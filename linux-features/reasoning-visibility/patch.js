"use strict";

const { findMatchingBrace } = require("../../scripts/patches/lib/minified-js.js");
const { withRuntime } = require("./runtime.js");
const { settingsDescriptor } = require("./settings.js");

const ident = String.raw`[A-Za-z_$][\w$]*`;
// The bundler emits module-member calls directly (`h.G(x)`) or indirectly
// (`(0,h.G)(x)`); both forms occur in the current official bundle.
const call = String.raw`(?:\(0,${ident}\.${ident}\)|${ident}\.${ident})`;
const marker = (id) => `/*community-reasoning-visibility-${id}*/`;
const escape = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const enabled = "codexLinuxReasoningVisibilityEnabled()";
const enabledPattern = escape(enabled);
const currentGroupingMarker = "/*community-reasoning-visibility-current-grouping*/";
const currentGrouping = new RegExp(
  String.raw`"reasoning"===(?<item>${ident})\.type(?<patched>&&!${enabledPattern}${escape(currentGroupingMarker)})?\?(?<group>${ident})\?\.push\(\k<item>\):\(\k<group>=void 0,(?<output>${ident})\.push\(\{kind:"item",item:\k<item>\}\)\)`,
  "g",
);

function applyCurrentGrouping(source) {
  const matches = [...source.matchAll(currentGrouping)];
  if (matches.length !== 1) return null;
  if (matches[0].groups.patched != null) return source;
  const { item, group, output } = matches[0].groups;
  const replacement = `"reasoning"===${item}.type&&!${enabled}${currentGroupingMarker}?${group}?.push(${item}):(${group}=void 0,${output}.push({kind:"item",item:${item}}))`;
  return withRuntime(source.slice(0, matches[0].index) + replacement +
    source.slice(matches[0].index + matches[0][0].length));
}

// Each contract accepts exactly the upstream form or our complete replacement.
// Markers alone are never evidence of a successfully patched contract.
// rspack can copy one module into several async chunks, so every chunk that
// carries all needles is patched and each one must hold the complete contract.
function recipe(id, pattern, replacement, assetNeedles, validate = () => true) {
  const regex = new RegExp(pattern, "g");
  const matches = (source) => [...source.matchAll(regex)].filter((match) => validate(match.groups));
  const apply = (source) => {
    const found = matches(source);
    if (found.length !== 1) {
      console.warn(`WARN: reasoning-visibility/${id}: expected one current contract, found ${found.length}; disable this feature and rebuild or update its patch.`);
      return source;
    }
    const match = found[0];
    const next = replacement(match.groups);
    return withRuntime(source.slice(0, match.index) + next + source.slice(match.index + match[0].length));
  };
  return {
    id,
    phase: "webview-asset",
    order: 20_745,
    ciPolicy: "optional",
    assetNeedles,
    missingDescription: `reasoning visibility ${id} contract`,
    apply,
  };
}

// The item classifier first drops hidden event types (a shared set that
// includes "reasoning") and then promotes the shared standalone set:
// `c:function(e,{dynamicToolCallRenderer:t,...}={}){if((0,o.QY)(e))return null;
// if((0,o.Lp)(e))return u(e,"standalone");switch(e.type){...`. Reasoning is
// promoted ahead of the hidden-type check while the setting is on.
const standalone = recipe(
  "standalone",
  String.raw`(?<prefix>function\((?<item>${ident}),\{dynamicToolCallRenderer:${ident},includeGeneratedImages:${ident}=!1,mcpServerStatuses:${ident}\}=\{\}\)\{)(?:if\(${enabledPattern}&&"reasoning"===\k<item>\.type\)return (?<patchedWrap>${ident})\(\k<item>,"standalone"\);${escape(marker("standalone"))})?(?<suffix>if\(\(0,${ident}\.${ident}\)\(\k<item>\)\)return null;if\(\(0,${ident}\.${ident}\)\(\k<item>\)\)return (?<wrap>${ident})\(\k<item>,"standalone"\);switch\(\k<item>\.type\)\{)`,
  ({ prefix, item, wrap, suffix }) => `${prefix}if(${enabled}&&"reasoning"===${item}.type)return ${wrap}(${item},"standalone");${marker("standalone")}${suffix}`,
  ["dynamicToolCallRenderer:", 'return null;if((0,', '"standalone");switch('],
  ({ patchedWrap, wrap }) => patchedWrap == null || patchedWrap === wrap,
);
const applyStandaloneLegacy = standalone.apply;
standalone.apply = (source) => applyCurrentGrouping(source) ?? applyStandaloneLegacy(source);
standalone.assetNeedles = ['kind:"exploration"', '"reasoning"===', 'kind:"item"'];

