"use strict";

const identifier = "[A-Za-z_$][\\w$]*";
const dockIconResourceHelper = "codexLinuxDockIconResourcePath";
const dockIconPatchMarker = "codexLinuxDockIcon";
const DOCK_ICON_WEBVIEW_ASSET_NEEDLES = Object.freeze([
  'queryKey:["dock-icon-previews"]',
  "getDockIconPreviews?.()",
]);

function matches(source, pattern) {
  if (typeof source !== "string") return [];
  pattern.lastIndex = 0;
  return [...source.matchAll(pattern)];
}

function oneMatch(source, pattern) {
  const found = matches(source, pattern);
  return found.length === 1 ? found[0] : null;
}

function sameAliases(...aliases) {
  return aliases.every((alias) => alias === aliases[0]);
}

// The current official main process is an rspack/SWC build. Dock ownership is
// in the unified window manager; the preview, packaged-resource lookup, macOS
// appearance observer, and tray owner remain in the same main-process chunk.
// Discover each owner semantically and require their minified aliases to agree.
const id = identifier;
const linuxOnly = '"linux"===process\\.platform';
function currentMainPatterns() {
  const packaged =
    `(?<electron>${id})\\.app\\.isPackaged\\?\\(0,(?<path>${id})\\.join\\)\\(process\\.resourcesPath,\\k<arg>\\):null`;
  const appInfoTail =
    `return (?<normalize>${id})\\(null!=\\k<candidate>&&\\(0,(?<exists>${id})\\.existsSync\\)\\(\\k<candidate>\\)\\?\\k<candidate>:` +
    `\\(0,\\k<path>\\.join\\)\\(\\k<electron>\\.app\\.getAppPath\\(\\),"src","icons",\\k<arg>\\)\\)\\}`;
  const appInfoOwner =
    `function (?<owner>${id})\\((?<arg>${id})\\)\\{if\\(null==\\k<arg>\\)return null;let (?<candidate>${id})=${packaged};${appInfoTail}`;

  return {
    preview: new RegExp(
      `getDockIconPreviews\\(\\)\\{if\\("darwin"!==process\\.platform\\)return null;let (?<preference>${id})=(?<preferenceResolver>${id}(?:\\.${id})*)\\(\\),` +
        `(?<theme>${id})=(?<themeHelper>${id})\\(\\k<preference>\\),(?<defaultIcon>${id})=(?<resource>${id})\\(\`\\$\\{(?<iconName>${id})\\(\\k<preference>\\)\\}\\.png\`\\),` +
        `(?<codexDark>${id})=\\k<resource>\\(\\k<theme>\\.dark\\),(?<codexLight>${id})=\\k<resource>\\(\\k<theme>\\.light\\),` +
        `(?<spaceDark>${id})=\\k<resource>\\(\\k<theme>\\.spaceDark\\),(?<spaceLight>${id})=\\k<resource>\\(\\k<theme>\\.spaceLight\\);` +
        "return null==\\k<defaultIcon>\\|\\|null==\\k<codexDark>\\|\\|null==\\k<codexLight>\\|\\|null==\\k<spaceDark>\\|\\|null==\\k<spaceLight>\\?null:" +
        `\\{appDefault:\\k<defaultIcon>,codexDark:\\k<codexDark>,codexLight:\\k<codexLight>,spaceDark:\\k<spaceDark>,spaceLight:\\k<spaceLight>\\}\\}`,
      "g",
    ),
    appInfo: new RegExp(appInfoOwner, "g"),
    tray: new RegExp(
      `(?<tray>${id})=new (?<electron>${id})\\.Tray\\((?<iconInfo>${id})\\.defaultIcon,` +
        `"win32"===process\\.platform&&\\k<electron>\\.app\\.isPackaged\\?`,
      "g",
    ),
    trayState: new RegExp(
      `let (?<controller>${id})=new (?:${id})\\((?<tray>${id})(?:,|\\))[^;]*;return\\((?<trayState>${id})=\\k<controller>,` +
        "await \\k<controller>\\.waitForReady\\(\\)&&\\k<trayState>===\\k<controller>\\)\\?",
      "g",
    ),
  };
}

