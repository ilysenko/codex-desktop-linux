"use strict";

const {
  findMatchingBrace,
} = require("../../scripts/patches/lib/minified-js.js");

const CATALOG_PATCH_MARKER = "codexLinuxModelPickerDefaultPresets";
const CATALOG_PRESET_OPTIONS_KEY = "codexLinuxDefaultPresetOptions";
const LOCAL_DEFAULT_PATCH_MARKER = "codex-linux-model-picker-default-presets-local-default";
const LOCAL_COMPOSER_CONFIG_MARKER =
  "codex-linux-model-picker-default-presets-local-composer-config";
const LOCAL_COMPOSER_RESOLVER_MARKER =
  "codex-linux-model-picker-default-presets-local-composer-resolver";
const EXISTING_CHAT_OPTIMISTIC_MARKER =
  "codex-linux-model-picker-default-presets-existing-chat-optimistic-selection";
const EXISTING_CHAT_PRESET_IDS_KEY = "codexLinuxExistingChatDefaultPresetIds";
const IDENT = "[A-Za-z_$][\\w$]*";
const EFFORT_TO_THINKING_EFFORT = Object.freeze({
  none: "zero",
  low: "min",
  medium: "standard",
  high: "extended",
  xhigh: "xhigh",
  max: "max",
  ultra: "ultra",
});

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

const THINKING_EFFORT_TO_EFFORT = Object.freeze(
  Object.fromEntries(
    Object.entries(EFFORT_TO_THINKING_EFFORT).map(([effort, thinkingEffort]) => [
      thinkingEffort,
      effort,
    ]),
  ),
);

function warn(message, patchName) {
  console.warn(`WARN: ${message} - skipping ${patchName}`);
}

function own(object, key) {
  return object != null && Object.prototype.hasOwnProperty.call(object, key);
}

function configuredPresetInput(context = {}) {
  const settings = context?.feature?.settings;
  if (own(settings, "presets")) {
    return { raw: settings.presets, userConfigured: true };
  }
  return {
    raw: context?.feature?.manifest?.presets ?? [],
    userConfigured: false,
  };
}

function normalizePresets(context = {}) {
  const { raw, userConfigured } = configuredPresetInput(context);
  if (!Array.isArray(raw)) {
    throw new Error("model-picker-default-presets presets must be an array");
  }
  if (userConfigured && raw.length === 0) {
    throw new Error("model-picker-default-presets user presets must contain at least one entry");
  }

  const normalized = [];
  const pairs = new Set();
  let defaultCount = 0;
  for (const [index, entry] of raw.entries()) {
    if (entry == null || typeof entry !== "object" || Array.isArray(entry)) {
      throw new Error(`model-picker-default-presets presets[${index}] must be an object`);
    }
    const unknownKeys = Object.keys(entry).filter(
      (key) => !["model", "effort", "default"].includes(key),
    );
    if (unknownKeys.length > 0) {
      throw new Error(
        `model-picker-default-presets presets[${index}] contains unknown field '${unknownKeys[0]}'`,
      );
    }
    if (typeof entry.model !== "string" || entry.model.trim().length === 0) {
      throw new Error(`model-picker-default-presets presets[${index}].model must be a non-empty string`);
    }
    if (!own(EFFORT_TO_THINKING_EFFORT, entry.effort)) {
      throw new Error(
        `model-picker-default-presets presets[${index}].effort must be one of ${Object.keys(
          EFFORT_TO_THINKING_EFFORT,
        ).join(", ")}`,
      );
    }
    if (own(entry, "default") && typeof entry.default !== "boolean") {
      throw new Error(`model-picker-default-presets presets[${index}].default must be a boolean`);
    }

    const preset = {
      modelSlug: entry.model.trim(),
      thinkingEffort: EFFORT_TO_THINKING_EFFORT[entry.effort],
      isDefault: entry.default === true,
    };
    const pair = `${preset.modelSlug}\0${preset.thinkingEffort}`;
    if (pairs.has(pair)) {
      throw new Error(
        `model-picker-default-presets contains duplicate model/effort pair at presets[${index}]`,
      );
    }
    pairs.add(pair);
    defaultCount += preset.isDefault ? 1 : 0;
    normalized.push(preset);
  }

  if (normalized.length > 0 && defaultCount !== 1) {
    throw new Error("model-picker-default-presets presets must contain exactly one default entry");
  }
  return normalized;
}

function codexLinuxModelPickerDefaultPresets(catalog, configured) {
  if (configured.length === 0) {
    return catalog;
  }
  const options = [
    ...(catalog?.options ?? []),
    ...(catalog?.internalOptions ?? []),
    ...(catalog?.versionOptions?.flatMap((version) => version?.options ?? []) ?? []),
  ];
  const supported = configured.flatMap((preset) => {
    const option = options.find((candidate) => candidate?.slug === preset.modelSlug);
    return option == null
      ? []
      : [{ preset, option: { ...option, thinkingEffort: preset.thinkingEffort } }];
  });
  if (supported.length === 0) {
    return catalog;
  }
  const selectedDefault =
    supported.find(({ preset }) => preset.isDefault)?.preset ?? supported[0].preset;
  return {
    ...catalog,
    codexLinuxDefaultPresetOptions: supported.map(({ option }) => option),
    sliderSettings: supported.map(({ preset }) => ({
      modelSlug: preset.modelSlug,
      thinkingEffort: preset.thinkingEffort,
    })),
    defaultModelSlug: selectedDefault.modelSlug,
    defaultThinkingEffortByModelSlug: {
      ...catalog.defaultThinkingEffortByModelSlug,
      [selectedDefault.modelSlug]: selectedDefault.thinkingEffort,
    },
  };
}

function functionSections(source) {
  const sections = [];
  const pattern = /function(?: [A-Za-z_$][\w$]*)?\([^)]*\)\{/g;
  for (const match of source.matchAll(pattern)) {
    const open = match.index + match[0].length - 1;
    const close = findMatchingBrace(source, open);
    if (close !== -1) {
      sections.push({
        end: close + 1,
        source: source.slice(match.index, close + 1),
        start: match.index,
      });
    }
  }
  return sections;
}

