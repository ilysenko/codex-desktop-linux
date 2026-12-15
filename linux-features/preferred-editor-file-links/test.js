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
const { createPatchReport, captureWarnings, enabledFeatureFailuresFromReport } = require("../../scripts/lib/patch-report.js");

// File-reference dispatch contract as compiled by official Linux 26.1212.21740
// (rspack, one conditional chain); upstream minified names are deliberately
// replaced by descriptive aliases. The branches before it handle file-manager
// targets and artifact-template skills; the last branch opens the side panel.
const fixture = "function click(file,modified,browser=false){directory?explicit():null!=template&&!modified&&artifactOpen()?resolved(file,null):" +
  "!panel||browser||modified?!modified||paths.previewable(file)&&panel?files.openWorkspaceFile({scope:scope,artifactNavigationTarget:artifact,path:file,line:line,column:column,cwd:cwd,hostConfig:host,hostId:hostId,browserEnabled:browser,endLine:endLine,...panel&&!modified?{isPreview:preview}:{},modifiedClick:modified,openInSidePanel:panel,onOpenTargetResolved:resolved}):" +
  "(async config=>{let{primaryTarget:primary}=targets(config);fallback({scope:scope,path:file,hostConfig:config,modifiedClick:!0,openInSidePanel:!1,target:primary?.target})})(host):" +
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
    open: args => calls.push(args), fallback: () => calls.push("fallback"), targets: () => ({ primaryTarget: { target: "zed" } }),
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

test("the 26.908.61612 resolver fixture follows preference changes between clicks", () => {
  // Verbatim preference functions from official Linux 26.908.61612 with the
  // preference-store read stubbed below. This fixture does not validate the
  // resolver in future bundles; official-code VM acceptance is a separate check.
  const resolve = vm.runInNewContext("function I0(e,t,n){let r=L0(e,t);return r&&n.has(r)?r:n.values().next().value??null}function L0(e,t){let n=P0(e);return(t?n.perPath?.[t]:void 0)??n.global??null}I0", { P0: value => value });
  const { calls, context } = harness();
  const preferences = { global: "zed", perPath: {} };
  const available = new Set(["zed", "vscode", "cursor"]);
  const chosen = [];
  context.open = args => {
    calls.push(args);
    chosen.push(args.target ?? resolve(preferences, args.cwd, available));
  };
  context.click("/repo/main.rs", false);
  preferences.global = "vscode";
  context.click("/repo/main.rs", false);
  preferences.perPath["/repo"] = "cursor";
  context.click("/repo/main.rs", false);
  assert.deepEqual(chosen, ["zed", "vscode", "cursor"]);
  available.delete("cursor");
  context.click("/repo/main.rs", false);
  assert.equal(chosen.at(-1), "zed"); // Existing available-target fallback.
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
  for (const source of ["", fixture + fixture, fixture.replace("onOpenTargetResolved", "changed"), fixture.replaceAll("hostConfig:host,", ""), fixture.replace("!modified||paths", "modified||paths"), fixture.replace("!modified||paths.previewable(file)", "!modified||(0,paths.previewable)(file)"), fixture.replace("modifiedClick:!0,openInSidePanel:!1,", "modifiedClick:!0,openInSidePanel:!0,"), fixture.replace("})})(host):", "})}):"), fixture.replace("openInSidePanel:panel,onOpenTargetResolved:resolved})}", "openInSidePanel:other,onOpenTargetResolved:resolved})}"), "/*preferred-editor-file-links*/" + fixture, apply(fixture) + fixture]) {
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
