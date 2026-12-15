"use strict";

const identifier = "[A-Za-z_$][\\w$]*";
const guardProperty = "workspaceRootsForSubmit:";

// Match the complete current guard, which upstream compiles as an inline
// function called with the composer submission state:
// `function(e){let{composerMode:t,workspaceRootsForSubmit:n,isRemoteProjectExecution:a}=e;return…}(e)`.
// It reports a missing workspace when the non-placeholder roots are all `/`.
// The placeholder-root predicate is a direct module-member call (`i.w(n)`).
// Capture minified aliases rather than pinning bundle symbols.
const guardParts = [
  String.raw`function\((?<param>${identifier})\)\{let\{composerMode:(?<mode>${identifier}),workspaceRootsForSubmit:(?<roots>${identifier}),isRemoteProjectExecution:(?<remote>${identifier})\}=\k<param>;`,
  String.raw`return"cloud"!==\k<mode>&&!\k<param>\.workspaceRootsLoading&&`,
  String.raw`\("local"!==\k<mode>\|\|!\k<param>\.isProjectlessConversation&&!\k<param>\.isBrowserEnvironmentSelectionActive&&`,
  String.raw`\(!!\k<remote>\|\|null==\k<param>\.followUp\|\|\k<param>\.currentLocalExecutionHostId!==${identifier}\.${identifier}\)\)&&`,
  String.raw`\(${identifier}\.${identifier}\(\k<roots>\)\?"local"!==\k<mode>\|\|!\k<param>\.canUseProjectlessThreads:`,
  String.raw`(?<rootOnly>!\k<remote>&&\k<roots>\.every\((?<item>${identifier})=>"\/"===\k<item>\))`,
  String.raw`(?<addition>&&!\("local"===\k<mode>&&\k<param>\.followUp\?\.type==="local"\))?\)\}\((?<state>${identifier})\)`,
];
const guardPattern = new RegExp(guardParts.join(""), "g");
// The submission state passed to the guard must be the object whose local
// follow-up the sibling workspace-status check already reads.
const STATE_LOOKAHEAD = 4000;

function findGuard(source) {
  const matches = [...source.matchAll(guardPattern)];
  if (matches.length !== 1) return null;
  const [match] = matches;
  const { state } = match.groups;
  const context = source.slice(Math.max(0, match.index - STATE_LOOKAHEAD), match.index + match[0].length + STATE_LOOKAHEAD);
  if (!context.includes(`${state}.followUp?.type==="local"`)) return null;
  return match;
}

function applyFilesystemRootFollowUpsPatch(source) {
  const match = findGuard(source);
  if (match == null) {
    console.warn("WARN: Could not uniquely match the current workspace submission guard - skipping filesystem root follow-ups patch");
    return source;
  }
  if (match.groups.addition) return source;

  // Only the `/`-only branch changes: an existing local follow-up in local
  // mode may submit from `/`. Placeholders and every other check are intact.
  const { param, mode, rootOnly } = match.groups;
  if (match[0].split(rootOnly).length !== 2) {
    console.warn("WARN: Could not uniquely match the current workspace submission guard - skipping filesystem root follow-ups patch");
    return source;
  }
  const patched = match[0].replace(rootOnly, () =>
    `${rootOnly}&&!("local"===${mode}&&${param}.followUp?.type==="local")`);
  return source.slice(0, match.index) + patched + source.slice(match.index + match[0].length);
}

// The composer module is duplicated into several rspack chunks. Every chunk
// that carries the guard must be patched; each one is proven independently.
const descriptors = [{
  id: "workspace-submission",
  phase: "webview-asset",
  order: 20_910,
  ciPolicy: "optional",
  assetNeedles: [guardProperty, "isRemoteProjectExecution:"],
  missingDescription: "filesystem root follow-ups workspace guard",
  skipDescription: "filesystem root follow-ups patch",
  apply: applyFilesystemRootFollowUpsPatch,
}];

module.exports = { applyFilesystemRootFollowUpsPatch, descriptors };
