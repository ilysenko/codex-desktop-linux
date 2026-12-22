"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const { applyPreferredEditorFileLinks: apply } = require("./patch.js");
const { loadLinuxFeaturePatchDescriptors } = require("../../scripts/lib/linux-features.js");
const { applyWebviewAssetPatchDescriptors } = require("../../scripts/patches/engine.js");
const { findWebviewAssetsContaining } = require("../../scripts/patches/lib/assets.js");
const { createPatchReport, captureWarnings, enabledFeatureFailuresFromReport } = require("../../scripts/lib/patch-report.js");

// File-reference dispatch contract in the current signed Linux package
// (rspack, one conditional chain); upstream minified names are deliberately
// replaced by descriptive aliases. The branches before it handle file-manager
// targets and artifact-template skills; the last branch opens the side panel.
const fixture = "function click(file,modified,browserEligible=false,browserCapable=browserEligible){directory?explicit():null!=template&&!modified&&artifactOpen()?resolved(file,null):" +
  "!panel||browserEligible||modified?!modified||paths.previewable(file)&&panel?files.openWorkspaceFile({scope:scope,artifactNavigationTarget:artifact,path:file,line:line,column:column,cwd:cwd,hostConfig:host,hostId:hostId,browserEnabled:browserCapable,endLine:endLine,...panel&&!modified?{isPreview:preview}:{},modifiedClick:modified,openInSidePanel:panel,onOpenTargetResolved:resolved}):" +
  "fallback(host,browserCapable):" +
  "files.openWorkspaceFile({scope:scope,activatePresentationAnnotationOnboarding:!0,artifactNavigationTarget:artifact,path:file,line:line,column:column,cwd:cwd,hostConfig:host,hostId:hostId,endLine:endLine,isPreview:preview,openInSidePanel:panel,onOpenTargetResolved:resolved})}";
const chunk = (body) => "export const __rspack_esm_id=391924;export const __rspack_esm_ids=[391924];" +
  `export const __webpack_modules__={Ab12(e,t,n){${body}}};`;

function harness(source = apply(fixture)) {
  const calls = [];
  const context = {
    panel: true, directory: false, template: null,
    scope: {}, artifact: {}, line: 12, column: 7, cwd: "/repo",
    host: { id: "remote" }, hostId: "remote", endLine: 13,
    preview: true, resolved: () => {},
    open: args => calls.push(args), fallback: () => calls.push("fallback"),
    explicit: () => calls.push("directory"), artifactOpen: () => { calls.push("artifact"); return true; },
    paths: { previewable: file => /\.(?:html|png|pdf)$/.test(file) },
  };
  context.files = { openWorkspaceFile: args => context.open(args) };
  vm.runInNewContext(source, context);
  return { calls, context };
}

test("source links bypass the panel and preserve the full location without forcing a target", () => {
  const baseline = harness(fixture);
  baseline.context.click("/repo/main.rs", false);
  assert.equal(baseline.calls[0].openInSidePanel, true);
  const { calls, context } = harness();
  for (const file of ["/repo/main.rs", "/repo/space here/a.ts", "/repo/README", "relative/main.py", "/repo/a.md"]) {
    context.click(file, false);
    const args = calls.at(-1);
    assert.equal(args.path, file);
    assert.equal(args.openInSidePanel, false);
    assert.equal(Object.hasOwn(args, "target"), false);
    assert.equal(Object.hasOwn(args, "activatePresentationAnnotationOnboarding"), false);
    for (const key of ["scope", "line", "column", "cwd", "hostId", "endLine"]) assert.equal(args[key], context[key]);
    assert.equal(args.hostConfig, context.host);
    assert.equal(args.onOpenTargetResolved, context.resolved);
  }
});

test("previews, modifiers, directories and artifact-template routes remain unchanged", () => {
  const { calls, context } = harness();
  for (const file of ["/repo/a.html", "/repo/a.png", "/repo/a.pdf", "/repo/a.xlsx", "/repo/a.unknown"]) {
    context.click(file, false);
    assert.equal(calls.at(-1).openInSidePanel, true);
  }
  context.click("/repo/main.rs", true);
  assert.equal(calls.at(-1), "fallback");
  context.click("/repo/main.rs", true, true);
  assert.equal(calls.at(-1), "fallback");
  context.click("https://example.test/main.rs", false, true);
  assert.equal(calls.at(-1).browserEnabled, true);
  assert.equal(calls.at(-1).modifiedClick, false);
  context.directory = true;
  context.click("/repo/directory.rs", false);
  assert.equal(calls.at(-1), "directory");
  context.directory = false;
  context.template = "skill";
  context.click("/repo/main.rs", false);
  assert.equal(calls.at(-1), "artifact");
});

