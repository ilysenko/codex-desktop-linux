#!/usr/bin/env node
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const {
  loadLinuxFeaturePatchDescriptors,
} = require("../../scripts/lib/linux-features.js");
const { applyWebviewAssetPatchDescriptors, normalizePatchDescriptors } = require("../../scripts/patches/engine.js");
const { createPatchReport } = require("../../scripts/lib/patch-report.js");
const {
  applyProjectGroupLastUpdatedSortPatch,
  descriptors,
} = require("./patch.js");
const currentProjectSource = [
  'function U(t,groups,items,O,chatRecency){let{chatSortMode:X,projectSortMode:Q}=t(f.by),',
  '{pinnedGroups:H,unpinnedGroups:j}=A.C(groups,N),B=new Set(items.filter(e=>e.isPinned).map(e=>e.key)),q,',
  'K=A.N({groups:H,hiddenTaskKeys:B,excludedTaskKeys:q}),V=A.N({groups:j,hiddenTaskKeys:B,excludedTaskKeys:q}),',
  '{chatSectionThreadKeys:C,threadKeys:D}=function(e){return{chatSectionThreadKeys:[],threadKeys:[]}}({spaceProjectKeys:q,getRecencyAt:chatRecency,items:items,manualThreadIds:[],projectGroups:groups,sortMode:X}),',
  'ei=e=>(function({getRecencyAt:g,items:i,manualThreadIds:m,sortMode:s}){return"manual"===s?manual(i,m).map(e=>e.key):recent(i,g).map(e=>e.key)})({getRecencyAt:O,items:e.threadKeys.flatMap(e=>[{key:e}]),manualThreadIds:[],sortMode:Q}),',
  'ea=V.map(e=>{let t=R.O(e.threadKeys,ei(e));return t===e.threadKeys?e:{...e,threadKeys:t}});',
  'return{projectGroups:ea,pinned:K}}',
].join("");
// Older-style indirect module-member calls remain accepted.
const indirectProjectSource = currentProjectSource.replace("=A.C(groups,N)", "=(0,A.C)(groups,N)")
  .replace("K=A.N({", "K=(0,A.N)({").replace("V=A.N({", "V=(0,A.N)({").replace("t=R.O(", "t=(0,R.O)(");
const chunk = (body) => "export const __rspack_esm_id=24191;export const __rspack_esm_ids=[24191];" +
  `export const __webpack_modules__={uSdb(e,t,n){${body}n.d(t,{U:()=>U})}};`;

function captureWarns(fn) {
  const originalWarn = console.warn;
  const warnings = [];
  console.warn = (message) => warnings.push(message);
  try {
    return { value: fn(), warnings };
  } finally {
    console.warn = originalWarn;
  }
}

function applyPatchTwice(source) {
  const patched = applyProjectGroupLastUpdatedSortPatch(source);
  const { value: secondPass, warnings } = captureWarns(() =>
    applyProjectGroupLastUpdatedSortPatch(patched),
  );
  assert.equal(secondPass, patched);
  assert.deepEqual(warnings, []);
  return patched;
}

