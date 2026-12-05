#!/usr/bin/env node
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const zlib = require("node:zlib");

require("./suggested-prompts.test.js");
require("./dock-icon.test.js");
require("./gentoo-support.test.js");
require("./custom-font-input.test.js");
require("./selected-text-more-details.test.js");
require("./selected-text-annotation-submit.test.js");

const {
  discoverLinuxFeatureManifests,
  loadLinuxFeaturePatchDescriptors,
} = require("../../scripts/lib/linux-features.js");
const {
  ADVANCED_MENU_VIEW_PATTERN,
  DYNAMIC_POWER_EFFORTS_RUNTIME_MARKER,
  INLINE_MODEL_LIST_RUNTIME_MARKER,
  MODEL_PICKER_EFFORT_ASSET_PATTERN,
  MODEL_PICKER_INLINE_ASSET_PATTERN,
  MODEL_PICKER_STATE_ASSET_PATTERN,
  SIMPLE_MENU_VIEW_PATTERN,
  applyDefaultAdvancedViewPatch,
  applyDynamicSupportedReasoningEffortsPatch,
  applyInlineModelListPatch,
} = require("./patches/model-picker-model-list.js");
const {
  DEFAULT_PROJECT_NAME_STYLE,
  PROJECT_NAME_LABEL_MARKERS,
  PROJECT_ROW_ATTRIBUTE,
  SIDEBAR_PROJECT_NAME_MARKERS,
  PROJECT_NAME_SELECTOR,
  RUNTIME_MARKER,
  STYLE_ID,
  applySidebarProjectNameStylePatch,
  descriptors: patches,
  sidebarProjectNameCss,
} = require("./patches/sidebar-project-name.js");
const {
  ENGLISH_REASONING_LABELS,
  applyEnglishReasoningLabels,
  applyEnglishReasoningLabelsToApp,
  descriptors: reasoningLabelDescriptors,
} = require("./patches/reasoning-effort-labels.js");
const {
  DEFAULT_MAX_UI_FONT_SIZE,
  EXPECTED_BUILD_FONT_SIZE_BUNDLE_COUNT,
  EXPECTED_FONT_SIZE_BUNDLE_COUNT,
  EXPECTED_WEBVIEW_FONT_SIZE_BUNDLE_COUNT,
  MAX_CONFIGURABLE_UI_FONT_SIZE,
  MIN_EXTENDED_UI_FONT_SIZE,
  RUNTIME_MARKER: UI_FONT_SIZE_RUNTIME_MARKER,
  applyUiFontSizeAppPatch,
  applyUiFontSizePatch,
  findUiFontSizeBundles,
  fontSizeLimitContract,
  normalizedMaxUiFontSize,
} = require("./patches/ui-font-size.js");

function projectBundleFixture() {
  return [
    "export const __rspack_esm_id=24191;export const __rspack_esm_ids=[24191];export const __webpack_modules__={",
    `aaaa(e,t,n){n.d(t,{IX:()=>i,rW:()=>s});let r={sidebarProjectLabel:"data-app-action-sidebar-project-label",sidebarProjectRow:"${PROJECT_ROW_ATTRIBUTE}"},`,
    "i={sidebarProjectRow:`[${r.sidebarProjectRow}]`},",
    "s={sidebarProjectRow:({collapsed:e,label:t,projectId:n})=>({[r.sidebarProjectLabel]:t,collapsed:e,projectId:n})}},",
    'bbbb(e,t,n){function l(e){return(0,r.jsx)("span",{...e,"data-marquee-text":!0,draggable:!1})}}};',
  ].join("");
}

function modelPickerStateBundleFixture() {
  return [
    "function picker(){",
    "vz=wu(`composer-model-picker-menu-view-v1`,`simple`);",
    "}",
    "function j_s(e){",
    "let d=`chatgpt-model-picker`,[h,g]=(0,F_s.useState)(``),[_,v]=(0,F_s.useState)(`simple`);",
    "return _}",
    "function next(){}",
  ].join("");
}

function modelPickerMenuBundleFixture() {
  return [
    "function j_s(){",
    "id:`composer.intelligenceDropdown.effort.title`;",
    "let re=[{id:`metadata`}],ie=re.find(e=>e.id),Ce=`label`,se=`text`;",
    "we=(0,K1.jsxs)(K1.Fragment,{children:[Ce,se]});return we}",
    "function Cgs(e){",
    "let t=[],{advancedConfig:r,hideAdvancedSubmenus:i}=e,v=i!==void 0&&i,ce;",
    "t[43]!==r.model||t[44]!==v?(ce=v||r.model==null?null:(0,H1.jsx)(wgs,{submenu:r.model}),t[43]=r.model,t[44]=v,t[45]=ce):ce=t[45];",
    "return ce}",
    "function wgs(e){",
    "let n=e.submenu,o=n.title==null?null:(0,H1.jsx)(hH.Title,{children:n.title}),l=n.options.map(Tgs);return [o,l]}",
    "function Tgs(e){return(0,H1.jsx)(hH.Item,{RightIcon:e.selected?fv:void 0,onSelect:t=>{t.preventDefault(),e.onSelect()},children:e.label},e.id)}",
    "function XVs(){",
    "id:`composer.intelligenceDropdown.model.title`;",
    "let g=fragment,ie=g;let fe;",
    "id:`composer.intelligenceDropdown.model.rowLabel`;}",
  ].join("");
}

function modelPickerPowerBundleFixture() {
  return [
    "function ARe(e,{includeUltraInSlider:t=!1,removeXHigh:n=!1}={}){let r=PRe((t?[...FRe,URe]:FRe).filter(({reasoningEffort:e})=>!n||e!==`xhigh`),e);if(r.length>=3)return r;let i=PRe(IRe.filter(({reasoningEffort:e})=>!n||e!==`xhigh`),e);return i.length>=3?i:[]}",
    "function MRe(e){return e?.flatMap(({displayName:e,model:t,supportedReasoningEfforts:n})=>{let r=e==null?`Custom`:e,i=n.flatMap(({reasoningEffort:e})=>[e]);return(i.length>0?i:[`medium`]).map(e=>({id:`${t}:${e}`,model:t,modelLabel:r,reasoningEffort:e}))})??[]}",
    "function PRe(e,t){return e.flatMap((e,n)=>t?.some(t=>t.model===e.model&&t.supportedReasoningEfforts.some(({reasoningEffort:t})=>t===e.reasoningEffort))?[{...e,powerSettingIndex:n}]:[])}",
    "var FRe=[{id:`gpt-5.6-terra:low`,model:`gpt-5.6-terra`,modelLabel:`5.6 Terra`,reasoningEffort:`low`},{id:`gpt-5.6-sol:low`,model:`gpt-5.6-sol`,modelLabel:`5.6 Sol`,reasoningEffort:`low`},{id:`gpt-5.6-sol:medium`,model:`gpt-5.6-sol`,modelLabel:`5.6 Sol`,reasoningEffort:`medium`},{id:`gpt-5.6-sol:high`,model:`gpt-5.6-sol`,modelLabel:`5.6 Sol`,reasoningEffort:`high`},{id:`gpt-5.6-sol:xhigh`,model:`gpt-5.6-sol`,modelLabel:`5.6 Sol`,reasoningEffort:`xhigh`}];",
    "var URe={id:`gpt-5.6-sol:ultra`,model:`gpt-5.6-sol`,modelLabel:`5.6 Sol`,reasoningEffort:`ultra`};",
    "var IRe=[{id:`gpt-5.6-terra:low`,model:`gpt-5.6-terra`,modelLabel:`5.6 Terra`,reasoningEffort:`low`},{id:`gpt-5.6-terra:medium`,model:`gpt-5.6-terra`,modelLabel:`5.6 Terra`,reasoningEffort:`medium`},{id:`gpt-5.6-terra:high`,model:`gpt-5.6-terra`,modelLabel:`5.6 Terra`,reasoningEffort:`high`},{id:`gpt-5.6-terra:xhigh`,model:`gpt-5.6-terra`,modelLabel:`5.6 Terra`,reasoningEffort:`xhigh`}];",
  ].join("");
}

