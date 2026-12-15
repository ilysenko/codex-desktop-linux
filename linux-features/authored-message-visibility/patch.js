"use strict";

// Activity partition loop from the current signed rspack/SWC package. The
// classifier is inlined into the loop as a sequence expression:
//   "standalone"===U.kind&&(<persistent tool>(U.item.item,opts)||(I=U.item.item,
//   B=idx<last,"assistant-message"===I.type?<final>(I):"user-message"===I.type&&
//   (<upstream user conditions>)))?P.push(U):C.push(U)
// The bundler emits module-member calls either directly (`h.G(x)`) or through
// the indirect form (`(0,h.G)(x)`), so both are accepted. The upstream user
// conditions are compared exactly after binding the local aliases, so a
// semantic change fails closed instead of being silently patched.
const identifier = String.raw`[A-Za-z_$][\w$]*`;
const call = String.raw`(?:\(0,${identifier}\.${identifier}\)|${identifier}\.${identifier})`;
// reasoning-visibility (order 20_745) may prefix the same classifier with its
// complete persistent-reasoning guard; accept it so both features compose in
// either application order.
const reasoningPersistent = String.raw`codexLinuxReasoningVisibilityEnabled\(\)&&"reasoning"===\k<unit>\.item\.item\.type\|\|\/\*community-reasoning-visibility-persistent-current\*\/`;
const partition = new RegExp(
  String.raw`(?<prefix>"standalone"===(?<unit>${identifier})\.kind&&\((?:${reasoningPersistent})?${call}\(\k<unit>\.item\.item,${identifier}\)\|\|` +
    String.raw`\((?<item>${identifier})=\k<unit>\.item\.item,(?<before>${identifier})=${identifier}<${identifier},` +
    String.raw`"assistant-message"===\k<item>\.type\?)(?<assistantPatched>!0\|\|)?(?<assistant>${call}\(\k<item>\))` +
    String.raw`(?<middle>:"user-message"===\k<item>\.type&&\()(?<userPatched>!0\|\|)?(?<user>"pending"===\k<item>\.steeringStatus[^?]{0,600}?)` +
    String.raw`(?<suffix>\)\)\)\?(?<persistent>${identifier})\.push\(\k<unit>\):(?!\k<persistent>\.)${identifier}\.push\(\k<unit>\))`,
  "g",
);
const recovery = "Disable authored-message-visibility and rebuild, or update its patch for the current official package.";

function expectedUserConditions(item, before) {
  return `"pending"===${item}.steeringStatus||!0===${item}.followsInterruptedFinalAnswer||` +
    `"accepted"===${item}.steeringStatus&&null==${item}.questionReplies&&null==${item}.codexDelegation&&!${item}.isToolOutput||` +
    `!0===${item}.wasInHistoryPreview||"not-sent"===${item}.deliveryStatus||!0===${item}.hookFeedback||!${before}`;
}

function partitionShape(match) {
  const { item, before, user, assistantPatched, userPatched } = match.groups;
  if (user !== expectedUserConditions(item, before)) return null;
  const isPatched = assistantPatched != null;
  if (isPatched !== (userPatched != null)) return null;
  return { match, patched: isPatched };
}

function applyAuthoredMessageVisibilityPatch(source) {
  const matches = [...source.matchAll(partition)];
  const shapes = matches.map(partitionShape);
  const original = shapes.filter((shape) => shape != null && !shape.patched);
  const patched = shapes.filter((shape) => shape != null && shape.patched);
  if (matches.length === 1 && patched.length === 1) return source;
  if (matches.length !== 1 || original.length !== 1) {
    console.warn(`WARN: authored-message-visibility: expected one complete activity classifier, found ${original.length} original and ${patched.length} patched of ${matches.length}. ${recovery}`);
    return source;
  }
  const { groups, index } = original[0].match;
  const replacement = `${groups.prefix}!0||${groups.assistant}${groups.middle}!0||${groups.user}${groups.suffix}`;
  return source.slice(0, index) + replacement + source.slice(index + original[0].match[0].length);
}

module.exports = {
  applyAuthoredMessageVisibilityPatch,
  descriptors: [{
    id: "persistent-messages",
    phase: "webview-asset",
    order: 20_740,
    ciPolicy: "optional",
    // Content-addressed: every chunk that carries the activity partition
    // module is patched, because rspack can duplicate a module across chunks.
    assetNeedles: ["collapsibleUnits:", "persistentUnits:", "keepMcpAppEntriesPersistent:"],
    missingWarning: `WARN: authored-message-visibility: activity partition bundle missing. ${recovery}`,
    apply: applyAuthoredMessageVisibilityPatch,
  }],
};
