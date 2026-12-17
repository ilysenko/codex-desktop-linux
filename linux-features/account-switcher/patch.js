"use strict";

const { findMatchingBrace } = require("../../scripts/patches/lib/minified-js.js");
const { createAccountSwitcher } = require("./runtime.js");
const IDENT = "[A-Za-z_$][\\w$]*";
// Module-member calls appear either as `(0,m.Xy)(...)` or directly as `m.X(...)`.
const MEMBER_CALLEE = `(?:\\(0,${IDENT}\\.${IDENT}\\)|${IDENT}\\.${IDENT})`;
const MAIN_MARKER = "codexLinuxAccountSwitcherMain";
const UI_MARKER = "codexLinuxAccountSwitcherUi";

function unique(source, pattern) {
  const matches = [...source.matchAll(pattern)];
  return matches.length === 1 ? matches[0] : null;
}

// Since 26.1209 webview app-server requests no longer travel as "mcp-request"
// view messages: each window owns an app-server service whose
// `async request(e)` forwards `{hostId,request}` to the connection registry
// and answers with an "mcp-response" envelope built by a module helper.
function applyMain(source) {
  if (source.includes(MAIN_MARKER)) return source;
  const service = unique(source, new RegExp(
    `async request\\((${IDENT})\\)\\{let\\{hostId:(${IDENT}),request:${IDENT}[^{}]*\\}=\\1,[^;]{0,200};` +
      `if\\("response"===(${IDENT})\\.type\\)return (${IDENT})\\(\\1,\\3\\.response\\);` +
      `let ${IDENT}=\\(\\)=>this\\.connections\\.getConnection\\(\\2\\)\\.handleClientRequest\\(this\\.window,`, "g"));
  const config = unique(source, new RegExp(
    `\\[\\.\\.\\.${MEMBER_CALLEE}\\((${IDENT})\\.globalState,\\1\\.hostConfig\\),` +
      `\\.\\.\\.await \\1\\.secretAuthStorageConfigOverrides,\\.\\.\\.await ` +
      `(?:${IDENT}\\(\\1\\)|${MEMBER_CALLEE}\\(\\1\\)|async function\\(\\1\\)\\{(?=[\\s\\S]{0,1200}?plugins\\.codex-app-tools@openai-bundled\\.mcp_servers\\.codex_app\\.enabled=)[\\s\\S]{1,1200}?\\}\\(\\1\\))\\]`, "g"));
  if (!service || !config || !source.includes("getAllHostIds")) {
    console.warn("WARN: Account switcher main-process contract drifted - skipping patch");
    return source;
  }
  const [, message, , , respond] = service;
  const prefix = `async request(${message}){`;
  // The switcher is shared by every window: it lives on the connection registry.
  const injected = `${prefix}/*${MAIN_MARKER}*/` +
    `if(${message}?.request?.method===\`community/accountSwitcher\`||this.connections.codexLinuxAccountSwitcher?.isBusy()){` +
    `let response;try{if(${message}.request.method!==\`community/accountSwitcher\`)throw Error(\`Account change in progress; retry shortly.\`);` +
    `let client=this.connections.getConnection(${message}.hostId);if(client.hostConfig.kind!==\`local\`)throw Error(\`Account switching is only available on this computer.\`);` +
    `this.connections.codexLinuxAccountSwitcher??=(${createAccountSwitcher.toString()})({` +
    `electron:require(\`electron\`),home:await client.codexHome(),` +
    `clients:()=>this.connections.getAllHostIds().map(id=>this.connections.getConnection(id))});` +
    `await this.connections.codexLinuxAccountSwitcher.open(client,this.window.browserWindow??require(\`electron\`).BrowserWindow.fromWebContents(this.window.webContents),${message}.request.params?.locale);response={id:${message}.request.id,result:{}}` +
    `}catch{response={id:${message}.request.id,error:{code:-32000,message:\`Account switching is unavailable.\`}}}` +
    `return ${respond}(${message},response)}`;
  // Work backwards to keep indices stable. Both changes are one fail-closed contract.
  const edits = [
    { index: service.index, old: prefix, replacement: injected },
    { index: config.index, old: config[0], replacement: config[0].slice(0, -1) + `,...(${config[1]}.hostConfig.id===\`local\`?[\`cli_auth_credentials_store="file"\`,\`features.secret_auth_storage=false\`]:[])]` },
  ].sort((a, b) => b.index - a.index);
  for (const edit of edits) source = source.slice(0, edit.index) + edit.replacement + source.slice(edit.index + edit.old.length);
  return source;
}

