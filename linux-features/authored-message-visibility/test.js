"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const vm = require("node:vm");
const test = require("node:test");
const {
  applyAuthoredMessageVisibilityPatch: apply,
  descriptors,
  matchesAuthoredMessageVisibilityContract: matchesContract,
} = require("./patch.js");
const { loadLinuxFeaturePatchDescriptors } = require("../../scripts/lib/linux-features.js");
const { applyWebviewAssetPatchDescriptors } = require("../../scripts/patches/engine.js");
const { createPatchReport, captureWarnings, enabledFeatureFailuresFromReport } = require("../../scripts/lib/patch-report.js");

// Current signed rspack/SWC partition loop with the inlined classifier and
// direct module-member calls, anchored by semantics rather than the chunk
// filename or minified aliases.
const fixture = 'function xO(e,{hasFollowingFinalAnswer:t=!1,isTurnInProgress:n=!1,keepMcpAppEntriesPersistent:a=!1,mcpServerStatuses:l,renderMcpApps:i=!1}={}){let s=[],r=[],o=[],d=[],c=null,u={keepMcpAppEntriesPersistent:a,mcpServerStatuses:l,renderMcpApps:i,isPersistentDynamicTool:x.Q},m=t?e.length:e.findLastIndex(h.H);for(let[t,a]of e.entries()){var p,f;if("standalone"===a.kind&&"worked-for"===a.item.item.type){c=a.item.item;continue}if("standalone"===a.kind&&"realtime-transcript"===a.item.item.type){0===r.length?d.push(a):(r.push(a),o.push(a));continue}r.push(a),n&&m>=0&&t>m||"standalone"===a.kind&&(h.G(a.item.item,u)||(p=a.item.item,f=t<m,"assistant-message"===p.type?g.Y(p):"user-message"===p.type&&("pending"===p.steeringStatus||!0===p.followsInterruptedFinalAnswer||"accepted"===p.steeringStatus&&null==p.questionReplies&&null==p.codexDelegation&&!p.isToolOutput||!0===p.wasInHistoryPreview||"not-sent"===p.deliveryStatus||!0===p.hookFeedback||!f)))?o.push(a):s.push(a)}return{collapsibleUnits:s,expandedUnits:r,persistentUnits:o,preToggleUnits:d,workedForItem:c}}';
// The bundler can also emit the indirect `(0,ns.member)(arg)` call form.
const indirectFixture = fixture.replace("h.G(a.item.item,u)", "(0,h.G)(a.item.item,u)").replace("g.Y(p)", "(0,g.Y)(p)");
const upstreamOwnedFixture = 'function m(e){return!e.isToolOutput&&null==e.questionReplies}function f(e,t,n=!1){return s.E(e)?{kind:"subagents"}:"keep"===t&&"user-message"===e.type&&m(e)?{kind:"input"}:"work"===t&&n?{kind:"pending-answer"}:"commentary"===t&&"assistant-message"===e.type?{kind:"commentary",streaming:!e.completed}:{kind:t}}function g(e,t=!1){return"not-sent"===e.deliveryStatus||"pending"===e.steeringStatus||!t&&(e.isToolOutput||null!=e.codexDelegation)||null!=e.questionReplies?"keep":"bubble"}function b(e){return s.E(e)?"keep":"assistant-message"===e.type?r.v(e):"user-message"===e.type?g(e):void 0}';
const isTool = (item, options) => item.type === "user-input-response" ? !item.completed :
  item.type === "mcp-tool-call" && item.interactive ? options.keepMcpAppEntriesPersistent : item.type === "dynamic-tool-call" && item.interactive === true;
function partition(source, units, options) {
  return vm.runInNewContext(source + ";xO", {
    g: { Y: item => item.final === true },
    h: { G: isTool, H: item => item.kind === "standalone" && item.item.item.type === "assistant-message" && item.item.item.final === true },
    x: { Q: () => false },
  })(units, options);
}
const unit = (type, id, extra = {}) => ({kind:"standalone",item:{item:{type,id,...extra}}});
const ids = units => Array.from(units, unit => unit.item.item.id);

