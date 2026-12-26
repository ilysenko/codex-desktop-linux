"use strict";

const fs = require("node:fs");
const path = require("node:path");
const { findMatchingBrace } = require("../../scripts/patches/lib/minified-js.js");
const { listWebviewScriptAssets } = require("../../scripts/patches/lib/assets.js");

// Skydive on Linux: the official Linux build ships no Skydive code, so this
// feature brings its own (app/) and connects it to the app in three patches:
//
// - app: the three files, loaded by the app's entry script, preload script
//   and index.html. They talk over an IPC channel of their own and use
//   nothing of the app's bundled code;
// - settings-section: Settings → Skydive, as on macOS;
// - sidebar-button: the Skydive button right of the profile, as on macOS.
//
// Only the last two depend on the shape of the minified webview.

const MAIN_FILE = ".vite/build/codex-linux-skydive.js";
const PRELOAD = ".vite/build/preload.js";
const PRELOAD_BRIDGE = '.exposeInMainWorld("electronBridge"';
const INDEX = "webview/index.html";
const PAGE_FILE = "webview/assets/codex-linux-skydive.js";
const START = 'require("./codex-linux-skydive.js").start(require("electron"));\n';
const SCRIPT = '<script src="/assets/codex-linux-skydive.js"></script>';

function appSource(file) {
  return fs.readFileSync(path.join(__dirname, "app", file), "utf8");
}

function applyAppPatch(extractedDir) {
  const read = (file) => fs.readFileSync(path.join(extractedDir, file), "utf8");
  const write = (file, text) => fs.writeFileSync(path.join(extractedDir, file), text, "utf8");
  const entry = path.normalize(JSON.parse(read("package.json")).main);
  if (path.dirname(entry) !== path.dirname(MAIN_FILE)) throw Error(`the app starts from an unknown place, ${entry}`);
  const [main, preload, index] = [entry, PRELOAD, INDEX].map(read);
  if (main.includes(START)) return 0;
  if (!preload.includes(PRELOAD_BRIDGE)) throw Error("could not resolve the app's preload script");
  if (index.split("</head>").length !== 2) throw Error("could not resolve the head of index.html");
  write(MAIN_FILE, appSource("main.js"));
  write(PAGE_FILE, appSource("webview.js"));
  write(entry, START + main);
  write(PRELOAD, `${preload}\n${appSource("preload.js")}`);
  write(INDEX, index.replace("</head>", `${SCRIPT}</head>`));
  return 1;
}

// The official webview is an rspack build: every module is a factory inside
// `__webpack_modules__={id(module,exports,require){...},...}`, minified names
// are only unique inside one factory, and a module may be copied into several
// lazily loaded chunks.
const ID = "[A-Za-z_$][\\w$]*";
const REF = `${ID}(?:\\.${ID})*`;

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function rspackModules(source) {
  const start = source.indexOf("__webpack_modules__={");
  if (start < 0) return [];
  const header = new RegExp(`^,?("[^"]+"|${ID}|\\d+)(?:(?:\\(((?:${ID}(?:,${ID}){0,2})?)\\))|(?::(\\()?function\\(((?:${ID}(?:,${ID}){0,2})?)\\)))\\{`, "u");
  const modules = [];
  let index = start + "__webpack_modules__={".length;
  while (index < source.length) {
    const match = header.exec(source.slice(index, index + 200));
    if (match == null) break;
    const open = index + match[0].length - 1;
    const close = findMatchingBrace(source, open);
    if (close < 0) break;
    modules.push({ id: match[1], params: (match[2] ?? match[4]).split(","), start: open, end: close + 1 });
    index = close + 1;
    if (match[3] != null && source[index] === ")") index += 1;
  }
  return modules;
}

function moduleAt(source, index) {
  return rspackModules(source).find(({ start, end }) => start < index && index < end) ?? null;
}

// Module-level imports such as `var n=a("ABep"),r=a("QosV")`: names the
// inserted code may use from anywhere in its factory.
function moduleImports(body, requireParam) {
  const imports = new Set();
  if (requireParam == null) return imports;
  const require = escapeRegExp(requireParam);
  for (const match of body.matchAll(new RegExp(`[{};,]\\s*(?:var |let |const )?(${ID})=${require}\\("[^"]+"\\)(?=[,;])`, "gu"))) {
    imports.add(match[1]);
  }
  return imports;
}