// rspack chunks hold many module factories keyed by hashed ids:
// `__webpack_modules__={abCd(e,t,n){...},...}`. Returns the factory that
// contains `index`, with its require parameter and body bounds.
function moduleFactoryAt(source, index) {
  const objectStart = source.indexOf("__webpack_modules__={");
  if (objectStart === -1) return null;
  const header = new RegExp(`([A-Za-z0-9_$]+|"[^"]*")(?:(?:\\((${IDENT}(?:,${IDENT}){0,2})?\\))|(?::(\\()?function\\((${IDENT}(?:,${IDENT}){0,2})?\\)))\\{`, "y");
  let cursor = objectStart + "__webpack_modules__={".length;
  while (cursor < source.length) {
    header.lastIndex = cursor;
    const match = header.exec(source);
    if (!match) return null;
    const open = cursor + match[0].length - 1;
    const end = findMatchingBrace(source, open);
    if (end === -1) return null;
    if (index > open && index < end) {
      const params = (match[2] ?? match[4] ?? "").split(",");
      return { bodyStart: open + 1, end, require: params[2] ?? null };
    }
    cursor = end + 1;
    if (match[3] != null && source[cursor] === ")") cursor += 1;
    if (source[cursor] !== ",") return null;
    cursor += 1;
  }
  return null;
}

// A module-scope import binding: `var a=n("ABep"),...` at the factory top.
function moduleImport(source, factory, name) {
  if (factory.require == null) return false;
  const body = source.slice(factory.bodyStart, factory.end);
  const pattern = new RegExp(`(?:\\bvar |,)${name.replace(/\$/g, "\\$")}=${factory.require.replace(/\$/g, "\\$")}\\("[^"]+"\\)`, "g");
  return [...body.matchAll(pattern)].length === 1;
}

function namedFunctionAt(source, index) {
  const pattern = new RegExp(`function (${IDENT})\\(${IDENT}\\)\\{`, "g");
  let owner = null;
  for (const match of source.matchAll(pattern)) {
    if (match.index > index) break;
    const open = match.index + match[0].length - 1;
    const end = findMatchingBrace(source, open);
    if (end >= index) owner = { name: match[1], start: match.index, end: end + 1 };
  }
  return owner;
}