function filteredGpt56Models(enabledReasoningEfforts) {
  const enabled = new Set(enabledReasoningEfforts);
  return [
    {
      displayName: "GPT-5.6-Terra",
      model: "gpt-5.6-terra",
      supportedReasoningEfforts: ["low", "medium", "high", "xhigh"]
        .filter((reasoningEffort) => enabled.has(reasoningEffort))
        .map((reasoningEffort) => ({ reasoningEffort })),
    },
    {
      displayName: "GPT-5.6-Sol",
      model: "gpt-5.6-sol",
      supportedReasoningEfforts: ["low", "medium", "high", "xhigh", "max", "ultra"]
        .filter((reasoningEffort) => enabled.has(reasoningEffort))
        .map((reasoningEffort) => ({ reasoningEffort })),
    },
  ];
}

const LOCALE_KEYS_ASSET = "assets/locales/keys.4b3fe023b4a1cd76.json.codex-gzip";

function localeValuesAsset(locale) {
  return `assets/locales/${locale}.keys.4b3fe023b4a1cd76.568fc325f482a18b.json.codex-gzip`;
}

// The official compressed catalogs are index-aligned arrays: one shared key
// list and one value list per locale.
function simplifiedChineseCatalog() {
  const entries = {
    "/+SIoK": "升级至 Plus",
    "composer.mode.local.reasoning.low.label": "低",
    "composer.mode.local.reasoning.none.label": "无",
    "composer.mode.local.reasoning.minimal.label": "极低",
    "composer.mode.local.reasoning.medium.label": "中",
    "composer.mode.local.reasoning.high.label": "高",
    "composer.mode.local.reasoning.xhigh.label": "极高",
    "composer.mode.local.reasoning.max.label": "最高",
    "composer.mode.local.reasoning.ultra.label": "极高",
    zaMBO4: "升级",
  };
  return { keys: Object.keys(entries), values: Object.values(entries) };
}

// Official 26.1201 locale chunk: the module fetches and zips both catalogs.
function localeChunkFixture(chunk, moduleId, locale) {
  return `export const __rspack_esm_ids=[${chunk}];export const __webpack_modules__={${moduleId}(e,o,s){` +
    's.a(e,async function(e,a){try{async function t(e){let o=await fetch(s.p+e);if(!o.ok)throw Error(' +
    '"Could not load locale catalog: "+o.status);return new Response(o.body.pipeThrough(new DecompressionStream(' +
    '"gzip"))).json()}s.r(o);let[e,c]=await Promise.all([' +
    `t("${LOCALE_KEYS_ASSET}"),t("${localeValuesAsset(locale)}")]);` +
    "o.default=Object.fromEntries(e.map((e,o)=>[e,c[o]])),a()}catch(e){a(e)}},1)}};";
}

function localeLoaderFixture(entries, { retiredBind = false } = {}) {
  return "export const __rspack_esm_ids=[475694];" +
    "export const __webpack_modules__={abcd(e,t,i){let n={" +
    entries.map(([locale, chunk, moduleId]) =>
      `"../locales/${locale}.json":function(){return i.e(${chunk}).then(` +
        (retiredBind ? `i.bind(i,"${moduleId}"))}` : `()=>i("${moduleId}"))}`)).join(",") +
    "}}};";
}

function writeGzipJson(filePath, value) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(filePath, zlib.gzipSync(Buffer.from(JSON.stringify(value))));
}

function readGzipJson(filePath) {
  return JSON.parse(zlib.gunzipSync(fs.readFileSync(filePath)));
}

function writeLocaleApp(root, {
  loaders = [["zh-CN", 547807, "F4or"], ["zh-TW", 645427, "nQdE"]],
  retiredBind = false,
  zhCnChunk = localeChunkFixture(547807, "F4or", "zh-CN"),
  catalog = simplifiedChineseCatalog(),
  writeValues = true,
} = {}) {
  const assetsDir = path.join(root, "webview", "assets");
  fs.mkdirSync(path.join(assetsDir, "async"), { recursive: true });
  fs.writeFileSync(path.join(assetsDir, "348410.09aab3f377.js"), "export const entry=1;");
  fs.writeFileSync(path.join(assetsDir, "async", "475694.7a62fe1312.js"), localeLoaderFixture(loaders, { retiredBind }));
  fs.writeFileSync(path.join(assetsDir, "async", "547807.a947648a6c.js"), zhCnChunk);
  fs.writeFileSync(path.join(assetsDir, "async", "645427.7a4cbb5155.js"), localeChunkFixture(645427, "nQdE", "zh-TW"));
  writeGzipJson(path.join(root, "webview", LOCALE_KEYS_ASSET), catalog.keys);
  if (writeValues) writeGzipJson(path.join(root, "webview", localeValuesAsset("zh-CN")), catalog.values);
  writeGzipJson(path.join(root, "webview", localeValuesAsset("zh-TW")),
    catalog.values.map((value) => value === "无" ? "無" : value));
  return {
    assetsDir,
    zhCnValues: path.join(root, "webview", localeValuesAsset("zh-CN")),
    zhTwValues: path.join(root, "webview", localeValuesAsset("zh-TW")),
  };
}

// Official 26.1029.61003 rspack webview settings registry: the shared limits
// object is consumed by both settings schemas and re-exported to the UI.
function uiFontSizeBundleFixture() {
  return [
    "export const __rspack_esm_id=976185;export const __rspack_esm_ids=[976185];export const __webpack_modules__={",
    'segj(e,t,n){var r=n("ASxG"),l=n("y2Fs");let c={sans:{min:11,max:16},code:{min:8,max:24}},u={',
    'sansFontSize:(0,l.IZ)({agentAccess:"read-write",default:14,description:"Base UI font size",key:"sansFontSize",schema:r.number().min(c.sans.min).max(c.sans.max)}),',
    'codeFontSize:(0,l.IZ)({agentAccess:"read-write",default:12,description:"Code font size",key:"codeFontSize",schema:r.number().min(c.code.min).max(c.code.max)})',
    "};n.d(t,{Y:()=>c,u:()=>u})}};",
  ].join("");
}

// Official rspack main-process entry, worker and webview settings-chunk shape:
// the registry is inlined as module-local constants consumed by both schemas.
function uiFontSizeMainProcessFixture() {
  return [
    "function settingsRegistry(o,setting){",
    "let rF=11,rZ=16,rW=8,rq=24,rB={",
    'sansFontSize:setting({agentAccess:"read-write",default:14,description:"Base UI font size",key:"sansFontSize",schema:o.number().min(rF).max(rZ)}),',
    'codeFontSize:setting({agentAccess:"read-write",default:12,description:"Code font size",key:"codeFontSize",schema:o.number().min(rW).max(rq)})',
    "};return rB}",
  ].join("");
}

function evaluateMainProcessFontSizeRegistry(source) {
  const schema = () => ({
    min(value) {
      this.minValue = value;
      return this;
    },
    max(value) {
      this.maxValue = value;
      return this;
    },
  });
  return Function(`${source};return settingsRegistry;`)()({ number: schema }, (value) => value);
}

function uiFontSizeContext(overrides = {}) {
  return {
    feature: {
      manifest: {
        tweaks: {
          appearance: {
            uiFontSize: {
              enabled: false,
              max: DEFAULT_MAX_UI_FONT_SIZE,
            },
          },
        },
      },
      settings: {
        tweaks: {
          appearance: {
            uiFontSize: {
              enabled: true,
              ...overrides,
            },
          },
        },
      },
    },
  };
}

