"use strict";

const fs = require("node:fs");
const path = require("node:path");
const zlib = require("node:zlib");
const { findWebviewAssetsContaining } = require("../../scripts/patches/lib/assets.js");
const { escapeRegExp, findMatchingBrace } = require("../../scripts/patches/lib/minified-js.js");

const SETTINGS_KEY = "codex-linux-start-minimized-to-tray";
const BOOT_ONLY_SETTINGS_KEY = "codex-linux-start-minimized-to-tray-only-on-boot";
const MAIN_MARKER = "codexLinuxStartMinimizedTrayReady";
const UI_MARKER = "codexLinuxStartMinimizedSetting";
const BOOT_ONLY_UI_MARKER = "codexLinuxStartMinimizedBootOnlySetting";
const LABEL_IDS = ["settings.general.startMinimizedToTray.label", "settings.general.startMinimizedToTrayOnlyOnBoot.label"];
const LABEL_TRANSLATIONS = require("./labels.json");
const DESCRIPTION_IDS = ["settings.general.startMinimizedToTray.description", "settings.general.startMinimizedToTrayOnlyOnBoot.description"];
const DESCRIPTION_TRANSLATIONS = require("./descriptions.json");
const ID = "[A-Za-z_$][\\w$]*";
// The webview's HTTP requests reach the main process through the per-window
// HTTP fetch service, which serves only network and dictation requests. This
// feature owns one private view message instead: the main-process
// view-message handler answers it from the profile global state through its
// inline view-message sender, the channel the settings client listens to.
const REQUEST_TYPE = "codex-linux-start-minimized-to-tray-request";
const RESPONSE_TYPE = "codex-linux-start-minimized-to-tray-response";
const ROUTE_MARKER = "/*codex-linux-start-minimized-to-tray-route*/";
const VIEW_HANDLER_FIELDS = ["globalState;", "appServerConnectionRegistry;"];
const HANDLE_MESSAGE = new RegExp(`async handleMessage\\((${ID}),(${ID})\\)\\{`, "g");

// Answers one settings request for the two owned preference keys.
function codexLinuxStartMinimizedRoute(request, globalState, respond) {
  const requestId = request?.requestId;
  try {
    let body;
    try {
      body = typeof request?.body === "string" && request.body.length > 0 ? JSON.parse(request.body) : request?.body ?? {};
    } catch {
      throw Error("Invalid start minimized to tray request");
    }
    const key = body?.key;
    if (key !== "codex-linux-start-minimized-to-tray" && key !== "codex-linux-start-minimized-to-tray-only-on-boot") {
      throw Error("Unsupported start minimized to tray preference");
    }
    let result;
    if (body.action === "get") {
      result = { value: globalState.get(key) };
    } else if (body.action === "set") {
      globalState.set(key, body.value === true);
      result = { success: true };
    } else {
      throw Error("Unsupported start minimized to tray action");
    }
    respond({ type: "codex-linux-start-minimized-to-tray-response", responseType: "success", requestId,
      bodyJsonString: JSON.stringify(result) });
  } catch (error) {
    respond({ type: "codex-linux-start-minimized-to-tray-response", responseType: "error", requestId,
      error: error instanceof Error ? error.message : String(error) });
  }
}

function routeSource(webContents, message, sender) {
  return `${ROUTE_MARKER}case${JSON.stringify(REQUEST_TYPE)}:codexLinuxStartMinimizedRoute(${message},this.globalState,codexLinuxStartMinimizedResponse=>this.${sender}.sendInlineMessageForView(${webContents},codexLinuxStartMinimizedResponse));break;`;
}