function withFeatureConfig(enabled, fn) {
  const originalConfig = process.env.CODEX_LINUX_FEATURES_CONFIG;
  const tempDir = fs.mkdtempSync(
    path.join(os.tmpdir(), "project-group-last-updated-sort-"),
  );
  process.env.CODEX_LINUX_FEATURES_CONFIG = path.join(tempDir, "features.json");
  try {
    fs.writeFileSync(process.env.CODEX_LINUX_FEATURES_CONFIG, JSON.stringify({ enabled }));
    return fn();
  } finally {
    if (originalConfig == null) {
      delete process.env.CODEX_LINUX_FEATURES_CONFIG;
    } else {
      process.env.CODEX_LINUX_FEATURES_CONFIG = originalConfig;
    }
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
}

test("feature is disabled until selected", () => {
  const featuresRoot = path.resolve(__dirname, "..");
  withFeatureConfig([], () => {
    assert.equal(
      loadLinuxFeaturePatchDescriptors({ featuresRoot }).some(
        (descriptor) =>
          descriptor.id ===
          "feature:project-group-last-updated-sort:last-updated-project-groups",
      ),
      false,
    );
  });
  withFeatureConfig(["project-group-last-updated-sort"], () => {
    assert.equal(
      loadLinuxFeaturePatchDescriptors({ featuresRoot }).some(
        (descriptor) =>
          descriptor.id ===
          "feature:project-group-last-updated-sort:last-updated-project-groups",
      ),
      true,
    );
  });
});

for (const [label, source] of [["direct", currentProjectSource], ["indirect", indirectProjectSource]])
test(`Last updated reorders only unpinned project groups, with stable ties (${label} calls)`, () => {
  assert.notEqual(source, label === "direct" ? indirectProjectSource : currentProjectSource);
  const renderer = vm.runInNewContext(`
    const f={},N=new Set(["pinned"]);
    const A={C:(groups,pins)=>({pinnedGroups:groups.filter(g=>pins.has(g.id)),unpinnedGroups:groups.filter(g=>!pins.has(g.id))}),
      N:({groups})=>groups};
    const manual=items=>items;
    const recent=(items,recency)=>items.slice().sort((a,b)=>(recency(b.key)??0)-(recency(a.key)??0));
    const R={O:(old,updated)=>old.every((key,index)=>key===updated[index])?old:updated};
    ${applyPatchTwice(source)};U;
  `);
  const groups = [
    { id: "older", threadKeys: ["old", "missing"] },
    { id: "newer", threadKeys: ["less-recent", "new"] },
    { id: "tie", projectUpdatedAt: 9, threadKeys: [] },
    { id: "empty", projectUpdatedAt: 5, threadKeys: [] },
    { id: "pinned", projectUpdatedAt: 99, threadKeys: [] },
  ];
  const getRecencyAt = key => ({ old: 1, new: 9 })[key];
  const evaluate = mode => renderer(() => ({ chatSortMode: "manual", projectSortMode: mode }), groups, [], getRecencyAt, key => ({ old: 99, new: 1 })[key]);
  const updated = evaluate("updated_at");
  assert.deepEqual(Array.from(updated.projectGroups, e => e.id), ["newer", "tie", "empty", "older"]);
  assert.deepEqual(Array.from(updated.pinned, e => e.id), ["pinned"]);
  assert.deepEqual(Array.from(updated.projectGroups[0].threadKeys), ["new", "less-recent"]);
  assert.equal(updated.projectGroups[1], groups[2]);
  for (const mode of ["manual", "priority", "created_at"]) {
    assert.deepEqual(Array.from(evaluate(mode).projectGroups, e => e.id), ["older", "newer", "tie", "empty"]);
  }
  assert.deepEqual(groups.map(e => e.id), ["older", "newer", "tie", "empty", "pinned"]);
});

test("drift, duplicates, partial patches and altered helpers fail closed", () => {
  const patched = applyPatchTwice(currentProjectSource);
  for (const source of [
    currentProjectSource.replace("groups:j,hiddenTaskKeys:", "groups:H,hiddenTaskKeys:"),
    currentProjectSource.replace("ea=V.map", "ea=K.map"),
    currentProjectSource.replace("ei(e));return", "another(e));return"),
    currentProjectSource.replace("recent(i,g)", "recent(i,other)"),
    patched.replace("getRecencyAt:O,items:e.threadKeys", "getRecencyAt:other,items:e.threadKeys"),
    currentProjectSource.replace("projectGroups:ea,pinned", "projectGroups:K,pinned"),
    currentProjectSource + currentProjectSource,
    currentProjectSource + patched,
    patched.replace("Math.max(value", "Math.min(value"),
    patched.replace("(V,O):V", "(V,other):V"),
    patched.replace('"updated_at"===Q', '"updated_at"===X'),
  ]) {
    const { value, warnings } = captureWarns(() => applyProjectGroupLastUpdatedSortPatch(source));
    assert.equal(value, source);
    assert.equal(warnings.length, 1);
    assert.equal(descriptors[0].assetMatch(source), false);
  }
});

test("descriptor selects the unique sidebar chunk independently of chunk name", t => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "project-group-last-updated-sort-assets-"));
  t.after(() => fs.rmSync(tempDir, { recursive: true, force: true }));
  const assetsDir = path.join(tempDir, "webview", "assets", "async");
  const assetPath = path.join(assetsDir, "24191.7b05d5cf83.js");
  const unrelated = path.join(assetsDir, "1.0000000000.js");
  fs.mkdirSync(assetsDir, { recursive: true });
  fs.writeFileSync(assetPath, chunk(currentProjectSource));
  fs.writeFileSync(unrelated, chunk("let ec=null;"));
  const patch = () => {
    const report = createPatchReport();
    const { warnings } = captureWarns(() =>
      applyWebviewAssetPatchDescriptors(tempDir, normalizePatchDescriptors(descriptors), {}, report));
    return { entry: report.patches[0], warnings };
  };
  assert.equal(patch().entry.status, "applied");
  assert.equal(fs.readFileSync(assetPath, "utf8"), chunk(applyProjectGroupLastUpdatedSortPatch(currentProjectSource)));
  assert.equal(patch().entry.status, "already-applied");
  assert.equal(fs.readFileSync(unrelated, "utf8"), chunk("let ec=null;"));

  fs.writeFileSync(assetPath, chunk(currentProjectSource));
  fs.writeFileSync(path.join(assetsDir, "2.0000000000.js"), chunk(currentProjectSource));
  const { entry, warnings } = patch();
  assert.notEqual(entry.status, "applied");
  assert.equal(warnings.length, 1);
  assert.equal(fs.readFileSync(assetPath, "utf8"), chunk(currentProjectSource));
  assert.equal(fs.readFileSync(path.join(assetsDir, "2.0000000000.js"), "utf8"), chunk(currentProjectSource));
});

const signedApp = process.env.CODEX_SIGNED_EXTRACTED_APP;
test("the signed official webview has one patchable project-group sorter", { skip: signedApp == null }, () => {
  const { findWebviewAssetsContaining } = require("../../scripts/patches/lib/assets.js");
  const sources = findWebviewAssetsContaining(signedApp, descriptors[0].assetNeedles)
    .map((name) => fs.readFileSync(path.join(signedApp, "webview", "assets", name), "utf8"))
    .filter(descriptors[0].assetMatch);
  assert.equal(sources.length, 1);
  const patched = applyPatchTwice(sources[0]);
  assert.notEqual(patched, sources[0]);
});