function createUiFontSizeExtractedApp() {
  const extractedDir = fs.mkdtempSync(path.join(os.tmpdir(), "ui-font-size-app-"));
  const buildDir = path.join(extractedDir, ".vite", "build");
  const webviewDir = path.join(extractedDir, "webview", "assets");
  fs.mkdirSync(buildDir, { recursive: true });
  fs.mkdirSync(path.join(webviewDir, "async"), { recursive: true });
  // Official 26.1201 layout: seven main-process bundles and two webview
  // chunks each carry their own copy of the settings registry.
  const targets = [
    path.join(buildDir, "app-server-host-512-0123456789abcdef.js"),
    path.join(buildDir, "app-server-host-817-0123456789abcdef.js"),
    path.join(buildDir, "chat-search-worker.js"),
    path.join(buildDir, "early-bootstrap.js"),
    path.join(buildDir, "runtime-probe-worker.js"),
    path.join(buildDir, "sqlite-writer.js"),
    path.join(buildDir, "thread-catalog-entry-worker.js"),
    path.join(webviewDir, "async", "181185.6a5b33b6ba.js"),
    path.join(webviewDir, "async", "456265.96fe78aa79.js"),
  ];
  assert.equal(targets.length, EXPECTED_FONT_SIZE_BUNDLE_COUNT);
  for (const [index, target] of targets.entries()) {
    fs.writeFileSync(
      target,
      index < EXPECTED_BUILD_FONT_SIZE_BUNDLE_COUNT ? uiFontSizeMainProcessFixture() : uiFontSizeBundleFixture(),
    );
  }
  fs.writeFileSync(path.join(buildDir, "early-bootstrap-916-0123456789abcdef.js"), "console.log('chunk');");
  fs.writeFileSync(path.join(buildDir, "unrelated.js"), "console.log('unrelated');");
  fs.writeFileSync(path.join(webviewDir, "782259.0123456789.js"), "console.log('entry');");
  fs.writeFileSync(path.join(webviewDir, "async", "24191.7b05d5cf83.js"), "console.log('unrelated');");
  return { extractedDir, targets };
}

function applyPatchTwice(source, context) {
  const patched = applySidebarProjectNameStylePatch(source, context);
  assert.equal(applySidebarProjectNameStylePatch(patched, context), patched);
  return patched;
}

function copyFeatureTo(featuresRoot) {
  const featureDir = path.join(featuresRoot, "ui-tweaks");
  fs.mkdirSync(featureDir, { recursive: true });
  for (const name of ["feature.json", "README.md", "patch.js"]) {
    fs.copyFileSync(path.join(__dirname, name), path.join(featureDir, name));
  }
  fs.cpSync(path.join(__dirname, "patches"), path.join(featureDir, "patches"), { recursive: true });
}

function withCapturedWarns(fn) {
  const warnings = [];
  const originalWarn = console.warn;
  console.warn = (message) => warnings.push(String(message));
  try {
    return { value: fn(), warnings };
  } finally {
    console.warn = originalWarn;
  }
}

