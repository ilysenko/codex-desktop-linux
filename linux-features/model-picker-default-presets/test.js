#!/usr/bin/env node
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const { loadLinuxFeaturePatchDescriptors } = require("../../scripts/lib/linux-features.js");
const { javascriptSourceParses } = require("../../scripts/patches/lib/javascript-syntax.js");
const { patchExtractedApp } = require("../../scripts/patches/runner.js");
const {
  CATALOG_PATCH_MARKER,
  CATALOG_PRESET_OPTIONS_KEY,
  EFFORT_TO_THINKING_EFFORT,
  EXISTING_CHAT_OPTIMISTIC_MARKER,
  LOCAL_DEFAULT_PATCH_MARKER,
  LOCAL_COMPOSER_CONFIG_MARKER,
  LOCAL_COMPOSER_RESOLVER_MARKER,
  SLIDER_PATCH_MARKER,
  applyCatalogPatch,
  applyExistingChatOptimisticPatch,
  applyLocalComposerConfigPatch,
  applyLocalComposerResolverPatch,
  applySliderMinimumPatch,
  catalogAssetMatch,
  catalogPatchContract,
  codexLinuxModelPickerDefaultPresets,
  existingChatOptimisticContract,
  normalizePresets,
  localComposerConfigContract,
  localComposerResolverContract,
  sliderAssetMatch,
  sliderPatchContract,
  upstreamDefaultSelectionAssetMatch,
  upstreamDefaultSelectionContract,
  upstreamResetEffectAssetMatch,
  upstreamResetEffectContract,
} = require("./patch.js");

function context(presets) {
  return {
    feature: {
      manifest: { presets: [] },
      settings: { presets },
    },
  };
}

function catalogFixture(name = "FOr") {
  return [
    `function ${name}(e){`,
    "let d=e.slider_settings.flatMap(e=>e),",
    "f=e.defaultThinkingEffortByModelSlug,p=e.defaultModelSlug,S=[],",
    "w=(e.internalOptions??[]).flatMap(e=>null==e.thinkingEfforts?[e]:",
    "e.thinkingEfforts.map(t=>{let n=t.label;return{slug:e.slug,thinkingEffort:t.effort,title:n}}));",
    'return S.length>0&&S.push("fast"),{categories:e.categories,modelConfigBySlug:e.modelConfigBySlug,',
    "defaultThinkingEffortByModelSlug:f,defaultModelSlug:p,",
    "internalOptions:w,options:e.options.map(e=>{let t=e;return{...t}}),sliderSettings:d,",
    "versionOptions:e.versionOptions,workspaceModelPolicy:e.workspaceModelPolicy}}",
    "function ZL(e,t){let n=[...e?.options??[],...e?.internalOptions??[],",
    "...e?.versionOptions?.flatMap(e=>e.options)??[]],",
    "r=t.thinkingEffort??e?.defaultThinkingEffortByModelSlug?.[t.slug]??null,",
    "i=n.find(e=>e.slug===t.slug&&(e.thinkingEffort??null)===r);",
    "return null!=i||null!=t.thinkingEffort?i:n.find(e=>e.slug===t.slug)}",
    "function Next(){}",
  ].join("");
}

// Regex literals with quotes and braces around the catalog functions, as in
// the 26.1027.51404 bundle where a quote-only scanner corrupted the asset.
function regexWrappedCatalogFixture(fixture = catalogFixture()) {
  return [
    "const t=e=>e;",
    "function yT(e){let n=e.trim();",
    "n=n.replace(/^[`\"'\\u201c\\u201d\\u2018\\u2019]+|[`\"'\\u201c\\u201d\\u2018\\u2019]+$/g,``);",
    "return n}",
    'function isQuote(e){return"\\""===e}',
    fixture,
    "function Pan(){return(Pan=t((()=>{Nan=/[\\t\\n!-,./:-@[-`\\f{-}$\\x80-\\uFFFF]/g})))()}",
    "var Nan;export{Pan,isQuote,yT};",
  ].join("");
}

// rspack registers each module factory in one `__webpack_modules__` object.
function rspackChunk(modules) {
  return [
    "export const __rspack_esm_id=1;export const __rspack_esm_ids=[1];",
    "export const __webpack_modules__={",
    Object.entries(modules).map(([id, body]) => `${id}(e,t,n){${body}}`).join(","),
    "};",
  ].join("");
}

// Evaluates one factory of an rspack chunk fixture and returns its exports.
function rspackModuleExports(source, id, globals = {}) {
  const modules = vm.runInNewContext(
    `${source.replaceAll("export const ", "const ")};__webpack_modules__`,
    globals,
  );
  const exports = {};
  const require = () => ({});
  require.n = (module) => () => module;
  require.d = (target, definitions) => {
    for (const [name, getter] of Object.entries(definitions)) {
      Object.defineProperty(target, name, { enumerable: true, get: getter });
    }
  };
  modules[id]({}, exports, require);
  return exports;
}

function defaultOptionBuilderModule(name = "o") {
  return [
    `function ${name}(e,{isTppConversation:t=!1,includeSyntheticDefault:n=!1,paidModelFallbackEnabled:r=!1}){`,
    "let i=e?.versionOptions?.find(({slugs:t,options:n})=>t.includes(e.defaultModelSlug)&&n.length>0)?.options??e?.options??[],",
    "s=e?.sliderSettings?.length?e.sliderSettings:d(i,t);",
    "return{defaultOption:n||r?c(e,i,s):void 0,",
    "versionOptions:e?.versionOptions?.map(n=>({...r?c(e,n.options,s):l(e,n.options,{isTppConversation:t}),version:n}))??[]}}",
    "function l(e,t,{isTppConversation:n=!1}={}){",
    "let r=e?.sliderSettings?.filter(({modelSlug:e})=>t.some(({slug:t})=>t===e))??[];",
    "return c(e,t,[...d(t,n),...r])}",
    "function d(e,t){return e.flatMap(({slug:e,thinkingEffort:n})=>t&&null==n?[]:[{modelSlug:e,thinkingEffort:n??null}])}",
    "function c(e,t,n){let r=n.flatMap(({modelSlug:n,thinkingEffort:r})=>t.find(e=>e.slug===n&&(e.thinkingEffort??null)===r)??[]);",
    "return{options:[...t,...r],powerSettings:n}}",
    `n.d(t,{nX:()=>${name}})`,
  ].join("");
}

function defaultOptionBuilderFixture(module = defaultOptionBuilderModule()) {
  return rspackChunk({
    // Another factory reuses the minified builder name for unrelated code.
    Aaaa: 'function c(e,t,n){return"unrelated"}n.d(t,{c:()=>c})',
    TuVM: module,
  });
}

function upstreamResetEffectFixture(name = "ResetPowerPicker", memoized = false) {
  const effect =
    "E=()=>{if(!i){if(!C){b.current=null;return}null!=x&&null!=S&&b.current!==S&&(b.current=S,T(x))}}";
  return [
    `function ${name}(e){`,
    "let{canRenderPowerPickerSurface:n,fallbackPowerSelection:r,isModelSettingsLoading:i,menuView:a,onReset:o,powerSelectionsWithXHigh:s,resetContextKey:c,selectedPowerSelectionWithXHigh:l,showXHighInSimplePicker:u}=e,",
    "h=n&&s.length>0,v=(0,Picker.resolveFallback)({canInitializePowerPicker:h,fallbackPowerSelection:r,menuView:a,selectedPowerSelection:l,showXHighInSimplePicker:u});",
    'let y=v,b=(0,React.useRef)(null),x=y?.id??null,S=null==x?null:`${c}:${x}`,C=!u&&h&&"simple"===a,w;',
    "w=e=>{y?.id===e&&o(y)};let T=(0,React.useEffectEvent)(w),E;",
    memoized
      ? `cache[0]!==C||cache[4]!==i?(${effect},cache[0]=C,cache[4]=i,cache[1]=E):E=cache[1];`
      : `${effect};`,
    memoized
      ? "let D;return cache[2]!==C?(D=[x,S,C,i],cache[2]=C,cache[3]=D):D=cache[3],(0,React.useEffect)(E,D),s}"
      : "let D=[x,S,C,i];return(0,React.useEffect)(E,D),s}",
    "function Next(){}",
  ].join("");
}

