"use strict";

const fs = require("node:fs");
const crypto = require("node:crypto");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

function requireSafeOfficialAppRoot(candidate, label) {
  const appRoot = path.resolve(candidate);
  const rootStat = fs.lstatSync(appRoot, { throwIfNoEntry: false });
  if (!rootStat?.isDirectory() || rootStat.isSymbolicLink()) {
    throw new Error(`${label} is missing or unsafe: ${appRoot}`);
  }
  for (const [relativePath, executable] of [
    ["ChatGPT", true],
    [path.join("resources", "app.asar"), false],
    [path.join("resources", "webview.asar"), false],
  ]) {
    const target = path.join(appRoot, relativePath);
    const stat = fs.lstatSync(target, { throwIfNoEntry: false });
    if (!stat?.isFile() || stat.isSymbolicLink() || (executable && (stat.mode & 0o111) === 0)) {
      throw new Error(`${label} has a missing or unsafe ${relativePath}: ${target}`);
    }
  }
  return appRoot;
}

function extractAsar(archive, destination) {
  const configured = process.env.CODEX_ASAR_BIN;
  const command = configured || "npx";
  const args = configured
    ? ["extract", archive, destination]
    : ["--yes", "@electron/asar", "extract", archive, destination];
  const result = spawnSync(command, args, { encoding: "utf8" });
  if (result.error || result.status !== 0) {
    const detail = result.error?.message || result.stderr?.trim() || `exit ${result.status}`;
    throw new Error(`Could not extract verified webview.asar: ${detail}`);
  }
}

function officialFeatureScratchRoot(env = process.env, home = os.homedir()) {
  const cacheHome = env.XDG_CACHE_HOME || path.join(home, ".cache");
  const root = path.resolve(cacheHome, "codex-desktop-dev");
  fs.mkdirSync(root, { recursive: true });
  return root;
}

function makeOfficialFeatureScratchDirectory(prefix, options = {}) {
  const root = options.root ?? officialFeatureScratchRoot(options.env, options.home);
  fs.mkdirSync(root, { recursive: true });
  return fs.mkdtempSync(path.join(root, prefix));
}

function safeTreeManifest(root) {
  const entries = [];
  const visit = (directory, relativeDirectory = "") => {
    const children = fs.readdirSync(directory, { withFileTypes: true })
      .sort((left, right) => left.name.localeCompare(right.name, "en"));
    for (const entry of children) {
      const relative = path.join(relativeDirectory, entry.name);
      const absolute = path.join(directory, entry.name);
      const stat = fs.lstatSync(absolute);
      if (stat.isSymbolicLink()) {
        throw new Error(`Official webview tree contains an unsafe symlink: ${absolute}`);
      }
      if (stat.isDirectory()) {
        entries.push([relative, "directory"]);
        visit(absolute, relative);
      } else if (stat.isFile()) {
        entries.push([
          relative,
          "file",
          crypto.createHash("sha256").update(fs.readFileSync(absolute)).digest("hex"),
        ]);
      } else {
        throw new Error(`Official webview tree contains an unsupported entry: ${absolute}`);
      }
    }
  };
  visit(root);
  return entries;
}

function ensureExtractedOfficialWebview(
  extractedAsar,
  appRoot,
  extractor = extractAsar,
  scratchOptions = {},
) {
  const extractedRoot = path.resolve(extractedAsar);
  const webview = path.join(extractedRoot, "webview");
  const existing = fs.lstatSync(webview, { throwIfNoEntry: false });
  if (existing != null && (!existing.isDirectory() || existing.isSymbolicLink())) {
    throw new Error(`Extracted official webview root is unsafe: ${webview}`);
  }

  const archive = path.join(appRoot, "resources", "webview.asar");
  const temporary = makeOfficialFeatureScratchDirectory("official-webview-", scratchOptions);
  try {
    extractor(archive, temporary);
    const stagedWebview = path.join(temporary, "webview");
    const stagedStat = fs.lstatSync(stagedWebview, { throwIfNoEntry: false });
    if (!stagedStat?.isDirectory() || stagedStat.isSymbolicLink()) {
      throw new Error("Verified webview.asar is missing a safe webview root");
    }
    if (existing != null) {
      const expected = safeTreeManifest(stagedWebview);
      const actual = safeTreeManifest(webview);
      if (JSON.stringify(actual) !== JSON.stringify(expected)) {
        throw new Error("Existing extracted webview does not match the verified webview.asar");
      }
      return false;
    }
    fs.cpSync(stagedWebview, webview, { recursive: true, errorOnExist: true });
    return true;
  } finally {
    fs.rmSync(temporary, { recursive: true, force: true });
  }
}

function resolveOfficialAppRoot(extractedAsar, explicitAppRoot) {
  if (explicitAppRoot != null && explicitAppRoot !== "") {
    return requireSafeOfficialAppRoot(explicitAppRoot, "Official app root");
  }
  const watchdogAppRoot = path.join(
    path.dirname(path.resolve(extractedAsar)),
    "upstream",
    "usr",
    "lib",
    "chatgpt",
  );
  return requireSafeOfficialAppRoot(
    watchdogAppRoot,
    "Adjacent verified-package app root",
  );
}

module.exports = {
  ensureExtractedOfficialWebview,
  makeOfficialFeatureScratchDirectory,
  officialFeatureScratchRoot,
  requireSafeOfficialAppRoot,
  resolveOfficialAppRoot,
};