// The activity partition loop inlines its persistent-unit classifier:
// `"standalone"===a.kind&&(h.G(a.item.item,u)||(p=a.item.item,f=t<m,
// "assistant-message"===p.type?…:…))?o.push(a):s.push(a)`. Reasoning is kept
// persistent ahead of the upstream tool classifier while the setting is on.
const persistent = recipe(
  "persistent",
  String.raw`(?<prefix>"standalone"===(?<unit>${ident})\.kind&&\()(?:${enabledPattern}&&"reasoning"===\k<unit>\.item\.item\.type\|\|${escape(marker("persistent-current"))})?(?<suffix>${call}\(\k<unit>\.item\.item,${ident}\)\|\|\((?<item>${ident})=\k<unit>\.item\.item,${ident}=${ident}<${ident},"assistant-message"===\k<item>\.type\?)`,
  ({ prefix, unit, suffix }) => `${prefix}${enabled}&&"reasoning"===${unit}.item.item.type||${marker("persistent-current")}${suffix}`,
  ["collapsibleUnits:", "persistentUnits:"],
);
const applyPersistentLegacy = persistent.apply;
persistent.apply = (source) => applyCurrentGrouping(source) ?? applyPersistentLegacy(source);
persistent.assetNeedles = ['kind:"exploration"', '"reasoning"===', 'kind:"item"'];

const upstreamSummary = String.raw`!0===${ident}\.getDefaultFeatureOverride\("concurrent_reasoning_summaries"\)\|\|${ident}\?"detailed":null`;
const summaries = recipe(
  "request-summaries",
  String.raw`reasoningSummaryOverride:(?:(?<upstream>${upstreamSummary})|${enabledPattern}\?"detailed":\((?<fallback>${upstreamSummary})\)${escape(marker("request-summaries"))})(?<suffix>,getRequestModel:(?<model>${ident})=>\k<model>,getRequestCollaborationMode\()`,
  ({ upstream, fallback, suffix }) => `reasoningSummaryOverride:${enabled}?"detailed":(${upstream ?? fallback})${marker("request-summaries")}${suffix}`,
  ["concurrent_reasoning_summaries", "getRequestCollaborationMode("],
);

function reasoningComponent(source) {
  const keys = [...source.matchAll(/key:"reasoning-markdown"/g)];
  if (keys.length !== 1) return null;
  const headers = [...source.slice(0, keys[0].index).matchAll(new RegExp(String.raw`function ${ident}\(${ident}\)\{`, "g"))];
  const header = headers.at(-1);
  if (header == null) return null;
  const end = findMatchingBrace(source, header.index + header[0].length - 1);
  if (end < keys[0].index) return null;
  const text = source.slice(header.index, end + 1);
  // Bind this state to the completed reasoning body and native disclosure.
  const pattern = new RegExp(
    String.raw`\[(?<state>${ident}),(?<setter>${ident})\]=\(0,(?<react>${ident})\.useState\)\((?:!1|${enabledPattern}${escape(marker("expanded"))})\),(?<disclosure>${ident})=!(?<stream>${ident})&&!!(?<body>${ident})[,;]`, "g",
  );
  const states = [...text.matchAll(pattern)];
  if (states.length !== 1) return null;
  const state = states[0];
  const { stream, body, state: expanded, setter } = state.groups;
  // The upstream completed body strips a leading heading. For a summary
  // consisting only of that heading this leaves nothing to display.
  const contentPattern = new RegExp(
    String.raw`(?<target>${ident})=${escape(stream)}\?"":(?:${enabledPattern}\?(?<patchedItem>${ident})\.content:${escape(marker("completed-content"))})?(?<callee>${call})\((?<item>${ident})\.content\)`, "g",
  );
  const contents = [...text.matchAll(contentPattern)];
  if (contents.length !== 1) return null;
  const content = contents[0];
  const { target, item, patchedItem } = content.groups;
  if ((patchedItem != null && patchedItem !== item) ||
      !text.includes(`{item:${item},`) || !text.includes(`let ${body}=${target},[`)) return null;
  if (!text.includes(`:${expanded},`) || !text.includes(`expanded:${expanded},onToggle:()=>{${setter}(`) ||
      !text.includes(`autoScrollToBottom:${stream},`) ||
      (!text.includes(`?${body}`) && !text.includes(`:${body},`) && !text.includes(`:${body};`))) return null;
  if (state[0].includes(marker("expanded")) !== content[0].includes(marker("completed-content"))) return null;
  return { start: header.index, text, state, content };
}

function applyExpandedPatch(source) {
  const component = reasoningComponent(source);
  if (component == null) {
    console.warn("WARN: reasoning-visibility/expanded: current reasoning disclosure contract missing or ambiguous; disable this feature and rebuild or update its patch.");
    return source;
  }
  const { state, content, text, start } = component;
  const replacement = state[0].replace(new RegExp(String.raw`\(!1\)|\(${enabledPattern}${escape(marker("expanded"))}\)`), `(${enabled}${marker("expanded")})`);
  const { target, item, callee } = content.groups;
  const contentReplacement = `${target}=${component.state.groups.stream}?"":${enabled}?${item}.content:${marker("completed-content")}${callee}(${item}.content)`;
  const edits = [{ index: state.index, length: state[0].length, replacement },
    { index: content.index, length: content[0].length, replacement: contentReplacement }].sort((a, b) => b.index - a.index);
  let next = text;
  for (const edit of edits) next = next.slice(0, edit.index) + edit.replacement + next.slice(edit.index + edit.length);
  return withRuntime(source.slice(0, start) + next + source.slice(start + text.length));
}

module.exports = {
  reasoningComponent,
  descriptors: [standalone, persistent, summaries, {
    id: "expanded",
    phase: "webview-asset",
    order: 20_746,
    ciPolicy: "optional",
    assetNeedles: ['key:"reasoning-markdown"'],
    missingDescription: "reasoning markdown disclosure component",
    apply: applyExpandedPatch,
  }, settingsDescriptor],
};
