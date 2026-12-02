"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const {
  ensureExtractedOfficialWebview,
  makeOfficialFeatureScratchDirectory,
  officialFeatureScratchRoot,
  resolveOfficialAppRoot,
} = require("./official-linux-feature-runtime.js");

function temporaryDirectory(t) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "official-feature-runtime-"));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  return directory;
}

function writeOfficialApp(root) {
  fs.mkdirSync(path.join(root, "resources"), { recursive: true });
  fs.writeFileSync(path.join(root, "ChatGPT"), "official-runtime", { mode: 0o755 });
  fs.writeFileSync(path.join(root, "resources", "app.asar"), "signed-asar");
  fs.writeFileSync(path.join(root, "resources", "webview.asar"), "signed-webview-asar");
}

test("official feature audit merges the verified split webview payload", (t) => {
  const root = temporaryDirectory(t);
  const extractedAsar = path.join(root, "extracted-asar");
  const appRoot = path.join(root, "signed-app");
  fs.mkdirSync(extractedAsar);
  writeOfficialApp(appRoot);
  const calls = [];

  const extractor = (archive, destination) => {
    calls.push(archive);
    fs.mkdirSync(path.join(destination, "webview", "assets"), { recursive: true });
    fs.writeFileSync(path.join(destination, "webview", "assets", "runtime.js"), "verified");
  };
  const scratchOptions = { root: path.join(root, "cache") };
  assert.equal(ensureExtractedOfficialWebview(extractedAsar, appRoot, extractor, scratchOptions), true);
  assert.deepEqual(calls, [path.join(appRoot, "resources", "webview.asar")]);
  assert.equal(
    fs.readFileSync(path.join(extractedAsar, "webview", "assets", "runtime.js"), "utf8"),
    "verified",
  );
  assert.equal(ensureExtractedOfficialWebview(extractedAsar, appRoot, extractor, scratchOptions), false);
  assert.deepEqual(calls, [
    path.join(appRoot, "resources", "webview.asar"),
    path.join(appRoot, "resources", "webview.asar"),
  ]);
});

test("official feature audit rejects stale or mismatched extracted webview trees", (t) => {
  const root = temporaryDirectory(t);
  const extractedAsar = path.join(root, "extracted-asar");
  const appRoot = path.join(root, "signed-app");
  fs.mkdirSync(path.join(extractedAsar, "webview", "assets"), { recursive: true });
  writeOfficialApp(appRoot);
  const extractVerified = (_archive, destination) => {
    fs.mkdirSync(path.join(destination, "webview", "assets"), { recursive: true });
    fs.writeFileSync(path.join(destination, "webview", "assets", "runtime.js"), "verified");
  };
  const scratchOptions = { root: path.join(root, "cache") };

  fs.writeFileSync(path.join(extractedAsar, "webview", "assets", "runtime.js"), "stale");
  assert.throws(
    () => ensureExtractedOfficialWebview(extractedAsar, appRoot, extractVerified, scratchOptions),
    /does not match the verified webview\.asar/u,
  );
  fs.writeFileSync(path.join(extractedAsar, "webview", "assets", "runtime.js"), "verified");
  fs.writeFileSync(path.join(extractedAsar, "webview", "assets", "foreign.js"), "foreign");
  assert.throws(
    () => ensureExtractedOfficialWebview(extractedAsar, appRoot, extractVerified, scratchOptions),
    /does not match the verified webview\.asar/u,
  );
});

test("official feature scratch defaults to the persistent cache, never OS temporary storage", (t) => {
  const root = temporaryDirectory(t);
  const home = path.join(root, "home");
  const osTemporary = path.resolve(os.tmpdir());
  const scratchRoot = officialFeatureScratchRoot({}, home);
  assert.equal(scratchRoot, path.join(home, ".cache", "codex-desktop-dev"));
  assert.notEqual(scratchRoot, osTemporary);
  const work = makeOfficialFeatureScratchDirectory("audit-", { env: {}, home });
  assert.equal(path.dirname(work), scratchRoot);
});

test("official feature audit rejects malformed split webview payloads", (t) => {
  const root = temporaryDirectory(t);
  const extractedAsar = path.join(root, "extracted-asar");
  const appRoot = path.join(root, "signed-app");
  fs.mkdirSync(extractedAsar);
  writeOfficialApp(appRoot);

  assert.throws(
    () => ensureExtractedOfficialWebview(
      extractedAsar,
      appRoot,
      () => {},
      { root: path.join(root, "cache") },
    ),
    /missing a safe webview root/u,
  );
});

test("official feature audit accepts an explicit verified app root", (t) => {
  const root = temporaryDirectory(t);
  const extractedAsar = path.join(root, "extracted-asar");
  const appRoot = path.join(root, "signed-app");
  fs.mkdirSync(extractedAsar);
  writeOfficialApp(appRoot);

  assert.equal(resolveOfficialAppRoot(extractedAsar, appRoot), appRoot);
});

test("official feature audit finds the watchdog's adjacent verified payload", (t) => {
  const root = temporaryDirectory(t);
  const extractedAsar = path.join(root, "app-asar");
  const appRoot = path.join(root, "upstream", "usr", "lib", "chatgpt");
  fs.mkdirSync(extractedAsar);
  writeOfficialApp(appRoot);

  assert.equal(resolveOfficialAppRoot(extractedAsar), appRoot);
});

test("official feature audit rejects missing or unsafe runtime evidence", (t) => {
  const root = temporaryDirectory(t);
  const extractedAsar = path.join(root, "app-asar");
  const appRoot = path.join(root, "signed-app");
  const foreignRoot = path.join(root, "foreign-app");
  fs.mkdirSync(extractedAsar);
  writeOfficialApp(appRoot);
  writeOfficialApp(foreignRoot);

  fs.rmSync(path.join(appRoot, "ChatGPT"));
  fs.symlinkSync(path.join(foreignRoot, "ChatGPT"), path.join(appRoot, "ChatGPT"));
  assert.throws(
    () => resolveOfficialAppRoot(extractedAsar, appRoot),
    /missing or unsafe ChatGPT/u,
  );
  assert.throws(
    () => resolveOfficialAppRoot(extractedAsar),
    /Adjacent verified-package app root is missing or unsafe/u,
  );
});