function sliderFixture(name = "Wkr") {
  return [
    `function ${name}(e){`,
    "let powerSelectionsWithXHigh=e,fallbackPowerSelection=e,",
    "show_xhigh_in_simple_picker=true,canInitializePowerPicker=true;",
    "if(powerSelectionsWithXHigh.length>=3)return powerSelectionsWithXHigh;",
    "return fallbackPowerSelection.length>=3?fallbackPowerSelection:[]}",
    "function Next(){}",
  ].join("");
}

function localComposerResolverFixture(name = "LocalPower") {
  return [
    `function ${name}(e,{removeXHigh:t=false,sliderModelsConfig:n,stripGptPrefix:r=true}={}){`,
    "if(n!=null){let i=MapModels(e,{stripGptPrefix:r});for(let a of n.presets){",
    'let n=a.filter(({reasoning_effort:e})=>!t||"xhigh"!==e).flatMap(({model:e,reasoning_effort:t})=>{let n=i.find(n=>n.model===e&&n.reasoningEffort===t);return null==n?[]:[n]}),o=unique(resolve(n,e,r),({id:e})=>e);',
    "if(o.length>=3)return o}}let i=fallbackA(e);if(i.length>=3)return i;",
    "let a=fallbackB(e);return a.length>=3?a:[]}",
    "function Next(){}",
  ].join("");
}

function localComposerFixture(name = "LocalComposer") {
  return [
    `function ${name}(available,serverConfig,conversationId,manualSelection){`,
    "let host={hostId:`local`,cwd:`/repo`},hostId=host.hostId;",
    "modelsForPicker(available);let{setDefaultModelAndReasoningEffort:setDefault}=selection,draftSelection=null;",
    "let He=available.find(Wqr),Ue=Power(available,{includeUltraInSlider:true,sliderModelsConfig:hosted?hostedConfig:serverConfig,stripGptPrefix:true}),",
    "Ge=Ue,Ke=(0,Picker.zae)(Ge,null==He?void 0:`${He.model}:${He.defaultReasoningEffort}`);",
    "picker({resetContextKey:JSON.stringify([conversationId,hostId,host.cwd])});",
    "composer.mode.local.model.custom;async function choose(e,t){let n=normalize(e);await (null==draftSelection?select(n,t):draftSelection.setModelAndReasoningEffort(n,t))}",
    "function normalize(e){return e}let selected=manualSelection?choose(`gpt-5.6-sol`,`high`):null;",
    "let reset=(0,Picker.zae)(Ue,null==He?void 0:`${He.model}:${He.defaultReasoningEffort}`);",
    "render({onSelectDefault:reset});",
    "return{powerSelections:Ue,fallback:Ke,reset,selected}}",
    "function Next(){}",
  ].join("");
}

function existingChatStateFixture(stateName = "q8a") {
  return [
    `function ${stateName}(e,t,n,memo=[]){`,
    'let C={c:()=>memo},slot=(0,C.c)(2),store=e,host={authMethod:t??"chatgpt"},H={tn:e=>e},authMethod=(0,H.tn)(host)?.authMethod??null,isChatGptAuth="chatgpt"===authMethod,',
    'target=n??["conversation","thread"],',
    'error=Error("No conversation available for next-turn model update"),',
    'write=async(e,t)=>{if(e.model==="reject")throw error;return e.model!=="fail"},',
    'immediate=function(e,t){return store.set(I.pendingAtom,target,e),write(e,t).finally(()=>{store.get(I.pendingAtom,target)===e&&store.set(I.pendingAtom,target,null)})},',
    'de;slot[0]!==store?(de=async function(t,n,r){let persisted=!1,x={model:t,reasoningEffort:n,onThreadModelApplied:r?.onThreadModelApplied,serviceTier:r?.threadSettings?.serviceTier,persistAsDefault:persisted},result=r?.threadSettings!=null?immediate(x,r.threadSettings).catch(()=>!1):(0,I.enqueueSelection)(store,target,x,()=>write(x));await result;return x},slot[0]=store,slot[1]=de):de=slot[1];',
    'return{modelSettings:null,async setModelAndReasoningEffortForNextTurn(e,t){return immediate({model:e,reasoningEffort:t})},',
    "setModelAndReasoningEffort:de,error}}",
    "function Next(){}",
  ].join("");
}

function evaluate(source, expression, globals = {}) {
  return vm.runInNewContext(`${source};${expression}`, globals);
}

function plain(value) {
  return JSON.parse(JSON.stringify(value));
}

function withCapturedWarnings(callback) {
  const warnings = [];
  const originalWarn = console.warn;
  console.warn = (message) => warnings.push(String(message));
  try {
    return { result: callback(), warnings };
  } finally {
    console.warn = originalWarn;
  }
}

function catalog(overrides = {}) {
  return {
    categories: ["manual-category"],
    defaultModelSlug: "upstream-default",
    defaultThinkingEffortByModelSlug: {
      "upstream-default": "standard",
      "gpt-6-astra": "standard",
      "gpt-5.6-sol": "min",
    },
    internalOptions: [{ slug: "internal-model", thinkingEffort: "extended" }],
    modelConfigBySlug: { "gpt-6-astra": { title: "Astra" } },
    options: [
      { slug: "upstream-default", thinkingEffort: "standard" },
      { slug: "gpt-6-astra", thinkingEffort: "standard" },
      { slug: "gpt-5.6-sol", thinkingEffort: "min" },
    ],
    sliderSettings: [{ modelSlug: "upstream-default", thinkingEffort: "standard" }],
    versionOptions: [
      {
        id: "version",
        options: [{ slug: "version-model", thinkingEffort: "xhigh" }],
        slugs: ["version-model"],
      },
    ],
    workspaceModelPolicy: { newThreadPrecedence: "prefer_policy" },
    ...overrides,
  };
}

test("normalizes every public effort without imposing a preset limit", () => {
  const entries = Object.keys(EFFORT_TO_THINKING_EFFORT).map((effort, index) => ({
    model: `model-${index}`,
    effort,
    ...(index === 4 ? { default: true } : {}),
  }));
  const normalized = normalizePresets(context(entries));
  assert.equal(normalized.length, entries.length);
  assert.deepEqual(
    normalized.map(({ thinkingEffort }) => thinkingEffort),
    ["zero", "min", "standard", "extended", "xhigh", "max", "ultra"],
  );
  assert.equal(normalized[4].isDefault, true);

  const longList = Array.from({ length: 256 }, (_, index) => ({
    model: `arbitrary-model-${index}`,
    effort: "medium",
    ...(index === 127 ? { default: true } : {}),
  }));
  assert.equal(normalizePresets(context(longList)).length, 256);
});

test("allows the empty manifest default only as a compatibility passthrough", () => {
  assert.deepEqual(
    normalizePresets({ feature: { manifest: { presets: [] }, settings: {} } }),
    [],
  );
  assert.throws(() => normalizePresets(context([])), /must contain at least one entry/);
});

test("rejects malformed preset settings", () => {
  const invalid = [
    ["not-an-array", /must be an array/],
    [[null], /presets\[0\] must be an object/],
    [[{ model: "", effort: "low", default: true }], /model must be a non-empty string/],
    [[{ model: "m", effort: "minimal", default: true }], /effort must be one of/],
    [[{ model: "m", effort: "low", default: "yes" }], /default must be a boolean/],
    [[{ model: "m", effort: "low", default: true, extra: 1 }], /unknown field 'extra'/],
    [[{ model: "m", effort: "low" }], /exactly one default entry/],
    [
      [
        { model: "m", effort: "low", default: true },
        { model: "n", effort: "high", default: true },
      ],
      /exactly one default entry/,
    ],
    [
      [
        { model: " m ", effort: "low", default: true },
        { model: "m", effort: "low" },
      ],
      /duplicate model\/effort pair/,
    ],
  ];
  for (const [presets, message] of invalid) {
    assert.throws(() => normalizePresets(context(presets)), message);
  }
});

