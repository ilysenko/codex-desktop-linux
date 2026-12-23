"use strict";

const fs = require("node:fs");
const path = require("node:path");
const { findMatchingBrace } = require("../../scripts/patches/lib/minified-js.js");
const { listWebviewScriptAssets } = require("../../scripts/patches/lib/assets.js");

// Skydive on Linux: the official Linux build ships no Skydive code at all
// (no helper controller, no settings page), so this feature adds its own.
//
// - main bundle: one fetch route for the webview, the settings socket of
//   the macOS helper protocol, and the helper's lifecycle;
// - webview runtime entry: the settings element and the sidebar button's
//   state and actions;
// - settings: a Skydive section of its own, Settings → Skydive, as on macOS;
// - sidebar: the Skydive button right of the profile, as on macOS.

const HANDLER_NAME = "linux-skydive";
const RUNTIME_VERSION = "codex-linux-skydive-v3";

function warn(message, patchName) {
  console.warn(`WARN: ${message} - skipping ${patchName}`);
}

function count(source, needle) {
  return source.split(needle).length - 1;
}

// The runtime sources are kept as readable files and injected as one line:
// they hold no line comments and end every statement explicitly.
function inlineSource(file) {
  return fs
    .readFileSync(path.join(__dirname, file), "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
    .join(" ");
}

// Since 26.1209 webview HTTP requests reach the main process through the
// per-window HTTP fetch service, which calls the fetch wrapper's
// `async fetchHttp(requestId,request,signal,...)`. After its `"use owl ..."`
// directive, its first statement serves the dictation route inline and answers
// with `{response}` or an error envelope. Skydive routes its own single URL
// between the two, so the directive stays first. Other
// Linux routes may already sit there as `/*codex-linux-<id>-route*/`
// statements; the entry tolerates them in any order.
const FETCH_ROUTE_URL = `vscode://codex/${HANDLER_NAME}`;
const FETCH_ROUTE_MARKER = "/*codex-linux-skydive-route*/";
const FETCH_ROUTE_HELPER = "function codexLinuxSkydiveFetch(";
const FETCH_REQUEST_ENTRY =
  /async fetchHttp\(([A-Za-z_$][\w$]*),([A-Za-z_$][\w$]*),([A-Za-z_$][\w$]*)(?:,[A-Za-z_$][\w$]*)*\)\{"use owl [^"]+";(?=(?:\/\*codex-linux-[a-z-]+-route\*\/[^\n]{0,4000}?)?if\(\2\.url===[A-Za-z_$][\w$]*(?:\.[A-Za-z_$][\w$]*)?\)return this\.getDictationStreamConnectInfo\(\1,\2,\3\);)/g;
const DICTATION_RESPONSE_METHOD =
  /async getDictationStreamConnectInfo\([A-Za-z_$][\w$]*,[A-Za-z_$][\w$]*,[A-Za-z_$][\w$]*\)\{/g;

function findFetchRequestEntry(source) {
  const entries = Array.from(source.matchAll(FETCH_REQUEST_ENTRY));
  const responders = Array.from(source.matchAll(DICTATION_RESPONSE_METHOD));
  if (entries.length !== 1 || responders.length !== 1) return null;
  // The dictation responder must answer with a `{response}` object and the
  // fetch-response error envelope; Skydive answers in the same shapes.
  const responderStart = responders[0].index;
  const responderBody = source.slice(responderStart, responderStart + 2000);
  if (
    !responderBody.includes("{response:Response.json(") ||
    !responderBody.includes('{type:"fetch-response",responseType:"error",')
  ) {
    return null;
  }
  const match = entries[0];
  return { insertAt: match.index + match[0].length, requestIdVar: match[1], requestVar: match[2], signalVar: match[3] };
}

function fetchRouteSource(requestIdVar, requestVar, signalVar) {
  return `${FETCH_ROUTE_MARKER}if(${JSON.stringify(FETCH_ROUTE_URL)}===${requestVar}?.url)return codexLinuxSkydiveFetch(${requestIdVar},${requestVar},${signalVar});`;
}

function applyMainBundlePatch(source) {
  const routeCount = count(source, FETCH_ROUTE_MARKER);
  const helperCount = count(source, FETCH_ROUTE_HELPER);
  if (routeCount === 1 && helperCount === 1) {
    return source;
  }
  if (routeCount !== 0 || helperCount !== 0) {
    warn("Found a partial or duplicate Skydive fetch route", "Skydive main-bundle patch");
    return source;
  }
  const entry = findFetchRequestEntry(source);
  if (entry == null) {
    warn("Could not find unique desktop fetch request entry", "Skydive main-bundle patch");
    return source;
  }
  const routed = `${source.slice(0, entry.insertAt)}${fetchRouteSource(entry.requestIdVar, entry.requestVar, entry.signalVar)}${source.slice(entry.insertAt)}`;
  const helperInsertAt = routed.startsWith(`"use strict";`)
    ? `"use strict";`.length
    : routed.startsWith(`'use strict';`)
      ? `'use strict';`.length
      : 0;
  return routed.slice(0, helperInsertAt) + inlineSource("main-runtime.js") + routed.slice(helperInsertAt);
}

// The webview runtime is appended to the rspack runtime entry chunks: the
// chunks that own the chunked host-message decoder and export the webpack
// require function. Each entry also defines the module exporting the desktop
// `appServices` getter; the runtime resolves it through the entry's own
// require binding at call time.
const RUNTIME_ENTRY_NEEDLES = ["codex-host-chunked-message-v1", "as __webpack_require__}"];
const RUNTIME_ENTRY_EXPORT = /export\{([A-Za-z_$][\w$]*) as __webpack_require__\}/g;
const APP_SERVICES_MODULE =
  /(?<=[{,])([A-Za-z0-9_$]+)\([A-Za-z_$][\w$]*,([A-Za-z_$][\w$]*),([A-Za-z_$][\w$]*)\)\{let [A-Za-z_$][\w$]*(?:,[A-Za-z_$][\w$]*)*;(?:\3\.r\(\2\),)?\3\.d\(\2,\{(?:[A-Za-z_$][\w$]*:\(\)=>[A-Za-z_$][\w$]*,)*appServices:\(\)=>/g;

function runtimeEntryServicesModule(source) {
  const exports = Array.from(source.matchAll(RUNTIME_ENTRY_EXPORT));
  const modules = Array.from(source.matchAll(APP_SERVICES_MODULE));
  if (exports.length !== 1 || modules.length !== 1 || !source.includes(RUNTIME_ENTRY_NEEDLES[0])) return null;
  return `${exports[0][1]}(${JSON.stringify(modules[0][1])})`;
}

function webviewRuntimeSource(servicesModule) {
  return inlineSource("webview-runtime.js")
    .replace("__SERVICES__", () => servicesModule)
    .replace("__GLYPH__", () => JSON.stringify(LAUNCHER_GLYPH))
    .replace("__SETTINGS_PATH__", () => JSON.stringify(SETTINGS_PATH));
}

function applyRuntimeEntryPatch(source) {
  if (source.includes(RUNTIME_VERSION)) return source;
  const servicesModule = runtimeEntryServicesModule(source);
  if (servicesModule == null) {
    warn("Could not find rspack webview runtime entry contract", "Skydive webview runtime patch");
    return source;
  }
  return `${source}\n${webviewRuntimeSource(servicesModule)}`;
}

// The rest lives in the webview chunks, patched after they are unpacked.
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

function extractedPatch(name, needles, contracts) {
  return (extractedDir) => {
    try {
      return { matched: true, changed: applyContracts(extractedDir, needles, contracts) };
    } catch (error) {
      const reason = error instanceof Error ? error.message : String(error);
      console.warn(`WARN: ${reason} - skipping ${name}`);
      return { matched: false, changed: 0, reason };
    }
  };
}

function extractedPatchStatus(result, warnings) {
  if (result?.matched !== true) {
    return { status: "skipped-optional", reason: result?.reason ?? warnings[0] ?? null };
  }
  return result.changed > 0 ? "applied" : "already-applied";
}

// The glyph: a six-petal blossom with a pointer in it (Skydive's mark) while
// Skydive is closed, a chevron while the composer is shown, a stop disc while
// a task runs. All three are drawn at once and the svg's
// `data-skydive-state` picks one; the webview runtime's style cross-fades
// them with macOS's blur and scale, 350 ms (160 ms while returning).
const BLOSSOM =
  "M6.76 4.38A3.3 3.3 0 0 1 13.24 4.38A3.3 3.3 0 0 1 16.48 10A3.3 3.3 0 0 1 13.24 15.62" +
  "A3.3 3.3 0 0 1 6.76 15.62A3.3 3.3 0 0 1 3.52 10A3.3 3.3 0 0 1 6.76 4.38Z";
const POINTER = "M7.05 6.55 13.35 9.2 10.75 10.75 9.2 13.35Z";
const LAUNCHER_GLYPH =
  `<g class="sd-blossom"><path d="${BLOSSOM}${POINTER}" fill="light-dark(#303238, white)" fill-opacity=".44" fill-rule="evenodd"/></g>` +
  '<path class="sd-fade sd-chevron" d="M5 7.5 10 12.5 15 7.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>' +
  '<path class="sd-fade sd-stop" d="M10 1.25a8.75 8.75 0 1 1 0 17.5 8.75 8.75 0 1 1 0-17.5Z M7.8 6.8h4.4q1 0 1 1v4.4q0 1-1 1H7.8q-1 0-1-1V7.8q0-1 1-1Z" ' +
  'fill="currentColor" fill-rule="evenodd"/>';
const NAV_GLYPH =
  `<path d="${BLOSSOM}" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>` +
  `<path d="${POINTER}" fill="currentColor"/>`;

// Settings → Skydive. The Linux build still carries the macOS section's slug,
// `native-companion` (codex://settings/native-companion), in the settings
// navigation with its page, label and icon stubbed out, the entry hidden and
// the section left out of the section catalog. The patch fills in those five
// sites: the label "Skydive", a blossom icon, the entry made visible, the
// catalog entry where macOS has it (after appshots), and a page. The page is exported from the General
// settings module, so it is drawn by the same settings page frame and titled
// through the same slug lookup as every other section; its content is the
// webview runtime's settings element.
const SETTINGS_SLUG = "native-companion";
const SETTINGS_PATH = `/settings/${SETTINGS_SLUG}`;
const SETTINGS_ELEMENT = "codex-linux-skydive-settings";
const SETTINGS_PAGE = "codexLinuxSkydiveSettingsPage";
const NAV_ICON = "codexLinuxSkydiveNavIcon";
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

// Icons: `"native-companion":{component:<fallback icon>}` in the icon map.
function navigationIconContract(assets) {
  const pattern = new RegExp(`"${SETTINGS_SLUG}":\\{component:(${REF})\\}`, "g");
  const sites = assets.flatMap((asset) => [...asset.source.matchAll(pattern)].map((site) => ({ asset, site })));
  if (sites.length !== 1) throw Error(`could not resolve the settings navigation icon (${sites.length})`);
  const [{ asset, site }] = sites;
  if (site[1] === NAV_ICON) return [];
  const module = moduleAt(asset.source, site.index);
  if (module == null) throw Error("could not resolve the settings icon module");
  const body = asset.source.slice(module.start, module.end);
  const jsx = new Set([...body.matchAll(new RegExp(`\\(0,(${ID})\\.jsxs?\\)\\(`, "g"))].map((match) => match[1]));
  if (jsx.size !== 1 || !imported(moduleImports(body, module.params[2]), [...jsx][0])) {
    throw Error("could not resolve the settings icon module's JSX runtime");
  }
  const icon =
    `;function ${NAV_ICON}(e){return(0,${[...jsx][0]}.jsx)("svg",{"aria-hidden":"true",width:"20",height:"20",` +
    `viewBox:"0 0 20 20",...e,dangerouslySetInnerHTML:{__html:${JSON.stringify(NAV_GLYPH)}}})}`;
  return [
    { asset, start: site.index, end: site.index + site[0].length, text: `"${SETTINGS_SLUG}":{component:${NAV_ICON}}` },
    { asset, start: module.end - 1, end: module.end - 1, text: icon },
  ];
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

const applySettingsPatch = extractedPatch("Skydive settings section", SETTINGS_NEEDLES, [
  navigationLabelContract,
  navigationVisibilityContract,
  navigationIconContract,
  catalogContract,
  routeContract,
  settingsPageContract,
]);

// The sidebar button, right of the profile at the bottom of the sidebar, as
// on macOS. The footer row renders the profile as `leading` and the usage
// meter and update button as `trailing`; the button joins `trailing`. It is
// drawn with the footer's own icon button, tooltip and context menu (the
// ones of the update button beside it; the glyph is scaled to two thirds of
// the button the way macOS's own class does), reports a failed open or stop
// with the footer module's own danger toast, as macOS does, and takes its
// state and actions from the webview runtime's `codexLinuxSkydiveLauncher`.
// Without the runtime it renders nothing.
const LAUNCHER = "codexLinuxSkydiveLauncher";
const LAUNCHER_NEEDLES = ["alignTrailingWithRows:!0", `function ${LAUNCHER}(`];

function launcherSource({ jsx, react, tooltip, button, menu, toast }) {
  const j = `(0,${jsx}.jsx)`;
  // The toast scope is a hook: it is read on every render, before the
  // early return.
  const scope = toast ? `let skydiveToasts=${toast.hook}.g(${toast.scope}.u);` : "";
  const report = toast ? `(skydiveTitle,skydiveMessage)=>skydiveToasts.get(${toast.toasts}.I).danger(skydiveTitle,{description:skydiveMessage})` : "";
  return (
    `;function ${LAUNCHER}Subscribe(e){let t=globalThis.${LAUNCHER};return t?t.subscribe(e):()=>{}}` +
    `function ${LAUNCHER}Snapshot(){let e=globalThis.${LAUNCHER};return e?e.snapshot():null}` +
    `function ${LAUNCHER}(){${scope}let e=(0,${react}.useSyncExternalStore)(${LAUNCHER}Subscribe,${LAUNCHER}Snapshot);` +
    `return null==e?null:${j}(${menu},{items:e.menu,children:${j}("div",{className:"contents",children:` +
    `${j}(${tooltip},{side:"top",content:e.label,children:${j}(${button},{"data-skydive-launcher":!0,pill:!0,selected:!1,` +
    `"aria-label":e.label,"aria-expanded":e.expanded,disabled:e.pending,disabledTone:"relaxed",onClick:()=>e.activate(${report}),` +
    `children:${j}("svg",{"aria-hidden":"true","data-no-autosize":!0,"data-skydive-state":e.state,` +
    `"data-returning":String("returning"===e.state),width:"100%",height:"100%",viewBox:"0 0 20 20",` +
    `style:{overflow:"visible",scale:"0.666667"},` +
    `dangerouslySetInnerHTML:{__html:e.icon}})})})})})}`
  );
}

// The toasts the footer module raises elsewhere:
// `<scope>=<hook>.g(<store>.u)` and later `<scope>.get(<toasts>.I).danger(`.
// Optional: without it a failure shows in the button's label for a while.
function toastReferences(body, imports) {
  const calls = [...body.matchAll(new RegExp(`(?<![\\w$.])(${ID})\\.get\\((${ID})\\.I\\)\\.danger\\(`, "g"))];
  const toasts = new Set(calls.map((call) => call[2]));
  if (toasts.size !== 1) return null;
  const tally = new Map();
  for (const call of calls) {
    const assignment = new RegExp(`(?<![\\w$.])${escapeRegExp(call[1])}=(${ID})\\.g\\((${ID})\\.u\\)`, "g");
    const before = [...body.slice(0, call.index).matchAll(assignment)].at(-1);
    if (before == null) continue;
    const key = `${before[1]} ${before[2]}`;
    tally.set(key, (tally.get(key) ?? 0) + 1);
  }
  const best = [...tally].sort((x, y) => y[1] - x[1])[0];
  if (best == null) return null;
  const [hook, scope] = best[0].split(" ");
  const references = { hook, scope, toasts: [...toasts][0] };
  return imported(imports, ...Object.values(references)) ? references : null;
}

function sidebarButtonContract(assets) {
  const footer = new RegExp(
    `\\(0,(${ID})\\.jsx\\)\\(${REF},\\{alignTrailingWithRows:!0,leading:${ID},trailing:\\(0,\\1\\.jsxs\\)\\(\\1\\.Fragment,\\{children:\\[${ID},${ID}((?:,\\(0,\\1\\.jsx\\)\\(${ID},\\{\\}\\))*)\\]\\}\\)\\}\\)`,
    "g",
  );
  const sites = assets.flatMap((asset) => [...asset.source.matchAll(footer)].map((site) => ({ asset, site })));
  if (sites.length !== 1) throw Error(`could not resolve the sidebar footer (${sites.length})`);
  const [{ asset, site }] = sites;
  const jsx = site[1];
  const mounted = `(0,${jsx}.jsx)(${LAUNCHER},{})`;
  const definitions = asset.source.split(`function ${LAUNCHER}(`).length - 1;
  if (site[2].includes(mounted)) {
    if (definitions !== 1) throw Error("partial Skydive sidebar button");
    return [];
  }
  if (definitions !== 0) throw Error("partial Skydive sidebar button");
  const module = moduleAt(asset.source, site.index);
  if (module == null) throw Error("could not resolve the sidebar footer module");
  const body = asset.source.slice(module.start, module.end);
  const j = escapeRegExp(jsx);
  // The update button beside it: an icon button in a context menu wrapper,
  // under a tooltip whose component and side are assigned to variables first
  // (`t=<tooltip>,p="top",f=<label>`). The wrapper takes its items from
  // another module (`t=<items>.m(<store>)`).
  const update = unique(body, new RegExp(`\\(0,${j}\\.jsx\\)\\((${ID}),\\{children:\\(0,${j}\\.jsx\\)\\((${REF}),\\{pill:!0,"aria-label":`, "g"));
  const tip = unique(body, new RegExp(`\\(0,${j}\\.jsx\\)\\((${ID}),\\{side:(${ID}),content:(${ID}),children:${ID}\\}\\)`, "g"));
  const tooltip = tip && unique(body, new RegExp(`(?<![\\w$.])${escapeRegExp(tip[1])}=(${ID}\\.${ID}),${escapeRegExp(tip[2])}="top",${escapeRegExp(tip[3])}=${ID}(?![\\w$.(])`, "g"));
  const wrapper = update && unique(body, new RegExp(`function ${escapeRegExp(update[1])}\\(${ID}\\)\\{`, "g"));
  const wrapperEnd = wrapper && findMatchingBrace(body, wrapper.index + wrapper[0].length - 1);
  const wrapperBody = wrapper && wrapperEnd > 0 ? body.slice(wrapper.index, wrapperEnd + 1) : "";
  const menuCall = unique(wrapperBody, new RegExp(`\\(0,${j}\\.jsx\\)\\((${REF}),\\{items:(${ID}),children:(${ID})\\}\\)`, "g"));
  const menu = menuCall &&
    wrapperBody.includes(`{children:${menuCall[3]}}=`) &&
    unique(wrapperBody, new RegExp(`(?<![\\w$.])${escapeRegExp(menuCall[2])}=${ID}\\.m\\(${ID}\\)`, "g")) &&
    menuCall;
  const reactNames = new Set([...body.matchAll(new RegExp(`\\(0,(${ID})\\.use(?:State|Effect|SyncExternalStore)\\)\\(`, "g"))].map((match) => match[1]));
  if (!update || !tooltip || !menu || reactNames.size !== 1) throw Error("could not resolve the sidebar footer's button, tooltip and menu");
  const imports = moduleImports(body, module.params[2]);
  const references = { jsx, react: [...reactNames][0], tooltip: tooltip[1], button: update[2], menu: menu[1] };
  if (!imported(imports, ...Object.values(references))) {
    throw Error("could not resolve the sidebar footer's imports");
  }
  references.toast = toastReferences(body, imports);
  const insertAt = site.index + site[0].length - "]})})".length;
  return [
    { asset, start: insertAt, end: insertAt, text: `,${mounted}` },
    { asset, start: module.end - 1, end: module.end - 1, text: launcherSource(references) },
  ];
}

const applySidebarButtonPatch = extractedPatch("Skydive sidebar button", LAUNCHER_NEEDLES, [sidebarButtonContract]);

module.exports = {
  LAUNCHER,
  SETTINGS_PATH,
  applyMainBundlePatch,
  applyRuntimeEntryPatch,
  applySettingsPatch,
  applySidebarButtonPatch,
  rspackModules,
  descriptors: [
    {
      id: "main-handler",
      phase: "main-bundle",
      order: 20700,
      ciPolicy: "optional",
      apply: applyMainBundlePatch,
    },
    {
      id: "webview-runtime",
      phase: "webview-asset",
      order: 20710,
      ciPolicy: "optional",
      assetNeedles: RUNTIME_ENTRY_NEEDLES,
      missingDescription: "rspack webview runtime entry",
      skipDescription: "Skydive webview runtime patch",
      apply: applyRuntimeEntryPatch,
    },
    {
      id: "settings-section",
      phase: "extracted-app:post-webview",
      order: 20720,
      ciPolicy: "optional",
      apply: applySettingsPatch,
      status: extractedPatchStatus,
    },
    {
      id: "sidebar-button",
      phase: "extracted-app:post-webview",
      order: 20730,
      ciPolicy: "optional",
      apply: applySidebarButtonPatch,
      status: extractedPatchStatus,
    },
  ],
};
