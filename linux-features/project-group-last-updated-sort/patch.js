"use strict";

const { escapeRegExp } = require("../../scripts/patches/lib/minified-js.js");

const id = String.raw`[A-Za-z_$][\w$]*`;
const call = String.raw`\(0,${id}\.${id}\)`;
const split = new RegExp(
  String.raw`\{pinnedGroups:(?<pinned>${id}),unpinnedGroups:(?<unpinned>${id})\}=${call}\(${id},${id}\),${id}=new Set\([^;]{1,250}\),(?<excluded>${id}),${id}=(?<filter>${call})\(\{groups:\k<pinned>,hiddenTaskKeys:(?<hidden>${id}),excludedTaskKeys:\k<excluded>\}\),(?<filtered>${id})=\k<filter>\(\{groups:\k<unpinned>,hiddenTaskKeys:\k<hidden>,excludedTaskKeys:\k<excluded>\}\)`,
  "g",
);
const modeBinding = new RegExp(String.raw`\{chatSortMode:(${id}),projectSortMode:(${id})\}=${id}\(${id}\.${id}\)`, "g");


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
  const [, chatMode, projectMode] = modes[0];
  const start = base.index + base[0].length;
  const after = source.slice(start, start + 3500);
  const resolver = after.match(new RegExp(
    String.raw`\}\(\{spaceProjectKeys:${escapeRegExp(base.groups.excluded)},getRecencyAt:(${id}),items:${id},manualThreadIds:[^,]{1,160},projectGroups:[^,]{1,160},sortMode:${escapeRegExp(chatMode)}\}\)`,
  ));
  if (!resolver) return null;
  const expected = groupOrder(base.groups.filtered, projectMode, resolver[1]);
  const rows = [...after.matchAll(new RegExp(
    String.raw`sortMode:${escapeRegExp(projectMode)}\}\),(${id})=(${escapeRegExp(base.groups.filtered)}|${escapeRegExp(expected)})\.map\((${id})=>\{let (${id})=${call}\(\3\.threadKeys,${id}\(\3\)\);return \4===\3\.threadKeys\?\3:\{\.\.\.\3,threadKeys:\4\}\}\)`,
    "g",
  ))];
  if (rows.length !== 1 || rows[0].index <= resolver.index) return null;
  const [row] = rows;
  const [, output, actual] = row;
  if (!new RegExp(String.raw`[,\{]projectGroups:${escapeRegExp(output)}[,}]`).test(after.slice(row.index + row[0].length))) return null;
  return { start: start + row.index + row[0].indexOf(`,${output}=`) + output.length + 2, actual, expected };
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
  assetNeedles: ["unpinnedGroups:", "projectSortMode:", "spaceProjectKeys:"],
  assetMatch: (source) => contract(source) != null,
  missingDescription: "unique project group sort webview bundle",
  skipDescription: "project group Last updated sorting feature patch",
  apply: applyProjectGroupLastUpdatedSortPatch,
}];

module.exports = { applyProjectGroupLastUpdatedSortPatch, descriptors };