test("runtime preserves order and resolves configured efforts from available models", () => {
  const upstream = catalog();
  const configured = normalizePresets(
    context([
      { model: "gpt-5.6-sol", effort: "high" },
      { model: "version-model", effort: "xhigh" },
      { model: "gpt-6-astra", effort: "medium", default: true },
      { model: "internal-model", effort: "high" },
    ]),
  );
  const result = codexLinuxModelPickerDefaultPresets(upstream, configured);
  assert.deepEqual(result.sliderSettings, [
    { modelSlug: "gpt-5.6-sol", thinkingEffort: "extended" },
    { modelSlug: "version-model", thinkingEffort: "xhigh" },
    { modelSlug: "gpt-6-astra", thinkingEffort: "standard" },
    { modelSlug: "internal-model", thinkingEffort: "extended" },
  ]);
  assert.equal(result.defaultModelSlug, "gpt-6-astra");
  assert.equal(result.defaultThinkingEffortByModelSlug["gpt-6-astra"], "standard");
  assert.deepEqual(
    result.codexLinuxDefaultPresetOptions.map(({ slug, thinkingEffort }) => ({
      slug,
      thinkingEffort,
    })),
    [
      { slug: "gpt-5.6-sol", thinkingEffort: "extended" },
      { slug: "version-model", thinkingEffort: "xhigh" },
      { slug: "gpt-6-astra", thinkingEffort: "standard" },
      { slug: "internal-model", thinkingEffort: "extended" },
    ],
  );
  assert.strictEqual(result.options, upstream.options);
  assert.strictEqual(result.internalOptions, upstream.internalOptions);
  assert.strictEqual(result.versionOptions, upstream.versionOptions);
  assert.strictEqual(result.workspaceModelPolicy, upstream.workspaceModelPolicy);
  assert.strictEqual(result.categories, upstream.categories);
});

test("runtime filters unavailable models and falls back from an unavailable default", () => {
  const configured = normalizePresets(
    context([
      { model: "missing", effort: "medium", default: true },
      { model: "gpt-5.6-sol", effort: "high" },
      { model: "gpt-5.6-sol", effort: "ultra" },
    ]),
  );
  const result = codexLinuxModelPickerDefaultPresets(catalog(), configured);
  assert.deepEqual(result.sliderSettings, [
    { modelSlug: "gpt-5.6-sol", thinkingEffort: "extended" },
    { modelSlug: "gpt-5.6-sol", thinkingEffort: "ultra" },
  ]);
  assert.equal(result.defaultModelSlug, "gpt-5.6-sol");
  assert.equal(result.defaultThinkingEffortByModelSlug["gpt-5.6-sol"], "extended");
});

test("runtime returns the exact upstream catalog when every pair is unavailable", () => {
  const upstream = catalog();
  const configured = normalizePresets(
    context([{ model: "missing", effort: "ultra", default: true }]),
  );
  assert.strictEqual(codexLinuxModelPickerDefaultPresets(upstream, configured), upstream);
});

test("catalog patch has one semantic target, is executable, and is idempotent", () => {
  const presets = context([
    { model: "gpt-6-astra", effort: "medium", default: true },
    { model: "gpt-5.6-sol", effort: "high" },
  ]);
  const source = catalogFixture();
  assert.equal(catalogPatchContract(source), "current");
  assert.equal(catalogAssetMatch(source), true);
  const patched = applyCatalogPatch(source, presets);
  assert.equal(catalogPatchContract(patched), "applied");
  assert.equal((patched.match(new RegExp(CATALOG_PATCH_MARKER, "g")) ?? []).length, 2);
  assert.equal((patched.match(new RegExp(CATALOG_PRESET_OPTIONS_KEY, "g")) ?? []).length, 2);
  assert.equal(applyCatalogPatch(patched, presets), patched);
  const result = plain(evaluate(patched, "FOr(input)", { input: catalog({ slider_settings: [] }) }));
  assert.deepEqual(result.sliderSettings, [
    { modelSlug: "gpt-6-astra", thinkingEffort: "standard" },
    { modelSlug: "gpt-5.6-sol", thinkingEffort: "extended" },
  ]);
  assert.equal(result.defaultModelSlug, "gpt-6-astra");
  assert.equal(
    plain(evaluate(patched, "ZL(result,{slug:'gpt-5.6-sol',thinkingEffort:'extended'})", {
      result,
    })).thinkingEffort,
    "extended",
  );
});

test("catalog patch keeps a bundle with quote-bearing regex literals parseable (#1659)", () => {
  const presets = context([{ model: "gpt-6-astra", effort: "medium", default: true }]);
  {
    const source = regexWrappedCatalogFixture();
    assert.equal(javascriptSourceParses(source), true);
    assert.equal(catalogPatchContract(source), "current");
    const patched = applyCatalogPatch(source, presets);
    assert.equal(catalogPatchContract(patched), "applied");
    assert.equal(javascriptSourceParses(patched), true);
    assert.ok(patched.includes(
      "function Pan(){return(Pan=t((()=>{Nan=/[\\t\\n!-,./:-@[-`\\f{-}$\\x80-\\uFFFF]/g})))()}var Nan;",
    ));
  }
});

test("catalog patch rejects a selection resolver that encloses the normalizer", () => {
  const presets = context([{ model: "gpt-6-astra", effort: "medium", default: true }]);
  const resolverStart = catalogFixture().indexOf("function ZL(");
  const source = [
    "function Outer(e,t){",
    catalogFixture().slice(0, resolverStart),
    "let n=[...e?.options??[],...e?.internalOptions??[],...e?.versionOptions?.flatMap(e=>e.options)??[]],",
    "r=t.thinkingEffort??e?.defaultThinkingEffortByModelSlug?.[t.slug]??null;",
    "return n.find(e=>e.slug===t.slug&&(e.thinkingEffort??null)===r)}",
  ].join("");
  assert.equal(catalogPatchContract(source), "drifted");
  const { result, warnings } = withCapturedWarnings(() => applyCatalogPatch(source, presets));
  assert.equal(result, source);
  assert.equal(warnings.length, 1);
});

test("catalog patch fails closed on drift, duplicate, and partial states", () => {
  const presets = context([{ model: "gpt-6-astra", effort: "medium", default: true }]);
  for (const source of [
    "function unrelated(){}",
    catalogFixture("One") + catalogFixture("Two"),
    `${CATALOG_PATCH_MARKER};${catalogFixture()}`,
    `${CATALOG_PRESET_OPTIONS_KEY};${catalogFixture()}`,
  ]) {
    const { result, warnings } = withCapturedWarnings(() => applyCatalogPatch(source, presets));
    assert.equal(result, source);
    assert.equal(warnings.length, 1);
  }
});

test("slider minimum makes two entries a slider while one stays fixed", () => {
  const presets = context([
    { model: "gpt-6-astra", effort: "medium", default: true },
    { model: "gpt-5.6-sol", effort: "high" },
    { model: "model-low", effort: "low" },
    { model: "model-none", effort: "none" },
    { model: "model-max", effort: "max" },
  ]);
  const source = sliderFixture();
  assert.equal(sliderPatchContract(source), "current");
  assert.equal(sliderAssetMatch(source, "fixture.js", presets), true);
  const patched = applySliderMinimumPatch(source, presets);
  assert.equal(sliderPatchContract(patched), "applied");
  assert.equal((patched.match(new RegExp(SLIDER_PATCH_MARKER, "g")) ?? []).length, 1);
  assert.equal((patched.match(new RegExp(LOCAL_DEFAULT_PATCH_MARKER, "g")) ?? []).length, 0);
  assert.equal(applySliderMinimumPatch(patched, presets), patched);
  const configured = [
    { id: "gpt-6-astra:medium" },
    { id: "gpt-5.6-sol:high" },
    { id: "model-low:low" },
    { id: "model-none:none" },
    { id: "model-max:max" },
  ];
  assert.deepEqual(plain(evaluate(patched, "Wkr(input)", { input: configured.slice(0, 1) })), []);
  assert.deepEqual(
    plain(evaluate(patched, "Wkr(input)", { input: configured.slice(0, 2) })),
    configured.slice(0, 2),
  );
  assert.deepEqual(
    plain(evaluate(patched, "Wkr(input)", { input: configured })),
    configured,
  );
  assert.deepEqual(
    plain(
      evaluate(patched, "Wkr(input)", {
        input: [{ id: "server-a:low" }, { id: "server-b:high" }],
      }),
    ),
    [],
  );
});