function dockIconConfig(context) {
  const defaults = context?.feature?.manifest?.tweaks?.appearance?.dockIcon;
  const settings = context?.feature?.settings?.tweaks?.appearance?.dockIcon;
  return {
    ...(defaults != null && typeof defaults === "object" && !Array.isArray(defaults) ? defaults : {}),
    ...(settings != null && typeof settings === "object" && !Array.isArray(settings) ? settings : {}),
  };
}

function dockIconEnabled(context) {
  return dockIconConfig(context).enabled === true;
}

// The preview query is duplicated into the settings route and its lazy chunk.
// Match the complete query/visibility pair by behavior, then require the
// minified query, atom and store aliases to agree before extending Linux.
function dockIconPreviewQueryPattern() {
  return new RegExp(
    `(?<query>${id})=\\(0,(?<atom>${id})\\.${id}\\)\\((?<store>${id}\\.${id}),\\(\\)=>\\(\\{` +
      'queryKey:\\["dock-icon-previews"\\],queryFn:async\\(\\)=>\\{' +
      `let (?<preview>${id})=(?<services>${id})\\.appServices\\.appInfo\\.getDockIconPreviews\\?\\.\\(\\);` +
      `return null==\\k<preview>\\?null:\\(0,(?<serializer>${id})\\.${id}\\)\\(\\k<preview>\\)\\},` +
      `networkMode:"always",staleTime:(?<time>${id})\\.${id}\\.INFINITE,gcTime:1/0\\}\\)\\)`,
    "g",
  );
}

function dockIconVisibilityPattern(patched) {
  const platformGate = patched
    ? `!\\["macOS","linux"\\]\\.includes\\(\\k<get>\\((?<platform>${id}\\.${id})\\)\\)`
    : `"macOS"!==\\k<get>\\((?<platform>${id}\\.${id})\\)`;
  return new RegExp(
    `(?<result>${id})=\\(0,(?<atom>${id})\\.${id}\\)\\((?<store>${id}\\.${id}),` +
      `\\(\\{get:(?<get>${id})\\}\\)=>\\{if\\("prod"===(?<flavor>${id}\\.${id})\\.Agent\\|\\|${platformGate}\\)return null;` +
      `let\\{data:(?<data>${id}),isPending:(?<pending>${id})\\}=\\k<get>\\((?<query>${id})\\);` +
      `return \\k<pending>\\?void 0:\\k<data>\\?\\?null\\}\\)`,
    "g",
  );
}

function dockIconWebviewContract(source) {
  if (typeof source !== "string" ||
      DOCK_ICON_WEBVIEW_ASSET_NEEDLES.some((needle) => !source.includes(needle))) {
    return { state: "drifted" };
  }
  const queries = matches(source, dockIconPreviewQueryPattern());
  const current = matches(source, dockIconVisibilityPattern(false));
  const patched = matches(source, dockIconVisibilityPattern(true));
  const visibility = current[0] ?? patched[0];
  const aliasesAgree = queries.length === 1 && visibility != null &&
    queries[0].groups.query === visibility.groups.query &&
    queries[0].groups.atom === visibility.groups.atom &&
    queries[0].groups.store === visibility.groups.store;
  if (aliasesAgree && current.length === 1 && patched.length === 0) {
    return { state: "current", match: current[0] };
  }
  if (aliasesAgree && current.length === 0 && patched.length === 1) {
    return { state: "patched" };
  }
  return { state: "drifted" };
}

