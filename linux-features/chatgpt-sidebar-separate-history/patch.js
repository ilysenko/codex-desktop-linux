"use strict";

const { escapeRegExp, findMatchingBrace } = require("../../scripts/patches/lib/minified-js.js");

const IDENT = String.raw`[A-Za-z_$][\w$]*`;

// The sidebar derives both values in one selector. Restrict only ChatGPT's mixed
// history; retain upstream gating, including Codex's linked-project mode.
const SELECTOR = new RegExp(
  String.raw`(?<![\w$.])(?<codex>${IDENT})="codex"===(?<product>${IDENT})&&!(?<get>${IDENT})\((?<module>${IDENT})\.${IDENT},\k<product>\),(?<src>${IDENT})="all";` +
    String.raw`\k<codex>\|\|!(?<capable>${IDENT})\?\k<src>="codex":(?<vis>${IDENT})\.cloudThreadsAllowed\|\|\k<vis>\.localThreadsAllowed\|\|\(\k<src>="chatgpt"\);` +
    String.raw`(?<sourcePatch>if\("chatgpt"===\k<product>&&"all"===\k<src>\)\k<src>="chatgpt";)?` +
    String.raw`let (?<filter>${IDENT})="tasks";(?<filterPatch>"chatgpt"===\k<product>&&"chatgpt"===\k<src>\?\k<filter>="chats":)?` +
    String.raw`\k<codex>\|\|\k<get>\(\k<module>\.${IDENT},"chatgpt"\)\.cloudThreadsAllowed\?"all"===\k<src>&&\(\k<filter>="all"\):\k<filter>="chats";`,
  "g",
);

// The selector's own result object must publish the computed source, Work
// visibility, and conversation filter; this ties the matched statements to
// the sidebar state rather than to an unrelated "all" literal.
function ownsSidebarState(source, match) {
  const { src, vis, filter } = match.groups;
  const start = match.index + match[0].length;
  const open = source.indexOf("return{", start);
  if (open < 0 || open - start > 1_000) return false;
  const close = findMatchingBrace(source, open + "return".length);
  if (close < 0) return false;
  const result = source.slice(open, close + 1);
  return result.startsWith(`return{source:${src},`) &&
    new RegExp(String.raw`[{,]workVisibility:${escapeRegExp(vis)}[,}]`).test(result) &&
    new RegExp(String.raw`[{,]conversationFilter:${escapeRegExp(filter)}[,}]`).test(result);
}

function contract(source) {
  const matches = [...source.matchAll(SELECTOR)];
  if (matches.length !== 1) return null;
  const [match] = matches;
  const { product, src, filter, sourcePatch, filterPatch } = match.groups;
  if (!ownsSidebarState(source, match) || Boolean(sourcePatch) !== Boolean(filterPatch)) return null;
  if (sourcePatch) return { patched: true };
  const filterInit = `let ${filter}="tasks";`;
  const replacement = match[0].replace(filterInit,
    `if("chatgpt"===${product}&&"all"===${src})${src}="chatgpt";${filterInit}` +
    `"chatgpt"===${product}&&"chatgpt"===${src}?${filter}="chats":`);
  return { start: match.index, end: match.index + match[0].length, replacement };
}

function matchesSidebarHistoryContract(source) {
  return contract(source) != null;
}

function applySidebarHistoryPatch(source) {
  const state = contract(source);
  if (state?.patched) return source;
  if (state == null) {
    console.warn("WARN: Could not prove one unique ChatGPT sidebar source selector - skipping separate history patch");
    return source;
  }
  return source.slice(0, state.start) + state.replacement + source.slice(state.end);
}

const descriptors = [{
  id: "source-preference",
  phase: "webview-asset",
  order: 20_950,
  ciPolicy: "optional",
  assetNeedles: ['"codex"===', "workVisibility:", "conversationFilter:", "cloudThreadsAllowed"],
  assetMatch: matchesSidebarHistoryContract,
  missingDescription: "unique ChatGPT sidebar source preference",
  skipDescription: "separate ChatGPT sidebar history patch",
  apply: applySidebarHistoryPatch,
}];

module.exports = { applySidebarHistoryPatch, matchesSidebarHistoryContract, descriptors };