test("upstream Default option uses configured presets while version options keep their models", () => {
  const presets = context([
    { model: "gpt-6-astra", effort: "medium", default: true },
    { model: "gpt-5.6-sol", effort: "high" },
  ]);
  const catalogSource = applyCatalogPatch(catalogFixture(), presets);
  const merged = evaluate(catalogSource, "FOr(input)", { input: catalog({ slider_settings: [] }) });
  const { nX: buildPickerOptions } = rspackModuleExports(defaultOptionBuilderFixture(), "TuVM");
  const defaults = buildPickerOptions(merged, { includeSyntheticDefault: true });
  assert.deepEqual(plain(defaults.defaultOption.powerSettings), [
    { modelSlug: "gpt-6-astra", thinkingEffort: "standard" },
    { modelSlug: "gpt-5.6-sol", thinkingEffort: "extended" },
  ]);
  assert.deepEqual(plain(defaults.versionOptions[0].powerSettings), [
    { modelSlug: "version-model", thinkingEffort: "xhigh" },
  ]);
});

test("upstream Default-selection compatibility audit fails closed on missing and ambiguous replacements", () => {
  const presets = context([{ model: "gpt-6-astra", effort: "medium", default: true }]);
  const fixture = defaultOptionBuilderFixture();
  assert.equal(javascriptSourceParses(fixture), true);
  assert.equal(upstreamDefaultSelectionContract(fixture), "current");
  assert.equal(upstreamDefaultSelectionAssetMatch(fixture, "async/1.js", presets), true);
  assert.equal(
    upstreamDefaultSelectionAssetMatch(fixture, "async/1.js", {
      feature: { manifest: { presets: [] }, settings: {} },
    }),
    false,
  );
  const module = defaultOptionBuilderModule();
  for (const drifted of [
    "function unrelated(){}",
    `${defaultOptionBuilderModule()}${defaultOptionBuilderModule("p")}`,
    module.replace("includeSyntheticDefault:", "includeDefault:"),
    module.replace(
      "s=e?.sliderSettings?.length?e.sliderSettings:d(i,t)",
      "s=[...d(i,t),...e?.sliderSettings??[]]",
    ),
    module.replace("?c(e,i,s):void 0", "?c(e,i,d(i,t)):void 0"),
    module.replace("powerSettings:n}}", "powerSettings:r}}"),
  ]) {
    const source = defaultOptionBuilderFixture(drifted);
    assert.equal(upstreamDefaultSelectionContract(source), "drifted");
    assert.equal(upstreamDefaultSelectionAssetMatch(source, "async/1.js", presets), false);
  }
  // Without the rspack module registry the builder cannot be scoped.
  assert.equal(upstreamDefaultSelectionContract(module), "drifted");
});

test("upstream reset effect is reset-context scoped and selects the resolved fallback pair", () => {
  const presets = context([{ model: "gpt-6-astra", effort: "medium", default: true }]);
  const source = upstreamResetEffectFixture();
  assert.equal(upstreamResetEffectContract(source), "current");
  assert.equal(upstreamResetEffectAssetMatch(source, "fixture.js", presets), true);
  const memoizedSource = upstreamResetEffectFixture("MemoizedResetPowerPicker", true);
  assert.equal(upstreamResetEffectContract(memoizedSource), "current");
  assert.equal(upstreamResetEffectAssetMatch(memoizedSource, "fixture.js", presets), true);

  const hooks = { refs: [] };
  const selections = [];
  const render = (resetContextKey) => {
    const effects = [];
    let refIndex = 0;
    const React = {
      useEffect(effect) {
        effects.push(effect);
      },
      useEffectEvent(callback) {
        return callback;
      },
      useRef(value) {
        const index = refIndex++;
        hooks.refs[index] ??= { current: value };
        return hooks.refs[index];
      },
    };
    evaluate(source, "ResetPowerPicker(input)", {
      React,
      input: {
        canRenderPowerPickerSurface: true,
        fallbackPowerSelection: { id: "gpt-6-astra:medium", model: "gpt-6-astra", reasoningEffort: "medium" },
        isModelSettingsLoading: false,
        menuView: "simple",
        onReset: (selection) => selections.push(plain(selection)),
        powerSelectionsWithXHigh: [{ id: "gpt-6-astra:medium" }],
        resetContextKey,
        selectedPowerSelectionWithXHigh: null,
        showXHighInSimplePicker: false,
      },
      Picker: {
        resolveFallback: ({ fallbackPowerSelection }) => fallbackPowerSelection,
      },
    });
    for (const effect of effects) effect();
  };

  render(JSON.stringify([null, "local", "/repo"]));
  assert.equal(selections.length, 1, "initial draft resets to the resolved fallback");
  render(JSON.stringify([null, "local", "/repo"]));
  assert.equal(selections.length, 1, "the same draft context resets only once");
  render(JSON.stringify(["created", "local", "/repo"]));
  assert.equal(selections.length, 2, "the created conversation has its own reset context");
  render(JSON.stringify([null, "local", "/repo"]));
  assert.equal(selections.length, 3, "the next draft resets to the resolved fallback");
  assert.deepEqual(selections, [
    { id: "gpt-6-astra:medium", model: "gpt-6-astra", reasoningEffort: "medium" },
    { id: "gpt-6-astra:medium", model: "gpt-6-astra", reasoningEffort: "medium" },
    { id: "gpt-6-astra:medium", model: "gpt-6-astra", reasoningEffort: "medium" },
  ]);
});