function applyDockIconWebviewPatch(source, context) {
  if (!dockIconEnabled(context)) return source;
  const contract = dockIconWebviewContract(source);
  if (contract.state === "patched") return source;
  if (contract.state !== "current") {
    console.warn(
      "WARN: Could not find the unique current Dock icon preview visibility contract - skipping Dock icon webview patch",
    );
    return source;
  }
  const { get, platform } = contract.match.groups;
  const currentGate = `"macOS"!==${get}(${platform})`;
  const patchedGate = `!["macOS","linux"].includes(${get}(${platform}))`;
  const replacement = contract.match[0].replace(currentGate, patchedGate);
  const result = replaceMatch(source, contract.match, replacement);
  if (dockIconWebviewContract(result).state !== "patched") {
    console.warn(
      "WARN: Could not validate the complete Dock icon webview patch - leaving the asset unchanged",
    );
    return source;
  }
  return result;
}

function replaceMatch(source, match, replacement) {
  return source.slice(0, match.index) + replacement + source.slice(match.index + match[0].length);
}

function currentMainContract(source) {
  const base = currentMainPatterns();
  const contract = {
    preview: oneMatch(source, base.preview),
    appInfo: oneMatch(source, base.appInfo),
    tray: oneMatch(source, base.tray),
    trayState: oneMatch(source, base.trayState),
    owner: oneMatch(source, new RegExp(
      `let (?<update>${id})=(?<isMac>${id})\\?function\\(\\{buildFlavor:(?<build>${id}),repoRoot:(?<repo>${id}),` +
        `isDevMode:(?<dev>${id}),settingsStore:(?<settings>${id}),disposables:(?<disposables>${id}),` +
        `errorReporter:(?<error>${id})\\}\\)\\{`, "g")),
    roots: oneMatch(source, new RegExp(
      `(?<roots>${id})=\\[\\.\\.\\.(?<electron>${id})\\.app\\.isPackaged\\?\\[process\\.resourcesPath\\]:\\[\\],` +
        `\\(0,(?<path>${id})\\.join\\)\\((?<repo>${id}),"electron","src","icons"\\)\\]`, "g")),
    guard: oneMatch(source, new RegExp(
      `(?<apply>${id})=(?<arg>${id})=>\\{if\\((?<disposed>${id})\\|\\|null==(?<appearance>${id})&&` +
        `"app-default"!==\\k<arg>\\)return;`, "g")),
    defaultGate: oneMatch(source, new RegExp(
      `if\\("app-default"===(?<arg>${id})&&(?<build>${id})!==${id}\\.${id}\\.Dev&&!(?<devIcons>${id})\\)\\{`, "g")),
    applyTail: oneMatch(source, new RegExp(
      `if\\(!(?<image>${id})\\.isEmpty\\(\\)\\)\\{if\\("app-default"!==(?<arg>${id})\\)\\{` +
        `let\\{width:(?<width>${id}),height:(?<height>${id})\\}=\\k<image>\\.getSize\\(\\),` +
        `(?<inset>${id})=Math\\.round\\(\\k<width>/128\\);\\k<image>=\\k<image>\\.crop\\(` +
        `\\{x:\\k<inset>,y:\\k<inset>,width:\\k<width>-2\\*\\k<inset>,height:\\k<height>-2\\*\\k<inset>\\}\\)\\}` +
        `(?<electron>${id})\\.app\\.dock\\?\\.setIcon\\(\\k<image>\\)\\}`, "g")),
    observer: oneMatch(source, new RegExp(
      `\\(async function\\((?<callback>${id})\\)\\{if\\(26>Number\\.parseInt\\(process\\.getSystemVersion\\(\\),10\\)\\)` +
        `return (?<fallback>${id})\\(\\k<callback>\\);`, "g")),
  };
  if (Object.values(contract).some((match) => match == null) || source.includes(dockIconPatchMarker)) return null;
  const groups = Object.fromEntries(Object.entries(contract).map(([name, match]) => [name, match.groups]));
  const aliasesAgree =
    groups.preview.resource === groups.appInfo.owner &&
    sameAliases(groups.appInfo.electron, groups.roots.electron, groups.applyTail.electron, groups.tray.electron) &&
    sameAliases(groups.appInfo.path, groups.roots.path) &&
    sameAliases(groups.owner.repo, groups.roots.repo) &&
    sameAliases(groups.guard.arg, groups.defaultGate.arg, groups.applyTail.arg) &&
    contract.observer.index > contract.owner.index && contract.observer.index < contract.owner.index + 10_000;
  return aliasesAgree ? { contract, groups } : null;
}

