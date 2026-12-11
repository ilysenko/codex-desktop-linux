"use strict";

const fs = require("node:fs");
const path = require("node:path");
const { escapeRegExp, findMatchingBrace } = require("../../scripts/patches/lib/minified-js.js");
const { findWebviewAssetsContaining } = require("../../scripts/patches/lib/assets.js");

const MARKER = "function codexLinuxDilMarkdownFallback(";
const IDENT = "[A-Za-z_$][\\w$]*";
const IDENTIFIER = /^[A-Za-z_$][\w$]*$/;
const MODULE_ID = /^[A-Za-z0-9_$]+$/;
const MODULES_MARKER = "export const __webpack_modules__={";
const RESPONSE_NEEDLES = ["model_dil_v2", "source_message_status", ".prepareDil(", "errorFallback:"];
const MARKDOWN_EXPORT_NEEDLE = "ChatGptMarkdown:";

// Lists the module factories of one rspack chunk
// (`export const __webpack_modules__={id(e,t,n){…},…}`), or null.
function chunkModules(source) {
  const start = source.indexOf(MODULES_MARKER);
  if (start < 0) return null;
  const header = /([A-Za-z0-9_$]+|"[^"\\]*")\(([A-Za-z_$][\w$]*(?:,[A-Za-z_$][\w$]*)*)?\)\{/y;
  const modules = [];
  let index = start + MODULES_MARKER.length;
  while (source[index] !== "}") {
    header.lastIndex = index;
    const match = header.exec(source);
    if (match == null) return null;
    const bodyStart = index + match[0].length;
    const close = findMatchingBrace(source, bodyStart - 1);
    if (close < 0) return null;
    modules.push({
      id: match[1].replace(/^"|"$/g, ""),
      params: match[2]?.split(",") ?? [],
      start: index,
      bodyStart,
      end: close + 1,
    });
    index = close + 1;
    if (source[index] === ",") index += 1;
  }
  return modules;
}

function moduleAt(modules, index) {
  return modules.find((module) => module.start <= index && index < module.end) ?? null;
}

// The fallback is declared at the top of the reply module's factory, so the
// factory's own require parameter resolves the native Markdown module. The
// JSX runtime and the original failure element are passed in from the reply.
// The Markdown module is resolved only when a failure is rendered; any
// resolution problem keeps the original upstream failure.
function fallbackSource(requireName, markdownModule, options = {}) {
  if (!MODULE_ID.test(markdownModule)) throw new Error("Invalid native ChatGPT Markdown module id");
  const lazy = options.lazy === true;
  const react = options.react;
  const markdownChunk = options.markdownChunk;
  if (lazy && (!IDENTIFIER.test(react) || !Number.isSafeInteger(markdownChunk))) {
    throw new Error("Invalid lazy native ChatGPT Markdown contract");
  }
  const resolveView = lazy
    ? `codexLinuxDilMarkdownView??=${react}.lazy(()=>${requireName}.e(${markdownChunk}).then(()=>({default:${requireName}("${markdownModule}").ChatGptMarkdown}))),codexLinuxView=codexLinuxDilMarkdownView`
    : `codexLinuxView=${requireName}("${markdownModule}").ChatGptMarkdown`;
  return `${lazy ? "let codexLinuxDilMarkdownView;" : ""}${MARKER}codexLinuxDilProps){` +
    "let codexLinuxDil=codexLinuxDilProps.reference?.model_dil_v2," +
    "codexLinuxMarkdown=codexLinuxDil?.fallbackMarkdown,codexLinuxView;" +
    "if(1!==codexLinuxDil?.fallbackMarkdownVersion||\"string\"!=typeof codexLinuxMarkdown||" +
    "0===codexLinuxMarkdown.trim().length)return codexLinuxDilProps.failure;" +
    `try{${resolveView}}catch{}` +
    "if(null==codexLinuxView)return codexLinuxDilProps.failure;" +
    "let codexLinuxJsx=codexLinuxDilProps.jsx.jsx;" +
    "let codexLinuxMarkdownChild=codexLinuxJsx(codexLinuxView,{isStreaming:!1,textStyle:{kind:\"assistant-message\"},children:codexLinuxMarkdown});" +
    (lazy
      ? `codexLinuxMarkdownChild=codexLinuxJsx(${react}.Suspense,{fallback:codexLinuxDilProps.failure,children:codexLinuxMarkdownChild});`
      : "") +
    "return codexLinuxJsx(\"div\",{\"data-dil-markdown-fallback\":\"\",children:codexLinuxMarkdownChild})}";
}

