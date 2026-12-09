"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const vm = require("node:vm");
const test = require("node:test");
const { loadLinuxFeaturePatchDescriptors } = require("../../scripts/lib/linux-features.js");
const { normalizePatchDescriptors, applyWebviewAssetPatchDescriptors } = require("../../scripts/patches/engine.js");
const { createPatchReport } = require("../../scripts/lib/patch-report.js");
const { applySidebarHistoryPatch, matchesSidebarHistoryContract, descriptors } = require("./patch.js");

// Reduced fixture for the signed stable 26.1204 sidebar and linked-project gate.
const SIDEBAR = 'sHm2(e,t,n){var o=n("CAPS"),q=n("WORK");' +
  'let W=function(e,{get:t}){let n=t(o.G,{name:"chatgpt"}),r=n.isCapable||n.isLoading,a=t(q.U,e),' +
  'c="codex"===e&&!t(q.B,e),s="all";c||!r?s="codex":a.cloudThreadsAllowed||a.localThreadsAllowed||(s="chatgpt");' +
  'let l="tasks";c||t(q.U,"chatgpt").cloudThreadsAllowed?"all"===s&&(l="all"):l="chats";let u="list";' +
  'return{source:s,mode:u,workVisibility:a,conversationFilter:l,enabled:!c}};' +
  'let X="all";n.d(t,{},{On:W,vs:X})}';
const chunk = (...modules) => "export const __rspack_esm_id=24191;export const __rspack_esm_ids=[24191];" +
  `export const __webpack_modules__={${modules.join(",")}};`;
const CURRENT = chunk(SIDEBAR);

function load(source) {
  const marker = "export const __webpack_modules__=";
  const factories = vm.runInNewContext(`(${source.slice(source.indexOf(marker) + marker.length).replace(/;$/, "")})`);
  const exports = {};
  const require = Object.assign((id) => ({ CAPS: { G: "caps" }, WORK: { U: "work", B: "sharedSidebar" } })[id], {
    d: (target, _getters, values = {}) => Object.assign(target, values),
  });
  factories.sHm2({}, exports, require);
  return (product, { capable = true, cloud = true, local = true, sharedSidebar = false, chatCloud = cloud } = {}) => {
    const state = exports.On(product, {
      get: (atom, requestedProduct) => (atom === "caps"
        ? { isCapable: capable, isLoading: false }
        : atom === "sharedSidebar" ? sharedSidebar
          : { cloudThreadsAllowed: requestedProduct === "chatgpt" ? chatCloud : cloud, localThreadsAllowed: local }),
    });
    return [state.source, state.conversationFilter];
  };
}

test("Work availability makes the upstream ChatGPT sidebar mix histories; the patch keeps Chat only", () => {
  const upstream = load(CURRENT);
  const patched = load(applySidebarHistoryPatch(CURRENT));
  assert.deepEqual(upstream("chatgpt"), ["all", "all"]);
  assert.deepEqual(upstream("chatgpt", { cloud: false }), ["all", "chats"]);
  assert.deepEqual(patched("chatgpt"), ["chatgpt", "chats"]);
  assert.deepEqual(patched("chatgpt", { cloud: false }), ["chatgpt", "chats"]);
  assert.deepEqual(patched("chatgpt", { local: false }), ["chatgpt", "chats"]);
  for (const options of [{ cloud: false, local: false }, { capable: false }]) {
    assert.deepEqual(patched("chatgpt", options), upstream("chatgpt", options));
  }
});

test("the Codex product and other products keep the upstream selector", () => {
  const upstream = load(CURRENT);
  const patched = load(applySidebarHistoryPatch(CURRENT));
  for (const product of ["codex", "chatgpt_work"]) {
    for (const options of [{}, { cloud: false }, { local: false }, { cloud: false, local: false }, { capable: false }, { sharedSidebar: true, chatCloud: false }, { sharedSidebar: true, cloud: false, chatCloud: true }]) {
      assert.deepEqual(patched(product, options), upstream(product, options));
    }
  }
});