// rspack chunks register `__webpack_modules__={id(e,t,n){...},...}`; minified
// helper names repeat across module factories, so related functions are looked
// up only inside the factory that owns a matched section.
function enclosingModuleFactory(source, index) {
  const registry = "__webpack_modules__={";
  const registryStart = source.indexOf(registry);
  if (registryStart < 0 || source.indexOf(registry, registryStart + 1) >= 0) return null;
  const entry = /(?:"[^"\\]*"|[\w$]+)(?:(?:\([^()]*\))|(?::(\()?function\([^()]*\)))\{/y;
  let cursor = registryStart + registry.length;
  while (cursor < source.length && source[cursor] !== "}") {
    entry.lastIndex = cursor;
    const match = entry.exec(source);
    if (match == null) return null;
    const open = cursor + match[0].length - 1;
    const close = findMatchingBrace(source, open);
    if (close < 0) return null;
    if (index > open && index < close) {
      return {
        bodyStart: open + 1,
        end: close + 1,
        source: source.slice(cursor, close + 1),
        start: cursor,
      };
    }
    cursor = close + 1;
    if (match[1] != null && source[cursor] === ")") cursor += 1;
    if (source[cursor] === ",") cursor += 1;
  }
  return null;
}

// Index of the body brace of a section that starts with a function header.
function functionBodyOpen(section) {
  const header = /^function(?: [A-Za-z_$][\w$]*)?\([^)]*\)\{/.exec(section);
  return header == null ? -1 : header[0].length - 1;
}

function uniqueFunctionWithMarkers(source, markers) {
  const matches = functionSections(source).filter((section) =>
    markers.every((marker) => section.source.includes(marker)),
  );
  const leafMatches = matches.filter((candidate) =>
    !matches.some((other) =>
      other !== candidate && other.start > candidate.start && other.end < candidate.end
    )
  );
  return leafMatches.length === 1 ? leafMatches[0] : null;
}

function catalogNormalizerSection(source) {
  return uniqueFunctionWithMarkers(source, [
    ".slider_settings.flatMap(",
    "defaultThinkingEffortByModelSlug",
    "defaultModelSlug",
    "workspaceModelPolicy",
  ]);
}

const CATALOG_OPTION_LIST_MARKERS = Object.freeze([
  "internalOptions??[]",
  "versionOptions?.flatMap(",
]);
const CATALOG_SELECTION_MARKERS = Object.freeze([
  "defaultThinkingEffortByModelSlug",
  ".thinkingEffort??null)===",
]);

// The selection resolver builds the flattened catalog option list inline; the
// patch target is the function that owns that option array.
function catalogSelectionResolverSection(source) {
  const inline = uniqueFunctionWithMarkers(source, [
    ...CATALOG_OPTION_LIST_MARKERS,
    ...CATALOG_SELECTION_MARKERS,
  ]);
  const optionList = uniqueFunctionWithMarkers(source, CATALOG_OPTION_LIST_MARKERS);
  return inline != null && optionList != null && optionList.start === inline.start
    ? inline
    : null;
}

// The flattened option array starts with the catalog's public options and
// includes its internal options.
function catalogOptionArrayStart(section, catalogParameter) {
  const head = `[...${catalogParameter}?.options??[]`;
  const start = section.indexOf(head);
  if (start < 0 || section.indexOf(head, start + 1) >= 0) {
    return -1;
  }
  const end = matchingSquareBracket(section, start);
  const internal = section.indexOf(`...${catalogParameter}?.internalOptions??[]`, start);
  return end > 0 && internal > start && internal < end ? start : -1;
}

function sectionsOverlap(left, right) {
  return left.start < right.end && right.start < left.end;
}

function matchingSquareBracket(source, openingIndex) {
  let depth = 0;
  for (let index = openingIndex; index < source.length; index += 1) {
    if (source[index] === "[") depth += 1;
    if (source[index] === "]") {
      depth -= 1;
      if (depth === 0) return index;
    }
  }
  return -1;
}

function stringLiteralEnd(source, openingIndex) {
  const quote = source[openingIndex];
  for (let index = openingIndex + 1; index < source.length; index += 1) {
    const character = source[index];
    if (character === "\\") {
      index += 1;
      continue;
    }
    if (character === quote) return index;
    if (quote === "`" && character === "$" && source[index + 1] === "{") {
      const closing = matchingCurlyBrace(source, index + 1);
      if (closing < 0) return -1;
      index = closing;
    }
  }
  return -1;
}

function matchingCurlyBrace(source, openingIndex) {
  let depth = 0;
  for (let index = openingIndex; index < source.length; index += 1) {
    const character = source[index];
    if (character === "'" || character === '"' || character === "`") {
      const closing = stringLiteralEnd(source, index);
      if (closing < 0) return -1;
      index = closing;
      continue;
    }
    if (character === "{") depth += 1;
    if (character === "}") {
      depth -= 1;
      if (depth === 0) return index;
    }
  }
  return -1;
}

function returnsObjectLiteralAt(section, objectIndex) {
  const preceding = section.slice(0, objectIndex).trimEnd();
  return preceding.endsWith("return") || preceding.endsWith(",");
}

// Upstream both nests object returns inside the catalog normalizer and returns
// the catalog through a comma expression, so no textual "return{" anchor is
// stable. The catalog object is the literal that closes the function body;
// wrapping anything else unbalances the bundle and blanks the renderer.
function catalogReturnObjectIndex(section, closingIndex) {
  if (closingIndex < 1) return -1;
  for (let index = closingIndex - 2; index >= 0; index -= 1) {
    if (section[index] !== "{") continue;
    if (matchingCurlyBrace(section, index) !== closingIndex - 1) continue;
    return returnsObjectLiteralAt(section, index) ? index : -1;
  }
  return -1;
}

function parsesStandalone(section) {
  try {
    new Function(section);
    return true;
  } catch {
    return false;
  }
}

// A patch that turns a parseable section into an unparseable one takes the
// whole renderer down with a blank window, so fail closed instead.
function keepsSectionParseable(original, patched) {
  return !parsesStandalone(original) || parsesStandalone(patched);
}