test("upstream reset-effect compatibility audit fails closed on missing, ambiguous, and partial drift", () => {
  const presets = context([{ model: "gpt-6-astra", effort: "medium", default: true }]);
  const fixture = upstreamResetEffectFixture();
  const memoizedFixture = upstreamResetEffectFixture("MemoizedResetPowerPicker", true);
  for (const source of [
    "function unrelated(){}",
    fixture + upstreamResetEffectFixture("DuplicateResetPowerPicker"),
    fixture.replace("resetContextKey:c,", "resetKey:c,"),
    fixture.replace("`${c}:${x}`", "`${x}`"),
    fixture.replace("o(y)", "o(e)"),
    fixture.replace('C=!u&&h&&"simple"===a', "C=!1"),
    fixture.replace('C=!u&&h&&"simple"===a', "C=globalThis.unrelated"),
    fixture.replace(
      'C=!u&&h&&"simple"===a,w;',
      'C=!u&&h&&"simple"===a;C=!1;let w;',
    ),
    fixture.replace(
      'C=!u&&h&&"simple"===a,w;',
      'C=!u&&h&&"simple"===a;C=globalThis.unrelated;let w;',
    ),
    fixture.replace(
      'C=!u&&h&&"simple"===a,w;',
      'C=!u&&h&&"simple"===a;[C]=[!1];let w;',
    ),
    fixture.replace(
      'C=!u&&h&&"simple"===a,w;',
      'C=!u&&h&&"simple"===a;({C}={C:!1});let w;',
    ),
    fixture.replace(
      'C=!u&&h&&"simple"===a,w;',
      'C=!u&&h&&"simple"===a;for(C of [!1]);let w;',
    ),
    fixture.replace(
      'C=!u&&h&&"simple"===a,w;',
      'C=!u&&h&&"simple"===a;C/*comment*/=!1;let w;',
    ),
    fixture.replace(
      'C=!u&&h&&"simple"===a,w;',
      'C=!u&&h&&"simple"===a;\\u0043=!1;let w;',
    ),
    fixture.replace(
      'C=!u&&h&&"simple"===a,w;',
      'C=!u&&h&&"simple"===a,Q=!u&&h&&"simple"===a,w;',
    ),
    fixture.replace(
      "return(0,React.useEffect)(E,D),s}",
      "return(0,React.useEffect)(E,D),C=!1,s}",
    ),
    fixture.replace("(0,React.useEffect)(E,D)", "E()"),
    memoizedFixture.replace("cache[0]=C", "cache[0]=C=!1"),
    memoizedFixture.replace("cache[2]=C", "cache[2]=C=!1"),
    memoizedFixture.replace("cache[0]=C", "cache[0]=C++"),
    memoizedFixture.replace("cache[2]=C", "cache[2]=C++"),
    memoizedFixture.replace("cache[0]=C", "cache[0]=C+=1"),
    memoizedFixture.replace("cache[2]=C", "cache[2]=C+=1"),
    ...["cache[0]=C", "cache[2]=C"].flatMap((anchor) =>
      ["\r", " ", " "].map((terminator) =>
        memoizedFixture.replace(anchor, `${anchor}//comment${terminator}=!1`)
      )
    ),
    ...[
      ["cache[0]!==C", "cache[0]!==C"],
      ["cache[0]=C", "cache[0]=C"],
      ["cache[2]!==C", "cache[2]!==C"],
      ["cache[2]=C", "cache[2]=C"],
    ].flatMap(([anchor, read]) => [
      `${read}//comment\r=!1`,
      `${read}//comment =!1`,
      `${read}//comment =!1`,
      `${read}//comment\n=!1`,
      `${read}/*comment*/=!1`,
      `${read} =!1`,
      `${read}||=!1`,
      `${read}??=!1`,
      `${read}&&=!1`,
    ].map((replacement) => memoizedFixture.replace(anchor, replacement)))
      .filter((source) => {
        try {
          new Function(source);
          return true;
        } catch {
          return false;
        }
      }),
  ]) {
    assert.doesNotThrow(() => new Function(source));
    assert.equal(upstreamResetEffectContract(source), "drifted");
    assert.equal(upstreamResetEffectAssetMatch(source, "fixture.js", presets), false);
  }
});

test("slider patch fails closed on drift, duplicate, and partial states", () => {
  const presets = context([{ model: "gpt-6-astra", effort: "medium", default: true }]);
  for (const source of [
    "function unrelated(){}",
    sliderFixture("One") + sliderFixture("Two"),
    sliderFixture().replace("{", `{/*${SLIDER_PATCH_MARKER}*/`),
    sliderFixture().replace("powerSelectionsWithXHigh.length>=3", "powerSelectionsWithXHigh.length>=2"),
  ]) {
    const { result, warnings } = withCapturedWarnings(() =>
      applySliderMinimumPatch(source, presets),
    );
    assert.equal(result, source);
    assert.equal(warnings.length, 1);
  }
});

