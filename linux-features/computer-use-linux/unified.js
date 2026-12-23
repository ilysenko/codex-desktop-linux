"use strict";

const { escapeRegExp, findMatchingBrace } = require("../../scripts/patches/lib/minified-js.js");

const ID = "[A-Za-z_$][\\w$]*";
const ROOT_KEY = "codexLinuxCuaPluginRoot";
const CONTEXT_KEY = "codexLinuxCuaContext";
const MARKERS = [
  "codexLinuxUnifiedCuaBuilder",
  "codexLinuxUnifiedCuaRoot",
  "codexLinuxUnifiedCuaThread",
  "codexLinuxUnifiedCuaStartup",
];
const MODULE_HEADER = /(?:modules=\{|\},)\d+\([\w$]+(?:,[\w$]+){0,2}\)\{/g;

function drift(description) {
  return new Error(`Linux unified Computer Use contract drift: ${description}`);
}

function unique(source, pattern, description) {
  const matches = [...source.matchAll(pattern)];
  if (matches.length !== 1) throw drift(`${description} matched ${matches.length} times`);
  return matches[0];
}

function enclosingFunction(source, index) {
  let owner = null;
  for (const match of source.matchAll(new RegExp(`(?:async )?function ${ID}\\([^)]*\\)\\{`, "gu"))) {
    if (match.index > index) break;
    const open = match.index + match[0].length - 1;
    const close = findMatchingBrace(source, open);
    if (close >= index) owner = { start: match.index, end: close + 1 };
  }
  return owner;
}

function callableScopes(source) {
  const scopes = [];
  const header = new RegExp(`(?:async )?function(?: ${ID})?\\([^)]*\\)\\{`, "gu");
  for (const match of source.matchAll(header)) {
    const open = match.index + match[0].length - 1;
    const close = findMatchingBrace(source, open);
    if (close < 0) throw drift("unterminated function owner");
    scopes.push({ start: match.index, open, end: close + 1, header: match[0] });
  }
  return scopes;
}

function innermostScope(scopes, index) {
  return scopes.filter(scope => scope.start < index && scope.end > index)
    .sort((a, b) => b.start - a.start)[0] ?? null;
}

function braceScopes(source) {
  const byEnd = new Map();
  for (const match of source.matchAll(/\{/gu)) {
    const end = findMatchingBrace(source, match.index);
    if (end < 0) continue;
    const existing = byEnd.get(end);
    if (existing == null || match.index < existing.start) {
      byEnd.set(end, { start: match.index, end: end + 1 });
    }
  }
  return [...byEnd.values()];
}

function lexicalOwner(scopes, index) {
  return innermostScope(scopes, index);
}

function accessibleBindingAt(source, callable, lexical, name, index) {
  const escaped = escapeRegExp(name);
  const containsUse = scope => scope == null || (scope.start < index && scope.end > index);
  const candidates = [];
  const add = (kind, declaration, scope) => {
    if (containsUse(scope)) candidates.push({
      key: `${kind}:${declaration}`,
      scopeStart: scope?.start ?? -1,
    });
  };

  for (const match of source.matchAll(new RegExp(`(?:async )?function ${escaped}\\(`, "gu"))) {
    add("function", match.index, lexicalOwner(lexical, match.index));
  }
  for (const scope of callable) {
    if (!containsUse(scope)) continue;
    const parameters = scope.header.slice(scope.header.indexOf("(") + 1, scope.header.lastIndexOf(")"));
    if (new RegExp(`(?:^|[,({])\\s*${escaped}\\s*(?=[,)=}]|=)`, "u").test(parameters) ||
        new RegExp(`:\\s*${escaped}\\s*(?=[,}])`, "u").test(parameters)) {
      add("parameter", scope.start, scope);
    }
  }
  for (const match of source.matchAll(/\b(?:let|const)\s+([^;]{1,2000});/gu)) {
    if (match.index >= index || !containsUse(lexicalOwner(lexical, match.index))) continue;
    const declaration = match[1];
    if (new RegExp(`(?:^|,)\\s*${escaped}\\s*(?==|,|$)`, "u").test(declaration) ||
        new RegExp(`:\\s*${escaped}\\s*(?=[,}])`, "u").test(declaration)) {
      add("lexical", match.index, lexicalOwner(lexical, match.index));
    }
  }
  for (const match of source.matchAll(/\bvar\s+([^;]{1,2000});/gu)) {
    if (match.index >= index || !containsUse(innermostScope(callable, match.index))) continue;
    const declaration = match[1];
    if (new RegExp(`(?:^|,)\\s*${escaped}\\s*(?==|,|$)`, "u").test(declaration) ||
        new RegExp(`:\\s*${escaped}\\s*(?=[,}])`, "u").test(declaration)) {
      add("var", match.index, innermostScope(callable, match.index));
    }
  }
  return candidates.sort((a, b) => b.scopeStart - a.scopeStart)[0] ?? null;
}

function requireAccessibleBindings(source, index, bindings, semanticUses = {}) {
  const callable = callableScopes(source);
  const lexical = braceScopes(source);
  for (const [description, name] of Object.entries(bindings)) {
    const binding = accessibleBindingAt(source, callable, lexical, name, index);
    if (binding == null) {
      throw drift(`${description} binding ${name} is not accessible from startup owner`);
    }
    if (semanticUses[description] != null) {
      const semanticBinding = accessibleBindingAt(source, callable, lexical, name, semanticUses[description]);
      if (semanticBinding == null || semanticBinding.key !== binding.key) {
        throw drift(`${description} binding ${name} does not resolve to the semantic declaration`);
      }
    }
  }
}

function startupPattern() {
  return new RegExp(
    `/\\*${MARKERS[3]}\\*/\\("linux"===(?<selection>${ID})\\.runtimePaths\\.platform&&\\k<selection>\\.computerUse&&\\(\\(\\)=>\\{` +
    `let codexLinuxCuaPlugin=(?<lookup>${ID})\\(\\{marketplaceName:(?<marketplaceName>${ID}),` +
    `marketplaces:(?<marketplaces>${ID}),pluginName:(?<pluginModule>${ID})\\.(?<pluginName>${ID})\\}\\);` +
    `if\\(!codexLinuxCuaPlugin\\?\\.plugin\\.installed\\)throw Error\\(\\x60Linux Computer Use trusted plugin root is unavailable\\x60\\);` +
    `\\k<selection>\\.${ROOT_KEY}=(?<rootModule>${ID})\\.(?<rootHelper>${ID})\\(\\{` +
    `codexHome:(?<codexHome>${ID}),localVersion:codexLinuxCuaPlugin\\.plugin\\.localVersion,` +
    `marketplaceName:codexLinuxCuaPlugin\\.marketplace\\.name,pluginName:codexLinuxCuaPlugin\\.plugin\\.name\\}\\)` +
    `\\}\\)\\(\\),(?<thread>${ID})\\(\\{appServerConnection:${ID},appVersion:${ID},selection:\\k<selection>,` +
    `hostServicesPipePath:null,includePrivateProcessEnv:!1\\}\\)\\)`, "gu");
}

function executorLaunchPattern(selection) {
  const context = selection ? `,${CONTEXT_KEY}:${escapeRegExp(selection)}` : "";
  const config = selection
    ? `\\{\\.\\.\\.\\k<config>,${ROOT_KEY}:${escapeRegExp(selection)}\\.${ROOT_KEY}\\}`
    : "\\k<config>";
  return new RegExp(
    `(?<call>\\}\\(\\{\\.\\.\\.(?<config>${ID}),codexHome:(?<codexHome>${ID}),marketplaceName:(?<marketplaceName>${ID}),` +
    `marketplaces:(?<marketplaces>${ID})${context}\\}\\))\\)\\?structuredClone\\(${config}\\):null`, "gu");
}

function validateStartupContract(source) {
  const startup = unique(source, startupPattern(), "startup verified-root publication");
  unique(source, executorLaunchPattern(startup.groups.selection), "Work executor verified-root publication");
  const semanticLookup = unique(source, new RegExp(
    `let (?<plugin>${ID})=${escapeRegExp(startup.groups.lookup)}\\(\\{` +
    `marketplaceName:(?<argument>${ID})\\.marketplaceName,marketplaces:\\k<argument>\\.marketplaces,` +
    `pluginName:${ID}\\.${ID}\\}\\);if\\(!\\k<plugin>\\?\\.plugin\\.installed\\)return!1;`, "gu"),
  "semantic plugin lookup");
  requireAccessibleBindings(source, startup.index, {
    selection: startup.groups.selection,
    "plugin lookup": startup.groups.lookup,
    "plugin constants": startup.groups.pluginModule,
    "plugin root helper": startup.groups.rootModule,
    "codex home": startup.groups.codexHome,
    "marketplace name": startup.groups.marketplaceName,
    marketplaces: startup.groups.marketplaces,
  }, { "plugin lookup": semanticLookup.index });
}

function moduleBounds(source, index) {
  let start = 0, end = source.length;
  for (const header of source.matchAll(MODULE_HEADER)) {
    if (header.index < index) start = header.index;
    else { end = header.index; break; }
  }
  return { start, end };
}

function selectorPattern() {
  return /(?<native>[\w$]+)=(?<ready>[\w$]+)&&(?<features>[\w$]+)\.computerUse&&(?<legacy>[\w$]+)\.computerUseEnabled&&\("win32"===(?<runtime>[\w$]+)\.platform\|\|"darwin"===\k<runtime>\.platform&&null!=\k<legacy>\.paths\.serviceAppPath\)(?<linux>\|\|\k<ready>&&"linux"===\k<runtime>\.platform&&\k<features>\.computerUse&&\k<legacy>\.computerUseEnabled)?,(?<mode>[\w$]+)=(?<modeLinux>"linux"===\k<runtime>\.platform\?\k<native>:)?(?<modeValue>\k<features>\.computerUse&&\(!\k<features>\.browserUseTinysky\|\|"darwin"!==\k<runtime>\.platform\|\|\k<legacy>\.computerUseEnabled\))(?=,)/gu;
}

function guard(root) {
  return `if(typeof ${root}!==\`string\`||${root}.length===0)throw Error(\`Linux Computer Use trusted plugin root is unavailable\`);`;
}

function pluginFile(root, name) {
  return `require("node:path").join(${root},"scripts","${name}")`;
}

function banner(root) {
  return `'await import("@oai/cua/tinyskyAlt");await(await import('+JSON.stringify(${pluginFile(root, "native-client.mjs")})+')).installLinuxComputerUse(cua);'`;
}

function applyCurrentSplitArchitecture(chunk) {
  const marker = "/*codex-linux-current-unified-cua*/";
  const selectors = [...chunk.matchAll(selectorPattern())];
  if (selectors.length !== 1) return null;
  const selector = selectors[0];
  const bounds = moduleBounds(chunk, selector.index);
  const selectionModule = chunk.slice(bounds.start, bounds.end);
  const selectionOwnerPattern = new RegExp(
    `async function\\(\\{appServerConnection:${ID},desktopFeatureAvailability:${ID},marketplaces:(?<marketplaces>${ID}),` +
      `shouldUseWslPaths:${ID},\\.\\.\\.${ID}\\}\\)\\{`, "gu");
  const selectionOwners = [...selectionModule.matchAll(selectionOwnerPattern)];
  // The previous unified owner shares the native surface selector, but not the
  // current split selection function. Let the legacy semantic contract inspect
  // it instead of misclassifying it as a drifted current owner.
  if (selectionOwners.length === 0) return null;
  if (selectionOwners.length !== 1) throw drift("current split selection owner");
  const selectionOwner = selectionOwners[0];
  const selectionReturn = unique(selectionModule, new RegExp(
    `\\{codexHome:(?<home>${ID}),marketplaceName:(?<market>${ID}),` +
    `browserServicePluginVersion:${ID}\\.browserServicePluginVersion,desktopFeatureAvailability:(?<features>${ID}),` +
    `runtimePaths:(?<runtime>${ID}),shouldUseWslPaths:${ID},browserBackends:${ID},computerUse:(?<computer>${ID}),` +
    `computerUsePaths:${ID}\\.paths,cuaReplSurfaces:(?<surfaceList>${ID})(?<selectionRoot>,${ROOT_KEY}:${ROOT_KEY})?\\}`, "gu"),
  "current split selection return");
  const lookup = unique(selectionModule, new RegExp(
    `let ${ID}=(?<lookup>${ID})\\.T\\(\\{marketplaceName:${ID},marketplaces:${ID},pluginName:(?<constants>${ID})\\.jr\\}\\);`, "gu"),
  "current unified plugin lookup");
  const builders = [...chunk.matchAll(new RegExp(
    `function (?<builder>${ID})\\(\\{browserBackends:(?<backends>${ID}),deferTools:(?<defer>${ID}),` +
      `confirmationPolicyConfig:(?<confirmation>${ID})="\\{\\}",omitCuaConfirmationPolicyBySku:(?<omit>${ID}),` +
      `surfaces:(?<builderSurfaces>${ID}),nodeRepl:(?<nodeRepl>${ID}),sharedPlugin:(?<shared>${ID})=!1` +
      `(?<root>,${ROOT_KEY})?\\}\\)\\{`, "gu"))];
  if (builders.length !== 1) return null;
  const builder = builders[0];
  const builderClose = findMatchingBrace(chunk, builder.index + builder[0].length - 1);
  if (builderClose < 0) throw drift("current split builder owner");
  const builderSource = chunk.slice(builder.index, builderClose + 1);
  const service = unique(builderSource, new RegExp(
    `${escapeRegExp(builder.groups.builderSurfaces)}\\.includes\\("computer"\\)&&\\((?<services>${ID})\\.sky=` +
      `(?<patched>"linux"===process\\.platform\\?${escapeRegExp(pluginFile(ROOT_KEY, "native-service.mjs"))}:)?"@oai/sky/service"\\)`, "gu"),
  "current split native service");
  const environment = unique(builderSource, new RegExp(
    `CUA_REPL_ENABLED_SURFACES:${escapeRegExp(builder.groups.builderSurfaces)}\\.join\\(","\\),` +
      `(?<patched>\\.\\.\\.\\("linux"===process\\.platform&&${escapeRegExp(builder.groups.builderSurfaces)}\\.includes\\("computer"\\)\\?\\{` +
      `CODEX_LINUX_CUA_HOST_SOCKET:process\\.env\\.CODEX_LINUX_CUA_HOST_SOCKET,NODE_REPL_JS_BANNER:[^}]+\\}:\\{\\}\\),)?`, "gu"),
  "current split builder environment");
  // Direct sync and Work both spread the launch options. Keep the selected
  // plugin root on those options *before* the structuredClone, so the paths
  // also participate in the executor cache key. Neither the temporary directory
  // nor the published executor directory is a NodeREPL trusted code root.
  const launch = unique(chunk, new RegExp(
    `\\{codexHome:(?<home>${ID}),marketplaceName:(?<market>${ID}),runtimePaths:${ID},` +
    `browserBackends:(?<backends>${ID}),cuaReplSurfaces:(?<surfaces>${ID})\\}=(?<selection>${ID}),` +
    `(?<thread>${ID})=await ${ID}\\.${ID}\\(\\{appServerConnection:${ID},appVersion:${ID},selection:\\k<selection>,` +
    `hostServicesPipePath:null,includePrivateProcessEnv:!1\\}\\)[^;]{0,200};if\\("local"===${ID}\\.hostConfig\\.kind\\)\\{let (?<repl>${ID})=\\k<thread>\\?\\.\\["mcp_servers\\.node_repl"\\],` +
    `(?<config>${ID})=\\{browserBackends:\\k<backends>,deferTools:(?<features>${ID})\\.deferCuaTools,` +
    `confirmationPolicyConfig:${ID},omitCuaConfirmationPolicyBySku:\\k<features>\\.omitCuaConfirmationPolicyBySku,` +
    `surfaces:\\k<surfaces>,(?<node>nodeRepl:${ID}\\?void 0:\\k<repl>)(?<root>,${ROOT_KEY}:\\k<selection>\\.${ROOT_KEY})?\\};` +
    `${ID}=\\(${ID}=await ${ID}\\.${ID}\\(\\{\\.\\.\\.\\k<config>,codexHome:\\k<home>,marketplaceName:\\k<market>,` +
    `marketplaces:${ID}\\}\\)\\)\\?structuredClone\\(\\k<config>\\):null`, "gu"),
  "current split Work launch options");
  const sharedCall = unique(chunk, new RegExp(
    `${escapeRegExp(builder.groups.builder)}\\(\\{\\.\\.\\.(?<options>${ID}),sharedPlugin:!0\\}\\)`, "gu"),
  "current split shared plugin builder");
  const sharedOwner = enclosingFunction(chunk, sharedCall.index);
  if (sharedOwner == null) throw drift("current split shared plugin synchronizer owner");
  const sharedOwnerSource = chunk.slice(sharedOwner.start, sharedOwner.end);
  const sharedOwnerHeader = sharedOwnerSource.match(new RegExp(
    `^async function (?<sync>${ID})\\((?<pluginRoot>${ID}),${escapeRegExp(sharedCall.groups.options)}\\)\\{`, "u"));
  if (sharedOwnerHeader == null) throw drift("current split shared plugin synchronizer parameters");
  unique(sharedOwnerSource, new RegExp(
    `${ID}(?:\\(\\))?\\.join\\(${escapeRegExp(sharedOwnerHeader.groups.pluginRoot)},"\\.mcp\\.json"\\)`, "gu"),
  "current split shared plugin root ownership");
  const ownerBounds = moduleBounds(chunk, sharedOwner.start);
  unique(chunk.slice(ownerBounds.start, ownerBounds.end), new RegExp(
    `\\(0,(?<fs>${ID})\\.cp\\)\\(${ID}\\.path,(?<temp>${ID}),\\{recursive:!0\\}\\),` +
    `await ${escapeRegExp(sharedOwnerHeader.groups.sync)}\\(\\k<temp>,${ID}\\),` +
    `await \\(0,\\k<fs>\\.rename\\)\\(\\k<temp>,${ID}\\)`, "gu"),
  "current split executor plugin publication");
  const daemonCall = unique(chunk, new RegExp(
    `${ID}\\.${ID}\\(\\{browserBackends:(?<selection>${ID})\\.browserBackends,` +
      `deferTools:\\k<selection>\\.desktopFeatureAvailability\\.deferCuaTools,confirmationPolicyConfig:${ID}\\.confirmationPolicyConfig,` +
      `omitCuaConfirmationPolicyBySku:\\k<selection>\\.desktopFeatureAvailability\\.omitCuaConfirmationPolicyBySku,` +
      `surfaces:\\k<selection>\\.cuaReplSurfaces,nodeRepl:${ID}(?<root>,${ROOT_KEY}:\\k<selection>\\.${ROOT_KEY})?\\}\\)`, "gu"),
  "current split daemon builder");
  const rootGuard = `if("linux"===process.platform&&${builder.groups.builderSurfaces}.includes("computer")){${guard(ROOT_KEY)}}`;
  const guarded = builderSource.startsWith(rootGuard, builder[0].length);
  const patched = selector.groups.linux != null || builder.groups.root != null || service.groups.patched != null ||
    environment.groups.patched != null || launch.groups.root != null || daemonCall.groups.root != null || guarded || chunk.includes(marker);
  if (patched) {
    if (selector.groups.linux != null && selector.groups.modeLinux != null && selectionReturn.groups.selectionRoot != null && builder.groups.root != null &&
        service.groups.patched != null && environment.groups.patched != null && launch.groups.root != null &&
        daemonCall.groups.root != null && guarded &&
        chunk.split(marker).length === 2) return chunk;
    throw drift("partial current split unified Computer Use patch");
  }
  const g = selector.groups;
  const selectorReplacement =
    `${g.native}=${g.ready}&&${g.features}.computerUse&&${g.legacy}.computerUseEnabled&&("win32"===${g.runtime}.platform||"darwin"===${g.runtime}.platform&&null!=${g.legacy}.paths.serviceAppPath)` +
    `||${g.ready}&&"linux"===${g.runtime}.platform&&${g.features}.computerUse&&${g.legacy}.computerUseEnabled,` +
    `${g.mode}="linux"===${g.runtime}.platform?${g.native}:${g.modeValue}`;
  const root = `codexLinuxCuaPluginRoot`;
  const selectionInjection = `${marker}let codexLinuxCuaPlugin=${lookup.groups.lookup}.T({marketplaceName:${selectionReturn.groups.market},` +
    `marketplaces:${selectionOwner.groups.marketplaces},pluginName:${lookup.groups.constants}.jr}),${root}=` +
    `codexLinuxCuaPlugin?.plugin.installed?${lookup.groups.constants}.Li({codexHome:${selectionReturn.groups.home},` +
    `localVersion:codexLinuxCuaPlugin.plugin.localVersion,marketplaceName:codexLinuxCuaPlugin.marketplace.name,` +
    `pluginName:codexLinuxCuaPlugin.plugin.name}):null;`;
  const returnReplacement = selectionReturn[0].replace(/\}$/, `,${ROOT_KEY}:${root}}`);
  const selectionReturnIndex = selectionModule.lastIndexOf("return ", selectionReturn.index);
  if (selectionReturnIndex < 0 || selectionReturn.index - selectionReturnIndex > 200) {
    throw drift("current split selection return owner");
  }
  const builderHeader = builder[0].replace(`${builder.groups.shared}=!1}){`, `${builder.groups.shared}=!1,${ROOT_KEY}}){`) + rootGuard;
  const serviceReplacement = `${builder.groups.builderSurfaces}.includes("computer")&&(${service.groups.services}.sky=` +
    `"linux"===process.platform?${pluginFile(ROOT_KEY, "native-service.mjs")}:"@oai/sky/service")`;
  const environmentReplacement = `CUA_REPL_ENABLED_SURFACES:${builder.groups.builderSurfaces}.join(","),` +
    `...("linux"===process.platform&&${builder.groups.builderSurfaces}.includes("computer")?{` +
    `CODEX_LINUX_CUA_HOST_SOCKET:process.env.CODEX_LINUX_CUA_HOST_SOCKET,NODE_REPL_JS_BANNER:${banner(ROOT_KEY)}}:{}),`;
  const launchReplacement = launch[0].replace(launch.groups.node,
    `${launch.groups.node},${ROOT_KEY}:${launch.groups.selection}.${ROOT_KEY}`);
  const daemonReplacement = daemonCall[0].replace(/\}\)$/, `,${ROOT_KEY}:${daemonCall.groups.selection}.${ROOT_KEY}})`);
  const edits = [
    { index: selector.index, length: selector[0].length, replacement: selectorReplacement },
    { index: bounds.start + selectionReturnIndex, length: 0, replacement: selectionInjection },
    { index: bounds.start + selectionReturn.index, length: selectionReturn[0].length, replacement: returnReplacement },
    { index: builder.index, length: builder[0].length, replacement: builderHeader },
    { index: builder.index + service.index, length: service[0].length, replacement: serviceReplacement },
    { index: builder.index + environment.index, length: environment[0].length, replacement: environmentReplacement },
    { index: launch.index, length: launch[0].length, replacement: launchReplacement },
    { index: daemonCall.index, length: daemonCall[0].length, replacement: daemonReplacement },
  ];
  let result = chunk;
  for (const edit of edits.sort((a, b) => b.index - a.index)) {
    result = result.slice(0, edit.index) + edit.replacement + result.slice(edit.index + edit.length);
  }
  return result;
}