test("idempotence and minified alias changes", () => {
  const patched = apply(fixture);
  assert.equal(apply(patched), patched);
  const renamed = fixture.replace(/\bfile\b/g, "minifiedPath");
  const { calls, context } = harness(apply(renamed));
  context.click("/repo/main.rs", false);
  assert.equal(calls[0].path, "/repo/main.rs");
  assert.equal(calls[0].openInSidePanel, false);
});

test("missing, duplicate, changed and partially patched contracts fail closed", () => {
  for (const source of ["", fixture + fixture, fixture.replace("onOpenTargetResolved", "changed"), fixture.replaceAll("hostConfig:host,", ""), fixture.replace("!modified||paths", "modified||paths"), fixture.replace("!modified||paths.previewable(file)", "!modified||(0,paths.previewable)(file)"), fixture.replace("fallback(host,browserCapable):", "fallback(other,browserCapable):"), fixture.replace("fallback(host,browserCapable):", "fallback(host,browserEligible):"), fixture.replace("openInSidePanel:panel,onOpenTargetResolved:resolved})}", "openInSidePanel:other,onOpenTargetResolved:resolved})}"), "/*preferred-editor-file-links*/" + fixture, apply(fixture) + fixture]) {
    const result = captureWarnings(() => apply(source));
    assert.equal(result.value, source);
    assert.equal(result.warnings.length, 1);
    assert.match(result.warnings[0], /Disable preferred-editor-file-links and rebuild/);
  }
});

test("optional feature discovery and enabled drift reporting", () => {
  assert.equal(require("./feature.json").defaultEnabled, false);
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "preferred-editor-links-"));
  try {
    const config = path.join(temp, "features.json");
    const assets = path.join(temp, "webview", "assets", "async");
    fs.mkdirSync(assets, { recursive: true });
    const options = { featuresRoot: path.join(__dirname, ".."), featuresConfigPath: config };
    fs.writeFileSync(config, JSON.stringify({ enabled: [] }));
    assert.deepEqual(loadLinuxFeaturePatchDescriptors(options), []);
    fs.writeFileSync(config, JSON.stringify({ enabled: ["preferred-editor-file-links"] }));
    const descriptors = loadLinuxFeaturePatchDescriptors(options);
    assert.equal(descriptors.length, 1);
    const file = path.join(assets, "391924.f510bb1655.js");
    for (const scenario of ["valid", "already", "missing", "drift", "ambiguous"]) {
      for (const name of fs.readdirSync(assets)) fs.unlinkSync(path.join(assets, name));
      const source = chunk(scenario === "already" ? apply(fixture) : scenario === "drift" ? fixture.replaceAll("hostConfig:host,", "") : scenario === "ambiguous" ? fixture + fixture : fixture);
      if (scenario !== "missing") fs.writeFileSync(file, source);
      const report = createPatchReport();
      report.enabledFeatures = ["preferred-editor-file-links"];
      captureWarnings(() => applyWebviewAssetPatchDescriptors(temp, descriptors, {}, report));
      if (["valid", "already"].includes(scenario)) {
        assert.equal(enabledFeatureFailuresFromReport(report).length, 0);
        assert.equal(fs.readFileSync(file, "utf8"), chunk(apply(fixture)));
      } else {
        assert.equal(enabledFeatureFailuresFromReport(report).length, 1);
        if (scenario !== "missing") assert.equal(fs.readFileSync(file, "utf8"), source);
      }
    }
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
});

test("signed official bundle has one coherent file-reference click contract", {
  skip: !process.env.CODEX_SIGNED_EXTRACTED_APP,
}, () => {
  const root = process.env.CODEX_SIGNED_EXTRACTED_APP;
  const assets = findWebviewAssetsContaining(root, [
    "activatePresentationAnnotationOnboarding:!0,artifactNavigationTarget:",
    "openWorkspaceFile",
  ]);
  assert.equal(assets.length, 1);
  const source = fs.readFileSync(path.join(root, "webview", "assets", assets[0]), "utf8");
  const first = captureWarnings(() => apply(source));
  assert.deepEqual(first.warnings, []);
  assert.notEqual(first.value, source);
  assert.equal(first.value.split("/*preferred-editor-file-links*/").length - 1, 1);
  const second = captureWarnings(() => apply(first.value));
  assert.deepEqual(second.warnings, []);
  assert.equal(second.value, first.value);
});