test("local composer uses configured pairs and lowers only its config threshold", () => {
  const presets = context([
    { model: "gpt-5.6-sol", effort: "medium", default: true },
    { model: "gpt-5.6-sol", effort: "high" },
    { model: "gpt-6-astra", effort: "high" },
  ]);
  const resolverSource = localComposerResolverFixture();
  assert.equal(localComposerResolverContract(resolverSource), "current");
  const patchedResolver = applyLocalComposerResolverPatch(resolverSource, presets);
  assert.equal(localComposerResolverContract(patchedResolver), "applied");
  assert.equal(applyLocalComposerResolverPatch(patchedResolver, presets), patchedResolver);
  assert.equal(
    (patchedResolver.match(new RegExp(LOCAL_COMPOSER_RESOLVER_MARKER, "g")) ?? []).length,
    1,
  );
  const resolverGlobals = {
    fallbackA: () => [],
    fallbackB: () => [],
    MapModels: (models) => models,
    resolve: (entries) => entries.map(({ model, reasoningEffort }) => ({
      id: `${model}:${reasoningEffort}`,
      model,
      reasoningEffort,
    })),
    unique: (entries) => entries,
  };
  const onePairConfig = {
    codexLinuxDefaultPresets: true,
    presets: [[{ model: "gpt-5.6-sol", reasoning_effort: "high" }]],
  };
  const available = [
    { model: "gpt-5.6-sol", reasoningEffort: "high" },
    { model: "gpt-5.6-sol", reasoningEffort: "xhigh" },
  ];
  assert.equal(
    evaluate(
      patchedResolver,
      "LocalPower(available,{sliderModelsConfig:config}).length",
      { ...resolverGlobals, config: onePairConfig, available },
    ),
    1,
  );
  assert.equal(
    evaluate(
      patchedResolver,
      "LocalPower(available,{sliderModelsConfig:config}).length",
      { ...resolverGlobals, config: { presets: onePairConfig.presets }, available },
    ),
    0,
  );

  const twoPairConfig = {
    codexLinuxDefaultPresets: true,
    presets: [[
      { model: "missing", reasoning_effort: "high" },
      { model: "gpt-5.6-sol", reasoning_effort: "xhigh" },
      { model: "gpt-5.6-sol", reasoning_effort: "high" },
    ]],
  };
  for (const removeXHigh of [false, true]) {
    assert.deepEqual(
      plain(evaluate(
        patchedResolver,
        "LocalPower(available,{sliderModelsConfig:config,removeXHigh}).map(({id})=>id)",
        { ...resolverGlobals, available, config: twoPairConfig, removeXHigh },
      )),
      removeXHigh ? ["gpt-5.6-sol:high"] : ["gpt-5.6-sol:xhigh", "gpt-5.6-sol:high"],
    );
  }
  assert.deepEqual(
    plain(evaluate(patchedResolver, "LocalPower([],{sliderModelsConfig:config})", {
      ...resolverGlobals, config: twoPairConfig,
      fallbackA: () => [{ id: "upstream-a" }, { id: "upstream-b" }, { id: "upstream-c" }],
    })),
    [{ id: "upstream-a" }, { id: "upstream-b" }, { id: "upstream-c" }],
  );

  const composerSource = localComposerFixture();
  assert.equal(localComposerConfigContract(composerSource), "current");
  const patchedComposer = applyLocalComposerConfigPatch(composerSource, presets);
  assert.equal(localComposerConfigContract(patchedComposer), "applied");
  assert.equal(applyLocalComposerConfigPatch(patchedComposer, presets), patchedComposer);
  assert.equal(
    (patchedComposer.match(new RegExp(LOCAL_COMPOSER_CONFIG_MARKER, "g")) ?? []).length,
    1,
  );
  assert.match(patchedComposer, /gpt-5\.6-sol:medium/);
  assert.ok(patchedComposer.includes(
    "sliderModelsConfig:(hosted?hostedConfig:serverConfig)==null?" +
      "(hosted?hostedConfig:serverConfig):codexLinuxLocalDefaultPresetConfig",
  ));
  const runComposer = ({
    available,
    conversationId = null,
    hookState = { refs: [] },
    hosted = false,
    hostedConfig = null,
    serverConfig = {},
    manualSelection = false,
  }) => {
    const effects = [];
    const selections = [];
    let refIndex = 0;
    const globals = {
      React: {
        useEffect(effect) {
          effects.push(effect);
        },
        useRef(value) {
          const index = refIndex++;
          hookState.refs[index] ??= { current: value };
          return hookState.refs[index];
        },
      },
      available,
      composer: { mode: { local: { model: { custom: null } } } },
      conversationId,
      draft: null,
      hosted,
      hostedConfig,
      manualSelection,
      modelsForPicker() {},
      picker() {},
      render() {},
      selection: { setDefaultModelAndReasoningEffort() {} },
      serverConfig,
      Wqr: ({ isDefault }) => isDefault === true,
      Picker: {
        zae: (selections, id) =>
          selections.find((selection) => selection.id === id) ?? selections[0],
      },
      Power: (models, { sliderModelsConfig }) => {
        if (sliderModelsConfig == null) return models;
        const availableIds = new Set(models.map(({ id }) => id));
        const configured = sliderModelsConfig.presets[0].flatMap(
          ({ model, reasoning_effort: effort }) => {
            const id = `${model}:${effort}`;
            return availableIds.has(id) ? [{ id, model, reasoningEffort: effort }] : [];
          },
        );
        return configured.length > 0 ? configured : models;
      },
      select: (model, effort, _callback, options) => {
        selections.push({ effort, model, options });
        return options ?? null;
      },
    };
    const result = plain(
      evaluate(
        patchedComposer,
        "LocalComposer(available,serverConfig,conversationId,manualSelection)",
        globals,
      ),
    );
    for (const effect of effects) effect();
    return { result, selections: plain(selections) };
  };
  const unavailableDefault = runComposer({
    available: [
      { id: "gpt-5.6-sol:high", model: "gpt-5.6-sol", reasoningEffort: "high" },
      {
        id: "upstream:medium",
        model: "upstream",
        defaultReasoningEffort: "medium",
        isDefault: true,
      },
    ],
  });
  assert.equal(unavailableDefault.result.fallback.id, "gpt-5.6-sol:high");
  assert.equal(unavailableDefault.result.reset.id, "gpt-5.6-sol:high");
  assert.deepEqual(unavailableDefault.selections, []);

  const hostedConfigured = runComposer({
    available: [
      { id: "gpt-5.6-sol:high", model: "gpt-5.6-sol", reasoningEffort: "high" },
      { id: "gpt-5.6-sol:medium", model: "gpt-5.6-sol", reasoningEffort: "medium" },
    ],
    hosted: true,
    hostedConfig: {},
    serverConfig: null,
  });
  assert.equal(hostedConfigured.result.fallback.id, "gpt-5.6-sol:medium");
  assert.deepEqual(
    hostedConfigured.result.powerSelections.map(({ id }) => id),
    ["gpt-5.6-sol:medium", "gpt-5.6-sol:high"],
  );

  const configuredDefault = runComposer({
    available: [
      { id: "gpt-5.6-sol:high", model: "gpt-5.6-sol", reasoningEffort: "high" },
      { id: "gpt-5.6-sol:medium", model: "gpt-5.6-sol", reasoningEffort: "medium" },
    ],
  });
  assert.deepEqual(configuredDefault.selections, []);

  const gatedOut = runComposer({
    available: [
      {
        id: "upstream:medium",
        model: "upstream",
        defaultReasoningEffort: "medium",
        isDefault: true,
      },
    ],
    serverConfig: null,
  });
  assert.equal(gatedOut.result.fallback.id, "upstream:medium");
  assert.equal(gatedOut.result.reset.id, "upstream:medium");
  assert.deepEqual(gatedOut.selections, []);

  const gatedManualSelection = runComposer({
    available: [
      { id: "gpt-5.6-sol:high", model: "gpt-5.6-sol", reasoningEffort: "high" },
    ],
    manualSelection: true,
    serverConfig: null,
  });
  assert.deepEqual(gatedManualSelection.selections, [
    { effort: "high", model: "gpt-5.6-sol" },
  ]);

  const completeFallback = runComposer({
    available: [
      {
        id: "upstream:medium",
        model: "upstream",
        defaultReasoningEffort: "medium",
        isDefault: true,
      },
    ],
  });
  assert.equal(completeFallback.result.fallback.id, "upstream:medium");
  assert.equal(completeFallback.result.reset.id, "upstream:medium");
  assert.deepEqual(completeFallback.selections, []);

  const existingConversation = runComposer({
    available: [
      { id: "gpt-5.6-sol:medium", model: "gpt-5.6-sol", reasoningEffort: "medium" },
    ],
    conversationId: "existing",
  });
  assert.deepEqual(existingConversation.selections, []);

  const existingConfiguredSelection = runComposer({
    available: [
      { id: "gpt-5.6-sol:high", model: "gpt-5.6-sol", reasoningEffort: "high" },
    ],
    conversationId: "existing",
    manualSelection: true,
  });
  assert.deepEqual(existingConfiguredSelection.selections, [
    {
      effort: "high",
      model: "gpt-5.6-sol",
    },
  ]);

  const lifecycleHooks = { refs: [] };
  const lifecycleAvailable = [
    { id: "gpt-5.6-sol:medium", model: "gpt-5.6-sol", reasoningEffort: "medium" },
  ];
  const firstDraft = runComposer({ available: lifecycleAvailable, hookState: lifecycleHooks });
  const createdConversation = runComposer({
    available: lifecycleAvailable,
    conversationId: "created",
    hookState: lifecycleHooks,
  });
  const nextDraft = runComposer({ available: lifecycleAvailable, hookState: lifecycleHooks });
  assert.equal(firstDraft.selections.length, 0);
  assert.equal(createdConversation.selections.length, 0);
  assert.equal(nextDraft.selections.length, 0);

  const manuallySelected = runComposer({
    available: [
      { id: "gpt-5.6-sol:medium", model: "gpt-5.6-sol", reasoningEffort: "medium" },
      { id: "gpt-5.6-sol:high", model: "gpt-5.6-sol", reasoningEffort: "high" },
    ],
    manualSelection: true,
  });
  assert.deepEqual(manuallySelected.selections, [
    {
      effort: "high",
      model: "gpt-5.6-sol",
    },
  ]);
});

test("existing chats retain configured optimistic selections until another selection replaces them", async () => {
  const presets = context([
    { model: "gpt-5.6-sol", effort: "medium", default: true },
    { model: "gpt-5.6-sol", effort: "xhigh" },
  ]);
  const source = existingChatStateFixture();
  assert.equal(existingChatOptimisticContract(source), "current");
  const patched = applyExistingChatOptimisticPatch(source, presets);
  assert.equal(existingChatOptimisticContract(patched), "applied");
  assert.equal(applyExistingChatOptimisticPatch(patched, presets), patched);
  assert.equal(
    (patched.match(new RegExp(EXISTING_CHAT_OPTIMISTIC_MARKER, "g")) ?? []).length,
    2,
  );

  const state = new Map();
  const key = (_atom, target) => JSON.stringify(target);
  const store = {
    get(atom, target) {
      return state.get(`${atom}:${key(atom, target)}`);
    },
    set(atom, target, value) {
      state.set(`${atom}:${key(atom, target)}`, value);
    },
  };
  const globals = {
    I: { pendingAtom: "pending", pu: "service-tier" },
    store,
  };
  const configured = await evaluate(
    patched,
    "q8a(store).setModelAndReasoningEffort('gpt-5.6-sol','xhigh',{threadSettings:{}})",
    { ...globals },
  );
  const target = ["conversation", "thread"];
  assert.strictEqual(store.get("pending", target), configured);

  const translatedConfigured = await evaluate(
    patched,
    "q8a(store).setModelAndReasoningEffort('gpt-5.6-sol','standard',{threadSettings:{}})",
    { ...globals },
  );
  assert.equal(translatedConfigured.codexLinuxKeepOptimisticSelection, true);

  const nonChatGptConfigured = await evaluate(
    patched,
    "q8a(store,'api-key').setModelAndReasoningEffort('gpt-5.6-sol','xhigh',{threadSettings:{}})",
    { ...globals },
  );
  assert.equal(nonChatGptConfigured.codexLinuxKeepOptimisticSelection, false);

  const newThreadConfigured = await evaluate(
    patched,
    "q8a(store,undefined,['default','local','/repo']).setModelAndReasoningEffort('gpt-5.6-sol','xhigh',{threadSettings:{}})",
    { ...globals },
  );
  assert.equal(newThreadConfigured.codexLinuxKeepOptimisticSelection, false);

  const rerender = evaluate(patched, "q8a", globals);
  const memo = [];
  const previous = rerender(store, "chatgpt", target, memo).setModelAndReasoningEffort;
  assert.equal(rerender(store, "chatgpt", target, memo).setModelAndReasoningEffort, previous);
  const refreshed = rerender(store, "api-key", target, memo).setModelAndReasoningEffort;
  assert.notEqual(refreshed, previous);
  assert.equal((await refreshed("gpt-5.6-sol", "xhigh", { threadSettings: {} })).codexLinuxKeepOptimisticSelection, false);
  assert.equal(store.get("pending", target), null);

  const manual = await evaluate(
    patched,
    "q8a(store).setModelAndReasoningEffort('gpt-6-astra','standard',{threadSettings:{}})",
    { ...globals },
  );
  assert.equal(manual.codexLinuxKeepOptimisticSelection, false);
  assert.equal(store.get("pending", target), null);
});