function imported(imports, ...references) {
  return references.every((reference) => imports.has(reference.split(".")[0]));
}

function unique(source, pattern) {
  const matches = [...source.matchAll(pattern)];
  return matches.length === 1 ? matches[0] : null;
}

// One webview asset as text, with edits collected before anything is written.
function webviewAssets(extractedDir, needles) {
  const assetsDir = path.join(extractedDir, "webview", "assets");
  return listWebviewScriptAssets(extractedDir)
    .map((name) => ({ name, file: path.join(assetsDir, name) }))
    .map((asset) => ({ ...asset, source: fs.readFileSync(asset.file, "utf8") }))
    .filter(({ source }) => needles.some((needle) => source.includes(needle)));
}

// Every contract either recognises its upstream site as already patched,
// returns its edits, or throws; nothing is written unless all of them hold.
function applyContracts(extractedDir, needles, contracts) {
  const assets = webviewAssets(extractedDir, needles);
  const edits = new Map();
  for (const contract of contracts) {
    for (const { asset, start, end, text } of contract(assets)) {
      if (!edits.has(asset)) edits.set(asset, []);
      edits.get(asset).push({ start, end, text });
    }
  }
  for (const [asset, list] of edits) {
    list.sort((a, b) => b.start - a.start);
    for (let i = 1; i < list.length; i++) {
      if (list[i].end > list[i - 1].start) throw Error(`overlapping edits in ${asset.name}`);
    }
  }
  let changed = 0;
  for (const [asset, list] of edits) {
    let text = asset.source;
    for (const edit of list) text = text.slice(0, edit.start) + edit.text + text.slice(edit.end);
    fs.writeFileSync(asset.file, text, "utf8");
    changed += 1;
  }
  return changed;
}

// Runs a patch that throws, with nothing written, when the app has changed.
function failClosed(name, apply) {
  return (extractedDir) => {
    try {
      return { matched: true, changed: apply(extractedDir) };
    } catch (error) {
      console.warn(`WARN: ${error.message} - skipping ${name}`);
      return { matched: false, changed: 0, reason: error.message };
    }
  };
}

function extractedPatchStatus(result, warnings) {
  if (result?.matched !== true) {
    return { status: "skipped-optional", reason: result?.reason ?? warnings[0] ?? null };
  }
  return result.changed > 0 ? "applied" : "already-applied";
}

// Settings → Skydive. The Linux build still carries the macOS section's slug,
// `native-companion` (codex://settings/native-companion), in the settings
// navigation with its page, label and icon stubbed out, the entry hidden and
// the section left out of the section catalog. The patch fills in those five
// sites: the label "Skydive", a blossom icon, the entry made visible, the
// catalog entry where macOS has it (after appshots), and a page. The page is
// exported from the General settings module, so it is drawn by the same
// settings page frame and titled through the same slug lookup as every other
// section; its content is the element of app/webview.js.
const SETTINGS_SLUG = "native-companion";
const SETTINGS_ELEMENT = "codex-linux-skydive-settings";
const SETTINGS_PAGE = "codexLinuxSkydiveSettingsPage";
const NAV_ICON = '{16:"codex-linux-skydive-icon-16",20:"codex-linux-skydive-icon-20"}';
const NAV_LABEL = `"${SETTINGS_SLUG}":{id:"settings.nav.skydive",defaultMessage:"Skydive"}`;
const NAV_VISIBLE = `case"${SETTINGS_SLUG}":return{visible:!0,pending:!1};`;
const SETTINGS_NEEDLES = [`"${SETTINGS_SLUG}"`, "GeneralSettings:()=>", '{slug:"appshots"}'];

// The label map has General's message under both `native-companion` and
// `family`; every copy of the module gets the Skydive label.
function navigationLabelContract(assets) {
  const pattern = new RegExp(`,"${SETTINGS_SLUG}":(${ID}),family:\\1,`, "g");
  const owners = assets.filter(({ source }) => source.includes('"settings.nav.accessibility"') &&
    (source.includes(`"${SETTINGS_SLUG}":`)));
  const edits = [];
  let patched = 0;
  for (const asset of owners) {
    const done = asset.source.split(`,${NAV_LABEL},family:`).length - 1;
    const sites = [...asset.source.matchAll(pattern)];
    const labelMaps = asset.source.split('{accessibility:{id:"settings.nav.accessibility"').length - 1;
    if (done + sites.length !== labelMaps) throw Error(`could not resolve the settings navigation labels in ${asset.name}`);
    patched += done;
    for (const site of sites) {
      edits.push({ asset, start: site.index, end: site.index + site[0].length, text: `,${NAV_LABEL},family:${site[1]},` });
    }
  }
  if (patched + edits.length === 0) throw Error("could not find the settings navigation labels");
  return edits;
}