function catalogPatchContract(source) {
  const markerCount = source.split(CATALOG_PATCH_MARKER).length - 1;
  const presetOptionsCount = source.split(CATALOG_PRESET_OPTIONS_KEY).length - 1;
  const normalizer = catalogNormalizerSection(source);
  const found = catalogSelectionResolverSection(source);
  const resolver = found != null && normalizer != null && sectionsOverlap(normalizer, found)
    ? null
    : found;
  const modernNormalizer = normalizer != null &&
    normalizer.source.includes("serviceTiersByModelSlug") &&
    normalizer.source.includes("modelConfigBySlug");
  if (markerCount === 0 && presetOptionsCount === 0) {
    if (normalizer == null) return "drifted";
    return resolver != null ? "current" : modernNormalizer ? "current-modern" : "drifted";
  }
  if (
    markerCount === 2 &&
    presetOptionsCount === 2 &&
    normalizer != null &&
    resolver != null &&
    normalizer.source.includes(`${CATALOG_PATCH_MARKER}({`) &&
    resolver.source.includes(`?.${CATALOG_PRESET_OPTIONS_KEY}??[]`)
  ) {
    return "applied";
  }
  if (
    markerCount === 2 &&
    presetOptionsCount === 1 &&
    modernNormalizer &&
    resolver == null &&
    normalizer.source.includes(`${CATALOG_PATCH_MARKER}({`)
  ) {
    return "applied-modern";
  }
  return "mixed";
}

function catalogRuntimeHelper(presets) {
  return `${codexLinuxModelPickerDefaultPresets.toString()}const codexLinuxDefaultPresetsConfigured=${JSON.stringify(presets)};`;
}

function applyCatalogPatch(source, context = {}) {
  const presets = normalizePresets(context);
  if (typeof source !== "string") {
    warn("Asset source is not a string", "model picker Default catalog patch");
    return source;
  }

  const contract = catalogPatchContract(source);
  if (contract === "applied" || contract === "applied-modern") {
    return source;
  }
  if (contract !== "current" && contract !== "current-modern") {
    warn(
      "Could not find one coherent ChatGPT model catalog normalizer contract",
      "model picker Default catalog patch",
    );
    return source;
  }

  const normalizer = catalogNormalizerSection(source);
  const resolver = catalogSelectionResolverSection(source);
  const closingIndex = normalizer.source.lastIndexOf("}");
  const returnIndex = catalogReturnObjectIndex(normalizer.source, closingIndex);
  if (returnIndex < 0) {
    warn(
      "Could not locate the ChatGPT model catalog return object",
      "model picker Default catalog patch",
    );
    return source;
  }

  const resolverSignature = resolver == null ? null :
    /^function(?: [A-Za-z_$][\w$]*)?\(([A-Za-z_$][\w$]*)[,)]/u.exec(resolver.source);
  const resolverOptionsStart = resolverSignature == null ? -1 :
    catalogOptionArrayStart(resolver.source, resolverSignature[1]);
  const resolverOptionsEnd = resolverOptionsStart < 0 ? -1 :
    matchingSquareBracket(resolver.source, resolverOptionsStart);
  if (contract === "current" && (resolverOptionsStart < 0 || resolverOptionsEnd < 0)) {
    warn(
      "Could not locate the ChatGPT model selection option array",
      "model picker Default catalog patch",
    );
    return source;
  }

  const patchedNormalizer =
    normalizer.source.slice(0, returnIndex) +
    ` ${CATALOG_PATCH_MARKER}(` +
    normalizer.source.slice(returnIndex, closingIndex) +
    ",codexLinuxDefaultPresetsConfigured)" +
    normalizer.source.slice(closingIndex);
  const catalogParameter = resolverSignature?.[1];
  const patchedResolver = resolver == null ? null :
    resolver.source.slice(0, resolverOptionsEnd) +
    `,...${catalogParameter}?.${CATALOG_PRESET_OPTIONS_KEY}??[]` +
    resolver.source.slice(resolverOptionsEnd);
  if (
    !keepsSectionParseable(normalizer.source, patchedNormalizer) ||
    (resolver != null && !keepsSectionParseable(resolver.source, patchedResolver))
  ) {
    warn(
      "Patched ChatGPT model catalog section no longer parses",
      "model picker Default catalog patch",
    );
    return source;
  }

  const replacements = [
    { ...normalizer, source: patchedNormalizer },
    ...(resolver == null ? [] : [{ ...resolver, source: patchedResolver }]),
  ].sort((left, right) => right.start - left.start);
  let patchedSource = source;
  for (const replacement of replacements) {
    patchedSource =
      patchedSource.slice(0, replacement.start) +
      replacement.source +
      patchedSource.slice(replacement.end);
  }
  const normalizerFactory = resolver == null ? enclosingModuleFactory(source, normalizer.start) : null;
  if (resolver == null && normalizerFactory == null) {
    warn(
      "Could not resolve the ChatGPT model catalog rspack module",
      "model picker Default catalog patch",
    );
    return source;
  }
  const helperIndex = resolver == null
    ? normalizerFactory.bodyStart
    : Math.min(normalizer.start, resolver.start);
  patchedSource =
    patchedSource.slice(0, helperIndex) +
    catalogRuntimeHelper(presets) +
    patchedSource.slice(helperIndex);
  // Re-read the result so a mis-scanned section cannot ship a mixed bundle.
  if (!["applied", "applied-modern"].includes(catalogPatchContract(patchedSource))) {
    warn(
      "Patched ChatGPT model catalog contract is incomplete",
      "model picker Default catalog patch",
    );
    return source;
  }
  return patchedSource;
}

// The merged picker builds its Default option from the catalog slider settings
// alone whenever the catalog provides any; version options keep their own
// model list. The configured presets replace the catalog slider settings, so
// this owner must keep using them exclusively for Default.
function defaultOptionBuilderSection(source) {
  return uniqueFunctionWithMarkers(source, [
    "includeSyntheticDefault:",
    "paidModelFallbackEnabled:",
    ".sliderSettings?.length?",
    "defaultOption:",
  ]);
}

function upstreamDefaultSelectionContract(source) {
  const section = defaultOptionBuilderSection(source);
  const catalogParameter = new RegExp(`^function(?: ${IDENT})?\\((${IDENT}),\\{`, "u")
    .exec(section?.source ?? "")?.[1];
  if (catalogParameter == null) return "drifted";
  const catalog = escapeRegExp(catalogParameter);
  const sliderSettings = uniqueMatch(
    section.source,
    new RegExp(
      `(${IDENT})=${catalog}\\?\\.sliderSettings\\?\\.length\\?${catalog}\\.sliderSettings:${IDENT}\\(`,
      "gu",
    ),
  )?.[1];
  if (sliderSettings == null) return "drifted";
  const defaultOption = uniqueMatch(
    section.source,
    new RegExp(
      `defaultOption:${IDENT}\\|\\|${IDENT}\\?(${IDENT})\\(${catalog},${IDENT},` +
        `${escapeRegExp(sliderSettings)}\\):void 0`,
      "gu",
    ),
  );
  if (defaultOption == null) return "drifted";
  // The option builder lives in the same rspack module factory and must expose
  // its third argument as the power settings.
  const moduleFactory = enclosingModuleFactory(source, section.start);
  const builders = functionSections(moduleFactory?.source ?? "").filter((candidate) =>
    candidate.source.startsWith(`function ${defaultOption[1]}(`)
  );
  if (builders.length !== 1) return "drifted";
  const builder = new RegExp(
    `^function ${escapeRegExp(defaultOption[1])}\\(${IDENT},${IDENT},(${IDENT})\\)\\{`,
    "u",
  ).exec(builders[0].source);
  return builder != null && builders[0].source.endsWith(`powerSettings:${builder[1]}}}`)
    ? "current"
    : "drifted";
}