test("ui-tweaks is discoverable and disabled until listed in features.json", () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "ui-tweaks-feature-"));
  try {
    const featuresRoot = path.join(tempDir, "linux-features");
    fs.mkdirSync(featuresRoot, { recursive: true });
    copyFeatureTo(featuresRoot);
    fs.writeFileSync(path.join(featuresRoot, "features.example.json"), '{"enabled":[]}\n');

    const manifests = discoverLinuxFeatureManifests({ featuresRoot });
    assert.equal(manifests.length, 1);
    assert.equal(manifests[0].id, "ui-tweaks");
    assert.equal(manifests[0].manifest.defaultEnabled, false);
    assert.deepEqual(loadLinuxFeaturePatchDescriptors({ featuresRoot }), []);

    fs.writeFileSync(path.join(featuresRoot, "features.json"), '{"enabled":["ui-tweaks"]}\n');
    const descriptors = loadLinuxFeaturePatchDescriptors({ featuresRoot });
    assert.deepEqual(
      descriptors.map((descriptor) => [descriptor.id, descriptor.phase, descriptor.ciPolicy]),
      [
        ["feature:ui-tweaks:sidebar-project-name-style", "webview-asset", "optional"],
        [
          "feature:ui-tweaks:extended-ui-font-size",
          "extracted-app:post-webview",
          "optional",
        ],
        ["feature:ui-tweaks:model-picker-default-advanced-view", "webview-asset", "optional"],
        ["feature:ui-tweaks:model-picker-inline-model-list", "webview-asset", "optional"],
        [
          "feature:ui-tweaks:model-picker-dynamic-supported-reasoning-efforts",
          "webview-asset",
          "optional",
        ],
        [
          "feature:ui-tweaks:reasoning-effort-labels-english",
          "extracted-app:post-webview",
          "optional",
        ],
        ["feature:ui-tweaks:appearance-dock-icon-main-process", "main-bundle", "optional"],
        ["feature:ui-tweaks:appearance-dock-icon-settings-row", "webview-asset", "optional"],
        ["feature:ui-tweaks:home-suggested-prompts-main-process", "main-bundle", "optional"],
        ["feature:ui-tweaks:home-suggested-prompts-feature-sync", "webview-asset", "optional"],
        ["feature:ui-tweaks:home-suggested-prompts-app-page", "webview-asset", "optional"],
        ["feature:ui-tweaks:home-suggested-prompts-work-page", "webview-asset", "optional"],
        ["feature:ui-tweaks:home-suggested-prompts-settings-row", "webview-asset", "optional"],
        ["feature:ui-tweaks:home-suggested-prompts-content", "webview-asset", "optional"],
        ["feature:ui-tweaks:appearance-custom-font-input", "webview-asset", "optional"],
        ["feature:ui-tweaks:selected-text-more-details", "extracted-app:post-webview", "optional"],
        ["feature:ui-tweaks:selected-text-annotation-submit", "extracted-app:post-webview", "optional"],
      ],
    );
    const modelPickerDescriptors = descriptors.filter((descriptor) =>
      descriptor.id.includes(":model-picker-"),
    );
    assert.equal(modelPickerDescriptors.length, 3);
    assert.ok(
      modelPickerDescriptors.every((descriptor) => typeof descriptor.enabled === "function"),
    );
    assert.ok(modelPickerDescriptors.every((descriptor) => descriptor.enabled({}) === false));
    const uiFontSizeDescriptor = descriptors.find((descriptor) =>
      descriptor.id.endsWith(":extended-ui-font-size"),
    );
    assert.equal(typeof uiFontSizeDescriptor?.enabled, "function");
    assert.equal(uiFontSizeDescriptor.enabled({}), false);
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

test("UI font size tweak raises the shared input and schema maximum", () => {
  const source = uiFontSizeBundleFixture();
  const patched = applyUiFontSizePatch(source, uiFontSizeContext());
  const modules = Function(`${patched.replaceAll("export const ", "const ")};return __webpack_modules__;`)();
  const exports = {};
  const schema = () => ({
    min(value) {
      this.minValue = value;
      return this;
    },
    max(value) {
      this.maxValue = value;
      return this;
    },
  });
  const requireModule = (id) => ({ ASxG: { number: schema }, y2Fs: { IZ: (value) => value } })[id];
  requireModule.d = (target, getters) => {
    for (const [name, get] of Object.entries(getters)) Object.defineProperty(target, name, { get });
  };
  modules.segj({}, exports, requireModule);
  const state = { limits: exports.Y, setting: exports.u.sansFontSize };

  assert.deepEqual(state.limits, {
    sans: { min: 11, max: DEFAULT_MAX_UI_FONT_SIZE },
    code: { min: 8, max: 24 },
  });
  assert.equal(state.setting.schema.maxValue, DEFAULT_MAX_UI_FONT_SIZE);
  assert.equal(exports.u.codeFontSize.schema.maxValue, 24);
  assert.match(patched, new RegExp(UI_FONT_SIZE_RUNTIME_MARKER));
  assert.equal((patched.match(new RegExp(UI_FONT_SIZE_RUNTIME_MARKER, "g")) ?? []).length, 1);
  assert.equal(applyUiFontSizePatch(patched, uiFontSizeContext()), patched);
});

test("UI font size tweak atomically patches all nine current runtime registries", () => {
  const { extractedDir, targets } = createUiFontSizeExtractedApp();
  try {
    const discovery = findUiFontSizeBundles(extractedDir);
    assert.equal(discovery.candidates.length, EXPECTED_FONT_SIZE_BUNDLE_COUNT);

    const result = applyUiFontSizeAppPatch(extractedDir, uiFontSizeContext({ max: 32 }));
    assert.equal(result.matched, EXPECTED_FONT_SIZE_BUNDLE_COUNT);
    assert.equal(result.changed, EXPECTED_FONT_SIZE_BUNDLE_COUNT);
    for (const [index, target] of targets.entries()) {
      const source = fs.readFileSync(target, "utf8");
      assert.match(source, index < EXPECTED_BUILD_FONT_SIZE_BUNDLE_COUNT ? /rZ=32\/\*/ : /sans:\{min:11,max:32\/\*/);
      assert.match(source, new RegExp(UI_FONT_SIZE_RUNTIME_MARKER));
    }
    const registry = evaluateMainProcessFontSizeRegistry(fs.readFileSync(targets[3], "utf8"));
    assert.equal(registry.sansFontSize.schema.maxValue, 32);
    assert.equal(registry.codeFontSize.schema.maxValue, 24);

    const repeated = applyUiFontSizeAppPatch(extractedDir, uiFontSizeContext({ max: 32 }));
    assert.equal(repeated.matched, EXPECTED_FONT_SIZE_BUNDLE_COUNT);
    assert.equal(repeated.changed, 0);
  } finally {
    fs.rmSync(extractedDir, { recursive: true, force: true });
  }
});

test("UI font size app patch rejects missing, duplicate, and mixed registries byte-identically", () => {
  for (const mutate of [
    ({ targets }) => fs.rmSync(targets[1]),
    ({ targets }) => fs.rmSync(targets[3]),
    ({ extractedDir }) =>
      fs.writeFileSync(
        path.join(extractedDir, ".vite", "build", "duplicate.js"),
        uiFontSizeBundleFixture(),
      ),
    ({ targets }) =>
      fs.writeFileSync(
        targets[0],
        applyUiFontSizePatch(fs.readFileSync(targets[0], "utf8"), uiFontSizeContext()),
      ),
    ({ targets }) =>
      fs.writeFileSync(
        targets[0],
        fs.readFileSync(targets[0], "utf8") + `/*${UI_FONT_SIZE_RUNTIME_MARKER}*/`,
      ),
    ({ targets }) => {
      for (const target of targets) {
        fs.writeFileSync(
          target,
          applyUiFontSizePatch(fs.readFileSync(target, "utf8"), uiFontSizeContext()),
        );
      }
      fs.writeFileSync(
        targets[0],
        applyUiFontSizePatch(uiFontSizeBundleFixture(), uiFontSizeContext({ max: 32 })),
      );
    },
  ]) {
    const fixture = createUiFontSizeExtractedApp();
    try {
      mutate(fixture);
      const before = fixture.targets
        .filter((target) => fs.existsSync(target))
        .map((target) => [target, fs.readFileSync(target, "utf8")]);
      const { value: result, warnings } = withCapturedWarns(() =>
        applyUiFontSizeAppPatch(fixture.extractedDir, uiFontSizeContext()),
      );

      assert.equal(result.matched, 0);
      assert.equal(result.changed, 0);
      assert.equal(warnings.length, 1);
      for (const [target, source] of before) {
        assert.equal(fs.readFileSync(target, "utf8"), source);
      }
    } finally {
      fs.rmSync(fixture.extractedDir, { recursive: true, force: true });
    }
  }
});

test("UI font size discovery finds the signed official main and rspack webview registries", {
  skip: process.env.CODEX_SIGNED_EXTRACTED_APP ? false : "CODEX_SIGNED_EXTRACTED_APP is not set",
}, () => {
  const root = process.env.CODEX_SIGNED_EXTRACTED_APP;
  const discovery = findUiFontSizeBundles(root);
  assert.equal(discovery.reason, null);
  assert.equal(discovery.candidates.length, EXPECTED_FONT_SIZE_BUNDLE_COUNT);
  const relative = discovery.candidates.map(({ filePath }) => path.relative(root, filePath));
  assert.equal(relative.filter((name) => name.startsWith(path.join(".vite", "build"))).length,
    EXPECTED_BUILD_FONT_SIZE_BUNDLE_COUNT);
  assert.equal(relative.filter((name) => name.startsWith(path.join("webview", "assets", "async"))).length,
    EXPECTED_WEBVIEW_FONT_SIZE_BUNDLE_COUNT);
  for (const { source, state } of discovery.candidates) {
    assert.equal(state, "current");
    const patched = applyUiFontSizePatch(source, uiFontSizeContext({ max: 32 }));
    assert.equal(fontSizeLimitContract(patched), "applied");
    assert.equal(applyUiFontSizePatch(patched, uiFontSizeContext({ max: 32 })), patched);
  }
});

test("sidebar project descriptor needles select one signed official chunk", {
  skip: process.env.CODEX_SIGNED_EXTRACTED_APP ? false : "CODEX_SIGNED_EXTRACTED_APP is not set",
}, () => {
  const { findWebviewAssetsContaining } = require("../../scripts/patches/lib/assets.js");
  const root = process.env.CODEX_SIGNED_EXTRACTED_APP;
  const descriptor = patches.find((patch) => patch.id === "sidebar-project-name-style");
  const candidates = findWebviewAssetsContaining(root, descriptor.assetNeedles);
  const labels = findWebviewAssetsContaining(root, PROJECT_NAME_LABEL_MARKERS);
  assert.equal(candidates.length, 1);
  assert.equal(labels.length, 1);
  assert.notEqual(labels[0], candidates[0]);
  const source = fs.readFileSync(path.join(root, "webview", "assets", candidates[0]), "utf8");
  assert.equal(descriptor.assetMatch(source), true);
  const patched = descriptor.apply(source, {});
  assert.notEqual(patched, source);
  assert.ok(patched.includes(RUNTIME_MARKER));
  assert.equal(descriptor.apply(patched, {}), patched);
});

test("UI font size tweak is disabled by default and accepts a custom maximum", () => {
  const source = uiFontSizeBundleFixture();
  const featureJson = JSON.parse(fs.readFileSync(path.join(__dirname, "feature.json"), "utf8"));
  const defaultContext = { feature: { manifest: featureJson } };
  const customContext = uiFontSizeContext({ max: 32 });

  assert.equal(featureJson.tweaks.appearance.uiFontSize.enabled, false);
  assert.equal(featureJson.tweaks.appearance.uiFontSize.max, DEFAULT_MAX_UI_FONT_SIZE);
  assert.equal(applyUiFontSizePatch(source, defaultContext), source);
  assert.match(applyUiFontSizePatch(source, customContext), /sans:\{min:11,max:32\/\*/);
  assert.equal(normalizedMaxUiFontSize(customContext), 32);
});

test("invalid UI font size maxima warn and fall back to the safe default", () => {
  for (const max of [16, 24.5, MAX_CONFIGURABLE_UI_FONT_SIZE + 1, "32"]) {
    const context = uiFontSizeContext({ max });
    const { value, warnings } = withCapturedWarns(() =>
      applyUiFontSizePatch(uiFontSizeBundleFixture(), context),
    );

    assert.match(value, new RegExp(`sans:\\{min:11,max:${DEFAULT_MAX_UI_FONT_SIZE}\\/\\*`));
    assert.equal(warnings.length, 1);
    assert.match(
      warnings[0],
      new RegExp(
        `must be an integer from ${MIN_EXTENDED_UI_FONT_SIZE} ` +
          `to ${MAX_CONFIGURABLE_UI_FONT_SIZE}`,
      ),
    );
  }
});

test("UI font size tweak raises only the main-process sans schema constant", () => {
  const source = uiFontSizeMainProcessFixture();
  assert.equal(fontSizeLimitContract(source), "current");
  const before = evaluateMainProcessFontSizeRegistry(source);
  assert.equal(before.sansFontSize.schema.maxValue, 16);
  const patched = applyUiFontSizePatch(source, uiFontSizeContext({ max: 40 }));
  assert.equal(fontSizeLimitContract(patched), "applied");
  const after = evaluateMainProcessFontSizeRegistry(patched);
  assert.equal(after.sansFontSize.schema.minValue, 11);
  assert.equal(after.sansFontSize.schema.maxValue, 40);
  assert.equal(after.codeFontSize.schema.minValue, 8);
  assert.equal(after.codeFontSize.schema.maxValue, 24);
  assert.equal(applyUiFontSizePatch(patched, uiFontSizeContext({ max: 40 })), patched);
});

test("main-process UI font size constants require both schema bindings", () => {
  const source = uiFontSizeMainProcessFixture();
  for (const [mutated, state] of [
    [source.replace(".min(rF).max(rZ)", ".min(rF).max(rq)"), "absent"],
    [source.replace(".min(rW).max(rq)", ".min(rW).max(rZ)"), "absent"],
    [source.replace('key:"sansFontSize"', 'key:"otherFontSize"'), "absent"],
    [source.replace("rZ=16", "rZ=18"), "absent"],
    [source.replace("rq=24,", "rq=24,a1=11,a2=16,a3=8,a4=24,"), "current"],
    [source + source, "absent"],
    [source + `/*${UI_FONT_SIZE_RUNTIME_MARKER}*/`, "drifted"],
  ]) {
    assert.equal(fontSizeLimitContract(mutated), state);
  }
});

test("UI font size drift and duplicate contracts fail closed", () => {
  for (const source of [
    "var limits={sans:{min:11,max:17},code:{min:8,max:24}};",
    uiFontSizeBundleFixture() + uiFontSizeBundleFixture(),
  ]) {
    const { value, warnings } = withCapturedWarns(() =>
      applyUiFontSizePatch(source, {
        ...uiFontSizeContext(),
        warnOnMissingMarkers: true,
      }),
    );

    assert.equal(value, source);
    assert.equal(warnings.length, 1);
    assert.match(warnings[0], /unique current UI and code font size limits/);
  }
});

test("model picker descriptors target the current state and menu bundles", () => {
  const stateAsset = "app-initial-BTphDPeq.js";
  const effortAsset = stateAsset;

  assert.match(stateAsset, MODEL_PICKER_STATE_ASSET_PATTERN);
  assert.match(stateAsset, MODEL_PICKER_INLINE_ASSET_PATTERN);
  assert.match(effortAsset, MODEL_PICKER_EFFORT_ASSET_PATTERN);

  // Current-package-only targeting must not retain previous chunks as fallbacks.
  assert.doesNotMatch(
    "app-initial~app-main~page-CMpPiY3-.js",
    MODEL_PICKER_STATE_ASSET_PATTERN,
  );
});

test("model picker opens advanced view and renders model choices inline", () => {
  const stateSource = modelPickerStateBundleFixture();
  const menuSource = modelPickerMenuBundleFixture();
  const patchedState = applyDefaultAdvancedViewPatch(stateSource);
  const patchedMenu = applyInlineModelListPatch(menuSource);
  const H1 = {
    Fragment: Symbol("Fragment"),
    jsx: (type, props, key) => ({ key, props, type }),
    jsxs: (type, props, key) => ({ key, props, type }),
  };
  const hH = { Item: Symbol("Item"), Title: Symbol("Title") };
  const renderAdvancedModelList = Function(
    "H1",
    "hH",
    "fv",
    `${patchedMenu};return Cgs;`,
  )(H1, hH, Symbol("Selected"));
  const selected = [];
  const modelOptions = [
    {
      id: "gpt-5.6-terra",
      label: "5.6 Terra",
      onSelect: () => selected.push("gpt-5.6-terra"),
      selected: false,
    },
    {
      id: "gpt-5.6-sol",
      label: "5.6 Sol",
      onSelect: () => selected.push("gpt-5.6-sol"),
      selected: true,
    },
  ];
  const rendered = renderAdvancedModelList({
    advancedConfig: { model: { label: "Model", options: modelOptions } },
    hideAdvancedSubmenus: false,
  });

  assert.match(patchedState, ADVANCED_MENU_VIEW_PATTERN);
  assert.doesNotMatch(patchedState, SIMPLE_MENU_VIEW_PATTERN);
  assert.match(patchedState, /useState\)\(`advanced`\)/);
  assert.doesNotMatch(patchedState, /useState\)\(`simple`\)/);
  assert.match(patchedMenu, new RegExp(INLINE_MODEL_LIST_RUNTIME_MARKER));
  assert.equal(
    (patchedMenu.match(new RegExp(INLINE_MODEL_LIST_RUNTIME_MARKER, "g")) ?? []).length,
    1,
  );
  assert.match(patchedMenu, /children:\[Ce,se\]/);
  assert.doesNotMatch(patchedMenu, /children:\[ie,\/\*codex-linux-inline-model-list\*\//);
  assert.equal(rendered.type, H1.Fragment);
  assert.equal(rendered.props.children[0].type, hH.Title);
  assert.equal(rendered.props.children[0].props.children, "Model");
  assert.equal(rendered.props.children[1].type, "div");
  assert.deepEqual(
    rendered.props.children[1].props.children.map((item) => item.props.children),
    ["5.6 Terra", "5.6 Sol"],
  );
  assert.ok(rendered.props.children[1].props.children.every((item) => item.type === hH.Item));
  assert.ok(
    rendered.props.children[1].props.children.every((item) => !modelOptions.includes(item)),
  );
  let prevented = false;
  rendered.props.children[1].props.children[1].props.onSelect({
    preventDefault: () => {
      prevented = true;
    },
  });
  assert.equal(prevented, true);
  assert.deepEqual(selected, ["gpt-5.6-sol"]);
  assert.equal(
    renderAdvancedModelList({
      advancedConfig: { model: { label: "Model", options: modelOptions } },
      hideAdvancedSubmenus: true,
    }),
    null,
  );
  assert.equal(
    renderAdvancedModelList({
      advancedConfig: { model: null },
      hideAdvancedSubmenus: false,
    }),
    null,
  );
  assert.equal(applyDefaultAdvancedViewPatch(patchedState), patchedState);
  assert.equal(applyInlineModelListPatch(patchedMenu), patchedMenu);
});

test("GPT-5.6 Power slider follows reasoning efforts enabled in settings", () => {
  const source = modelPickerPowerBundleFixture();
  const patched = applyDynamicSupportedReasoningEffortsPatch(source);
  const resolvePowerSelections = Function(`${patched};return ARe;`)();

  assert.match(patched, new RegExp(DYNAMIC_POWER_EFFORTS_RUNTIME_MARKER));
  assert.equal(applyDynamicSupportedReasoningEffortsPatch(patched), patched);
  assert.deepEqual(
    resolvePowerSelections(filteredGpt56Models(["low", "medium", "high", "xhigh", "max"]))
      .map(({ id }) => id),
    [
      "gpt-5.6-terra:low",
      "gpt-5.6-sol:low",
      "gpt-5.6-sol:medium",
      "gpt-5.6-sol:high",
      "gpt-5.6-sol:xhigh",
      "gpt-5.6-sol:max",
    ],
  );
  assert.deepEqual(
    resolvePowerSelections(filteredGpt56Models(["low", "medium", "high", "xhigh"]))
      .map(({ id }) => id),
    [
      "gpt-5.6-terra:low",
      "gpt-5.6-sol:low",
      "gpt-5.6-sol:medium",
      "gpt-5.6-sol:high",
      "gpt-5.6-sol:xhigh",
    ],
  );
  assert.deepEqual(
    resolvePowerSelections(
      filteredGpt56Models(["low", "medium", "high", "xhigh", "ultra"]),
      { includeUltraInSlider: true },
    ).map(({ id }) => id),
    [
      "gpt-5.6-terra:low",
      "gpt-5.6-sol:low",
      "gpt-5.6-sol:medium",
      "gpt-5.6-sol:high",
      "gpt-5.6-sol:xhigh",
      "gpt-5.6-sol:ultra",
    ],
  );
});

test("GPT-5.6 Power slider effort patch fails soft when upstream markers drift", () => {
  const source = "function modelPickerPowerSelections(){return []}";
  const { value, warnings } = withCapturedWarns(() =>
    applyDynamicSupportedReasoningEffortsPatch(source, { warnOnMissingMarkers: true }),
  );

  assert.equal(value, source);
  assert.equal(warnings.length, 1);
  assert.match(warnings[0], /Could not find the supported reasoning effort mapper/);
});

test("model picker tweak is disabled by default and can be explicitly enabled", () => {
  const stateSource = modelPickerStateBundleFixture();
  const menuSource = modelPickerMenuBundleFixture();
  const featureJson = JSON.parse(fs.readFileSync(path.join(__dirname, "feature.json"), "utf8"));
  const defaultContext = {
    feature: {
      manifest: featureJson,
    },
  };
  const enabledContext = {
    feature: {
      manifest: featureJson,
      settings: {
        tweaks: {
          modelPicker: {
            showModelsByDefault: {
              enabled: true,
            },
          },
        },
      },
    },
  };

  assert.equal(featureJson.tweaks.modelPicker.showModelsByDefault.enabled, false);
  assert.equal(applyDefaultAdvancedViewPatch(stateSource, defaultContext), stateSource);
  assert.equal(applyInlineModelListPatch(menuSource, defaultContext), menuSource);
  assert.equal(
    applyDynamicSupportedReasoningEffortsPatch(modelPickerPowerBundleFixture(), defaultContext),
    modelPickerPowerBundleFixture(),
  );
  assert.match(
    applyDefaultAdvancedViewPatch(stateSource, enabledContext),
    ADVANCED_MENU_VIEW_PATTERN,
  );
  assert.match(
    applyInlineModelListPatch(menuSource, enabledContext),
    new RegExp(INLINE_MODEL_LIST_RUNTIME_MARKER),
  );
  assert.match(
    applyDynamicSupportedReasoningEffortsPatch(modelPickerPowerBundleFixture(), enabledContext),
    new RegExp(DYNAMIC_POWER_EFFORTS_RUNTIME_MARKER),
  );
});

test("model picker drift warns and leaves the asset unchanged", () => {
  const source = "console.log('model picker drifted');";
  const { value, warnings } = withCapturedWarns(() =>
    applyDefaultAdvancedViewPatch(source, { warnOnMissingMarkers: true }),
  );

  assert.equal(value, source);
  assert.equal(warnings.length, 1);
  assert.match(warnings[0], /^WARN: Could not find the persisted model picker view marker/);
});

test("model picker mixed, duplicate, and incomplete contracts fail closed", () => {
  const mixedState = modelPickerStateBundleFixture().replace(
    "`composer-model-picker-menu-view-v1`,`simple`",
    "`composer-model-picker-menu-view-v2`,`advanced`",
  );
  const duplicateMenu = modelPickerMenuBundleFixture() + modelPickerMenuBundleFixture();
  const incompleteMenu = modelPickerMenuBundleFixture().replace(
    "n.options.map(Tgs)",
    "n.options",
  );

  for (const [source, apply] of [
    [mixedState, applyDefaultAdvancedViewPatch],
    [duplicateMenu, applyInlineModelListPatch],
    [incompleteMenu, applyInlineModelListPatch],
  ]) {
    const { value, warnings } = withCapturedWarns(() =>
      apply(source, { warnOnMissingMarkers: true }),
    );
    assert.equal(value, source);
    assert.equal(warnings.length, 1);
  }
});

test("reasoning effort labels stay in English in the Simplified Chinese catalog", () => {
  const { keys, values } = simplifiedChineseCatalog();
  const patched = applyEnglishReasoningLabels(keys, values);

  assert.equal(
    Object.hasOwn(ENGLISH_REASONING_LABELS, "composer.mode.local.reasoning.low.label"),
    false,
  );
  for (const [key, label] of Object.entries(ENGLISH_REASONING_LABELS)) {
    assert.equal(patched[keys.indexOf(key)], label, key);
  }
  assert.equal(patched[keys.indexOf("composer.mode.local.reasoning.low.label")], "低");
  assert.equal(patched[keys.indexOf("/+SIoK")], "升级至 Plus");
  assert.equal(values[keys.indexOf("composer.mode.local.reasoning.none.label")], "无");
  assert.deepEqual(applyEnglishReasoningLabels(keys, patched), patched);
});

test("reasoning effort descriptor follows the zh-CN locale loader to its compressed catalog", () => {
  const [descriptor] = reasoningLabelDescriptors;
  assert.equal(descriptor.phase, "extracted-app:post-webview");
  assert.equal(descriptor.pattern, undefined);
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "ui-tweaks-zh-cn-"));
  try {
    const { keys } = simplifiedChineseCatalog();
    const app = writeLocaleApp(root);
    const zhTwBefore = fs.readFileSync(app.zhTwValues);
    const result = descriptor.apply(root, {});
    assert.deepEqual(result, {
      matched: 1,
      changed: 1,
      targets: [path.join("webview", localeValuesAsset("zh-CN"))],
    });
    const patched = readGzipJson(app.zhCnValues);
    for (const [key, label] of Object.entries(ENGLISH_REASONING_LABELS)) {
      assert.equal(patched[keys.indexOf(key)], label, key);
    }
    assert.deepEqual(fs.readFileSync(app.zhTwValues), zhTwBefore);
    const patchedBytes = fs.readFileSync(app.zhCnValues);
    assert.equal(descriptor.apply(root, {}).changed, 0);
    assert.deepEqual(fs.readFileSync(app.zhCnValues), patchedBytes);
    assert.equal(descriptor.enabled({
      feature: { settings: { tweaks: { reasoning: { keepEffortLabelsEnglish: { enabled: false } } } } },
    }), false);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("reasoning effort descriptor rejects missing, duplicate and mismatched locale contracts", () => {
  const drifted = simplifiedChineseCatalog();
  drifted.keys = drifted.keys.map((key) => key.replace(".ultra.label", ".ultra.missing"));
  const duplicated = simplifiedChineseCatalog();
  duplicated.keys.push("composer.mode.local.reasoning.high.label");
  duplicated.values.push("高");
  const misaligned = simplifiedChineseCatalog();
  misaligned.values.pop();
  const cases = [
    ["no loader", { loaders: [["zh-TW", 645427, "nQdE"]] }, /Expected one Simplified Chinese locale loader, found 0/],
    ["retired bind loader", { retiredBind: true }, /Expected one Simplified Chinese locale loader, found 0/],
    ["duplicate loader", { loaders: [["zh-CN", 547807, "F4or"], ["zh-CN", 547807, "F4or"]] },
      /Expected one Simplified Chinese locale loader, found 2/],
    ["missing chunk", { loaders: [["zh-CN", 547808, "F4or"]] }, /Expected one Simplified Chinese locale chunk 547808/],
    ["undeclared chunk", { zhCnChunk: localeChunkFixture(547808, "F4or", "zh-CN") },
      /does not declare rspack chunk 547807/],
    ["wrong module", { loaders: [["zh-CN", 547807, "zzzz"]] }, /Expected one Simplified Chinese compressed catalog/],
    ["wrong locale catalog", { zhCnChunk: localeChunkFixture(547807, "F4or", "zh-TW") },
      /Expected one Simplified Chinese compressed catalog/],
    ["missing catalog", { writeValues: false }, /compressed catalog .*zh-CN.* is missing/],
    ["misaligned catalog", { catalog: misaligned }, /Invalid Simplified Chinese compressed catalog/],
    ["drifted label", { catalog: drifted }, /composer\.mode\.local\.reasoning\.ultra\.label/],
    ["duplicate label", { catalog: duplicated }, /composer\.mode\.local\.reasoning\.high\.label/],
  ];
  for (const [name, options, expected] of cases) {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "ui-tweaks-zh-cn-"));
    try {
      const app = writeLocaleApp(root, options);
      const before = fs.existsSync(app.zhCnValues) ? fs.readFileSync(app.zhCnValues) : null;
      const { value, warnings } = withCapturedWarns(() => applyEnglishReasoningLabelsToApp(root, {}));
      assert.equal(value.matched, 0, name);
      assert.equal(value.changed, 0, name);
      assert.equal(warnings.length, 1, name);
      assert.match(warnings[0], expected, name);
      assert.match(value.reason, expected, name);
      assert.deepEqual(fs.existsSync(app.zhCnValues) ? fs.readFileSync(app.zhCnValues) : null, before, name);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  }
});

test("reasoning effort labels apply to the signed official compressed Simplified Chinese locale", {
  skip: process.env.CODEX_SIGNED_EXTRACTED_APP ? false : "CODEX_SIGNED_EXTRACTED_APP is not set",
}, (t) => {
  const signed = process.env.CODEX_SIGNED_EXTRACTED_APP;
  const signedAssets = path.join(signed, "webview", "assets");
  const names = ["", "async"].flatMap((directory) => fs.readdirSync(path.join(signedAssets, directory))
    .filter((name) => name.endsWith(".js"))
    .map((name) => directory ? `${directory}/${name}` : name));
  const loaders = names.filter((name) =>
    fs.readFileSync(path.join(signedAssets, name), "utf8").includes('"../locales/zh-CN.json":'));
  assert.equal(loaders.length, 1);
  const loaderSource = fs.readFileSync(path.join(signedAssets, loaders[0]), "utf8");
  const loader = /"\.\.\/locales\/zh-CN\.json":function\(\)\{return ([\w$]+)\.e\((\d+)\)\.then\(\(\)=>\1\("([^"\\]+)"\)\)\}/.exec(loaderSource);
  assert.ok(loader);
  const chunks = names.filter((name) => new RegExp(`^async/${loader[2]}\\.[0-9a-f]+\\.js$`).test(name));
  assert.equal(chunks.length, 1);
  const chunkSource = fs.readFileSync(path.join(signedAssets, chunks[0]), "utf8");
  const catalogs = [...chunkSource.matchAll(/"(assets\/locales\/(?:keys|zh-CN)[^"\\]+\.json\.codex-gzip)"/g)]
    .map((match) => match[1]);
  assert.equal(catalogs.length, 2);

  const copy = fs.mkdtempSync(path.join(os.tmpdir(), "ui-tweaks-current-zh-cn-"));
  t.after(() => fs.rmSync(copy, { recursive: true, force: true }));
  for (const relative of [loaders[0], chunks[0]].map((name) => path.join("webview", "assets", name))
    .concat(catalogs.map((name) => path.join("webview", name)))) {
    const target = path.join(copy, relative);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.copyFileSync(path.join(signed, relative), target);
  }
  const descriptor = require("./patch.js").descriptors.find((entry) =>
    entry.id === "reasoning-effort-labels-english");
  const applied = descriptor.apply(copy, {});
  assert.equal(applied.matched, 1);
  assert.equal(applied.changed, 1);
  assert.deepEqual(applied.targets, [path.join("webview", catalogs[1])]);
  const keys = readGzipJson(path.join(copy, "webview", catalogs[0]));
  const values = readGzipJson(path.join(copy, "webview", catalogs[1]));
  const original = readGzipJson(path.join(signed, "webview", catalogs[1]));
  for (const [key, label] of Object.entries(ENGLISH_REASONING_LABELS)) {
    assert.equal(values[keys.indexOf(key)], label, key);
  }
  assert.equal(values.length, original.length);
  assert.equal(values.filter((value, index) => value !== original[index]).length <=
    Object.keys(ENGLISH_REASONING_LABELS).length, true);
  assert.equal(descriptor.apply(copy, {}).changed, 0);
});

test("mixed upstream reasoning effort labels translate the remaining labels atomically", () => {
  const { keys, values } = simplifiedChineseCatalog();
  values[keys.indexOf("composer.mode.local.reasoning.medium.label")] = "Medium";
  const patched = applyEnglishReasoningLabels(keys, values);

  for (const [key, label] of Object.entries(ENGLISH_REASONING_LABELS)) {
    assert.equal(patched[keys.indexOf(key)], label, key);
  }
  assert.deepEqual(applyEnglishReasoningLabels(keys, patched), patched);
});

test("English reasoning effort labels can be disabled", () => {
  const context = {
    feature: {
      settings: {
        tweaks: {
          reasoning: {
            keepEffortLabelsEnglish: {
              enabled: false,
            },
          },
        },
      },
    },
  };
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "ui-tweaks-zh-cn-"));
  try {
    const app = writeLocaleApp(root);
    const before = fs.readFileSync(app.zhCnValues);
    assert.deepEqual(applyEnglishReasoningLabelsToApp(root, context), { matched: 0, changed: 0 });
    assert.deepEqual(fs.readFileSync(app.zhCnValues), before);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("sidebar project descriptor discovers the rspack chunk by semantic needles", () => {
  const descriptor = patches.find((patch) => patch.id === "sidebar-project-name-style");
  assert.equal(descriptor.pattern, undefined);
  assert.deepEqual(descriptor.assetNeedles, SIDEBAR_PROJECT_NAME_MARKERS);
  assert.ok(descriptor.assetNeedles.every((needle) => projectBundleFixture().includes(needle)));
  assert.equal(descriptor.assetMatch(projectBundleFixture()), true);
  assert.equal(
    descriptor.assetMatch(projectBundleFixture().replace(`sidebarProjectRow:"${PROJECT_ROW_ATTRIBUTE}"`, "")),
    false,
  );
  assert.equal(
    descriptor.assetMatch(projectBundleFixture().replace(
      `sidebarProjectRow:"${PROJECT_ROW_ATTRIBUTE}"`,
      `sidebarProjectRow:\`${PROJECT_ROW_ATTRIBUTE}\``,
    )),
    false,
  );
});

test("patch injects sidebar project-name stylesheet runtime once", () => {
  const context = {
    feature: {
      manifest: {
        tweaks: {
          sidebar: {
            projectName: {
              style: DEFAULT_PROJECT_NAME_STYLE,
            },
          },
        },
      },
      settings: {
        tweaks: {
          sidebar: {
            projectName: {
              style: "font-weight: 800 !important; color: red;",
            },
          },
        },
      },
    },
  };

  const patched = applyPatchTwice(projectBundleFixture(), context);

  assert.match(patched, new RegExp(STYLE_ID));
  assert.match(patched, new RegExp(RUNTIME_MARKER));
  assert.match(patched, /font-weight: 800 !important; color: red;/);
  assert.ok(
    patched.includes(JSON.stringify(sidebarProjectNameCss("font-weight: 800 !important; color: red;"))),
  );
  assert.equal((patched.match(new RegExp(STYLE_ID, "g")) ?? []).length, 1);
});

test("sidebar project name selector follows the semantic project-row marquee contract", () => {
  assert.equal(
    PROJECT_NAME_SELECTOR,
    `[${PROJECT_ROW_ATTRIBUTE}] [data-marquee-text]`,
  );
  assert.doesNotMatch(PROJECT_NAME_SELECTOR, /folder-row|text-fade-truncate/);
});

test("feature manifest defaults reach descriptor context through the feature loader", () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "ui-tweaks-manifest-defaults-"));
  try {
    const featuresRoot = path.join(tempDir, "linux-features");
    fs.mkdirSync(featuresRoot, { recursive: true });
    copyFeatureTo(featuresRoot);
    fs.writeFileSync(path.join(featuresRoot, "features.json"), '{"enabled":["ui-tweaks"]}\n');

    const [descriptor] = loadLinuxFeaturePatchDescriptors({ featuresRoot });
    const patched = descriptor.apply(projectBundleFixture(), {});

    assert.match(patched, /font-weight: 700 !important;/);
    assert.doesNotMatch(patched, /padding-top/);
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

test("default project name style is bold without changing fixed row geometry", () => {
  const featureJson = JSON.parse(fs.readFileSync(path.join(__dirname, "feature.json"), "utf8"));
  assert.equal(featureJson.tweaks.sidebar.projectName.style, DEFAULT_PROJECT_NAME_STYLE);
  assert.match(DEFAULT_PROJECT_NAME_STYLE, /font-weight:\s*700\s*!important/);
  assert.doesNotMatch(DEFAULT_PROJECT_NAME_STYLE, /(?:padding|margin|height)/i);
  assert.doesNotMatch(DEFAULT_PROJECT_NAME_STYLE, /color/i);
  assert.doesNotMatch(sidebarProjectNameCss(DEFAULT_PROJECT_NAME_STYLE), /#000|black/i);
});

test("feature settings override the tracked defaults through features.json", () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "ui-tweaks-settings-"));
  try {
    const featuresRoot = path.join(tempDir, "linux-features");
    fs.mkdirSync(featuresRoot, { recursive: true });
    copyFeatureTo(featuresRoot);
    fs.writeFileSync(
      path.join(featuresRoot, "features.json"),
      `${JSON.stringify(
        {
          enabled: ["ui-tweaks"],
          settings: {
            "ui-tweaks": {
              tweaks: {
                appearance: {
                  uiFontSize: {
                    enabled: true,
                    max: 32,
                  },
                },
                sidebar: {
                  projectName: {
                    style: "font-weight: 800 !important; color: red;",
                  },
                },
                modelPicker: {
                  showModelsByDefault: {
                    enabled: true,
                  },
                },
              },
            },
          },
        },
        null,
        2,
      )}\n`,
    );

    const descriptors = loadLinuxFeaturePatchDescriptors({ featuresRoot });
    const [descriptor] = descriptors;
    const patched = descriptor.apply(projectBundleFixture(), {});

    assert.match(patched, /font-weight: 800 !important; color: red;/);
    assert.ok(
      descriptors
        .filter((candidate) => candidate.id.includes(":model-picker-"))
        .every((candidate) => candidate.enabled({}) === true),
    );
    const uiFontSizeDescriptor = descriptors.find((candidate) =>
      candidate.id.endsWith(":extended-ui-font-size"),
    );
    assert.equal(uiFontSizeDescriptor.enabled({}), true);
    const fontSizeFixture = createUiFontSizeExtractedApp();
    try {
      const result = uiFontSizeDescriptor.apply(fontSizeFixture.extractedDir, {});
      assert.equal(result.changed, EXPECTED_FONT_SIZE_BUNDLE_COUNT);
      for (const target of fontSizeFixture.targets) {
        assert.match(fs.readFileSync(target, "utf8"), /(?:max:|=)32\/\*/);
      }
    } finally {
      fs.rmSync(fontSizeFixture.extractedDir, { recursive: true, force: true });
    }
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

test("invalid feature settings warn and fall back to defaults", () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "ui-tweaks-invalid-settings-"));
  try {
    const featuresRoot = path.join(tempDir, "linux-features");
    fs.mkdirSync(featuresRoot, { recursive: true });
    copyFeatureTo(featuresRoot);
    fs.writeFileSync(
      path.join(featuresRoot, "features.json"),
      '{"enabled":["ui-tweaks"],"settings":{"ui-tweaks":false}}\n',
    );

    const { value: descriptors, warnings } = withCapturedWarns(() =>
      loadLinuxFeaturePatchDescriptors({ featuresRoot }),
    );
    const patched = descriptors[0].apply(projectBundleFixture(), {});

    assert.match(warnings.join("\n"), /WARN: Linux feature 'ui-tweaks' settings/);
    assert.match(patched, /font-weight: 700 !important;/);
    assert.doesNotMatch(patched, /padding-top/);
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

test("patch skips unrelated assets", () => {
  const source = "console.log('not the sidebar');";
  const { value, warnings } = withCapturedWarns(() => applySidebarProjectNameStylePatch(source));

  assert.equal(value, source);
  assert.deepEqual(warnings, []);
});

test("drift warning returns source unchanged", () => {
  const source = [
    `let r={sidebarProjectRow:"${PROJECT_ROW_ATTRIBUTE}"};`,
    "function row(){return actions.sidebarProjectRow({collapsed:r,label:c,projectId:l})}",
  ].join("");

  const { value, warnings } = withCapturedWarns(() => applySidebarProjectNameStylePatch(source));

  assert.equal(value, source);
  assert.equal(warnings.length, 1);
  assert.match(warnings[0], /^WARN: Could not find current sidebar project name markers/);
});

test("obsolete project-name markers do not produce a false applied result", () => {
  const source = [
    "function row(){let j=Pn(`group/folder-row group relative flex`);",
    "let V=(0,Iy.jsx)(`span`,{className:`text-fade-truncate pe-1`,children:p});return [j,V]}",
    'function marquee(){return {"data-marquee-text":!0}}',
  ].join("");

  const { value, warnings } = withCapturedWarns(() => patches[0].apply(source, {}));

  assert.equal(value, source);
  assert.equal(warnings.length, 1);
  assert.match(warnings[0], /^WARN: Could not find current sidebar project name markers/);
});

test("target asset drift warning returns source unchanged when all markers are missing", () => {
  const source = "console.log('projects sidebar bundle drifted');";

  const { value, warnings } = withCapturedWarns(() => patches[0].apply(source, {}));

  assert.equal(value, source);
  assert.equal(warnings.length, 1);
  assert.match(warnings[0], /^WARN: Could not find current sidebar project name markers/);
});

test("invalid and empty styles warn and fall back without throwing", () => {
  for (const badStyle of [42, "   "]) {
    const { value, warnings } = withCapturedWarns(() =>
      applySidebarProjectNameStylePatch(projectBundleFixture(), {
        feature: {
          manifest: {
            tweaks: {
              sidebar: {
                projectName: {
                  style: DEFAULT_PROJECT_NAME_STYLE,
                },
              },
            },
          },
          settings: {
            tweaks: {
              sidebar: {
                projectName: {
                  style: badStyle,
                },
              },
            },
          },
        },
      }),
    );

    assert.match(value, new RegExp(STYLE_ID));
    assert.match(value, /font-weight: 700 !important;/);
    assert.doesNotMatch(value, /padding-top/);
    assert.equal(warnings.length, 1);
    assert.match(warnings[0], /^WARN: ui-tweaks sidebar project name style/);
  }
});

test("unsafe styles warn, stay scoped, and fall back to the default", () => {
  const unsafeStyle = "font-weight:700;} body{display:none} /*";
  const { value, warnings } = withCapturedWarns(() =>
    applySidebarProjectNameStylePatch(projectBundleFixture(), {
      feature: {
        settings: {
          tweaks: {
            sidebar: {
              projectName: {
                style: unsafeStyle,
              },
            },
          },
        },
      },
    }),
  );

  assert.match(value, new RegExp(STYLE_ID));
  assert.match(value, /font-weight: 700 !important;/);
  assert.doesNotMatch(value, /padding-top/);
  assert.doesNotMatch(value, /body\{display:none\}/);
  assert.equal(value.includes(unsafeStyle), false);
  assert.equal(warnings.length, 1);
  assert.match(warnings[0], /^WARN: ui-tweaks sidebar project name style must be a safe CSS declaration list/);
});