test("queued writes retain only successful preset selections and clear the active slot", async () => {
  const descriptor = require("./patch.js").descriptors.find(({ id }) =>
    id.endsWith("queued-optimistic-selection"));
  const presets = context([{ model: "gpt-5.6-sol", effort: "medium", default: true }]);
  const source = [
    'let active="active",pending="pending",out={},F={define:(_key,fn)=>fn,context:null},R={d:(into,_unused,api)=>Object.assign(into,api)};',
    'let dispatch=(0,F.define)(F.context,(_,{scope:v})=>{return async function queued(job){let r,i;let u=!1;try{u=await job.write()}catch{}r=v,i=job,r.get(active,i.target)===i.selection&&(r.resolve(active,i.target).set(null),r.get(pending,i.target)===i.selection&&r.resolve(pending,i.target).set(null)),job.resolve(u)}});',
    'R.d(out,{},{pendingAtom:pending,enqueueSelection:function(s,t,n,w){return new Promise(k=>{s.get(dispatch,JSON.stringify(t))({resolve:k,selection:n,target:t,write:w})})}});',
  ].join("");
  assert.ok(descriptor.assetNeedles.every((needle) => source.includes(needle)));
  const patched = descriptor.apply(source, presets);
  assert.notEqual(patched, source);
  assert.equal(descriptor.apply(patched, presets), patched);
  const queued = evaluate(patched, "dispatch");
  for (const [keep, write, succeeded, replaced] of [
    [true, async () => true, true, false],
    [true, async () => false, false, false],
    [true, async () => { throw Error("offline"); }, false, false],
    [false, async () => true, true, false],
    [true, async () => true, true, true],
  ]) {
    const selection = { codexLinuxKeepOptimisticSelection: keep };
    const next = { newer: true };
    const state = new Map([["active", selection], ["pending", replaced ? next : selection]]);
    const scope = { get: (atom) => state.get(atom), resolve: (atom) => ({ set: (value) => state.set(atom, value) }) };
    let written;
    await queued(null, { scope })({ selection, target: "test", write, resolve: (value) => { written = value; } });
    assert.equal(written, succeeded);
    assert.equal(state.get("active"), null);
    assert.equal(state.get("pending"), replaced ? next : keep && succeeded ? selection : null);
  }
  const hook = applyExistingChatOptimisticPatch(existingChatStateFixture(), presets);
  const scopeWithQueue = evaluate(patched + hook, [
    '(function(){const states=new Map;I=out;const connector={',
    'get(atom,target){return typeof atom==="function"?job=>{',
    'this.set("active",job.target,job.selection);this.set("pending",job.target,job.selection);',
    'atom(null,{scope:this})(job)}:states.get(atom+":"+target)},',
    'set(atom,target,value){states.set(atom+":"+target,value)},',
    'resolve(atom,target){return{set:value=>this.set(atom,target,value)}}};',
    'return {connector,pick:q8a(connector)}})()',
  ].join(""), { I: null });
  const result = await scopeWithQueue.pick.setModelAndReasoningEffort("gpt-5.6-sol", "medium");
  assert.equal(result.codexLinuxKeepOptimisticSelection, true);
  assert.equal(scopeWithQueue.connector.get("pending", ["conversation", "thread"]), result);
  await scopeWithQueue.pick.setModelAndReasoningEffort("other", "medium");
  assert.equal(scopeWithQueue.connector.get("pending", ["conversation", "thread"]), null);

  const marker = "/*codex-linux-model-picker-default-presets-queued-optimistic-cleanup*/";
  for (const drifted of [
    source + source,
    source.replace("pendingAtom:pending", "pendingAtom:active"),
    source.replace("r.get(active", "r.get(pending").replace("r.resolve(active", "r.resolve(pending"),
    source.replace("write:w}", "write:n}"),
    source.replace("s.get(dispatch,", "s.get(other,"),
    source.replace("R.d(out", "unrelated();R.d(out"),
    source.replace("r=v,i=job", "r=foreign,i=job"),
    source.replace("r.resolve(pending", "r.resolve(other"),
    source + marker,
    patched + marker,
    patched.replace("codexLinuxKeepOptimisticSelection!==", "codexLinuxKeepOptimisticSelection==="),
  ]) {
    const { result, warnings } = withCapturedWarnings(() => descriptor.apply(drifted, presets));
    assert.equal(result, drifted);
    assert.equal(warnings.length, 1);
  }
});

test("existing-chat patch fails closed on drift, duplicate, and partial states", () => {
  const presets = context([{ model: "gpt-5.6-sol", effort: "medium", default: true }]);
  const patched = applyExistingChatOptimisticPatch(existingChatStateFixture(), presets);
  assert.equal(existingChatOptimisticContract(patched), "applied");
  for (const source of [
    "function unrelated(){}",
    existingChatStateFixture("qOne") + existingChatStateFixture("qTwo"),
    existingChatStateFixture().replace("store.get(I.pendingAtom", "store.get(I.otherAtom"),
    existingChatStateFixture().replace("(0,I.enqueueSelection)", "(0,J.enqueueSelection)"),
    existingChatStateFixture().replace("(0,I.enqueueSelection)", "(0,I.pendingAtom)"),
    existingChatStateFixture().replace("()=>write(x)", "()=>other(x)"),
    existingChatStateFixture().replace("authMethod=(0,H.tn)(host)?.authMethod??null,", "authMethod=host.authMethod,"),
    existingChatStateFixture().replace("onThreadModelApplied:r?.onThreadModelApplied,", ""),
    existingChatStateFixture().replace("slot[0]!==store", "slot[2]!==store"),
    existingChatStateFixture().replace("slot[0]=store", "slot[0]=host"),
    `${EXISTING_CHAT_OPTIMISTIC_MARKER};${existingChatStateFixture()}`,
    patched.replace("(0,C.c)(3)", "(0,C.c)(2)"),
    patched.replace("||slot[2]!==isChatGptAuth", ""),
    patched.replace(",slot[2]=isChatGptAuth", ""),
    patched.replace("slot[2]!==isChatGptAuth", "slot[2]!==host"),
    patched.replace("slot[2]=isChatGptAuth", "slot[2]=host"),
  ]) {
    const { result, warnings } = withCapturedWarnings(() =>
      applyExistingChatOptimisticPatch(source, presets),
    );
    assert.equal(result, source);
    assert.equal(warnings.length, 1);
  }
});