test("matching follows renamed aliases and applying twice is idempotent", () => {
  const renamed = chunk(SIDEBAR
    .replaceAll("s=", "$s=").replaceAll('===s', "===$s").replace("source:s", "source:$s")
    .replaceAll("a.", "$a.").replace(",a=t(", ",$a=t(").replace("workVisibility:a", "workVisibility:$a")
    .replaceAll("l=", "$l=").replace("conversationFilter:l", "conversationFilter:$l"));
  for (const source of [CURRENT, renamed]) {
    const patched = applySidebarHistoryPatch(source);
    assert.notEqual(patched, source);
    assert.equal(matchesSidebarHistoryContract(patched), true);
    assert.equal(applySidebarHistoryPatch(patched), patched);
    assert.ok(patched.endsWith(source.slice(source.indexOf("let u="))));
  }
  assert.deepEqual(load(applySidebarHistoryPatch(renamed))("chatgpt"), ["chatgpt", "chats"]);
});

test("missing, ambiguous, drifted, and partly patched contracts fail closed", () => {
  const original = console.warn;
  console.warn = () => {};
  try {
    for (const source of [
      "const unrelated=true;",
      chunk(SIDEBAR, SIDEBAR.replace("sHm2", "sHm3")),
      chunk(SIDEBAR, applySidebarHistoryPatch(CURRENT).match(/sHm2\(.*\}(?=\};$)/s)[0].replace("sHm2", "sHm3")),
      CURRENT.replace('s="all";', 's="codex";'),
      CURRENT.replace('let l="tasks";', 'let l="chats";'),
      CURRENT.replace("return{source:s,", "return{origin:s,"),
      CURRENT.replace("workVisibility:a", "workVisibility:n"),
      CURRENT.replace("conversationFilter:l", "conversationFilter:u"),
      applySidebarHistoryPatch(CURRENT).replace('"chatgpt"===e&&"chatgpt"===s?l="chats":', ""),
      applySidebarHistoryPatch(CURRENT).replace('if("chatgpt"===e&&"all"===s)s="chatgpt";', ""),
    ]) {
      assert.equal(matchesSidebarHistoryContract(source), false);
      assert.equal(applySidebarHistoryPatch(source), source);
    }
  } finally { console.warn = original; }
});

test("feature is opt-in and the descriptor selects one semantic rspack chunk", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "separate-chatgpt-sidebar-"));
  const previous = process.env.CODEX_LINUX_FEATURES_CONFIG;
  try {
    const config = path.join(dir, "features.json");
    process.env.CODEX_LINUX_FEATURES_CONFIG = config;
    const featuresRoot = path.resolve(__dirname, "..");
    const selected = () => loadLinuxFeaturePatchDescriptors({ featuresRoot })
      .filter(d => d.id === "feature:chatgpt-sidebar-separate-history:source-preference");
    fs.writeFileSync(config, JSON.stringify({ enabled: [] }));
    assert.equal(selected().length, 0);
    fs.writeFileSync(config, JSON.stringify({ enabled: ["chatgpt-sidebar-separate-history"] }));
    assert.equal(selected().length, 1);
    const assets = path.join(dir, "webview", "assets");
    fs.mkdirSync(path.join(assets, "async"), { recursive: true });
    const target = path.join(assets, "async", "24191.7b05d5cf83.js");
    fs.writeFileSync(target, CURRENT);
    fs.writeFileSync(path.join(assets, "async", "1.0000000000.js"), chunk('AAAA(e,t,n){let x=":\\"codex\\""}'));
    const report = createPatchReport();
    applyWebviewAssetPatchDescriptors(dir, normalizePatchDescriptors(descriptors), {}, report);
    assert.deepEqual(report.patches.map(({ status }) => status), ["applied"]);
    assert.equal(fs.readFileSync(target, "utf8"), applySidebarHistoryPatch(CURRENT));
  } finally {
    if (previous == null) delete process.env.CODEX_LINUX_FEATURES_CONFIG;
    else process.env.CODEX_LINUX_FEATURES_CONFIG = previous;
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

const signedApp = process.env.CODEX_SIGNED_EXTRACTED_APP;
test("the signed official webview has one patchable sidebar source contract", { skip: signedApp == null }, () => {
  const { findWebviewAssetsContaining } = require("../../scripts/patches/lib/assets.js");
  const assets = findWebviewAssetsContaining(signedApp, descriptors[0].assetNeedles);
  const sources = assets.map((name) => fs.readFileSync(path.join(signedApp, "webview", "assets", name), "utf8"));
  const matching = sources.filter(matchesSidebarHistoryContract);
  assert.equal(matching.length, 1);
  const patched = applySidebarHistoryPatch(matching[0]);
  assert.notEqual(patched, matching[0]);
  assert.equal(applySidebarHistoryPatch(patched), patched);
});
