"use strict";

const { escapeRegExp, findMatchingBrace } = require("../../scripts/patches/lib/minified-js.js");

const id = String.raw`[A-Za-z_$][\w$]*`;
// Current bundles emit both indirect `(0,X.y)(…)` and direct `X.y(…)` calls.
const call = String.raw`(?:\(0,${id}\.${id}\)|${id}\.${id})`;
const split = new RegExp(
  String.raw`\{pinnedGroups:(?<pinned>${id}),unpinnedGroups:(?<unpinned>${id})\}=${call}\(${id},${id}\),${id}=new Set\([^;]{1,250}\),(?<excluded>${id}),${id}=(?<filter>${call})\(\{groups:\k<pinned>,hiddenTaskKeys:(?<hidden>${id}),excludedTaskKeys:\k<excluded>\}\),(?<filtered>${id})=\k<filter>\(\{groups:\k<unpinned>,hiddenTaskKeys:\k<hidden>,excludedTaskKeys:\k<excluded>\}\)`,
  "g",
);
const modeBinding = new RegExp(String.raw`\{chatSortMode:${id},projectSortMode:(${id})\}=${id}\(${id}\.${id}\)`, "g");
// The parent passes this getter to the callback that sorts the children of
// each project. Do not infer it from the adjacent projectless chats sorter.
const rowSorter = new RegExp(
  String.raw`,(?<sortRows>${id})=(?<group>${id})=>\(function\(\{getRecencyAt:(?<get>${id}),items:(?<items>${id}),manualThreadIds:(?<manualIds>${id}),sortMode:(?<mode>${id})\}\)\{return ?"manual"===\k<mode>\?${id}\(\k<items>,\k<manualIds>\)\.map\((?<manualItem>${id})=>\k<manualItem>\.key\):${id}\(\k<items>,\k<get>\)\.map\((?<recentItem>${id})=>\k<recentItem>\.key\)\}\)\(\{`,
  "g",
);

function groupOrder(groups, mode, recency) {
  return `("updated_at"===${mode}?((groups,getRecencyAt)=>groups.map((group,index)=>({group,index,recencyAt:group.threadKeys.reduce((value,key)=>Math.max(value,getRecencyAt(key)??0),group.projectUpdatedAt??0)})).sort((a,b)=>b.recencyAt-a.recencyAt||a.index-b.index).map(({group})=>group))(${groups},${recency}):${groups})`;
}

function contract(source) {
  const splits = [...source.matchAll(split)];
  if (splits.length !== 1) return null;
  const [base] = splits;
  const before = source.slice(Math.max(0, base.index - 1000), base.index);
  const modes = [...before.matchAll(modeBinding)];
  if (modes.length !== 1) return null;
  const [, projectMode] = modes[0];
  const start = base.index + base[0].length;
  const after = source.slice(start, start + 3500);
  const sorters = [...after.matchAll(rowSorter)];
  if (sorters.length !== 1) return null;
  const [sorter] = sorters;
  const open = sorter.index + sorter[0].length - 1;
  const close = findMatchingBrace(after, open);
  if (close < 0) return null;
  const args = after.slice(open, close + 1);
  const resolver = args.match(new RegExp(
    String.raw`^\{getRecencyAt:(${id}),items:${escapeRegExp(sorter.groups.group)}\.threadKeys\.flatMap\(`,
  ));
  if (!resolver || !args.endsWith(`,sortMode:${projectMode}}`)) return null;
  const expected = groupOrder(base.groups.filtered, projectMode, resolver[1]);
  const row = after.slice(close + 1).match(new RegExp(
    String.raw`^\),(${id})=(${escapeRegExp(base.groups.filtered)}|${escapeRegExp(expected)})\.map\((${id})=>\{let (${id})=${call}\(\3\.threadKeys,${escapeRegExp(sorter.groups.sortRows)}\(\3\)\);return \4===\3\.threadKeys\?\3:\{\.\.\.\3,threadKeys:\4\}\}\)`,
  ));
  if (!row) return null;
  const [, output, actual] = row;
  if (!new RegExp(String.raw`[,\{]projectGroups:${escapeRegExp(output)}[,}]`).test(after.slice(close + 1 + row[0].length))) return null;
  return { start: start + close + 1 + row[0].indexOf(`,${output}=`) + output.length + 2, actual, expected };
}

function applyProjectGroupLastUpdatedSortPatch(source) {
  const found = contract(source);
  if (!found) {
    console.warn("WARN: Could not find current project group sorting insertion points - skipping project group Last updated sort feature patch");
    return source;
  }
  if (found.actual === found.expected) return source;
  return source.slice(0, found.start) + found.expected + source.slice(found.start + found.actual.length);
}

const descriptors = [{
  id: "last-updated-project-groups",
  phase: "webview-asset",
  order: 20_900,
  ciPolicy: "optional",
  assetNeedles: ["unpinnedGroups:", "projectSortMode:", "manualThreadIds:"],
  assetMatch: (source) => contract(source) != null,
  missingDescription: "unique project group sort webview bundle",
  skipDescription: "project group Last updated sorting feature patch",
  apply: applyProjectGroupLastUpdatedSortPatch,
}];

module.exports = { applyProjectGroupLastUpdatedSortPatch, descriptors };