// The navigation hides the section unless the macOS companion reports ready.
function navigationVisibilityContract(assets) {
  const pattern = new RegExp(`case"${SETTINGS_SLUG}":return\\{visible:[^{};]*?,pending:[^{};]*?\\};`, "g");
  const sites = assets.flatMap((asset) => [...asset.source.matchAll(pattern)].map((site) => ({ asset, site })));
  if (sites.length !== 1) throw Error(`could not resolve the settings navigation visibility (${sites.length})`);
  const [{ asset, site }] = sites;
  if (site[0] === NAV_VISIBLE) return [];
  return [{ asset, start: site.index, end: site.index + site[0].length, text: NAV_VISIBLE }];
}

// Icons: `"native-companion":{component:<fallback icon>}` in the icon map. The
// navigation takes a component or, as here, one for each size it draws; the
// latter may be an element's name.
function navigationIconContract(assets) {
  const pattern = new RegExp(`"${SETTINGS_SLUG}":\\{component:(${REF}|${escapeRegExp(NAV_ICON)})\\}`, "g");
  const sites = assets.flatMap((asset) => [...asset.source.matchAll(pattern)].map((site) => ({ asset, site })));
  if (sites.length !== 1) throw Error(`could not resolve the settings navigation icon (${sites.length})`);
  const [{ asset, site }] = sites;
  if (site[1] === NAV_ICON) return [];
  return [{ asset, start: site.index, end: site.index + site[0].length, text: `"${SETTINGS_SLUG}":{component:${NAV_ICON}}` }];
}

// The section catalog the navigation is built from: macOS lists Skydive
// right after appshots.
const CATALOG_ENTRY = `{slug:"${SETTINGS_SLUG}"}`;

function catalogContract(assets) {
  const owners = assets.flatMap((asset) => {
    const anchors = asset.source.split('{slug:"appshots"},').length - 1;
    return anchors === 0 ? [] : [{ asset, anchors }];
  });
  if (owners.length !== 1 || owners[0].anchors !== 1) throw Error("could not resolve the settings section catalog");
  const [{ asset }] = owners;
  const entries = asset.source.split(CATALOG_ENTRY).length - 1;
  const at = asset.source.indexOf('{slug:"appshots"},') + '{slug:"appshots"},'.length;
  if (entries === 1 && asset.source.startsWith(`${CATALOG_ENTRY},`, at)) return [];
  if (entries !== 0) throw Error("could not resolve the settings section catalog");
  return [{ asset, start: at, end: at, text: `${CATALOG_ENTRY},` }];
}

// Routes: `"native-companion":<General page loader>` in the settings route
// table. Skydive's route loads the same module and takes its own export.
function routeContract(assets) {
  const pattern = new RegExp(`\\{"${SETTINGS_SLUG}":(${ID}|${REF}\\((async\\(\\)=>[^;]*?)\\.${SETTINGS_PAGE}\\)),`, "g");
  const sites = assets.flatMap((asset) => [...asset.source.matchAll(pattern)].map((site) => ({ asset, site })));
  if (sites.length !== 1) throw Error(`could not resolve the settings route (${sites.length})`);
  const [{ asset, site }] = sites;
  if (site[2] != null) return [];
  const loader = unique(asset.source, new RegExp(`(?<![\\w$.])${escapeRegExp(site[1])}=(${REF})\\((async\\(\\)=>[^;]*?)\\.GeneralSettings\\)`, "g"));
  if (loader == null) throw Error("could not resolve the General settings route loader");
  return [{
    asset,
    start: site.index,
    end: site.index + site[0].length,
    text: `{"${SETTINGS_SLUG}":${loader[1]}(${loader[2]}.${SETTINGS_PAGE}),`,
  }];
}

