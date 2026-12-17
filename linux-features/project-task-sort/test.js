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
  applyProjectTaskSortPatch,
  matchesProjectTaskSortContract,
  descriptors,
} = require("./patch.js");

// The local row uses the same timestamp selector as the populated
// conversation resolver; pending rows never call it.
const currentProjectSource = [
  'function local(s,t,n){return {kind:"local",key:z.z(K.A(t,n,s.hostId)),at:choose(s,t(V.W)),summary:s}}',
  'function pending(n){return {kind:"local",key:n.key,at:n.createdAt,summary:null,pendingThreadStart:n}}',
  'function resolve(e,t,n){let r=lookup(e,t,e(cache,t));return null==r?0:choose(r,n)}',
  'function choose(e,t){return finite("updated_at"===t?e.recencyAt??e.updatedAt:e.createdAt,e.createdAt)}',
  'function finite(e,t){return null!=e&&Number.isFinite(e)?e:null!=t&&Number.isFinite(t)?t:0}',
].join("");
const chunk = (body) => "export const __rspack_esm_id=24191;export const __rspack_esm_ids=[24191];" +
  `export const __webpack_modules__={YZnq(e,t,n){${body}n.d(t,{choose:()=>choose})}};`;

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
  const patched = applyProjectTaskSortPatch(source);
  const { value: secondPass, warnings } = captureWarns(() =>
    applyProjectTaskSortPatch(patched),
  );
  assert.equal(secondPass, patched);
  assert.deepEqual(warnings, []);
  return patched;
}

function timestampFunction(source = currentProjectSource, select = "choose") {
  const patched = applyPatchTwice(source);
  const context = {};
  vm.runInNewContext(`${patched};globalThis.timestamp=${select}`, context);
  return context.timestamp;
}

function withFeatureConfig(enabled, fn) {
  const originalConfig = process.env.CODEX_LINUX_FEATURES_CONFIG;
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "project-task-sort-"));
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
      loadLinuxFeaturePatchDescriptors({ featuresRoot })
        .some((descriptor) => descriptor.id === "feature:project-task-sort:creation-time"),
      false,
    );
  });
  withFeatureConfig(["project-task-sort"], () => {
    assert.equal(
      loadLinuxFeaturePatchDescriptors({ featuresRoot })
        .some((descriptor) => descriptor.id === "feature:project-task-sort:creation-time"),
      true,
    );
  });
});

test("populated local summaries recover Created time from UUIDv7 IDs", () => {
  const timestamp = timestampFunction();
  const older = { conversationId: "019e0000-0000-7000-8000-000000000001", recencyAt: 400 };
  const newer = { conversationId: "019f0000-0000-7000-8000-000000000002", recencyAt: 100 };
  assert.equal(timestamp(older, "created_at"), Number.parseInt("019e00000000", 16));
  assert.ok(timestamp(newer, "created_at") > timestamp(older, "created_at"));
  assert.equal(timestamp(older, "updated_at"), 400);
});

test("explicit timestamps, pending rows and Updated behavior are preserved", () => {
  const patched = applyPatchTwice(currentProjectSource);
  const timestamp = timestampFunction();
  const local = { conversationId: "019e0000-0000-7000-8000-000000000001", recencyAt: 400, updatedAt: 300 };
  assert.equal(timestamp({ ...local, createdAt: 123 }, "created_at"), 123);
  assert.equal(timestamp({ ...local, createdAt: 123, recencyAt: null, updatedAt: null }, "updated_at"), 123);
  assert.equal(vm.runInNewContext(`${patched};pending({createdAt:900}).at`), 900);
  for (const conversationId of ["legacy-id", "019e0000-0000-7000-7000-000000000001", "019e0000-0000-7garbage", null]) {
    assert.equal(timestamp({ ...local, conversationId }, "created_at"), 400);
  }
});

test("summaries without an ID fall back without disturbing explicit timestamps", () => {
  const timestamp = timestampFunction();
  assert.equal(timestamp({ recencyAt: 123, updatedAt: 90 }, "created_at"), 123);
  assert.equal(timestamp({ updatedAt: 90 }, "created_at"), 90);
  assert.equal(timestamp({ conversationId: { unexpected: true }, createdAt: 0, updatedAt: 90 }, "created_at"), 0);
  assert.equal(timestamp({}, "created_at"), 0);
});

test("semantic matching is independent of minified aliases", () => {
  const renamed = currentProjectSource.replaceAll("choose", "creationTimestamp")
    .replaceAll("finite", "useFinite").replaceAll("resolve", "resolveSummary");
  const timestamp = timestampFunction(renamed, "creationTimestamp");
  assert.equal(
    timestamp({ conversationId: "019e0000-0000-7000-8000-000000000001" }, "created_at"),
    Number.parseInt("019e00000000", 16),
  );
});

test("indirect module-member calls in the local row are still recognized", () => {
  const indirect = currentProjectSource.replace("key:z.z(K.A(t,n,s.hostId))", "key:(0,z.z)((0,K.A)(t,n,s.hostId))");
  assert.notEqual(indirect, currentProjectSource);
  assert.equal(matchesProjectTaskSortContract(indirect), true);
  assert.notEqual(applyPatchTwice(indirect), indirect);
});

