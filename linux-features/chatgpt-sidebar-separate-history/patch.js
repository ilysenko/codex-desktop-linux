"use strict";

const { escapeRegExp, findMatchingBrace } = require("../../scripts/patches/lib/minified-js.js");

const IDENT = String.raw`[A-Za-z_$][\w$]*`;

// The current sidebar selector hard-codes the ChatGPT product source to "all"
// (ChatGPT conversations plus Codex Work) whenever the account may see local
// or cloud Work. Upstream no longer ships the Chat / Work / All filter or its
// in-memory source atom, so the ChatGPT product sidebar always mixes both
// histories. The source and the matching conversation filter are computed in
// one place:
//
//   s="all";"codex"!==e&&r?a.cloudThreadsAllowed||a.localThreadsAllowed||(s="chatgpt"):s="codex";
//   let l="tasks";a.cloudThreadsAllowed?"all"===s&&(l="all"):l="chats";
//   ...return{source:s,...,workVisibility:a,...,conversationFilter:l,...}
//
// The patch selects "chatgpt" for the ChatGPT product and keeps the "chats"
// conversation filter for that source, which is the Chat filter behavior of
// the previous upstream selector. Codex and any other product keep upstream.
function selectorPattern(flags = "g") {
  return new RegExp(
    String.raw`(?<![\w$.])(?<src>${IDENT})="all";"codex"!==(?<product>${IDENT})&&(?<capable>${IDENT})\?` +
      String.raw`(?<vis>${IDENT})\.cloudThreadsAllowed\|\|\k<vis>\.localThreadsAllowed\|\|\(\k<src>="chatgpt"\):\k<src>="codex";` +
      String.raw`let (?<filter>${IDENT})="tasks";\k<vis>\.cloudThreadsAllowed\?"all"===\k<src>&&\(\k<filter>="all"\):\k<filter>="chats";`,
    flags,
  );
}

function patchedPattern(flags = "g") {
  return new RegExp(
    String.raw`(?<![\w$.])(?<src>${IDENT})="chatgpt"===(?<product>${IDENT})\?"chatgpt":"all";"codex"!==\k<product>&&(?<capable>${IDENT})\?` +
      String.raw`(?<vis>${IDENT})\.cloudThreadsAllowed\|\|\k<vis>\.localThreadsAllowed\|\|\(\k<src>="chatgpt"\):\k<src>="codex";` +
      String.raw`let (?<filter>${IDENT})="tasks";\k<vis>\.cloudThreadsAllowed&&"chatgpt"!==\k<src>\?"all"===\k<src>&&\(\k<filter>="all"\):\k<filter>="chats";`,
    flags,
  );
}

function replacement({ src, product, capable, vis, filter }) {
  return `${src}="chatgpt"===${product}?"chatgpt":"all";"codex"!==${product}&&${capable}?` +
    `${vis}.cloudThreadsAllowed||${vis}.localThreadsAllowed||(${src}="chatgpt"):${src}="codex";` +
    `let ${filter}="tasks";${vis}.cloudThreadsAllowed&&"chatgpt"!==${src}?"all"===${src}&&(${filter}="all"):${filter}="chats";`;
}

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
  const original = [...source.matchAll(selectorPattern())];
  const patched = [...source.matchAll(patchedPattern())];
  if (original.length + patched.length !== 1) return null;
  const [match] = original.length === 1 ? original : patched;
  if (!ownsSidebarState(source, match)) return null;
  if (patched.length === 1) return { patched: true };
  return { start: match.index, end: match.index + match[0].length, replacement: replacement(match.groups) };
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
  assetNeedles: ['"codex"!==', "workVisibility:", "conversationFilter:", "cloudThreadsAllowed"],
  assetMatch: matchesSidebarHistoryContract,
  missingDescription: "unique ChatGPT sidebar source preference",
  skipDescription: "separate ChatGPT sidebar history patch",
  apply: applySidebarHistoryPatch,
}];

module.exports = { applySidebarHistoryPatch, matchesSidebarHistoryContract, descriptors };