test("commentary stays visible in order while tools collapse; expansion contains each item once", () => {
  const units = [unit("assistant-message","c1"),unit("exec","tool"),unit("user-message","steering",{steeringStatus:"accepted"}),unit("assistant-message","c2"),unit("user-message","ordinary"),unit("user-message","interrupted",{followsInterruptedFinalAnswer:true}),unit("user-message","hook",{hookFeedback:true})];
  assert.deepEqual(ids(partition(fixture,units,{hasFollowingFinalAnswer:true}).persistentUnits), ["steering","interrupted","hook"]);
  const patched = apply(fixture);
  assert.notEqual(patched, fixture);
  for (let toggle = 0; toggle < 3; toggle++) {
    const result = partition(patched, units);
    assert.deepEqual(ids(result.persistentUnits), ["c1","steering","c2","ordinary","interrupted","hook"]);
    assert.deepEqual(ids(result.collapsibleUnits), ["tool"]);
    assert.deepEqual(ids(result.expandedUnits), ids(units));
  }
  assert.equal(apply(patched), patched);
});

test("tool exceptions, grouped activity and worked-for handling remain upstream-owned", () => {
  const tools = [unit("exec","exec"),unit("dynamic-tool-call","dynamic",{interactive:true}),unit("mcp-tool-call","mcp",{interactive:true}),unit("worked-for","duration")];
  const options = {hasFollowingFinalAnswer:true,keepMcpAppEntriesPersistent:true};
  assert.equal(JSON.stringify(partition(apply(fixture),tools,options)),JSON.stringify(partition(fixture,tools,options)));
  const group = {kind:"group",items:[]};
  assert.equal(partition(apply(fixture),[group]).collapsibleUnits[0],group);
});

test("missing, duplicate, mixed and changed classifiers remain byte-identical with actionable warnings", () => {
  const patched = apply(fixture);
  for (const source of ["",fixture+fixture,patched+patched,fixture+patched,fixture.replace('"not-sent"===p.deliveryStatus','"queued"===p.deliveryStatus'),fixture.replace("p=a.item.item","p=a.item.other"),fixture.replace("||!f)))","||!f||!0===p.extra)))"),patched.replace("?!0||g.Y(p)","?g.Y(p)")]) {
    const result = captureWarnings(() => apply(source));
    assert.equal(result.value,source);
    assert.equal(result.warnings.length,1);
    assert.match(result.warnings[0],/Disable authored-message-visibility and rebuild/);
  }
});

test("classifier aliases and both call forms patch to the same behavior", () => {
  const source = fixture.replace(/\bp\b/g,"itemAlias");
  assert.deepEqual(ids(partition(apply(source),[unit("assistant-message","c")] ).persistentUnits),["c"]);
  const units = [unit("assistant-message","c1"),unit("exec","tool"),unit("user-message","ordinary")];
  const patched = apply(indirectFixture);
  assert.notEqual(patched, indirectFixture);
  assert.equal(apply(patched), patched);
  assert.deepEqual(ids(partition(patched,units).persistentUnits),["c1","ordinary"]);
  assert.deepEqual(ids(partition(patched,units).collapsibleUnits),["tool"]);
});

test("current activity roles already keep authored rows outside collapsible work", () => {
  assert.equal(matchesContract(upstreamOwnedFixture), true);
  assert.equal(apply(upstreamOwnedFixture), upstreamOwnedFixture);
  for (const drifted of [
    upstreamOwnedFixture.replace('?"keep":"bubble"', '?"keep":"work"'),
    upstreamOwnedFixture.replace('{kind:"commentary",streaming:!e.completed}', '{kind:"work"}'),
    upstreamOwnedFixture + upstreamOwnedFixture,
  ]) {
    assert.equal(matchesContract(drifted), false);
    const result = captureWarnings(() => apply(drifted));
    assert.equal(result.value, drifted);
    assert.equal(result.warnings.length, 1);
  }
});