function patchedMainContract(source) {
  const required = [
    `var ${dockIconPatchMarker}=1`,
    `function ${dockIconResourceHelper}(`,
    '"linux"===process.platform?codexLinuxDockIconResourcePath(',
    "globalThis.codexLinuxDockIconImage=",
    'codexLinuxDockIconResourcePath("sync-desktop-icon.sh")',
    '"linux"===process.platform&&globalThis.codexLinuxDockIconImage',
  ];
  const observer = new RegExp(
    `\\(async function\\((${id})\\)\\{if\\("linux"===process\\.platform\\)return (${id})\\(\\1\\);` +
      `if\\(26>Number\\.parseInt\\(process\\.getSystemVersion\\(\\),10\\)\\)return \\2\\(\\1\\);`,
    "g",
  );
  return required.every((needle) => source.split(needle).length === 2) &&
    matches(source, observer).length === 1 &&
    source.split('if("darwin"!==process.platform&&"linux"!==process.platform)return null').length === 2;
}

function applyCurrentDockIconMainPatch(source, current) {
  const { contract, groups } = current;
  const preview = groups.preview;
  const info = groups.appInfo;
  const roots = groups.roots;
  const guard = groups.guard;
  const tail = groups.applyTail;
  const trayState = groups.trayState.trayState;
  const linux = '"linux"===process.platform';
  const replacements = [
    [contract.preview, `getDockIconPreviews(){if("darwin"!==process.platform&&"linux"!==process.platform)return null;let ${preview.preference}=${preview.preferenceResolver}(),${preview.theme}=${preview.themeHelper}(${preview.preference}),${preview.defaultIcon}=${preview.resource}(\`\${${preview.iconName}(${preview.preference})}.png\`),${preview.codexDark}=${preview.resource}(${preview.theme}.dark),${preview.codexLight}=${preview.resource}(${preview.theme}.light),${preview.spaceDark}=${linux}?${preview.codexDark}:${preview.resource}(${preview.theme}.spaceDark),${preview.spaceLight}=${linux}?${preview.codexLight}:${preview.resource}(${preview.theme}.spaceLight);return null==${preview.defaultIcon}||null==${preview.codexDark}||null==${preview.codexLight}||null==${preview.spaceDark}||null==${preview.spaceLight}?null:{appDefault:${preview.defaultIcon},codexDark:${preview.codexDark},codexLight:${preview.codexLight},spaceDark:${preview.spaceDark},spaceLight:${preview.spaceLight}}}`],
    [contract.appInfo, `var ${dockIconPatchMarker}=1;function ${dockIconResourceHelper}(${info.arg}){return ${linux}?(0,${info.path}.join)(process.resourcesPath,"dock-icon",${info.arg}):(0,${info.path}.join)(process.resourcesPath,${info.arg})}function ${info.owner}(${info.arg}){if(null==${info.arg})return null;let ${info.candidate}=${info.electron}.app.isPackaged||${linux}?${dockIconResourceHelper}(${info.arg}):null;return ${info.normalize}(null!=${info.candidate}&&(0,${info.exists}.existsSync)(${info.candidate})?${info.candidate}:(0,${info.path}.join)(${info.electron}.app.getAppPath(),"src","icons",${info.arg}))}`],
    [contract.owner, contract.owner[0].replace(`${groups.owner.isMac}?function`, `${groups.owner.isMac}||${linux}?function`)],
    [contract.roots, `${roots.roots}=[...${roots.electron}.app.isPackaged?[${linux}?(0,${roots.path}.join)(process.resourcesPath,"dock-icon"):process.resourcesPath]:[],(0,${roots.path}.join)(${roots.repo},"electron","src","icons")]`],
    [contract.guard, `${guard.apply}=${guard.arg}=>{if(${guard.disposed}||null==${guard.appearance}&&"app-default"!==${guard.arg}&&"linux"!==process.platform)return;`],
    [contract.defaultGate, contract.defaultGate[0].replace("&&", '&&"linux"!==process.platform&&')],
    [contract.applyTail, `if(${tail.image}.isEmpty())return;if("linux"!==process.platform&&"app-default"!==${tail.arg}){let{width:${tail.width},height:${tail.height}}=${tail.image}.getSize(),${tail.inset}=Math.round(${tail.width}/128);${tail.image}=${tail.image}.crop({x:${tail.inset},y:${tail.inset},width:${tail.width}-2*${tail.inset},height:${tail.height}-2*${tail.inset}})}if(${linux}){let codexLinuxIconSelection="app-default"===${tail.arg}?"chatgpt":${tail.electron}.nativeTheme.shouldUseDarkColorsForSystemIntegratedUI?"codex-dark":"codex-light";globalThis.codexLinuxDockIconImage=${tail.image};for(let codexLinuxWindow of ${tail.electron}.BrowserWindow.getAllWindows())codexLinuxWindow.isDestroyed()||codexLinuxWindow.setIcon(${tail.image});null!=${trayState}?.tray&&!${trayState}.tray.isDestroyed()&&${trayState}.tray.setImage(${tail.image});let codexLinuxSyncScript=${dockIconResourceHelper}("sync-desktop-icon.sh");if(require("node:fs").existsSync(codexLinuxSyncScript))try{let codexLinuxChild=require("node:child_process").spawn(codexLinuxSyncScript,[codexLinuxIconSelection],{detached:!0,stdio:["pipe","ignore","ignore"]});codexLinuxChild.on("error",()=>{}),codexLinuxChild.stdin.on("error",()=>{}),codexLinuxChild.stdin.end(${tail.image}.toPNG()),codexLinuxChild.unref()}catch{}return}${tail.electron}.app.dock?.setIcon(${tail.image})`],
    [contract.observer, contract.observer[0].replace("{if(", `{if(${linux})return ${groups.observer.fallback}(${groups.observer.callback});if(`)],
    [contract.tray, contract.tray[0].replace(
      `${groups.tray.iconInfo}.defaultIcon`,
      `${linux}&&globalThis.codexLinuxDockIconImage&&!globalThis.codexLinuxDockIconImage.isEmpty()?globalThis.codexLinuxDockIconImage:${groups.tray.iconInfo}.defaultIcon`,
    )],
  ];
  let patched = source;
  for (const [match, replacement] of replacements.sort(([left], [right]) => right.index - left.index)) {
    patched = replaceMatch(patched, match, replacement);
  }
  return patchedMainContract(patched) ? patched : source;
}