function replyContract(source) {
  const modules = chunkModules(source);
  if (modules == null) return null;
  const fallbacks = [...source.matchAll(new RegExp(
    `errorFallback:(${IDENT})\\?null:\\(0,(${IDENT})\\.jsx\\)\\((${IDENT}(?:\\.${IDENT})?),\\{([^{}]{0,200})\\}\\),diagnostics:`, "g",
  ))];
  if (fallbacks.length !== 1) return null;
  const [fallback] = fallbacks;
  const module = moduleAt(modules, fallback.index);
  const requireName = module?.params[2];
  if (requireName == null) return null;
  // React Compiler now receives one props object and destructures the reply
  // contract inside the component. Select the unique enclosing function by
  // that semantic destructure (now led by the reply turn), never by its
  // minified name.
  const owners = [];
  const declarations = source.slice(module.bodyStart, fallback.index).matchAll(new RegExp(
    `function ${IDENT}\\((?<props>${IDENT})\\)\\{`, "g",
  ));
  for (const declaration of declarations) {
    const start = module.bodyStart + declaration.index;
    const bodyStart = start + declaration[0].length - 1;
    const end = findMatchingBrace(source, bodyStart);
    if (end < fallback.index || end >= module.end) continue;
    const ownerSource = source.slice(start, end + 1);
    const props = escapeRegExp(declaration.groups.props);
    const destructure = ownerSource.match(new RegExp(
      `\\{turn:${IDENT},experiment:${IDENT},assistantMessageId:${IDENT},reference:(${IDENT}),source:${IDENT},` +
        `onAutoSafeUrls:${IDENT},dilComponents:${IDENT},loadPublicComponents:${IDENT},surface:${IDENT}\\}=${props}`,
    ));
    if (destructure != null && RESPONSE_NEEDLES.every((needle) => ownerSource.includes(needle))) {
      const reactAliases = new Set(
        [...ownerSource.matchAll(new RegExp(`\\(0,(${IDENT})\\.use(?:Context|Ref|State)\\)\\(`, "g"))]
          .map((match) => match[1]),
      );
      owners.push({ reference: destructure[1], react: reactAliases.size === 1 ? [...reactAliases][0] : null });
    }
  }
  if (owners.length !== 1) return null;
  const [, preparing, jsx, failure, failureProps] = fallback;
  return {
    module,
    requireName,
    fallback,
    preparing,
    jsx,
    failure,
    failureProps,
    reference: owners[0].reference,
    react: owners[0].react,
  };
}

// Some reply chunks preload the native Markdown exporter while the current
// signed bundle emits it separately. Discovery always supplies the unique
// exporter chunk; this check selects synchronous versus React-lazy rendering.
function chunkLoadsMarkdownAsync(source, markdownChunk) {
  return Number.isSafeInteger(markdownChunk) &&
    new RegExp(`(?<![\\w$.])${IDENT}\\.e\\(${markdownChunk}\\)`).test(source);
}

function applyDilMarkdownFallback(source, markdownModule, markdownChunk) {
  if (!MODULE_ID.test(markdownModule)) throw new Error("Invalid native ChatGPT Markdown module id");
  const markerCount = source.split(MARKER).length - 1;
  if (markerCount > 0) {
    const patchedFallbacks = source.split("jsx)(codexLinuxDilMarkdownFallback,{reference:").length - 1;
    if (markerCount === 1 && patchedFallbacks === 1 &&
        source.includes(`("${markdownModule}").ChatGptMarkdown`) &&
        (chunkLoadsMarkdownAsync(source, markdownChunk) ||
          source.includes(`.e(${markdownChunk}).then(()=>({default:`))) {
      return source;
    }
    throw new Error("Incomplete ChatGPT DIL Markdown fallback patch");
  }
  const contract = replyContract(source);
  if (contract == null) throw new Error("ChatGPT interactive reply fallback contract changed");
  const preloaded = chunkLoadsMarkdownAsync(source, markdownChunk);
  const { module, requireName, fallback, preparing, jsx, failure, failureProps, reference, react } = contract;
  if (!preloaded && react == null) {
    throw new Error("Interactive reply does not expose React for lazy native Markdown loading");
  }
  const replacement = `errorFallback:${preparing}?null:(0,${jsx}.jsx)(codexLinuxDilMarkdownFallback,` +
    `{reference:${reference},jsx:${jsx},failure:(0,${jsx}.jsx)(${failure},{${failureProps}})}),diagnostics:`;
  return source.slice(0, module.bodyStart) + fallbackSource(requireName, markdownModule, {
    lazy: !preloaded,
    markdownChunk,
    react,
  }) +
    source.slice(module.bodyStart, fallback.index) + replacement +
    source.slice(fallback.index + fallback[0].length);
}