function upstreamDefaultSelectionAssetMatch(source, _assetName, context = {}) {
  return normalizePresets(context).length > 0 &&
    upstreamDefaultSelectionContract(source) === "current";
}

function uniqueMatch(source, pattern) {
  const matches = [...source.matchAll(pattern)];
  return matches.length === 1 ? matches[0] : null;
}

function localComposerResolverSection(source) {
  return uniqueFunctionWithMarkers(source, [
    "sliderModelsConfig:",
    "stripGptPrefix:",
    ".presets){",
  ]);
}

function localComposerSection(source) {
  const prefix = uniqueFunctionWithMarkers(source, [
    "sliderModelsConfig:",
    "modelsForPicker(",
    "setDefaultModelAndReasoningEffort:",
  ]);
  return prefix != null && prefix.source.includes("onSelectDefault:") ? prefix : null;
}

function localComposerResolverContract(source) {
  const markerCount = source.split(LOCAL_COMPOSER_RESOLVER_MARKER).length - 1;
  const section = localComposerResolverSection(source);
  if (markerCount === 0) {
    if (section == null) return "drifted";
    const configParameter = /sliderModelsConfig:([A-Za-z_$][\w$]*)/.exec(
      section.source,
    )?.[1];
    if (configParameter == null) return "drifted";
    const thresholds =
      section.source.match(/if\(([A-Za-z_$][\w$]*)\.length>=3\)return \1/gu) ?? [];
    const configLoopThresholds = section.source.match(
      new RegExp(
        `for\\(let [A-Za-z_$][\\w$]* of ${configParameter}\\.presets\\)\\{[\\s\\S]{0,2000}?if\\(([A-Za-z_$][\\w$]*)\\.length>=3\\)return \\1`,
        "gu",
      ),
    );
    return thresholds.length === 2 && configLoopThresholds?.length === 1
      ? "current"
      : "drifted";
  }
  if (
    markerCount === 1 &&
    section != null &&
    section.source.includes(`/*${LOCAL_COMPOSER_RESOLVER_MARKER}*/`) &&
    (section.source.match(/codexLinuxIsConfiguredDefaultPresets\?1:3/g) ?? []).length === 1
  ) {
    return "applied";
  }
  return "mixed";
}

function applyLocalComposerResolverPatch(source, context = {}) {
  const presets = normalizePresets(context);
  if (presets.length === 0) return source;
  const contract = localComposerResolverContract(source);
  if (contract === "applied") return source;
  if (contract !== "current") {
    warn(
      "Could not find one coherent local composer slider config resolver contract",
      "model picker Default local composer resolver patch",
    );
    return source;
  }
  const section = localComposerResolverSection(source);
  const configParameter = /sliderModelsConfig:([A-Za-z_$][\w$]*)/.exec(section.source)?.[1];
  if (configParameter == null) return source;
  let patchedSection = section.source.replace(
    new RegExp(
      `(for\\(let [A-Za-z_$][\\w$]* of ${configParameter}\\.presets\\)\\{)`,
      "u",
    ),
    `let codexLinuxIsConfiguredDefaultPresets=${configParameter}?.codexLinuxDefaultPresets===!0/*${LOCAL_COMPOSER_RESOLVER_MARKER}*/;$1`,
  );
  patchedSection = patchedSection.replace(
    new RegExp(
      `(for\\(let [A-Za-z_$][\\w$]* of ${configParameter}\\.presets\\)\\{[\\s\\S]{0,2000}?)if\\(([A-Za-z_$][\\w$]*)\\.length>=3\\)return \\2`,
      "u",
    ),
    "$1if($2.length>=(codexLinuxIsConfiguredDefaultPresets?1:3))return $2",
  );
  const patchedSource =
    source.slice(0, section.start) + patchedSection + source.slice(section.end);
  if (localComposerResolverContract(patchedSource) !== "applied") {
    warn(
      "Could not apply the complete local composer slider config resolver contract",
      "model picker Default local composer resolver patch",
    );
    return source;
  }
  return patchedSource;
}

function localComposerConfig(presets) {
  const configured = presets.map(({ modelSlug, thinkingEffort }) => ({
    model: modelSlug,
    reasoning_effort: THINKING_EFFORT_TO_EFFORT[thinkingEffort],
  }));
  const selectedDefault = presets.find(({ isDefault }) => isDefault);
  return {
    codexLinuxDefaultPresets: true,
    codexLinuxDefaultPresetIds: configured.map(
      ({ model, reasoning_effort: effort }) => `${model}:${effort}`,
    ),
    codexLinuxDefaultPresetId: `${selectedDefault.modelSlug}:${THINKING_EFFORT_TO_EFFORT[selectedDefault.thinkingEffort]}`,
    presets: [configured],
  };
}

function localComposerRuntime(config) {
  return (
    `/*${LOCAL_COMPOSER_CONFIG_MARKER}*/` +
    `const codexLinuxLocalDefaultPresetConfig=${JSON.stringify(config)},` +
    "codexLinuxLocalDefaultPresetIds=new Set(codexLinuxLocalDefaultPresetConfig.codexLinuxDefaultPresetIds);" +
    "function codexLinuxLocalDefaultPresetSelection(codexLinuxSelections){" +
    "let codexLinuxAvailable=codexLinuxSelections.filter(({id:codexLinuxId})=>codexLinuxLocalDefaultPresetIds.has(codexLinuxId));" +
    "return codexLinuxAvailable.find(({id:codexLinuxId})=>codexLinuxId===codexLinuxLocalDefaultPresetConfig.codexLinuxDefaultPresetId)??codexLinuxAvailable[0]??null}" +
    "function codexLinuxLocalDefaultPresetFallback(codexLinuxEnabled,codexLinuxSelections,codexLinuxUpstreamDefault){" +
    "return codexLinuxEnabled?codexLinuxLocalDefaultPresetSelection(codexLinuxSelections)?.id??codexLinuxUpstreamDefault:codexLinuxUpstreamDefault}"
  );
}

