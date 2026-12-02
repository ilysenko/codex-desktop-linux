"use strict";

const fs = require("node:fs");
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

function ensureExtractedOfficialWebview(extractedAsar, appRoot, extractor = extractAsar) {
  const extractedRoot = path.resolve(extractedAsar);
  const webview = path.join(extractedRoot, "webview");
  const existing = fs.lstatSync(webview, { throwIfNoEntry: false });
  if (existing != null) {
    if (!existing.isDirectory() || existing.isSymbolicLink()) {
      throw new Error(`Extracted official webview root is unsafe: ${webview}`);
    }
    return false;
  }

  const archive = path.join(appRoot, "resources", "webview.asar");
  const temporary = fs.mkdtempSync(path.join(os.tmpdir(), "codex-official-webview-"));
  try {
    extractor(archive, temporary);
    const stagedWebview = path.join(temporary, "webview");
    const stagedStat = fs.lstatSync(stagedWebview, { throwIfNoEntry: false });
    if (!stagedStat?.isDirectory() || stagedStat.isSymbolicLink()) {
      throw new Error("Verified webview.asar is missing a safe webview root");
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
  requireSafeOfficialAppRoot,
  resolveOfficialAppRoot,
};