// Finds the unique module exporting the named ChatGptMarkdown component.
function findMarkdownModule(extractedDir) {
  const assets = path.join(extractedDir, "webview", "assets");
  const ids = new Set();
  for (const assetName of findWebviewAssetsContaining(extractedDir, [MARKDOWN_EXPORT_NEEDLE])) {
    const source = fs.readFileSync(path.join(assets, assetName), "utf8");
    const modules = chunkModules(source);
    if (modules == null) continue;
    for (const entry of source.matchAll(new RegExp(`[{,]ChatGptMarkdown:(?:\\(\\)=>)?${IDENT}(?=[,}])`, "g"))) {
      const module = moduleAt(modules, entry.index);
      const requireName = module?.params[2];
      if (requireName == null) continue;
      // The entry must be part of the factory's export definition call.
      const before = source.slice(module.bodyStart, entry.index);
      const exportCall = before.lastIndexOf(`${requireName}.d(`);
      if (exportCall < 0 || /[;]/.test(before.slice(exportCall).replace(/"[^"]*"/g, ""))) continue;
      ids.add(module.id);
    }
  }
  return [...ids];
}

function findMarkdownChunk(extractedDir, markdownModule) {
  const assets = path.join(extractedDir, "webview", "assets");
  const chunks = new Set();
  for (const assetName of findWebviewAssetsContaining(extractedDir, [MARKDOWN_EXPORT_NEEDLE])) {
    const source = fs.readFileSync(path.join(assets, assetName), "utf8");
    const modules = chunkModules(source);
    if (!modules?.some((module) => module.id === markdownModule)) continue;
    const header = source.match(/^export const __rspack_esm_ids=\[(\d+)\];/);
    if (header != null) chunks.add(Number(header[1]));
  }
  return [...chunks];
}

function patchDilMarkdownFallback(extractedDir) {
  const assets = path.join(extractedDir, "webview", "assets");
  const responses = findWebviewAssetsContaining(extractedDir, RESPONSE_NEEDLES).map((file) => ({
    file,
    source: fs.readFileSync(path.join(assets, file), "utf8"),
  })).filter(({ source }) => source.includes(MARKER) || replyContract(source) != null);
  const markdown = findMarkdownModule(extractedDir);
  const markdownChunks = markdown.length === 1 ? findMarkdownChunk(extractedDir, markdown[0]) : [];
  if (responses.length === 0 || markdown.length !== 1 || markdownChunks.length !== 1) {
    throw new Error(
      `Expected interactive reply modules, one native Markdown module, and one Markdown async chunk; ` +
      `found ${responses.length}, ${markdown.length}, and ${markdownChunks.length}`,
    );
  }
  const markdownChunk = markdownChunks[0];
  // Validate every copy of the reply module before writing any of them.
  const outputs = responses.map(({ file, source }) => ({ file, source, output: applyDilMarkdownFallback(source, markdown[0], markdownChunk) }));
  const changed = outputs.filter(({ source, output }) => output !== source);
  for (const { file, output } of changed) fs.writeFileSync(path.join(assets, file), output, "utf8");
  return { changed: changed.length > 0 };
}

module.exports = {
  fallbackSource,
  applyDilMarkdownFallback,
  findMarkdownModule,
  findMarkdownChunk,
  patchDilMarkdownFallback,
  descriptors: [{
    id: "chatgpt-dil-markdown-fallback",
    phase: "extracted-app:pre-webview",
    ciPolicy: "opt-in",
    apply: patchDilMarkdownFallback,
  }],
};