function applyDockIconMainPatch(source) {
  if (patchedMainContract(source)) return source;
  const current = currentMainContract(source);
  if (current != null) return applyCurrentDockIconMainPatch(source, current);
  console.warn(
    "WARN: Could not find the complete current Dock icon main-process contract - skipping Dock icon main patch",
  );
  return source;
}

const descriptors = [
  {
    id: "appearance-dock-icon-main-process",
    phase: "main-bundle",
    order: 20_940,
    ciPolicy: "optional",
    enabled: dockIconEnabled,
    apply: applyDockIconMainPatch,
  },
  {
    id: "appearance-dock-icon-settings-row",
    phase: "webview-asset",
    order: 20_950,
    ciPolicy: "optional",
    enabled: dockIconEnabled,
    assetNeedles: DOCK_ICON_WEBVIEW_ASSET_NEEDLES,
    missingDescription: "current Dock icon preview visibility bundles",
    skipDescription: "Dock icon settings row patch",
    apply: applyDockIconWebviewPatch,
  },
];

module.exports = {
  DOCK_ICON_WEBVIEW_ASSET_NEEDLES,
  applyDockIconWebviewPatch,
  applyDockIconMainPatch,
  descriptors,
  dockIconConfig,
  dockIconEnabled,
  dockIconWebviewContract,
};