// The view-message switch belongs to exactly one handler class: the one
// declaring the profile global state, inline view-message sender and app
// server connection registry. Look it up by its declaration rather than the
// nearest "class " keyword, because other Linux features inject helpers
// (some with their own classes) into the handler's methods.
const CLASS_OPEN = new RegExp(`class ${ID}(?: extends ${ID}(?:\\.${ID})*)?\\{`, "g");
function viewHandlerClasses(source) {
  return [...source.matchAll(CLASS_OPEN)]
    .map((match) => match.index + match[0].length - 1)
    .map((open) => {
      const fields = source.slice(open, open + 1000).split(/[(=]/, 1)[0];
      const sender = fields.includes("chunkedMessageSender;") ||
          source.slice(open, open + 5000).includes("this.chunkedMessageSender.sendInlineMessageForView(")
        ? "chunkedMessageSender"
        : fields.includes("windowManager;") ? "windowManager" : null;
      return VIEW_HANDLER_FIELDS.every((field) => fields.includes(field)) && sender != null
        ? { open, sender } : null;
    })
    .filter(Boolean)
    .map(({ open, sender }) => ({ open, sender, end: findMatchingBrace(source, open) }));
}

// The dispatcher is the first switch on the message type in the owner's
// `handleMessage(webContents,message)`, recognized by upstream view messages
// it acknowledges. Other Linux features may add their own cases right after
// the switch head; they are tolerated, so the head stays the insertion point.
function viewMessageSwitch(source) {
  const classes = viewHandlerClasses(source);
  if (classes.length !== 1 || classes[0].end === -1) return null;
  const [owner] = classes;
  const methods = [...source.slice(owner.open, owner.end).matchAll(HANDLE_MESSAGE)];
  if (methods.length !== 1) return null;
  const [method] = methods;
  const [, webContents, message] = method;
  const open = owner.open + method.index + method[0].length - 1;
  const close = findMatchingBrace(source, open);
  if (close === -1 || close > owner.end) return null;
  const body = source.slice(open, close);
  const head = `switch(${message}.type){`;
  const headIndex = body.indexOf(head);
  if (headIndex === -1 || body.indexOf("switch(") !== headIndex) return null;
  const switchOpen = open + headIndex + head.length - 1;
  const switchClose = findMatchingBrace(source, switchOpen);
  if (switchClose === -1 || switchClose > close) return null;
  const cases = source.slice(switchOpen, switchClose);
  if (!['case"show-settings":', 'case"view-focused":', 'case"ready":'].every((needle) => cases.includes(needle))) return null;
  return { insertAt: switchOpen + 1, switchClose, webContents, message, sender: owner.sender };
}

function viewMessageRoutePlan(source) {
  const dispatcher = viewMessageSwitch(source);
  if (!dispatcher) return null;
  const route = routeSource(dispatcher.webContents, dispatcher.message, dispatcher.sender);
  const routeCount = source.split(ROUTE_MARKER).length - 1;
  if (routeCount === 1) {
    const index = source.indexOf(route);
    return index > dispatcher.insertAt - 1 && index < dispatcher.switchClose && source.split(route).length === 2
      ? (patched) => patched : null;
  }
  if (routeCount !== 0 || source.includes(JSON.stringify(REQUEST_TYPE))) return null;
  // Other edits of this patch shift offsets, so re-resolve the switch in the
  // patched source; the contract is unchanged by those edits.
  return (patched) => {
    const current = viewMessageSwitch(patched);
    if (!current || current.message !== dispatcher.message || current.webContents !== dispatcher.webContents ||
        current.sender !== dispatcher.sender) {
      throw Error("Start minimized to tray view-message switch changed while patching");
    }
    return patched.slice(0, current.insertAt) + route + patched.slice(current.insertAt);
  };
}

// systemd's XDG generator uses app-<escaped desktop ID>@autostart.service.
// GNOME session launches expose DESKTOP_AUTOSTART_ID. Other launchers can
// explicitly mark only their login command with --codex-autostart.
function codexLinuxStartMinimizedAutostart(runtime = process, readCgroup = () => require("node:fs").readFileSync("/proc/self/cgroup", "utf8")) {
  if (runtime.platform !== "linux") return false;
  if (runtime.argv.slice(1).includes("--codex-autostart") || runtime.env.DESKTOP_AUTOSTART_ID?.trim()) return true;
  try {
    return readCgroup().split("\n").some(line => /^\d+:[^:]*:.*\/app-[^/]+@autostart\.service(?:\/|$)/.test(line));
  } catch {
    return false;
  }
}

function codexLinuxStartMinimizedPreference(globalState, runtime = process, readCgroup) {
  const enabled = globalState.getStored("codex-linux-start-minimized-to-tray") === true;
  const onlyOnBoot = globalState.getStored("codex-linux-start-minimized-to-tray-only-on-boot") === true;
  const autostart = onlyOnBoot && codexLinuxStartMinimizedAutostart(runtime, readCgroup);
  return {
    enabled, onlyOnBoot, autostart,
    requested: runtime.platform === "linux" && (onlyOnBoot ? autostart : enabled) &&
      !runtime.argv.includes("--codex-community-new-window") &&
      runtime.argv.slice(1).every(arg => arg.startsWith("-")),
  };
}

// Use upstream's ready tray, with a bounded fallback to a visible window.
async function codexLinuxStartMinimizedTrayReady(setup, isReady, timeoutMs = 3000) {
  let timer;
  try {
    await Promise.race([
      setup,
      new Promise((resolve) => { timer = setTimeout(resolve, timeoutMs); }),
    ]);
    return isReady() === true;
  } catch {
    return false;
  } finally {
    clearTimeout(timer);
  }
}

function unique(source, pattern) {
  const matches = [...source.matchAll(pattern)];
  return matches.length === 1 ? matches[0] : null;
}

// The startup window-services call passes upstream's tray readiness predicate;
// the window-services factory destructures the same property name, so require
// the passed value to be the tray readiness function declaration.
function trayReadyContract(source, fromIndex) {
  const matches = [...source.slice(fromIndex).matchAll(new RegExp(`canHideLastWindowToTray:(${ID}),isRemoteHostedPIPEnabled:`, "g"))]
    .filter((match) => unique(source, new RegExp(`function ${escapeRegExp(match[1])}\\(\\)\\{return ${ID}&&${ID}\\?\\.isReady\\(\\)===!0\\}`, "g")));
  return matches.length > 0 && new Set(matches.map((match) => match[1])).size === 1 ? matches[0] : null;
}

// The renderer mode handler; its upstream background deferral must replay
// the same webContents and mode the hidden-start deferral captures.
function windowModeContract(source) {
  const match = unique(source, new RegExp(`setPrimaryWindowMode\\((${ID}),(${ID})\\)\\{let (${ID})=(${ID})\\.BrowserWindow\\.fromWebContents\\(\\1\\);if\\(!\\3\\|\\|\\3\\.isDestroyed\\(\\)\\)return;let (${ID})=this\\.windowManager\\.getPrimaryWindow\\(\\);if\\(!\\5\\|\\|\\5\\.isDestroyed\\(\\)\\|\\|\\5\\.id!==\\3\\.id\\)return;`, "g"));
  if (!match) return null;
  const [, webContents, mode, window] = match;
  const body = source.slice(match.index, findMatchingBrace(source, source.indexOf("{", match.index)) + 1);
  const deferral = `if((!this.shouldShowPrimaryWindow()||this.windowManager.isWaitingForInitialActivation(${window}))&&!${window}.isVisible())return void ${window}.once("show",()=>this.setPrimaryWindowMode(${webContents},${mode}));`;
  return body.split(deferral).length === 2 ? match : null;
}

function hiddenWindowModeBody(webContents, mode, window) {
  return `if(this.windowManager.codexLinuxStartMinimized===!0&&!${window}.isVisible()){let pending=this.codexLinuxStartMinimizedWindowMode;if(pending?.window===${window}){pending.mode=${mode};return}this.codexLinuxStartMinimizedWindowMode={window:${window},webContents:${webContents},mode:${mode}};${window}.once(\`show\`,()=>{let pending=this.codexLinuxStartMinimizedWindowMode;if(pending?.window!==${window})return;this.codexLinuxStartMinimizedWindowMode=null;this.setPrimaryWindowMode(pending.webContents,pending.mode)});${window}.once(\`closed\`,()=>{if(this.codexLinuxStartMinimizedWindowMode?.window===${window})this.codexLinuxStartMinimizedWindowMode=null});return}`;
}

function preferenceDeclaration(state) {
  return `codexLinuxStartMinimizedPreferences=codexLinuxStartMinimizedPreference(${state}.globalState),codexLinuxStartMinimized=codexLinuxStartMinimizedPreferences.requested,codexLinuxStartMinimizedRequested=codexLinuxStartMinimized,`;
}

function trayReadinessStatement(services, isReady) {
  return `if(codexLinuxStartMinimized){let ready=await ${MAIN_MARKER}(codexLinuxStartMinimizedTraySetup,${isReady});console.info(\`[start-minimized-to-tray] tray readiness\`,{ready});codexLinuxStartMinimized=codexLinuxStartMinimized&&ready}${services}.windowManager.codexLinuxStartMinimized=codexLinuxStartMinimized;`;
}

const traySetupSource = (enabled, setup) =>
  `;let codexLinuxStartMinimizedTraySetup=(${enabled}||"linux"===process.platform)?${setup}():null;`;

// Current upstream startup: the profile state is loaded right after the
// startup logger, the first window is created hidden behind the startup
// screen and revealed later unless this is a background launch, and that
// reveal is the interactive-launch callback.
function startupContracts(source) {
  const state = unique(source, new RegExp(`let ${ID}=${ID}(?:\\.${ID})?\\(\\),(${ID})=await ${ID}(?:\\.${ID})?\\(\\{moduleDir:__dirname\\}\\),`, "g"));
  const startup = unique(source, new RegExp(`shouldShowPrimaryWindow:\\(\\)=>(${ID})\\.shouldShowPrimaryWindow(?:&&!codexLinuxStartMinimized)?,`, "g"));
  const windowCreation = unique(source, new RegExp(
    `let (${ID})=${ID}\\.deepLinks\\.isWakeOnlyLaunch\\(\\)&&!${ID}\\?null:await (${ID})\\.ensureWindow\\(\\{background:!0,startupScreen:!0,restoreLastRoute:${ID}\\("startup"\\)\\}\\),` +
      `${ID}=null==\\1\\?null:\\2\\.windowManager\\.getPersistenceWindowId\\(\\1\\);`,
    "g",
  ));
  const trayReady = state && trayReadyContract(source, state.index);
  const windowMode = windowModeContract(source);
  if (!state || !startup || !windowCreation || !trayReady || !windowMode) return null;
  const owner = startup[1];
  const services = windowCreation[2];
  return {
    state, startup, windowCreation, owner, services, trayReady, windowMode,
    clearHidden: `codexLinuxStartMinimized=!1;${services}.windowManager.codexLinuxStartMinimized=!1;`,
    readiness: trayReadinessStatement(services, trayReady[1]),
    shouldShow: `shouldShowPrimaryWindow:()=>${owner}.shouldShowPrimaryWindow&&!codexLinuxStartMinimized,`,
  };
}

// The initial reveal owns the same startup-state object passed to the window
// context, validates the persisted startup window, and delegates visibility to
// the window manager. Bind every name semantically so a nearby callback cannot
// become the insertion point.
function startupRevealContract(source, contracts) {
  const { owner, services, windowCreation } = contracts;
  const match = unique(source, new RegExp(
    `let (${ID})=\\((${ID})=!0\\)=>\\{${escapeRegExp(owner)}\\.shouldShowPrimaryWindow&&(${MEMBER})\\((${ID})\\)&&` +
      `${escapeRegExp(services)}\\.windowManager\\.whenReadyToShow\\(\\4,\\(\\)=>(${MEMBER})\\(\\4,\\2\\)\\)\\};` +
      `\\1\\(!(${ID})\\),${escapeRegExp(owner)}\\.onInteractiveLaunch=\\1`,
    "g",
  ));
  return match && match[4] === windowCreation[1] ? match : null;
}

function patchedStartupRevealContract(source, contracts) {
  const { owner, services, windowCreation, clearHidden, readiness } = contracts;
  const match = unique(source, new RegExp(
    `let (${ID})=\\((${ID})=!0\\)=>\\{${escapeRegExp(owner)}\\.shouldShowPrimaryWindow&&!codexLinuxStartMinimized&&` +
      `(${MEMBER})\\((${ID})\\)&&${escapeRegExp(services)}\\.windowManager\\.whenReadyToShow\\(\\4,` +
      `\\(\\)=>(${MEMBER})\\(\\4,\\2\\)\\)\\};${escapeRegExp(readiness)}\\1\\(!(${ID})\\),` +
      `${escapeRegExp(owner)}\\.onInteractiveLaunch=\\(\\)=>\\{${escapeRegExp(clearHidden)}\\1\\(\\)\\}`,
    "g",
  ));
  return match && match[4] === windowCreation[1] ? match : null;
}

function patchedStartupRevealSource(contracts, reveal) {
  const { owner, services, clearHidden, readiness } = contracts;
  const [, revealWindow, visible, isPersistedWindow, window, showWindow, startInBackground] = reveal;
  return `let ${revealWindow}=(${visible}=!0)=>{${owner}.shouldShowPrimaryWindow&&!codexLinuxStartMinimized&&` +
    `${isPersistedWindow}(${window})&&${services}.windowManager.whenReadyToShow(${window},()=>${showWindow}(${window},${visible}))};` +
    `${readiness}${revealWindow}(!${startInBackground}),${owner}.onInteractiveLaunch=()=>{${clearHidden}${revealWindow}()}`;
}

const HELPERS = [codexLinuxStartMinimizedRoute, codexLinuxStartMinimizedAutostart,
  codexLinuxStartMinimizedPreference, codexLinuxStartMinimizedTrayReady].map((helper) => helper.toString());

// A patched chunk is accepted only when every inserted piece is present
// exactly once and bound to the same upstream names it was derived from.
function hasCompleteMainPatch(source, contracts) {
  const { state, clearHidden, shouldShow, windowMode } = contracts;
  const exactlyOnce = (value) => source.split(value).length === 2;
  const clear = escapeRegExp(clearHidden);
  const reveal = patchedStartupRevealContract(source, contracts);
  const traySetup = unique(source, new RegExp(`;let codexLinuxStartMinimizedTraySetup=\\((${ID})\\|\\|"linux"===process\\.platform\\)\\?(${ID})\\(\\):null;`, "g"));
  const activate = unique(source, new RegExp(`${ID}\\.app\\.on\\("activate",\\(\\)=>\\{${clear}if\\(!${ID}\\)\\{`, "g"));
  return reveal != null && traySetup != null && activate != null &&
    [...HELPERS, state[0] + preferenceDeclaration(state[1]), shouldShow,
      windowMode[0] + hiddenWindowModeBody(...windowMode.slice(1, 4))].every(exactlyOnce) &&
    // Exactly two resets (interactive launch and app activation), each
    // clearing both the startup flag and the window-manager copy.
    source.split(clearHidden).length === 3 && source.split("codexLinuxStartMinimized=!1").length === 5;
}

function applyMainPatch(source) {
  const installRoute = viewMessageRoutePlan(source);
  if (!installRoute) {
    console.warn("WARN: Start minimized to tray view-message route owner missing or ambiguous");
    return source;
  }
  const contracts = startupContracts(source);
  if (source.includes("codexLinuxStartMinimized")) {
    if (!contracts || !hasCompleteMainPatch(source, contracts) || source.split(ROUTE_MARKER).length !== 2) {
      console.warn("WARN: Start minimized to tray patched startup contract missing or ambiguous");
    }
    return source;
  }
  const reveal = contracts && startupRevealContract(source, contracts);
  const traySetup = unique(source, new RegExp(`;\\((${ID})\\|\\|"linux"===process\\.platform\\)&&(${ID})\\(\\);`, "g"));
  const activate = unique(source, new RegExp(`${ID}\\.app\\.on\\("activate",\\(\\)=>\\{if\\(!${ID}\\)\\{`, "g"));
  if (!contracts || !reveal || !traySetup || !activate) {
    console.warn("WARN: Start minimized to tray startup contract missing or ambiguous");
    return source;
  }
  const { state, startup, clearHidden, shouldShow, windowMode } = contracts;
  // Function replacements keep `$`-named minified bindings literal.
  const edits = [
    [state[0], state[0] + preferenceDeclaration(state[1])],
    [traySetup[0], traySetupSource(traySetup[1], traySetup[2])],
    [reveal[0], patchedStartupRevealSource(contracts, reveal)],
    [startup[0], shouldShow],
    [windowMode[0], windowMode[0] + hiddenWindowModeBody(...windowMode.slice(1, 4))],
    [activate[0], activate[0].replace("=>{", `=>{${clearHidden}`)],
  ];
  const patched = edits.reduce((current, [from, to]) => current.replace(from, () => to), source);
  // rspack chunks are CommonJS files; these helpers become chunk-scoped
  // declarations visible to the startup module factory below them.
  return installRoute(`${HELPERS.join("\n")}\n${patched}`);
}

const MEMBER = `${ID}(?:\\.${ID})*`;
const SETTINGS_ASSET_NEEDLES = ['"settings.general.macMenuBar.ariaLabel"', ".macMenuBarEnabled"];
const LOCALE_LOADER_NEEDLES = ['"../locales/', ".json\":function(){return "];
const MAC_MENU_BAR_LABEL = '"settings.general.macMenuBar.label"';
const POST_FUNCTION = "codexLinuxStartMinimizedPost";

// rspack chunks hold `__webpack_modules__={id(module,exports,require){...},...}`.
// Injected settings code must live inside the owning module factory, whose
// imported bindings are factory-local variables.
function webpackModuleFactories(source) {
  const marker = "__webpack_modules__={";
  const markerIndex = source.indexOf(marker);
  if (markerIndex === -1 || source.indexOf(marker, markerIndex + 1) !== -1) return null;
  const factories = [];
  const head = new RegExp(`(?:"[^"\\\\]+"|${ID})(?:(?:\\((${ID})(?:,(${ID}))?(?:,(${ID}))?\\))|(?::(\\()?function\\((${ID})(?:,(${ID}))?(?:,(${ID}))?\\)))\\{`, "y");
  let index = markerIndex + marker.length;
  while (source[index] !== "}") {
    head.lastIndex = index;
    const match = head.exec(source);
    if (!match) return null;
    const open = index + match[0].length - 1;
    const end = findMatchingBrace(source, open);
    if (end === -1) return null;
    factories.push({ start: index, open, end, requireName: match[3] ?? match[7] ?? null });
    index = end + 1;
    if (match[4] != null && source[index] === ")") index += 1;
    if (source[index] === ",") index += 1;
  }
  return factories;
}

function factoryImports(factory, source, name) {
  if (factory.requireName == null) return false;
  const body = source.slice(factory.open, factory.end);
  return new RegExp(`(?:var |,)${escapeRegExp(name)}=${escapeRegExp(factory.requireName)}\\("`).test(body) ||
    new RegExp(`(?:^|[;{}])function ${escapeRegExp(name)}\\(`).test(body.slice(1));
}

function settingsContract(source) {
  const owner = unique(source, new RegExp(`function (${ID})\\((${ID})\\)\\{let [^;]*?\\{platform:(${ID})\\}=(${MEMBER})\\(\\),.{0,200}?(${ID})=${MEMBER}\\(${MEMBER}\\.macMenuBarEnabled\\);if\\("macOS"!==\\3\\)return null;`, "g"));
  const factories = owner && webpackModuleFactories(source);
  const factory = factories?.find(({ open, end }) => open < owner.index && end > owner.index);
  if (!factory) return null;
  const ownerEnd = findMatchingBrace(source, source.indexOf("{", owner.index));
  if (ownerEnd === -1 || !/[;{}]/.test(source[owner.index - 1])) return null;
  const body = source.slice(owner.index, ownerEnd + 1);
  const row = unique(body, new RegExp(`\\(0,(${ID})\\.jsx\\)\\((${MEMBER}),\\{entry:${MEMBER},description:${ID},control:${ID}\\}\\)`, "g"));
  const toggle = unique(body, new RegExp(`\\(0,${ID}\\.jsx\\)\\((${MEMBER}),\\{checked:${ID},onChange:${ID},ariaLabel:${ID}\\}\\)`, "g"));
  const intlUse = unique(body, new RegExp(`(${ID})\\.formatMessage\\(\\{id:"settings\\.general\\.macMenuBar\\.ariaLabel"`, "g"));
  const intl = intlUse && unique(body, new RegExp(`(?<![\\w$.])${escapeRegExp(intlUse[1])}=(${MEMBER})\\(\\)`, "g"));
  const factorySource = source.slice(factory.open, factory.end + 1);
  const reactUses = [...factorySource.matchAll(new RegExp(`\\(0,(${ID})\\.use(?:State|Effect)\\)\\(`, "g"))].map((match) => match[1]);
  const react = reactUses.length > 0 && reactUses.every((name) => name === reactUses[0]) ? reactUses[0] : null;
  if (!row || !toggle || !intl || !react) return null;
  const jsx = row[1];
  const renderPattern = new RegExp(`\\(0,${escapeRegExp(jsx)}\\.jsx\\)\\(${escapeRegExp(owner[1])},\\{appName:[^{}]*\\}\\)(?=[,\\]])`, "g");
  const renders = [...factorySource.matchAll(renderPattern)].map((match) => ({ index: factory.open + match.index, text: match[0] }));
  const bindings = [jsx, react, row[2], toggle[1], owner[4], intl[1]].map((name) => name.split(".")[0]);
  if (renders.length === 0 || renders.some(({ index }) => index > owner.index && index < ownerEnd) ||
      !bindings.every((name) => factoryImports(factory, source, name))) {
    return null;
  }
  return { ownerEnd, factoryEnd: factory.end, renders, row: row[2], toggle: toggle[1], react, platformHook: owner[4], jsx, intlHook: intl[1] };
}

// Self-contained webview client for this feature's main-process view
// message. It posts through the upstream view bridge and listens on the
// window message channel that inline view messages are delivered to.
function settingsPostSource() {
  return `function ${POST_FUNCTION}(codexLinuxBody){let codexLinuxState=globalThis.codexLinuxStartMinimizedRequests;if(codexLinuxState==null){codexLinuxState={sequence:0,pending:new Map};globalThis.codexLinuxStartMinimizedRequests=codexLinuxState;window.addEventListener("message",codexLinuxEvent=>{let codexLinuxData=codexLinuxEvent?.data;if(codexLinuxData==null||"object"!=typeof codexLinuxData||${JSON.stringify(RESPONSE_TYPE)}!==codexLinuxData.type)return;let codexLinuxEntry=codexLinuxState.pending.get(codexLinuxData.requestId);if(codexLinuxEntry==null)return;codexLinuxState.pending.delete(codexLinuxData.requestId);clearTimeout(codexLinuxEntry.timer);if("success"===codexLinuxData.responseType){let codexLinuxParsed=null;try{codexLinuxParsed=codexLinuxData.bodyJsonString?JSON.parse(codexLinuxData.bodyJsonString):null}catch{}codexLinuxEntry.resolve(codexLinuxParsed)}else codexLinuxEntry.reject(Error(codexLinuxData.error||"Could not reach the startup preference service"))})}let codexLinuxRequestId="codex-linux-start-minimized-"+Date.now()+"-"+ ++codexLinuxState.sequence;return new Promise((codexLinuxResolve,codexLinuxReject)=>{let codexLinuxTimer=setTimeout(()=>{codexLinuxState.pending.delete(codexLinuxRequestId);codexLinuxReject(Error("Timed out reading the startup preference"))},1e4);codexLinuxState.pending.set(codexLinuxRequestId,{resolve:codexLinuxResolve,reject:codexLinuxReject,timer:codexLinuxTimer});let codexLinuxPayload={type:${JSON.stringify(REQUEST_TYPE)},requestId:codexLinuxRequestId,body:JSON.stringify(codexLinuxBody)},codexLinuxBridge=window.electronBridge,codexLinuxMessage=new CustomEvent("codex-message-from-view",{detail:codexLinuxPayload});if(codexLinuxBridge?.sendMessageFromView){codexLinuxMessage.__codexForwardedViaBridge=!0;codexLinuxBridge.sendMessageFromView(codexLinuxPayload).catch(()=>{})}window.dispatchEvent(codexLinuxMessage)})}`;
}

function settingComponent({ row, toggle, react, platformHook, jsx, intlHook }, bootOnly = false) {
  const key = bootOnly ? BOOT_ONLY_SETTINGS_KEY : SETTINGS_KEY;
  const marker = bootOnly ? BOOT_ONLY_UI_MARKER : UI_MARKER;
  const label = bootOnly ? "Start minimized to tray only on boot" : "Start minimized to tray";
  const description = bootOnly
    ? "Hide the main window only when started automatically at login. Manual launches open normally. Takes priority over Start minimized to tray; does not enable autostart."
    : "Start with the main window hidden in the system tray. Applies after quitting and restarting the app, unless the boot-only option is enabled.";
  return `function ${marker}(){let{platform:codexLinuxPlatform}=(0,${platformHook})(),[codexLinuxEnabled,codexLinuxSetEnabled]=(0,${react}.useState)(!1),[codexLinuxPending,codexLinuxSetPending]=(0,${react}.useState)(!0),[codexLinuxError,codexLinuxSetError]=(0,${react}.useState)(null),codexLinuxIntl=(0,${intlHook})(),codexLinuxLabel=codexLinuxIntl.formatMessage({id:${JSON.stringify(LABEL_IDS[Number(bootOnly)])},defaultMessage:${JSON.stringify(label)}}),codexLinuxDescription=codexLinuxIntl.formatMessage({id:${JSON.stringify(DESCRIPTION_IDS[Number(bootOnly)])},defaultMessage:${JSON.stringify(description)}});(0,${react}.useEffect)(()=>{let codexLinuxAlive=!0;return ${POST_FUNCTION}({action:"get",key:${JSON.stringify(key)}}).then(codexLinuxResult=>{if(codexLinuxAlive)codexLinuxSetEnabled(codexLinuxResult?.value===!0)}).catch(codexLinuxProblem=>{if(codexLinuxAlive)codexLinuxSetError(String(codexLinuxProblem))}).finally(()=>{if(codexLinuxAlive)codexLinuxSetPending(!1)}),()=>{codexLinuxAlive=!1}},[]);if("linux"!==codexLinuxPlatform)return null;let codexLinuxChange=async codexLinuxValue=>{codexLinuxSetPending(!0);codexLinuxSetError(null);try{let codexLinuxResult=await ${POST_FUNCTION}({action:"set",key:${JSON.stringify(key)},value:codexLinuxValue===!0});if(codexLinuxResult?.success!==!0)throw Error("Could not save startup preference");codexLinuxSetEnabled(codexLinuxValue===!0)}catch(codexLinuxProblem){codexLinuxSetError(String(codexLinuxProblem))}finally{codexLinuxSetPending(!1)}};return(0,${jsx}.jsx)(${row},{entry:{id:${JSON.stringify(key)},title:{localizedText:codexLinuxLabel}},anchored:!1,description:codexLinuxError??codexLinuxDescription,control:(0,${jsx}.jsx)(${toggle},{checked:codexLinuxEnabled,disabled:codexLinuxPending,onChange:codexLinuxChange,ariaLabel:codexLinuxLabel})})}`;
}

function escapeSingleQuotedJson(text) {
  return text.replace(/\\/g, "\\\\").replace(/'/g, "\\'");
}

// The locale loader maps "../locales/<locale>.json" to a numbered async chunk
// and the module inside it; each catalog module is `e.exports=JSON.parse('...')`.
function labelCatalogPatches(extractedDir) {
  const assetsDir = path.join(extractedDir, "webview", "assets");
  const loaders = findWebviewAssetsContaining(extractedDir, LOCALE_LOADER_NEEDLES);
  if (loaders.length !== 1) throw Error("Start minimized to tray locale loader missing or ambiguous");
  const loader = fs.readFileSync(path.join(assetsDir, loaders[0]), "utf8");
  const entries = [...loader.matchAll(new RegExp(`"\\.\\./locales/([A-Za-z]{2}(?:-(?:[A-Za-z]{2,4}|\\d{3}))?)\\.json":function\\(\\)\\{return (${ID})\\.e\\((\\d+)\\)\\.then\\(\\(\\)=>\\2\\("([^"\\\\]+)"\\)\\)\\}`, "g"))]
    .map(([, locale, , chunk, moduleId]) => ({ locale, chunk, moduleId }));
  if (entries.length === 0 || entries.length !== loader.split('"../locales/').length - 1) {
    throw Error("Start minimized to tray locale loader contract missing or ambiguous");
  }
  const asyncNames = fs.readdirSync(path.join(assetsDir, "async"));
  const patches = [];
  const compressed = new Map();
  for (const { locale, chunk, moduleId } of entries) {
    const files = asyncNames.filter((name) => name.startsWith(`${chunk}.`) && name.endsWith(".js"));
    if (files.length !== 1) throw Error(`Start minimized to tray ${locale} label catalog chunk missing or ambiguous`);
    const target = path.join(assetsDir, "async", files[0]);
    const source = fs.readFileSync(target, "utf8");
    const labels = LABEL_TRANSLATIONS[locale];
    if (!labels) throw Error(`Start minimized to tray label translations missing for ${locale}`);
    const descriptions = DESCRIPTION_TRANSLATIONS[locale];
    if (!descriptions) throw Error(`Start minimized to tray description translations missing for ${locale}`);
    const fetched = unique(source, /Promise\.all\(\[\w+\("(assets\/locales\/keys\.[^"\\]+\.json\.codex-gzip)"\),\w+\("(assets\/locales\/[^"\\]+\.json\.codex-gzip)"\)\]\)/g);
    if (fetched) {
      const [keysPath, valuesPath] = fetched.slice(1).map((name) => path.join(extractedDir, "webview", name));
      let keys;
      let values;
      try {
        keys = JSON.parse(zlib.gunzipSync(fs.readFileSync(keysPath)));
        values = JSON.parse(zlib.gunzipSync(fs.readFileSync(valuesPath)));
      } catch {
        throw Error(`Start minimized to tray ${locale} compressed catalog missing or invalid`);
      }
      if (!Array.isArray(keys) || !Array.isArray(values) || keys.length !== values.length || !keys.includes(JSON.parse(MAC_MENU_BAR_LABEL))) {
        throw Error(`Start minimized to tray ${locale} compressed catalog missing or ambiguous`);
      }
      const ids = [...LABEL_IDS, ...DESCRIPTION_IDS];
      const messages = [...labels, ...descriptions];
      const indexes = ids.map((id) => keys.indexOf(id));
      if (indexes.some((index) => index >= 0) && indexes.some((index) => index < 0)) throw Error(`Start minimized to tray ${locale} compressed catalog is partially patched`);
      if (indexes.every((index) => index >= 0)) {
        if (indexes.some((index, message) => values[index] !== messages[message])) throw Error(`Start minimized to tray ${locale} compressed catalog is inconsistent`);
        continue;
      }
      compressed.set(keysPath, compressed.get(keysPath) ?? [...keys, ...ids]);
      compressed.set(valuesPath, [...values, ...messages]);
      continue;
    }
    if (!source.includes(MAC_MENU_BAR_LABEL)) continue;
    const id = escapeRegExp(moduleId);
    const catalog = unique(source, new RegExp(`(?:"${id}"|(?<![\\w$."])${id})\\((${ID})\\)\\{\\1\\.exports=JSON\\.parse\\('\\{`, "g"));
    if (!catalog) throw Error(`Start minimized to tray ${locale} label catalog contract missing or ambiguous`);
    const open = catalog.index + catalog[0].length;
    const ids = [...LABEL_IDS, ...DESCRIPTION_IDS];
    const messages = [...labels, ...descriptions];
    const inserted = escapeSingleQuotedJson(
      ids.map((messageId, index) => `${JSON.stringify(messageId)}:${JSON.stringify(messages[index])},`).join(""),
    );
    if (ids.some((messageId) => source.includes(JSON.stringify(messageId)))) {
      if (source.slice(open, open + inserted.length) !== inserted ||
          ids.some((messageId) => source.split(JSON.stringify(messageId)).length !== 2)) {
        throw Error(`Start minimized to tray ${locale} patched label catalog contract missing or ambiguous`);
      }
      continue;
    }
    patches.push({ target, source: source.slice(0, open) + inserted + source.slice(open) });
  }
  for (const [target, value] of compressed) patches.push({ target, source: zlib.gzipSync(Buffer.from(JSON.stringify(value))) });
  return patches;
}

function applySettingsPatch(extractedDir) {
  const assetsDir = path.join(extractedDir, "webview", "assets");
  const candidates = findWebviewAssetsContaining(extractedDir, SETTINGS_ASSET_NEEDLES);
  if (candidates.length !== 1) throw Error("Start minimized to tray General settings asset missing or ambiguous");
  const target = path.join(assetsDir, candidates[0]);
  const source = fs.readFileSync(target, "utf8");
  const contract = settingsContract(source);
  if (!contract) throw Error("Start minimized to tray General settings contract missing or ambiguous");
  const injected = `${settingsPostSource()}${settingComponent(contract)}${settingComponent(contract, true)}`;
  const rendered = `,(0,${contract.jsx}.jsx)(${UI_MARKER},{}),(0,${contract.jsx}.jsx)(${BOOT_ONLY_UI_MARKER},{})`;
  // Validate every affected catalog before writing settings or translations.
  const catalogs = labelCatalogPatches(extractedDir);
  let patched = source;
  if (source.includes(`function ${UI_MARKER}(`)) {
    // Other Linux settings features may declare their own rows in the same
    // factory, so the declarations need not stay adjacent to the owner.
    const injectedIndex = source.indexOf(injected);
    if (source.split(injected).length !== 2 || injectedIndex <= contract.ownerEnd || injectedIndex > contract.factoryEnd ||
        source.split(rendered).length - 1 !== contract.renders.length ||
        contract.renders.some(({ index, text }) => source.slice(index + text.length, index + text.length + rendered.length) !== rendered)) {
      throw Error("Start minimized to tray patched General settings contract missing or ambiguous");
    }
  } else {
    if (source.includes("codexLinuxStartMinimized")) {
      throw Error("Start minimized to tray patched General settings contract missing or ambiguous");
    }
    const edits = [
      { index: contract.ownerEnd + 1, text: injected },
      ...contract.renders.map(({ index, text }) => ({ index: index + text.length, text: rendered })),
    ].sort((left, right) => right.index - left.index);
    for (const edit of edits) patched = patched.slice(0, edit.index) + edit.text + patched.slice(edit.index);
  }
  if (patched !== source) fs.writeFileSync(target, patched);
  for (const catalog of catalogs) fs.writeFileSync(catalog.target, catalog.source);
  return { changed: patched !== source || catalogs.length > 0 };
}

module.exports = {
  SETTINGS_KEY, BOOT_ONLY_SETTINGS_KEY, REQUEST_TYPE, RESPONSE_TYPE, applyMainPatch, applySettingsPatch, settingsContract, settingComponent,
  settingsPostSource, codexLinuxStartMinimizedRoute,
  codexLinuxStartMinimizedTrayReady, codexLinuxStartMinimizedAutostart, codexLinuxStartMinimizedPreference,
  LABEL_IDS, LABEL_TRANSLATIONS, DESCRIPTION_IDS, DESCRIPTION_TRANSLATIONS,
  descriptors: [
    { id: "startup", phase: "main-bundle", order: 20970, apply: applyMainPatch },
    { id: "general-setting", phase: "extracted-app:post-webview", order: 20970, apply: applySettingsPatch },
  ],
};