// The composer derives its Default fallback in one helper that both the
// Default menu entry and the selection checks call:
// `function tC(e=to){return eG.P(e,null==tt?void 0:\`${tt.model}:${tt.defaultReasoningEffort}\`)}`.
// The resolver is a direct or indirect module-member call.
const LOCAL_COMPOSER_RETURN_FALLBACK_PATTERN =
  /return ?((?:\(0,[A-Za-z_$][\w$]*\.[A-Za-z_$][\w$]*\))|(?:[A-Za-z_$][\w$]*\.[A-Za-z_$][\w$]*))\(([A-Za-z_$][\w$]*),null==([A-Za-z_$][\w$]*)\?void 0:`\$\{\3\.model\}:\$\{\3\.defaultReasoningEffort\}`\)/gu;
function localComposerFallbackCount(source) {
  return (source.match(LOCAL_COMPOSER_RETURN_FALLBACK_PATTERN) ?? []).length;
}
// The composer picks the slider config from one of two ChatGPT-gated sources.
const LOCAL_COMPOSER_CONFIG_PATTERN =
  /sliderModelsConfig:([A-Za-z_$][\w$]*\?[A-Za-z_$][\w$]*:[A-Za-z_$][\w$]*)(?=[,}])/gu;
// The composer hands its Default selection to the picker exactly once.
function localComposerSelectionCount(source) {
  return (source.match(/onSelectDefault:/gu) ?? []).length;
}