function applyUnifiedComputerUsePatch(chunk) {
  if (!chunk.includes("cuaReplSurfaces")) {
    console.warn("WARN: Could not find the unified Computer Use surface selector - skipping Linux unified Computer Use patch");
    return chunk;
  }
  const current = applyCurrentSplitArchitecture(chunk);
  if (current != null) return current;
  const selectors = [...chunk.matchAll(selectorPattern())];
  if (selectors.length !== 1) throw drift(`native surface selector matched ${selectors.length} times`);
  const bounds = moduleBounds(chunk, selectors[0].index);
  const source = chunk.slice(bounds.start, bounds.end);
  const patched = applyModule(source);
  return patched === source ? chunk : chunk.slice(0, bounds.start) + patched + chunk.slice(bounds.end);
}

function applyModule(source) {
  const selector = unique(source, selectorPattern(), "native surface selector");
  const markerCounts = MARKERS.map(marker => source.split(marker).length - 1);
  const g = selector.groups;
  if (Boolean(g.linux) !== Boolean(g.modeLinux)) throw drift("partial native selector patch");
  if (markerCounts.every(count => count === 1)) {
    if (!g.linux) throw drift("markers exist without Linux selector");
    validateStartupContract(source);
    return source;
  }
  if (g.linux || markerCounts.some(count => count !== 0)) throw drift("partial unified Computer Use patch");

  const builder = unique(source, new RegExp(
    `function (?<builder>${ID})\\(\\{browserBackends:(?<backends>${ID}),deferTools:(?<defer>${ID}),` +
    `confirmationPolicyConfig:(?<confirmation>${ID})="\\{\\}",omitCuaConfirmationPolicyBySku:(?<omit>${ID}),` +
    `surfaces:(?<surfaces>${ID}),nodeRepl:(?<nodeRepl>${ID}),sharedPlugin:(?<shared>${ID})=!1\\}\\)\\{`, "gu"),
  "native config builder");
  const builderOwner = enclosingFunction(source, builder.index);
  if (builderOwner == null || builderOwner.start !== builder.index) throw drift("native config builder owner");
  const builderSource = source.slice(builderOwner.start, builderOwner.end);
  const surfaces = builder.groups.surfaces;
  const service = unique(builderSource, new RegExp(
    `${escapeRegExp(surfaces)}\\.includes\\("computer"\\)&&\\((?<services>${ID})\\.sky="@oai/sky/service"\\)`, "gu"),
  "native service selector");
  const environment = unique(builderSource, new RegExp(
    `CUA_REPL_ENABLED_SURFACES:${escapeRegExp(surfaces)}\\.join\\(","\\),`, "gu"),
  "builder environment");
  if (builderSource.split("NODE_REPL_TRUSTED_SERVICES:").length - 1 !== 1 ||
      builderSource.split("NODE_REPL_JS_BANNER:").length - 1 !== 1) {
    throw drift("packaged environment fallback changed");
  }

  const cache = unique(source, new RegExp(
    `return await (?<connection>${ID})\\.sendAppServerRequest\\("config/batchWrite",[\\s\\S]{0,500}?` +
    `\\{selection:(?<selection>${ID}),cuaReplEnabled:${ID},executorLaunch:${ID},confirmationPolicyConfig:${ID}\\}`, "gu"),
  "synchronized selection cache");
  const selection = cache.groups.selection;
  const root = unique(source, new RegExp(
    `let (?<plugin>${ID})=(?<lookup>${ID})\\(\\{marketplaceName:(?<argument>${ID})\\.marketplaceName,` +
    `marketplaces:\\k<argument>\\.marketplaces,pluginName:(?<pluginModule>${ID})\\.(?<pluginName>${ID})\\}\\);` +
    `if\\(!\\k<plugin>\\?\\.plugin\\.installed\\)return!1;` +
    `let (?<root>${ID})=(?<rootModule>${ID})\\.(?<rootHelper>${ID})\\(\\{codexHome:\\k<argument>\\.codexHome,` +
    `localVersion:\\k<plugin>\\.plugin\\.localVersion,marketplaceName:\\k<plugin>\\.marketplace\\.name,` +
    `pluginName:\\k<plugin>\\.plugin\\.name\\}\\);return await (?<sync>${ID})\\(\\k<root>,\\k<argument>\\)`, "gu"),
  "verified plugin root");
  const invocation = unique(source, executorLaunchPattern(), "plugin synchronization and Work executor clone");
  const daemon = unique(source, new RegExp(
    `${escapeRegExp(builder.groups.builder)}\\(\\{browserBackends:(?<daemonSelection>${ID})\\.browserBackends,` +
    `deferTools:\\k<daemonSelection>\\.desktopFeatureAvailability\\.deferCuaTools,confirmationPolicyConfig:${ID}\\.confirmationPolicyConfig,` +
    `omitCuaConfirmationPolicyBySku:\\k<daemonSelection>\\.desktopFeatureAvailability\\.omitCuaConfirmationPolicyBySku,` +
    `surfaces:\\k<daemonSelection>\\.cuaReplSurfaces,nodeRepl:${ID}\\}\\)`, "gu"),
  "thread daemon config");
  const aqHeader = unique(source, new RegExp(
    `function (?<aq>${ID})\\(\\{appServerConnection:${ID},appVersion:${ID},selection:(?<selection>${ID}),[\\s\\S]{0,220}?\\}\\)\\{`, "gu"),
  "thread config owner");
  const aqClose = findMatchingBrace(source, aqHeader.index + aqHeader[0].length - 1);
  const aqOwner = aqClose < 0 ? null : { start: aqHeader.index, end: aqClose + 1 };
  if (aqOwner == null) throw drift("thread config function owner");
  const aqSource = source.slice(aqOwner.start, aqOwner.end);
  const aqBindings = unique(aqSource, new RegExp(
    `let\\{codexHome:${ID},marketplaceName:${ID},browserServicePluginVersion:${ID},desktopFeatureAvailability:${ID},` +
    `runtimePaths:(?<runtime>${ID}),shouldUseWslPaths:${ID},browserBackends:${ID},computerUse:(?<computer>${ID}),` +
    `computerUsePaths:${ID}\\}=${escapeRegExp(aqHeader.groups.selection)};`, "gu"),
  "thread selection bindings");
  const configReady = unique(aqSource, new RegExp(`if\\(null==(?<config>${ID})\\)return null;`, "gu"),
    "thread node-repl config");
  const trustedKey = unique(aqSource, new RegExp(
    `\\[(?<constants>${ID})\\.(?<constant>${ID})\\]:null!=${ID}\\|\\|${ID}\\?JSON\\.stringify\\(` +
    `\\{[\\s\\S]{0,500}?sky:"@oai/sky/service"`, "gu"), "thread trusted-services key");
  const initialThread = unique(source, new RegExp(
    `${escapeRegExp(aqHeader.groups.aq)}\\(\\{appServerConnection:${ID},appVersion:${ID},` +
    `selection:${escapeRegExp(selection)},hostServicesPipePath:null,includePrivateProcessEnv:!1\\}\\)`, "gu"),
  "initial thread config");
  requireAccessibleBindings(source, initialThread.index, {
    selection,
    "plugin lookup": root.groups.lookup,
    "plugin constants": root.groups.pluginModule,
    "plugin root helper": root.groups.rootModule,
    "codex home": invocation.groups.codexHome,
    "marketplace name": invocation.groups.marketplaceName,
    marketplaces: invocation.groups.marketplaces,
  }, { "plugin lookup": root.index });

  const builderHeader = builder[0].slice(0, -3) + `,${ROOT_KEY}}){/*${MARKERS[0]}*/` +
    `if("linux"===process.platform&&${surfaces}.includes("computer")){${guard(ROOT_KEY)}}`;
  const builderService = `${surfaces}.includes("computer")&&(${service.groups.services}.sky=` +
    `"linux"===process.platform?${pluginFile(ROOT_KEY, "native-service.mjs")}:"@oai/sky/service")`;
  const builderEnvironment = `CUA_REPL_ENABLED_SURFACES:${surfaces}.join(","),` +
    `...("linux"===process.platform&&${surfaces}.includes("computer")?{` +
    `CODEX_LINUX_CUA_HOST_SOCKET:process.env.CODEX_LINUX_CUA_HOST_SOCKET,NODE_REPL_JS_BANNER:${banner(ROOT_KEY)}}:{}),`;
  const rootPublish = root[0].replace(
    `;return await ${root.groups.sync}(${root.groups.root},${root.groups.argument})`,
    `;/*${MARKERS[1]}*/${root.groups.argument}.${ROOT_KEY}=${root.groups.root};` +
      `${root.groups.argument}.${CONTEXT_KEY}.${ROOT_KEY}=${root.groups.root};` +
      `return await ${root.groups.sync}(${root.groups.root},${root.groups.argument})`,
  );
  // Synchronization receives a spread copy. Work clones the original config,
  // so carry over only the verified root published on the selection.
  const invocationWithContext = invocation.groups.call.slice(0, -2) + `,${CONTEXT_KEY}:${selection}}))` +
    `?structuredClone({...${invocation.groups.config},${ROOT_KEY}:${selection}.${ROOT_KEY}}):null`;
  const initialRoot = `/*${MARKERS[3]}*/("linux"===${selection}.runtimePaths.platform&&${selection}.computerUse&&(()=>{` +
    `let codexLinuxCuaPlugin=${root.groups.lookup}({marketplaceName:${invocation.groups.marketplaceName},` +
    `marketplaces:${invocation.groups.marketplaces},pluginName:${root.groups.pluginModule}.${root.groups.pluginName}});` +
    `if(!codexLinuxCuaPlugin?.plugin.installed)throw Error(\`Linux Computer Use trusted plugin root is unavailable\`);` +
    `${selection}.${ROOT_KEY}=${root.groups.rootModule}.${root.groups.rootHelper}({` +
    `codexHome:${invocation.groups.codexHome},localVersion:codexLinuxCuaPlugin.plugin.localVersion,` +
    `marketplaceName:codexLinuxCuaPlugin.marketplace.name,pluginName:codexLinuxCuaPlugin.plugin.name})})(),` +
    `${initialThread[0]})`;
  const daemonWithRoot = daemon[0].slice(0, -2) +
    `,${ROOT_KEY}:${daemon.groups.daemonSelection}.${ROOT_KEY}})`;
  const aqRoot = `${aqHeader.groups.selection}.${ROOT_KEY}`;
  const aqInjection = `/*${MARKERS[2]}*/if("linux"===${aqBindings.groups.runtime}.platform&&${aqBindings.groups.computer}){` +
    `let ${ROOT_KEY}=${aqRoot};${guard(ROOT_KEY)}` +
    `let codexLinuxCuaEnv=${configReady.groups.config}["mcp_servers.node_repl"].env,` +
    `codexLinuxCuaServices=JSON.parse(codexLinuxCuaEnv[${trustedKey.groups.constants}.${trustedKey.groups.constant}]??"{}");` +
    `codexLinuxCuaServices.sky=${pluginFile(ROOT_KEY, "native-service.mjs")};` +
    `codexLinuxCuaEnv[${trustedKey.groups.constants}.${trustedKey.groups.constant}]=JSON.stringify(codexLinuxCuaServices);` +
    `codexLinuxCuaEnv.CODEX_LINUX_CUA_HOST_SOCKET=process.env.CODEX_LINUX_CUA_HOST_SOCKET;` +
    `codexLinuxCuaEnv.NODE_REPL_JS_BANNER=${banner(ROOT_KEY)};}`;

  const edits = [
    { index: selector.index, length: selector[0].length, replacement:
      `${g.native}=${g.ready}&&${g.features}.computerUse&&${g.legacy}.computerUseEnabled&&("win32"===${g.runtime}.platform||"darwin"===${g.runtime}.platform&&null!=${g.legacy}.paths.serviceAppPath)` +
      `||${g.ready}&&"linux"===${g.runtime}.platform&&${g.features}.computerUse&&${g.legacy}.computerUseEnabled,` +
      `${g.mode}="linux"===${g.runtime}.platform?${g.native}:${g.modeValue}` },
    { index: builder.index, length: builder[0].length, replacement: builderHeader },
    { index: builderOwner.start + service.index, length: service[0].length, replacement: builderService },
    { index: builderOwner.start + environment.index, length: environment[0].length, replacement: builderEnvironment },
    { index: root.index, length: root[0].length, replacement: rootPublish },
    { index: invocation.index, length: invocation[0].length, replacement: invocationWithContext },
    { index: initialThread.index, length: initialThread[0].length, replacement: initialRoot },
    { index: daemon.index, length: daemon[0].length, replacement: daemonWithRoot },
    { index: aqOwner.start + configReady.index + configReady[0].length, length: 0, replacement: aqInjection },
  ];
  let result = source;
  for (const edit of edits.sort((a, b) => b.index - a.index)) {
    result = result.slice(0, edit.index) + edit.replacement + result.slice(edit.index + edit.length);
  }
  return result;
}

module.exports = { applyUnifiedComputerUsePatch };