test("composes with reasoning-visibility at the shared partition loop in either order", () => {
  const reasoning = require("../reasoning-visibility/patch.js").descriptors.find((descriptor) => descriptor.id === "persistent");
  const quiet = (fn) => captureWarnings(fn);
  const first = quiet(() => reasoning.apply(apply(fixture)));
  const second = quiet(() => apply(reasoning.apply(fixture)));
  assert.deepEqual(first.warnings, []);
  assert.deepEqual(second.warnings, []);
  assert.equal(first.value, second.value);
  assert.match(first.value, /community-reasoning-visibility-persistent-current/);
  assert.notEqual(first.value, reasoning.apply(fixture));
  assert.equal(quiet(() => apply(first.value)).value, first.value);
  assert.equal(quiet(() => reasoning.apply(first.value)).value, first.value);
});

test("feature registration, duplicate chunk copies and enabled drift enforcement", () => {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(),"authored-visibility-"));
  try {
    const config = path.join(temp,"features.json");
    const assets = path.join(temp,"webview","assets");
    fs.mkdirSync(assets,{recursive:true});
    const options = {featuresRoot:path.join(__dirname,".."),featuresConfigPath:config};
    fs.writeFileSync(config,JSON.stringify({enabled:[]}));
    assert.deepEqual(loadLinuxFeaturePatchDescriptors(options),[]);
    fs.writeFileSync(config,JSON.stringify({enabled:["authored-message-visibility"]}));
    const loaded = loadLinuxFeaturePatchDescriptors(options);
    assert.equal(loaded.length,1);
    const file = path.join(assets,"async","366297.f0d89078fe.js");
    const routedFixture = upstreamOwnedFixture;
    for (const scenario of ["valid","already","missing","drift","duplicated","noise"]) {
      fs.rmSync(assets,{recursive:true,force:true}); fs.mkdirSync(assets,{recursive:true});
      const source = scenario === "drift" ? routedFixture.replace('?"keep":"bubble"', '?"keep":"work"') : routedFixture;
      fs.mkdirSync(path.dirname(file),{recursive:true});
      if (scenario !== "missing") fs.writeFileSync(file,source);
      // Rspack can duplicate the current role module, so every semantic owner
      // is accepted while needle-only noise fails enabled-feature enforcement.
      const other = path.join(assets,"async","918273.0a1b2c3d4e.js");
      if (["duplicated","noise"].includes(scenario)) {
        fs.mkdirSync(path.dirname(other),{recursive:true});
        fs.writeFileSync(other,scenario === "noise" ? descriptors[0].assetNeedles.join(";") : source);
      }
      const report = createPatchReport(); report.enabledFeatures=["authored-message-visibility"];
      captureWarnings(() => applyWebviewAssetPatchDescriptors(temp,loaded,{},report));
      if (["valid","already","duplicated"].includes(scenario)) {
        assert.equal(enabledFeatureFailuresFromReport(report).length,0);
        assert.equal(fs.readFileSync(file,"utf8"),apply(routedFixture));
        if (scenario === "duplicated") assert.equal(fs.readFileSync(other,"utf8"),routedFixture);
      } else {
        assert.equal(enabledFeatureFailuresFromReport(report).length,1);
        if (scenario !== "missing") assert.equal(fs.readFileSync(file,"utf8"),source);
      }
    }
  } finally { fs.rmSync(temp,{recursive:true,force:true}); }
});

const signedApp = process.env.CODEX_SIGNED_EXTRACTED_APP;
test("official signed webview has one complete classifier that patches to valid JavaScript", { skip: !signedApp }, () => {
  const { findWebviewAssetsContaining } = require("../../scripts/patches/lib/assets.js");
  const { patchBreaksJavaScriptSyntax } = require("../../scripts/patches/lib/javascript-syntax.js");
  const names = findWebviewAssetsContaining(signedApp, descriptors[0].assetNeedles);
  assert.ok(names.length >= 1);
  for (const name of names) {
    const source = fs.readFileSync(path.join(signedApp, "webview", "assets", name), "utf8");
    const result = captureWarnings(() => apply(source));
    assert.deepEqual(result.warnings, [], name);
    assert.equal(result.value, source, name);
    assert.equal(apply(result.value), result.value, name);
    assert.equal(patchBreaksJavaScriptSyntax(source, result.value), false, name);
  }
});