function applyUi(source) {
  if (source.includes(UI_MARKER)) return source;
  // Since 26.1209 the webview reaches the desktop host through typed app
  // services; the pet toggle names the module that exports them.
  const services = unique(source, new RegExp(`(${IDENT})\\.appServices\\?\\.avatarOverlay\\?\\.toggle\\(\\{open:!${IDENT}\\}\\)`, "g"));
  const jsx = unique(source, new RegExp(
    `\\(0,(${IDENT})\\.jsx\\)\\((${IDENT}),\\{embeddedMenu:${IDENT},accountIcon:${IDENT},accountSwitcher:${IDENT},additionalItems:(${IDENT}),` +
      `[\\s\\S]{0,500}?onCloseMenu:(${IDENT}),`, "g"));
  // The Settings row is its own component forwarding its props to the menu item.
  const settings = unique(source, new RegExp(
    `(${IDENT})=\\(0,(${IDENT})\\.jsx\\)\\(${IDENT}\\.${IDENT},\\{id:"codex\\.profileDropdown\\.settingsPage",[^{}]{0,200}\\}\\)` +
      `[\\s\\S]{0,450}?(${IDENT})=\\(0,\\2\\.jsx\\)\\((${IDENT})\\.(${IDENT}),` +
      `\\{leftIconAsset:${IDENT}(?:\\.${IDENT})?,\\.\\.\\.${IDENT},children:\\1\\}\\)`, "g"));
  const intl = unique(source, new RegExp(`(${IDENT})\\.formatMessage\\(\\{id:"codex\\.profileDropdown\\.copyUserIdForEmail"`, "g"));
  const settingsOwner = settings == null ? null : namedFunctionAt(source, settings.index);
  const regular = settingsOwner == null ? null : unique(source, new RegExp(
    `(${IDENT})=\\(0,${settings[2].replace(/\$/g, "\\$")}\\.jsx\\)\\(${settingsOwner.name.replace(/\$/g, "\\$")},\\{[^{}]{1,300}\\}\\)` +
      `[\\s\\S]{0,500}?children:\\[(${IDENT}),(${IDENT}),\\1\\]`, "g"));
  if (!services || !jsx || !regular || !settings || !intl) {
    console.warn("WARN: Account switcher profile-menu contract drifted - skipping patch");
    return source;
  }
  const [, jsxAlias, , additional, close] = jsx;
  const [, , runtimeAlias, , menuModule, menuExport] = settings;
  const [, servicesModule] = services;
  const factory = moduleFactoryAt(source, settings.index);
  const sameModule = factory != null && [services.index, jsx.index, regular.index, intl.index]
    .every((index) => index > factory.bodyStart && index < factory.end);
  if (!sameModule || runtimeAlias !== jsxAlias ||
      ![jsxAlias, menuModule, servicesModule].every((name) => moduleImport(source, factory, name))) {
    console.warn("WARN: Account switcher profile-menu module contract drifted - skipping patch");
    return source;
  }
  // Minifiers reuse import aliases inside nested scopes (the sidebar branch can
  // name the pet's onClick callback like the menu-item module). The row is a
  // module-scope function, so it always resolves the module's import bindings;
  // only the menu's close callback and intl object come from the call site.
  const helpers = `/*${UI_MARKER}*/function codexLinuxAccountSwitcherRow(close,intl){` +
    `return(0,${jsxAlias}.jsx)(${menuModule}.${menuExport},{onClick:()=>{close();` +
    `let server=${servicesModule}.appServices?.appServer;` +
    `Promise.resolve(server?.request({hostId:"local",request:{id:"community-account-switcher-"+Date.now(),` +
    `method:"community/accountSwitcher",params:{locale:intl.locale}}})).then(reply=>{reply?.[Symbol.dispose]?.()}).catch(()=>{})},` +
    `children:intl.locale?.startsWith("pl")?"Przełącz konto…":intl.locale?.startsWith("zh")?"切换账户…":"Switch account…"})}` +
    `function codexLinuxAccountSwitcherItems(items,close,intl){` +
    `return(0,${jsxAlias}.jsxs)(${jsxAlias}.Fragment,{children:[items,codexLinuxAccountSwitcherRow(close,intl)]})}`;
  const row = `codexLinuxAccountSwitcherRow(${close},${intl[1]})`;
  // Keep the existing React memo dependencies: the action references the same
  // onClose callback as the adjacent settings items and contains no account data.
  const edits = [
    { index: factory.bodyStart + (source.startsWith('"use strict";', factory.bodyStart) ? 13 : 0), old: "", replacement: helpers },
    { index: jsx.index, old: jsx[0], replacement: jsx[0].replace(`additionalItems:${additional},`,
      `additionalItems:codexLinuxAccountSwitcherItems(${additional},${close},${intl[1]}),`) },
    { index: regular.index, old: regular[0], replacement: regular[0].replace(`children:[${regular[2]},${regular[3]},${regular[1]}]`,
      `children:[${regular[2]},${regular[3]},${regular[1]},${row}]`) },
  ].sort((a, b) => b.index - a.index);
  for (const edit of edits) source = source.slice(0, edit.index) + edit.replacement + source.slice(edit.index + edit.old.length);
  return source;
}

const descriptors = [
  { id: "account-switcher-main", phase: "main-bundle", order: 20_970, ciPolicy: "optional", apply: applyMain },
  {
    id: "account-switcher-profile-menu", phase: "webview-asset", order: 20_970, ciPolicy: "optional",
    assetNeedles: ['id:"codex.profileDropdown.settingsPage"', 'id:"codex.profileDropdown.copyUserIdForEmail"', ".appServices?.avatarOverlay?.toggle(", "onCloseMenu:"],
    missingDescription: "profile dropdown bundle", apply: applyUi,
  },
];

module.exports = { applyMain, applyUi, descriptors };