function localComposerConfigContract(source) {
  const markerCount = source.split(LOCAL_COMPOSER_CONFIG_MARKER).length - 1;
  const section = localComposerSection(source);
  if (markerCount === 0) {
    if (section == null) return "drifted";
    const configMatches = section.source.match(LOCAL_COMPOSER_CONFIG_PATTERN) ?? [];
    const fallbackMatches = localComposerFallbackCount(section.source);
    const selectionMatches = localComposerSelectionCount(section.source);
    return configMatches.length === 1 &&
      fallbackMatches === 1 &&
      selectionMatches === 1
      ? "current"
      : "drifted";
  }
  if (
    markerCount === 1 &&
    section != null &&
    section.source.includes(`/*${LOCAL_COMPOSER_CONFIG_MARKER}*/`) &&
    section.source.includes(":codexLinuxLocalDefaultPresetConfig") &&
    (section.source.match(/codexLinuxLocalDefaultPresetFallback\(/g) ?? []).length >= 2 &&
    (section.source.match(/codexLinuxLocalDefaultPresetSelection\(/g) ?? []).length >= 1 &&
    localComposerSelectionCount(section.source) === 1
  ) {
    return "applied";
  }
  return "mixed";
}

function modelSettingsStateSection(source) {
  return uniqueFunctionWithMarkers(source, [
    "persistAsDefault:",
    "async setModelAndReasoningEffortForNextTurn(",
    "No conversation available for next-turn model update",
  ]);
}

// The existing-chat next-turn handler builds one selection object and hands
// it to the shared pending-selection writer together with its write callback:
//   h={model:o,reasoningEffort:t,persistAsDefault:l,…},v=N.H(eO,tv,h,()=>tq(h),
//   e||null!=h.unsentThreadSettings?"immediate":"debounced")
// The writer module clears the optimistic selection after every write unless
// the selection is marked (see the queued optimistic-selection patch).
function modelSettingsOptimisticTarget(section) {
  const source = section?.source ?? "";
  const id = "[A-Za-z_$][\\w$]*";
  const call = `(?:\\(0,${id}\\.${id}\\)|${id}\\.${id})`;
  const selections = [...source.matchAll(new RegExp(
    `(?<selection>${id})=\\{pickerTurnId:[^,{}]{1,120},model:(?<model>${id}),reasoningEffort:(?<effort>${id}),persistAsDefault:(?<persist>${id})` +
      `(?<patched>,codexLinuxKeepOptimisticSelection:[^{}]{1,300}?/\\*${escapeRegExp(EXISTING_CHAT_OPTIMISTIC_MARKER)}\\*/)?` +
      `,onThreadModelApplied:`,
    "gu",
  ))];
  if (selections.length !== 1) return null;
  const selection = selections[0];
  const open = selection.index + selection.groups.selection.length + 1;
  const close = matchingCurlyBrace(source, open);
  if (close < 0) return null;
  const { selection: name } = selection.groups;
  const route = new RegExp(
    `^,(?<result>${id})=${call}\\((?<store>${id}),(?<target>${id}),${escapeRegExp(name)},` +
      `\\(\\)=>(?<writer>${id})\\(${escapeRegExp(name)}(?:,[^(){}]{1,100})?\\),[^;{}]{1,200}?"immediate":"debounced"\\)`,
    "u",
  ).exec(source.slice(close + 1));
  if (route == null) return null;
  // The memo helper anchors on the full selection statement.
  const statement = source.slice(selection.index, close + 1 + route[0].length);
  return {
    selection: Object.assign([statement], { index: selection.index, groups: { ...selection.groups, ...route.groups } }),
  };
}

// This compiler memo array is local to the hook and sized by its useMemoCache
// call. Prove the used boundary and the selected closure's corresponding
// compare/store pairs before adding an auth dependency in a new slot.
function selectionMemoTarget(section, selection, auth, patched = false) {
  const source = section.source;
  const id = "[A-Za-z_$][\\w$]*";
  const firstStatementEnd = source.indexOf(";");
  const bodyStart = source.indexOf("{") + 1;
  const declarations = patched && source.slice(bodyStart).startsWith(`const ${EXISTING_CHAT_PRESET_IDS_KEY}=new Set(`)
    ? source.slice(firstStatementEnd + 1, source.indexOf(";", firstStatementEnd + 1))
    : source.slice(bodyStart, firstStatementEnd);
  const caches = [...declarations.matchAll(new RegExp(
    `(?<cache>${id})=(?:\\(0,${id}\\.c\\)|${id}\\.c)\\((?<size>\\d+)\\)`, "g",
  ))];
  if (caches.length !== 1) return null;
  const { cache, size } = caches[0].groups;
  const cachePattern = escapeRegExp(cache);
  const slots = [...source.matchAll(new RegExp(`${cachePattern}\\[([^\\]]+)\\]`, "g"))]
    .map((match) => /^\d+$/.test(match[1]) ? Number(match[1]) : NaN);
  if (Math.max(...slots) !== Number(size) - 1) return null;
  const slot = `${cachePattern}\\[\\d+\\]`;
  const dependency = `${id}(?:\\?\\.${id})?`;
  const prefix = source.slice(0, selection.index);
  const conditions = [...prefix.matchAll(new RegExp(
    `(?<checks>${slot}!==${dependency}(?:\\|\\|${slot}!==${dependency})*)` +
    `\\?\\((?<fn>${id})=async function\\([^)]*\\)\\{`, "g",
  ))];
  const condition = conditions.at(-1);
  if (condition == null) return null;
  const { checks, fn } = condition.groups;
  const suffix = source.slice(selection.index + selection[0].length);
  const stores = [...suffix.matchAll(new RegExp(
    `\\},(?<values>${slot}=${dependency}(?:,${slot}=${dependency})*),` +
    `(?<result>${slot})=${escapeRegExp(fn)}\\):${escapeRegExp(fn)}=\\k<result>;`, "g",
  ))];
  if (stores.length !== 1) return null;
  const { values, result } = stores[0].groups;
  if (values !== checks.replaceAll("!==", "=").replaceAll("||", ",")) return null;
  if (patched) {
    const current = Number(size) - 1;
    const tracked = `${cache}[${current}]`;
    return checks.endsWith(`||${tracked}!==${auth}`) &&
      values.endsWith(`,${tracked}=${auth}`) &&
      slots.filter((index) => index === current).length === 2 &&
      Math.max(...slots.filter((index) => index !== current)) === current - 1
      ? { tracked }
      : null;
  }
  if (checks.split("||").some((check) => check.endsWith(`!==${auth}`))) return null;
  const extra = `${cache}[${size}]`;
  return { initializer: caches[0][0], adjustedInitializer: caches[0][0].replace(`(${size})`, `(${Number(size) + 1})`),
    checks, checkedAuth: `${checks}||${extra}!==${auth}`,
    values: `${values},${result}=`, storedAuth: `${values},${extra}=${auth},${result}=` };
}

const QUEUED_CLEANUP_MARKER = "/*codex-linux-model-picker-default-presets-queued-optimistic-cleanup*/";

// Every next-turn settings write, immediate or debounced, runs through one
// scoped writer in the pending-selection module:
//   async function a({selection:e,result:n,target:r,write:l}){…;t.set(i,r,e);
//   try{return await l()}finally{t.get(i,r)===e&&t.set(i,r,null),
//   t.get(o,r)===e&&t.set(o,r,null)}}
// `i` tracks the in-flight write; `o` is the optimistic selection that the
// dispatcher (`t.set(o,e.target,e.selection)`) publishes to the composer.
// The patch keeps only `o` after a successful write of a marked selection.
function queuedOptimisticWriterPattern(patched) {
  const id = "[A-Za-z_$][\\w$]*";
  const body = patched
    ? `let codexLinuxWritten=!1;try\\{return codexLinuxWritten=await \\k<write>\\(\\)\\}finally\\{`
    : `try\\{return await \\k<write>\\(\\)\\}finally\\{`;
  const guard = patched
    ? `\\(codexLinuxWritten!==!0\\|\\|\\k<sel>\\?\\.codexLinuxKeepOptimisticSelection!==!0\\)&&`
    : "";
  const marker = patched ? escapeRegExp(QUEUED_CLEANUP_MARKER) : "";
  return new RegExp(
    `async function (?<writer>${id})\\(\\{selection:(?<sel>${id}),result:${id},target:(?<target>${id}),write:(?<write>${id})\\}\\)\\{` +
      `[^{};]{0,300}?(?<store>${id})\\.set\\((?<active>${id}),\\k<target>,\\k<sel>\\);(?<body>${body})` +
      `\\k<store>\\.get\\(\\k<active>,\\k<target>\\)===\\k<sel>&&\\k<store>\\.set\\(\\k<active>,\\k<target>,null\\),` +
      `${guard}(?<cleanup>\\k<store>\\.get\\((?<pending>${id}),\\k<target>\\)===\\k<sel>&&\\k<store>\\.set\\(\\k<pending>,\\k<target>,null\\))${marker}\\}\\}`,
    "gu",
  );
}

// Bind the writer to its own rspack module: the same scoped store publishes the
// optimistic selection atom through the dispatcher, and the module exports the
// immediate/debounced enqueue wrapper.
function ownsQueuedOptimisticCleanup(source, match) {
  const id = "[A-Za-z_$][\\w$]*";
  const { active, pending, store } = match.groups;
  if (active === pending) return false;
  const factory = enclosingModuleFactory(source, match.index);
  if (factory == null || factory.end < match.index + match[0].length) return false;
  const publish = new RegExp(
    `(?<![\\w$.])${escapeRegExp(store)}\\.set\\(${escapeRegExp(pending)},(${id})\\.target,\\1\\.selection\\)`,
    "gu",
  );
  const wrapper = new RegExp(
    `\\(\\{result:${id},selection:${id},target:${id},write:${id}\\},"immediate"===${id}\\)`,
    "gu",
  );
  return (factory.source.match(publish) ?? []).length === 1 &&
    (factory.source.match(wrapper) ?? []).length === 1;
}

function queuedOptimisticCleanup(source, patched = false) {
  const matches = [...source.matchAll(queuedOptimisticWriterPattern(patched))];
  return matches.length === 1 && ownsQueuedOptimisticCleanup(source, matches[0]) ? matches[0] : null;
}

function applyQueuedOptimisticCleanupPatch(source, context = {}) {
  if (normalizePresets(context).length === 0) return source;
  const markerCount = source.split(QUEUED_CLEANUP_MARKER).length - 1;
  const match = queuedOptimisticCleanup(source);
  if (markerCount === 1 && match == null && queuedOptimisticCleanup(source, true) != null) return source;
  if (markerCount !== 0 || match == null) {
    warn("Could not find one coherent queued optimistic model-selection cleanup",
      "model picker Default queued selection patch");
    return source;
  }
  const { sel, body, cleanup } = match.groups;
  const replaced = match[0]
    .replace(body, `let codexLinuxWritten=!1;${body.replace("return await", "return codexLinuxWritten=await")}`)
    .replace(cleanup,
      `(codexLinuxWritten!==!0||${sel}?.codexLinuxKeepOptimisticSelection!==!0)&&${cleanup}${QUEUED_CLEANUP_MARKER}`);
  return source.slice(0, match.index) + replaced + source.slice(match.index + match[0].length);
}

// The hook reads the host auth method once, either directly
// (`ez=(0,h.tn)(eV)?.authMethod??null`) or through the host auth state
// (`eZ=v.t(eQ),eX=eZ?.authMethod??null`), and derives the ChatGPT flag from it
// (`to="chatgpt"===eX`).
function chatGptAuthVariable(section) {
  const source = section?.source ?? "";
  const id = "[A-Za-z_$][\\w$]*";
  const call = `(?:\\(0,${id}\\.${id}\\)|${id}\\.${id})`;
  const matches = [
    ...source.matchAll(/([A-Za-z_$][\w$]*)="chatgpt"===([A-Za-z_$][\w$]*)(?=[,;])/gu),
  ];
  if (matches.length !== 1) return null;
  const authMethod = escapeRegExp(matches[0][2]);
  const owners = [...source.matchAll(new RegExp(
    `(?:[,;]|let )${authMethod}=(?:${call}\\(${id}\\)|(?<state>${id}))\\?\\.authMethod\\?\\?null[,;]`,
    "gu",
  ))];
  if (owners.length !== 1) return null;
  const state = owners[0].groups.state;
  if (state != null) {
    const states = source.match(new RegExp(
      `(?:[,;]|let )${escapeRegExp(state)}=${call}\\(${id}\\)[,;]`, "gu",
    )) ?? [];
    if (states.length !== 1) return null;
  }
  return matches[0][1];
}

function existingChatPresetRuntime(presets) {
  const ids = new Set();
  for (const { modelSlug, thinkingEffort } of presets) {
    ids.add(`${modelSlug}:${THINKING_EFFORT_TO_EFFORT[thinkingEffort]}`);
    ids.add(`${modelSlug}:${thinkingEffort}`);
  }
  return `${existingChatPresetRuntime.prefix}${JSON.stringify([...ids])});`;
}
existingChatPresetRuntime.prefix = `const ${EXISTING_CHAT_PRESET_IDS_KEY}=new Set(`;

function existingChatSelectionMarker(auth, groups) {
  return `,codexLinuxKeepOptimisticSelection:${auth}&&${groups.target}[0]==="conversation"&&` +
    `${EXISTING_CHAT_PRESET_IDS_KEY}.has(${groups.model}+":"+${groups.effort})/*${EXISTING_CHAT_OPTIMISTIC_MARKER}*/`;
}

function existingChatPatchedMemoIsCoherent(section) {
  const auth = chatGptAuthVariable(section);
  const target = modelSettingsOptimisticTarget(section);
  if (auth == null || target == null) return false;
  const { groups } = target.selection;
  return groups.patched === existingChatSelectionMarker(auth, groups) &&
    section.source.startsWith(`{${existingChatPresetRuntime.prefix}`, section.source.indexOf("{")) &&
    selectionMemoTarget(section, target.selection, auth, true) != null;
}

function existingChatOptimisticContract(source) {
  const markerCount = source.split(EXISTING_CHAT_OPTIMISTIC_MARKER).length - 1;
  const presetIdsCount = source.split(EXISTING_CHAT_PRESET_IDS_KEY).length - 1;
  const modelState = modelSettingsStateSection(source);
  if (markerCount === 0 && presetIdsCount === 0) {
    if (modelState == null) return "drifted";
    const target = modelSettingsOptimisticTarget(modelState);
    const auth = chatGptAuthVariable(modelState);
    return target != null && target.selection.groups.patched == null && auth != null &&
      selectionMemoTarget(modelState, target.selection, auth) != null
      ? "current"
      : "drifted";
  }
  if (
    markerCount === 1 &&
    presetIdsCount === 2 &&
    modelState != null &&
    existingChatPatchedMemoIsCoherent(modelState)
  ) {
    return "applied";
  }
  return "mixed";
}

function applyExistingChatOptimisticPatch(source, context = {}) {
  const presets = normalizePresets(context);
  if (presets.length === 0) return source;
  const contract = existingChatOptimisticContract(source);
  if (contract === "applied") return source;
  if (contract !== "current") {
    warn(
      "Could not find one coherent existing-chat optimistic model-selection contract",
      "model picker Default existing-chat selection patch",
    );
    return source;
  }

  const modelState = modelSettingsStateSection(source);
  const optimisticTarget = modelSettingsOptimisticTarget(modelState);
  const chatGptAuth = chatGptAuthVariable(modelState);
  const memo = selectionMemoTarget(modelState, optimisticTarget.selection, chatGptAuth);
  const { groups: selection } = optimisticTarget.selection;
  const statement = optimisticTarget.selection[0];
  const persist = `persistAsDefault:${selection.persist}`;
  let patchedModelState = modelState.source.replace(
    statement,
    () => statement.replace(persist, () => `${persist}${existingChatSelectionMarker(chatGptAuth, selection)}`),
  );
  patchedModelState = patchedModelState.replace(memo.initializer, () => memo.adjustedInitializer)
    .replace(memo.checks, () => memo.checkedAuth)
    .replace(memo.values, () => memo.storedAuth);
  patchedModelState = patchedModelState.replace("{", () => `{${existingChatPresetRuntime(presets)}`);
  const patchedSource =
    source.slice(0, modelState.start) +
    patchedModelState +
    source.slice(modelState.end);
  if (existingChatOptimisticContract(patchedSource) !== "applied") {
    warn(
      "Could not apply the complete existing-chat optimistic model-selection contract",
      "model picker Default existing-chat selection patch",
    );
    return source;
  }
  return patchedSource;
}

function applyLocalComposerConfigPatch(source, context = {}) {
  const presets = normalizePresets(context);
  if (presets.length === 0) return source;
  const contract = localComposerConfigContract(source);
  if (contract === "applied") return source;
  if (contract !== "current") {
    warn(
      "Could not find one coherent local composer model picker contract",
      "model picker Default local composer config patch",
    );
    return source;
  }
  const section = localComposerSection(source);
  const configMatches = [...section.source.matchAll(LOCAL_COMPOSER_CONFIG_PATTERN)];
  const configMatch = configMatches.length === 1 ? configMatches[0] : null;
  const fallbackMatches = localComposerFallbackCount(section.source);
  const selectionMatches = localComposerSelectionCount(section.source);
  if (configMatch == null || fallbackMatches !== 1 || selectionMatches !== 1) {
    return source;
  }
  const configExpression = `(${configMatch[1]})`;
  let patchedSection = section.source.replace(
    configMatch[0],
    () =>
      `sliderModelsConfig:${configExpression}==null?${configExpression}:codexLinuxLocalDefaultPresetConfig`,
  );
  patchedSection = patchedSection.replace(
    LOCAL_COMPOSER_RETURN_FALLBACK_PATTERN,
    (_match, resolver, selections, upstreamDefault) =>
      `return ${resolver}(${selections},codexLinuxLocalDefaultPresetFallback(` +
      `${configExpression}!=null,${selections},null==${upstreamDefault}?void 0:` +
      `\`\${${upstreamDefault}.model}:\${${upstreamDefault}.defaultReasoningEffort}\`))`,
  );
  // The composer destructures its props in the parameter list, so the runtime
  // goes after the body brace rather than the first brace of the section.
  const bodyOpen = functionBodyOpen(patchedSection);
  if (bodyOpen < 0) return source;
  patchedSection = patchedSection.slice(0, bodyOpen + 1) +
    localComposerRuntime(localComposerConfig(presets)) + patchedSection.slice(bodyOpen + 1);
  const patchedSource =
    source.slice(0, section.start) +
    patchedSection +
    source.slice(section.end);
  if (localComposerConfigContract(patchedSource) !== "applied") {
    warn(
      "Could not apply the complete local composer model picker contract",
      "model picker Default local composer config patch",
    );
    return source;
  }
  return patchedSource;
}

function catalogAssetMatch(source) {
  return catalogPatchContract(source) !== "drifted";
}

const descriptors = [
  {
    id: "model-picker-default-presets-upstream-default-selection",
    phase: "webview-asset",
    order: 20_797,
    ciPolicy: "optional",
    assetNeedles: ["includeSyntheticDefault:", "paidModelFallbackEnabled:", ".sliderSettings?.length?"],
    enabled: (context = {}) => normalizePresets(context).length > 0,
    assetMatch: upstreamDefaultSelectionAssetMatch,
    missingDescription: "upstream merged model picker Default-selection bundle",
    skipDescription: "model picker upstream Default-selection compatibility audit",
    apply: (source) => source,
  },
  {
    id: "model-picker-default-presets-catalog",
    phase: "webview-asset",
    order: 20_798,
    ciPolicy: "optional",
    assetNeedles: [".slider_settings.flatMap(", "workspaceModelPolicy"],
    assetMatch: catalogAssetMatch,
    missingDescription: "ChatGPT model catalog normalizer bundle",
    skipDescription: "model picker Default catalog patch",
    enabled: (context = {}) => {
      normalizePresets(context);
      return true;
    },
    apply: applyCatalogPatch,
  },
  {
    id: "model-picker-default-presets-local-composer-resolver",
    phase: "webview-asset",
    order: 20_800,
    ciPolicy: "optional",
    assetNeedles: ["sliderModelsConfig:", "stripGptPrefix:", ".presets){", "powerSettingIndex:"],
    enabled: (context = {}) => normalizePresets(context).length > 0,
    // rspack inlines the resolver module into every composer surface chunk;
    // each copy is patched and any drifted copy warns.
    missingDescription: "local composer slider config resolver bundle",
    skipDescription: "model picker Default local composer resolver patch",
    apply: applyLocalComposerResolverPatch,
  },
  {
    id: "model-picker-default-presets-existing-chat-optimistic-selection",
    phase: "webview-asset",
    order: 20_801,
    ciPolicy: "optional",
    assetNeedles: [
      "No conversation available for next-turn model update",
      "async setModelAndReasoningEffortForNextTurn(",
      "persistAsDefault:",
    ],
    enabled: (context = {}) => normalizePresets(context).length > 0,
    missingDescription: "existing-chat model settings state bundle",
    skipDescription: "model picker Default existing-chat selection patch",
    apply: applyExistingChatOptimisticPatch,
  },
  {
    id: "model-picker-default-presets-queued-optimistic-selection",
    phase: "webview-asset",
    order: 20_801,
    ciPolicy: "optional",
    assetNeedles: ["speedChange?.resolve(", ",result:", ",target:", ",write:", "finally{", '"immediate"==='],
    enabled: (context = {}) => normalizePresets(context).length > 0,
    missingDescription: "queued optimistic model settings writer",
    skipDescription: "model picker Default queued selection patch",
    apply: applyQueuedOptimisticCleanupPatch,
  },
  {
    id: "model-picker-default-presets-local-composer-config",
    phase: "webview-asset",
    order: 20_802,
    ciPolicy: "optional",
    assetNeedles: [
      "composer.mode.local.model.custom",
      "sliderModelsConfig:",
      "setDefaultModelAndReasoningEffort",
      "modelsForPicker(",
    ],
    enabled: (context = {}) => normalizePresets(context).length > 0,
    assetMatch: (source) => localComposerConfigContract(source) !== "drifted",
    missingDescription: "local composer model picker bundle",
    skipDescription: "model picker Default local composer config patch",
    apply: applyLocalComposerConfigPatch,
  },
];

module.exports = {
  CATALOG_PATCH_MARKER,
  CATALOG_PRESET_OPTIONS_KEY,
  EFFORT_TO_THINKING_EFFORT,
  EXISTING_CHAT_OPTIMISTIC_MARKER,
  LOCAL_COMPOSER_CONFIG_MARKER,
  LOCAL_COMPOSER_RESOLVER_MARKER,
  LOCAL_DEFAULT_PATCH_MARKER,
  THINKING_EFFORT_TO_EFFORT,
  applyCatalogPatch,
  applyExistingChatOptimisticPatch,
  applyLocalComposerConfigPatch,
  applyLocalComposerResolverPatch,
  catalogAssetMatch,
  catalogPatchContract,
  codexLinuxModelPickerDefaultPresets,
  descriptors,
  normalizePresets,
  existingChatOptimisticContract,
  localComposerConfig,
  localComposerConfigContract,
  localComposerResolverContract,
  upstreamDefaultSelectionAssetMatch,
  upstreamDefaultSelectionContract,
};
