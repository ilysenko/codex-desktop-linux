"use strict";

const { escapeRegExp } = require("../../scripts/patches/lib/minified-js.js");

const id = String.raw`[A-Za-z_$][\w$]*`;
// Current bundles emit both indirect `(0,X.y)(…)` and direct `X.y(…)` calls.
const call = String.raw`(?:\(0,${id}\.${id}\)|${id}\.${id})`;

// The renderer now centralizes timestamp selection for populated local
// summaries. Bind the helper to both a local row and the summary resolver;
// pending rows construct their timestamps separately and bypass it.
const helper = new RegExp(
  String.raw`function (?<resolve>${id})\((?<get>${id}),(?<key>${id}),(?<sort>${id})\)\{let (?<row>${id})=${id}\(\k<get>,\k<key>,\k<get>\(${id},\k<key>\)\);return null==\k<row>\?0:(?<select>${id})\(\k<row>,\k<sort>\)\}function \k<select>\((?<summary>${id}),(?<mode>${id})\)\{return (?<finite>${id})\("updated_at"===\k<mode>\?\k<summary>\.recencyAt\?\?\k<summary>\.updatedAt:(?<created>(?:[^;{}]|\{\d+\}){1,420}),\k<summary>\.createdAt\)\}`,
  "g",
);

function creationFallback(summary) {
  return `${summary}.createdAt??((id)=>typeof id==="string"&&/^[\\da-f]{8}-[\\da-f]{4}-7[\\da-f]{3}-[89ab][\\da-f]{3}-[\\da-f]{12}$/i.test(id)?Number.parseInt(id.replaceAll("-","").slice(0,12),16):${summary}.recencyAt??${summary}.updatedAt)(${summary}.conversationId)`;
}

function contract(source) {
  const matches = [...source.matchAll(helper)];
  if (matches.length !== 1) return null;
  const [m] = matches;
  const { select, summary, created, finite } = m.groups;
  const expected = creationFallback(summary);
  if (created !== `${summary}.createdAt` && created !== expected) return null;
  const prefix = source.slice(Math.max(0, m.index - 15000), m.index);
  const tail = source.slice(m.index + m[0].length, m.index + m[0].length + 1500);
  if (!new RegExp(String.raw`\{kind:"local",key:${call}\(${call}\(${id},${id},(${id})\.hostId\)\),at:${escapeRegExp(select)}\(\1,${id}\(${id}\.${id}\)\),summary:\1\}`).test(prefix)) return null;
  if (!new RegExp(String.raw`function ${escapeRegExp(finite)}\((${id}),(${id})\)\{return null!=\1&&Number\.isFinite\(\1\)\?\1:null!=\2&&Number\.isFinite\(\2\)\?\2:0\}`).test(tail)) return null;
  const start = m.index + m[0].lastIndexOf(`:${created},${summary}.createdAt)`) + 1;
  return { start, created, expected };
}

function applyProjectTaskSortPatch(source) {
  const found = contract(source);
  if (!found) {
    console.warn("WARN: Could not find one unique current project task timestamp comparator - skipping project task sort feature patch");
    return source;
  }
  if (found.created === found.expected) return source;
  return source.slice(0, found.start) + found.expected + source.slice(found.start + found.created.length);
}

const matchesProjectTaskSortContract = (source) => contract(source) != null;
const descriptors = [{
  id: "creation-time",
  phase: "webview-asset",
  order: 20_900,
  ciPolicy: "optional",
  assetNeedles: ['"local",key:', "recencyAt??", "createdAt", "pendingThreadStart:"],
  assetMatch: matchesProjectTaskSortContract,
  missingDescription: "unique project task timestamp comparator",
  skipDescription: "project task creation timestamp feature patch",
  apply: applyProjectTaskSortPatch,
}];

module.exports = { applyProjectTaskSortPatch, matchesProjectTaskSortContract, descriptors };