test("drift and duplicate semantic comparators fail closed byte-identically", () => {
  const patched = applyProjectTaskSortPatch(currentProjectSource);
  const drifted = currentProjectSource.replace(":e.createdAt,e.createdAt)", ":e.otherAt,e.createdAt)");
  for (const source of [
    drifted,
    currentProjectSource.replace("summary:s}", "summary:n}"),
    currentProjectSource + currentProjectSource,
    currentProjectSource + drifted,
    patched + currentProjectSource,
    patched.replace("replaceAll", "replace"),
  ]) {
    const { value, warnings } = captureWarns(() => applyProjectTaskSortPatch(source));
    assert.equal(value, source);
    assert.equal(warnings.length, 1);
    assert.match(warnings[0], /one unique current project task timestamp comparator/);
    assert.equal(matchesProjectTaskSortContract(source), false);
  }
});

test("descriptor locates one semantic rspack chunk and rejects missing or ambiguous chunks", () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "project-task-sort-assets-"));
  try {
    const assetsDir = path.join(tempDir, "webview", "assets");
    fs.mkdirSync(path.join(assetsDir, "async"), { recursive: true });
    const target = path.join(assetsDir, "async", "24191.7b05d5cf83.js");
    fs.writeFileSync(target, chunk(currentProjectSource));
    fs.writeFileSync(path.join(assetsDir, "async", "1.0000000000.js"), chunk("function other(){}"));
    const run = () => {
      const report = createPatchReport();
      const { warnings } = captureWarns(() =>
        applyWebviewAssetPatchDescriptors(tempDir, normalizePatchDescriptors(descriptors), {}, report));
      return { report: report.patches[0], warnings };
    };

    let result = run();
    assert.equal(result.report.status, "applied");
    assert.equal(result.report.assetName, "async/24191.7b05d5cf83.js");
    assert.equal(fs.readFileSync(target, "utf8"), chunk(applyProjectTaskSortPatch(currentProjectSource)));
    assert.equal(run().report.status, "already-applied");

    fs.writeFileSync(target, chunk(currentProjectSource));
    const duplicate = path.join(assetsDir, "async", "2.0000000000.js");
    fs.writeFileSync(duplicate, chunk(currentProjectSource));
    result = run();
    assert.notEqual(result.report.status, "applied");
    assert.equal(fs.readFileSync(target, "utf8"), chunk(currentProjectSource));
    assert.equal(fs.readFileSync(duplicate, "utf8"), chunk(currentProjectSource));

    fs.rmSync(duplicate);
    fs.rmSync(target);
    result = run();
    assert.notEqual(result.report.status, "applied");
    assert.equal(result.warnings.length, 1);
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});


const signedApp = process.env.CODEX_SIGNED_EXTRACTED_APP;
test("the signed official webview has one patchable project-task timestamp selector", { skip: signedApp == null }, () => {
  const { findWebviewAssetsContaining } = require("../../scripts/patches/lib/assets.js");
  const sources = findWebviewAssetsContaining(signedApp, descriptors[0].assetNeedles)
    .map(name => fs.readFileSync(path.join(signedApp, "webview", "assets", name), "utf8"))
    .filter(descriptors[0].assetMatch);
  assert.equal(sources.length, 1);
  const [signed] = sources;
  // The signed renderer projects the live list's source thread ID onto its
  // summary, and likewise normalizes the source thread ID for catalog rows.
  // The producers live in a sibling chunk of the comparator.
  const producers = findWebviewAssetsContaining(signedApp, ["getListSummary(", "createdAt:1e3*"])
    .map(name => fs.readFileSync(path.join(signedApp, "webview", "assets", name), "utf8"));
  assert.equal(producers.length, 1);
  const [producer] = producers;
  const liveProducer = producer.match(/getListSummary\(\w+\)\{[^{}]{0,250}?([\w$]+)\(\w+,this\.access\.getHostId\(\)\)/);
  assert.ok(liveProducer, "live list summary producer is missing");
  const { escapeRegExp } = require("../../scripts/patches/lib/minified-js.js");
  assert.match(producer, new RegExp(
    String.raw`function ${escapeRegExp(liveProducer[1])}\((?<thread>[\w$]+),(?<host>[\w$]+)\)\{` +
      String.raw`let (?<saved>[\w$]+)=null==\k<thread>\.latestThreadSettings&&"resumed"!==\k<thread>\.resumeState\?\k<thread>\.savedModelSettings:void 0;` +
      String.raw`return\{conversationId:\k<thread>\.id,forkedFromId:\k<thread>\.forkedFromId,hostId:\k<thread>\.hostId\?\?\k<host>,` +
      String.raw`createdAt:\k<thread>\.createdAt,updatedAt:\k<thread>\.updatedAt,recencyAt:\k<thread>\.recencyAt,`,
  ));
  assert.match(producer, /function [\w$]+\(([\w$]+),[\w$]+\)\{return\{conversationId:(?:\(0,[\w$]+\.[\w$]+\)|[\w$]+\.[\w$]+)\(\1\.threadId\),hostId:\1\.hostId,createdAt:1e3\*\1\.sourceCreatedAt,/);
  assert.notEqual(applyPatchTwice(signed), signed);
});
