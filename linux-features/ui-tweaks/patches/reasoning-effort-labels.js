"use strict";

const fs = require("node:fs");
const path = require("node:path");
const zlib = require("node:zlib");

const ZH_CN_LOCALE_MODULE = "../locales/zh-CN.json";
const ENGLISH_REASONING_LABELS = Object.freeze({
  "composer.mode.local.reasoning.none.label": "None",
  "composer.mode.local.reasoning.minimal.label": "Minimal",
  "composer.mode.local.reasoning.medium.label": "Medium",
  "composer.mode.local.reasoning.high.label": "High",
  "composer.mode.local.reasoning.xhigh.label": "XHigh",
  "composer.mode.local.reasoning.max.label": "Max",
  "composer.mode.local.reasoning.ultra.label": "Ultra",
});
const IDENT = "[A-Za-z_$][\\w$]*";

function warn(message) {
  console.warn(`WARN: ${message} - skipping ui-tweaks reasoning label patch`);
}

function reasoningLabelConfig(context) {
  const defaults = context?.feature?.manifest?.tweaks?.reasoning?.keepEffortLabelsEnglish;
  const settings = context?.feature?.settings?.tweaks?.reasoning?.keepEffortLabelsEnglish;
  return {
    ...(defaults != null && typeof defaults === "object" && !Array.isArray(defaults) ? defaults : {}),
    ...(settings != null && typeof settings === "object" && !Array.isArray(settings) ? settings : {}),
  };
}

function enabled(context) {
  return reasoningLabelConfig(context).enabled !== false;
}

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

// The rspack webview loads each locale through one lazy map entry such as
// "../locales/zh-CN.json":function(){return i.e(547807).then(()=>i("F4or"))}.
// The locale file name is the only stable identity of the Simplified Chinese
// catalog; its chunk and module ids are captured from that entry, never assumed.
function zhCnLoaderPattern() {
  return new RegExp(
    `"${escapeRegExp(ZH_CN_LOCALE_MODULE)}":function\\(\\)\\{return (?<require>${IDENT})\\.e\\((?<chunk>\\d+)\\)` +
      `\\.then\\(\\(\\)=>\\k<require>\\("(?<module>[^"\\\\]+)"\\)\\)\\}`,
    "g",
  );
}

// The catalog module fetches two gzip-compressed JSON arrays, the shared
// message keys and the zh-CN values at the same indexes, and zips them:
// F4or(e,o,s){...Promise.all([t("assets/locales/keys.<h>.json.codex-gzip"),
// t("assets/locales/zh-CN.keys.<h>.<h>.json.codex-gzip")])...}
function localeCatalogPattern(moduleId) {
  const escaped = escapeRegExp(moduleId);
  return new RegExp(
    `(?:^|[,{])(?:"${escaped}"|${escaped})\\(${IDENT}(?:,${IDENT})*\\)\\{[\\s\\S]{0,800}?` +
      `Promise\\.all\\(\\[${IDENT}\\("(?<keys>assets/locales/keys\\.[^"\\\\/]+\\.json\\.codex-gzip)"\\),` +
      `${IDENT}\\("(?<values>assets/locales/zh-CN\\.[^"\\\\/]+\\.json\\.codex-gzip)"\\)\\]\\)`,
    "g",
  );
}

// Returns the catalog values with the reasoning labels kept in English, or
// throws when any label key is missing or ambiguous.
function applyEnglishReasoningLabels(keys, values) {
  if (!Array.isArray(keys) || !Array.isArray(values) || keys.length !== values.length) {
    throw new Error("Invalid Simplified Chinese compressed catalog");
  }
  const patched = [...values];
  const missingKeys = [];
  for (const [key, label] of Object.entries(ENGLISH_REASONING_LABELS)) {
    const indexes = keys.flatMap((candidate, index) => candidate === key ? [index] : []);
    if (indexes.length !== 1 || typeof values[indexes[0]] !== "string") {
      missingKeys.push(key);
      continue;
    }
    patched[indexes[0]] = label;
  }
  if (missingKeys.length > 0) {
    throw new Error(`Could not find exactly one ${missingKeys.join(", ")}`);
  }
  return patched;
}