test("local composer patches fail closed on drift, duplicate, and partial states", () => {
  const presets = context([{ model: "gpt-5.6-sol", effort: "medium", default: true }]);
  for (const [apply, fixture, marker] of [
    [applyLocalComposerResolverPatch, localComposerResolverFixture, LOCAL_COMPOSER_RESOLVER_MARKER],
    [applyLocalComposerConfigPatch, localComposerFixture, LOCAL_COMPOSER_CONFIG_MARKER],
  ]) {
    for (const source of [
      "function unrelated(){}",
      fixture("One") + fixture("Two"),
      `${marker};${fixture()}`,
      ...(apply === applyLocalComposerResolverPatch ? [
        fixture().replace("removeXHigh:", "changed:"),
        fixture().replace("if(o.length>=3)return o", "if(o.length>=4)return o"),
      ] : [fixture().replace(
        "[conversationId,hostId,host.cwd]",
        "[conversationId,host.hostId,host.cwd]",
      )]),
    ]) {
      const { result, warnings } = withCapturedWarnings(() => apply(source, presets));
      assert.equal(result, source);
      assert.equal(warnings.length, 1);
    }
  }

  const driftedComposer = localComposerFixture().replace(
    /let reset=\(0,Picker\.zae\)\([^;]+;/u,
    "let reset=null;",
  );
  const decoy =
    "function Decoy(y,z){let x=(0,Picker.zae)(y,null==z?void 0:`${z.model}:${z.defaultReasoningEffort}`);return x}";
  const driftedWithDecoy = driftedComposer + decoy;
  const { result, warnings } = withCapturedWarnings(() =>
    applyLocalComposerConfigPatch(driftedWithDecoy, presets),
  );
  assert.equal(result, driftedWithDecoy);
  assert.equal(warnings.length, 1);
});

test("empty manifest is a runtime passthrough used for compatibility auditing", () => {
  const passthrough = { feature: { manifest: { presets: [] }, settings: {} } };
  const patchedCatalog = applyCatalogPatch(catalogFixture(), passthrough);
  const upstream = catalog({ slider_settings: [{ modelSlug: "server", thinkingEffort: "min" }] });
  assert.deepEqual(plain(evaluate(patchedCatalog, "FOr(input)", { input: upstream })), {
    categories: upstream.categories,
    modelConfigBySlug: upstream.modelConfigBySlug,
    defaultThinkingEffortByModelSlug: upstream.defaultThinkingEffortByModelSlug,
    defaultModelSlug: upstream.defaultModelSlug,
    internalOptions: upstream.internalOptions,
    options: upstream.options,
    sliderSettings: upstream.slider_settings,
    versionOptions: upstream.versionOptions,
    workspaceModelPolicy: upstream.workspaceModelPolicy,
  });
  assert.equal(applySliderMinimumPatch(sliderFixture(), passthrough), sliderFixture());
  assert.equal(sliderAssetMatch(sliderFixture(), "fixture.js", passthrough), false);
});

test("feature descriptors load alone and alongside ui-tweaks", () => {
  const root = path.resolve(__dirname, "..");
  const temporaryDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "model-picker-presets-"));
  const configPath = path.join(temporaryDirectory, "features.json");
  const writeConfig = (enabled, presets = [{ model: "gpt-6-astra", effort: "medium", default: true }]) =>
    fs.writeFileSync(
      configPath,
      `${JSON.stringify({
        enabled,
        settings: {
          "model-picker-default-presets": {
            presets,
          },
        },
      })}\n`,
    );
  try {
    writeConfig([]);
    assert.deepEqual(
      loadLinuxFeaturePatchDescriptors({ featuresRoot: root, featuresConfigPath: configPath }),
      [],
    );
    writeConfig(["model-picker-default-presets"]);
    const alone = loadLinuxFeaturePatchDescriptors({
      featuresRoot: root,
      featuresConfigPath: configPath,
    });
    assert.equal(alone.length, 8);
    assert.ok(alone.every(({ featureId }) => featureId === "model-picker-default-presets"));
    const [scenario] = require("./feature.json").officialBundleAuditScenarios;
    writeConfig(["model-picker-default-presets"], scenario.settings.presets);
    assert.equal(loadLinuxFeaturePatchDescriptors({
      featuresRoot: root,
      featuresConfigPath: configPath,
    }).length, 8);
    writeConfig(["model-picker-default-presets", "ui-tweaks"]);
    const together = loadLinuxFeaturePatchDescriptors({
      featuresRoot: root,
      featuresConfigPath: configPath,
    });
    assert.ok(together.some(({ featureId }) => featureId === "model-picker-default-presets"));
    assert.ok(together.some(({ featureId }) => featureId === "ui-tweaks"));
  } finally {
    fs.rmSync(temporaryDirectory, { recursive: true, force: true });
  }
});

test("invalid user settings stop an enabled feature build", () => {
  const root = path.resolve(__dirname, "..");
  const temporaryDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "model-picker-invalid-"));
  const configPath = path.join(temporaryDirectory, "features.json");
  fs.writeFileSync(
    configPath,
    `${JSON.stringify({
      enabled: ["model-picker-default-presets"],
      settings: { "model-picker-default-presets": { presets: "invalid" } },
    })}\n`,
  );
  try {
    assert.throws(
      () =>
        patchExtractedApp(temporaryDirectory, {
          featuresRoot: root,
          featuresConfigPath: configPath,
        }),
      /presets must be an array/,
    );
  } finally {
    fs.rmSync(temporaryDirectory, { recursive: true, force: true });
  }
});

const signedApp = process.env.CODEX_SIGNED_EXTRACTED_APP;
test("official rspack webview chunks satisfy every descriptor contract", {
  skip: signedApp == null,
}, () => {
  const { listWebviewScriptAssets } = require("../../scripts/patches/lib/assets.js");
  const { descriptors } = require("./patch.js");
  const [scenario] = require("./feature.json").officialBundleAuditScenarios;
  const assetsDir = path.join(signedApp, "webview", "assets");
  const configured = context(scenario.settings.presets);
  const passthrough = { feature: { manifest: { presets: [] }, settings: {} } };
  const mutatingDescriptorIds = new Set([
    "model-picker-default-presets-catalog",
    "model-picker-default-presets-slider-minimum",
    "model-picker-default-presets-local-composer-resolver",
    "model-picker-default-presets-existing-chat-optimistic-selection",
    "model-picker-default-presets-queued-optimistic-selection",
    "model-picker-default-presets-local-composer-config",
  ]);
  const allNeedles = [...new Set(descriptors.flatMap(({ assetNeedles }) => assetNeedles))];
  const sources = new Map();
  for (const assetName of listWebviewScriptAssets(signedApp)) {
    const source = fs.readFileSync(path.join(assetsDir, assetName), "utf8");
    if (allNeedles.some((needle) => source.includes(needle))) sources.set(assetName, source);
  }
  const patched = new Map();
  for (const descriptor of descriptors) {
    for (const featureContext of [configured, passthrough]) {
      if (descriptor.enabled?.(featureContext) === false) continue;
      const candidates = [...sources.keys()].filter((assetName) =>
        descriptor.assetNeedles.every((needle) => sources.get(assetName).includes(needle))
      );
      assert.ok(candidates.length > 0, `${descriptor.id} has no needle candidates`);
      const targets = descriptor.assetMatch == null
        ? candidates
        : candidates.filter((assetName) =>
          descriptor.assetMatch(patched.get(assetName) ?? sources.get(assetName), assetName, featureContext)
        );
      assert.ok(
        descriptor.assetMatch == null ? targets.length > 0 : targets.length === 1,
        `${descriptor.id} matched ${targets.length} official chunks`,
      );
      let changedTargets = 0;
      for (const assetName of targets) {
        const source = patched.get(assetName) ?? sources.get(assetName);
        const { result, warnings } = withCapturedWarnings(() =>
          descriptor.apply(source, featureContext)
        );
        assert.deepEqual(warnings, [], `${descriptor.id} warned on ${assetName}`);
        assert.equal(descriptor.apply(result, featureContext), result);
        if (featureContext === configured && result !== source) {
          assert.equal(javascriptSourceParses(result), true, `${descriptor.id} broke ${assetName}`);
          patched.set(assetName, result);
          changedTargets += 1;
        }
      }
      if (featureContext === configured) {
        assert.equal(
          changedTargets,
          mutatingDescriptorIds.has(descriptor.id) ? targets.length : 0,
          `${descriptor.id} did not patch every semantic target atomically`,
        );
      }
    }
  }
  // Asset counts and filenames drift as upstream adds or removes composer
  // surfaces. Every current semantic target must still be patched, while the
  // two compatibility-audit descriptors must leave their targets unchanged.
  // The reset-effect audit still holds on the slider-patched picker.
  const resetDescriptor = descriptors.find(({ id }) => id.endsWith("upstream-reset-effect"));
  assert.equal(
    [...patched.values()].filter((source) => resetDescriptor.assetMatch(source, "", configured)).length,
    1,
  );
});