// The page, exported from the General settings module beside GeneralSettings.
function settingsPageContract(assets) {
  const owners = assets.filter(({ source }) => source.includes('slug:"general-settings"') && source.includes("GeneralSettings:()=>"));
  if (owners.length !== 1) throw Error(`could not resolve the General settings module (${owners.length})`);
  const [asset] = owners;
  const exported = unique(asset.source, new RegExp(`(${ID})\\.d\\((${ID}),\\{((?:[\\w$]+:\\(\\)=>${ID},)*)GeneralSettings:\\(\\)=>${ID}`, "g"));
  if (exported == null) throw Error("could not resolve the General settings exports");
  if (exported[3].includes(`${SETTINGS_PAGE}:()=>`)) {
    if (asset.source.split(`function ${SETTINGS_PAGE}(`).length !== 2) throw Error("partial Skydive settings page");
    return [];
  }
  const module = moduleAt(asset.source, exported.index);
  if (module == null) throw Error("could not resolve the General settings module");
  const body = asset.source.slice(module.start, module.end);
  const title = unique(body, new RegExp(`\\(0,(${ID})\\.jsx\\)\\((${REF}),\\{slug:"general-settings"\\}\\)`, "g"));
  if (title == null) throw Error("could not resolve the settings page title");
  const jsx = title[1];
  const frame = unique(body, new RegExp(`\\(0,${escapeRegExp(jsx)}\\.jsxs?\\)\\((${REF}),\\{(?:overview:${ID},)?title:${ID},children:`, "g"));
  if (frame == null || !imported(moduleImports(body, module.params[2]), jsx, title[2], frame[1])) {
    throw Error("could not resolve the settings page frame");
  }
  const page =
    `;function ${SETTINGS_PAGE}(){return(0,${jsx}.jsx)(${frame[1]},{title:(0,${jsx}.jsx)(${title[2]},{slug:"${SETTINGS_SLUG}"}),` +
    `children:(0,${jsx}.jsx)("${SETTINGS_ELEMENT}",{})})}`;
  const exportAt = exported.index + exported[0].lastIndexOf("GeneralSettings:()=>");
  return [
    { asset, start: exportAt, end: exportAt, text: `${SETTINGS_PAGE}:()=>${SETTINGS_PAGE},` },
    { asset, start: module.end - 1, end: module.end - 1, text: page },
  ];
}

const SETTINGS_CONTRACTS = [
  navigationLabelContract,
  navigationVisibilityContract,
  navigationIconContract,
  catalogContract,
  routeContract,
  settingsPageContract,
];

// The sidebar button, right of the profile at the bottom of the sidebar, as
// on macOS. The footer row renders the profile as `leading` and the usage
// meter and update button as `trailing`; the button's element joins
// `trailing` and is on its own from there.
const BUTTON_ELEMENT = "codex-linux-skydive-button";
const FOOTER_NEEDLE = "alignTrailingWithRows:!0";

function sidebarButtonContract(assets) {
  const footer = new RegExp(
    `\\{alignTrailingWithRows:!0,leading:${ID},trailing:\\(0,(${ID})\\.jsxs\\)\\(\\1\\.Fragment,\\{children:\\[[^\\[\\]]*(?=\\]\\}\\)\\})`,
    "g",
  );
  const sites = assets.flatMap((asset) => [...asset.source.matchAll(footer)].map((site) => ({ asset, site })));
  if (sites.length !== 1) throw Error(`could not resolve the sidebar footer (${sites.length})`);
  const [{ asset, site }] = sites;
  if (site[0].includes(BUTTON_ELEMENT)) return [];
  const at = site.index + site[0].length;
  return [{ asset, start: at, end: at, text: `,(0,${site[1]}.jsx)("${BUTTON_ELEMENT}",{})` }];
}

const applyApp = failClosed("Skydive", applyAppPatch);
const applySettings = failClosed("Skydive settings section", (dir) => applyContracts(dir, SETTINGS_NEEDLES, SETTINGS_CONTRACTS));
const applySidebarButton = failClosed("Skydive sidebar button", (dir) => applyContracts(dir, [FOOTER_NEEDLE], [sidebarButtonContract]));

module.exports = {
  applyApp,
  applySettings,
  applySidebarButton,
  rspackModules,
  descriptors: [
    ["app", 20700, applyApp],
    ["settings-section", 20710, applySettings],
    ["sidebar-button", 20720, applySidebarButton],
  ].map(([id, order, apply]) => ({
    id,
    phase: "extracted-app:post-webview",
    order,
    ciPolicy: "optional",
    apply,
    status: extractedPatchStatus,
  })),
};