// Relative to webview/assets: entry chunks plus lazily loaded async chunks.
function listWebviewScriptAssets(extractedDir) {
  const assetsDir = path.join(extractedDir, "webview", "assets");
  return ["", "async"].flatMap((directory) => {
    const dir = path.join(assetsDir, directory);
    if (!fs.existsSync(dir)) return [];
    return fs.readdirSync(dir, { withFileTypes: true })
      .filter((entry) => entry.isFile() && entry.name.endsWith(".js"))
      .map((entry) => (directory === "" ? entry.name : `${directory}/${entry.name}`));
  }).sort();
}

function readGzipJson(filePath) {
  return JSON.parse(zlib.gunzipSync(fs.readFileSync(filePath)).toString("utf8"));
}

function findZhCnLocaleCatalog(extractedDir) {
  const assetsDir = path.join(extractedDir, "webview", "assets");
  const assetNames = listWebviewScriptAssets(extractedDir);
  const loaders = [];
  for (const assetName of assetNames) {
    const source = fs.readFileSync(path.join(assetsDir, assetName), "utf8");
    if (source.includes(`"${ZH_CN_LOCALE_MODULE}":`)) loaders.push(...source.matchAll(zhCnLoaderPattern()));
  }
  if (loaders.length !== 1) {
    throw new Error(`Expected one Simplified Chinese locale loader, found ${loaders.length}`);
  }
  const { chunk, module: moduleId } = loaders[0].groups;
  const chunkPattern = new RegExp(`^async/${chunk}\\.[0-9a-f]+\\.js$`);
  const chunkAssets = assetNames.filter((assetName) => chunkPattern.test(assetName));
  if (chunkAssets.length !== 1) {
    throw new Error(`Expected one Simplified Chinese locale chunk ${chunk}, found ${chunkAssets.length}`);
  }
  const assetName = chunkAssets[0];
  const source = fs.readFileSync(path.join(assetsDir, assetName), "utf8");
  if (!source.startsWith(`export const __rspack_esm_ids=[${chunk}];`)) {
    throw new Error(`Simplified Chinese locale chunk ${assetName} does not declare rspack chunk ${chunk}`);
  }
  const catalogs = [...source.matchAll(localeCatalogPattern(moduleId))];
  if (catalogs.length !== 1) {
    throw new Error(`Expected one Simplified Chinese compressed catalog in ${assetName}, found ${catalogs.length}`);
  }
  const keysPath = path.join(extractedDir, "webview", catalogs[0].groups.keys);
  const valuesPath = path.join(extractedDir, "webview", catalogs[0].groups.values);
  for (const filePath of [keysPath, valuesPath]) {
    if (!fs.existsSync(filePath)) {
      throw new Error(`Simplified Chinese compressed catalog ${path.relative(extractedDir, filePath)} is missing`);
    }
  }
  return { keysPath, valuesPath };
}

function applyEnglishReasoningLabelsToApp(extractedDir, context = {}) {
  if (!enabled(context)) return { matched: 0, changed: 0 };
  try {
    const { keysPath, valuesPath } = findZhCnLocaleCatalog(extractedDir);
    const values = readGzipJson(valuesPath);
    const patched = applyEnglishReasoningLabels(readGzipJson(keysPath), values);
    const changed = patched.some((value, index) => value !== values[index]);
    if (changed) {
      fs.writeFileSync(valuesPath, zlib.gzipSync(Buffer.from(JSON.stringify(patched), "utf8")));
    }
    return { matched: 1, changed: Number(changed), targets: [path.relative(extractedDir, valuesPath)] };
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    warn(reason);
    return { matched: 0, changed: 0, reason };
  }
}

const descriptors = [
  {
    id: "reasoning-effort-labels-english",
    phase: "extracted-app:post-webview",
    order: 20_797,
    ciPolicy: "optional",
    enabled,
    apply: applyEnglishReasoningLabelsToApp,
  },
];

module.exports = {
  ENGLISH_REASONING_LABELS,
  ZH_CN_LOCALE_MODULE,
  applyEnglishReasoningLabels,
  applyEnglishReasoningLabelsToApp,
  descriptors,
  findZhCnLocaleCatalog,
};
