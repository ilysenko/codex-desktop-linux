"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const { findMainProcessChunks } = require("../../scripts/patches/lib/assets.js");
const { applyUnifiedComputerUsePatch } = require("./unified.js");

test("official current split Computer Use publishes and propagates the verified plugin root", {
  skip: !process.env.CODEX_SIGNED_EXTRACTED_APP,
}, () => {
  const main = findMainProcessChunks(process.env.CODEX_SIGNED_EXTRACTED_APP);
  assert(main);
  const owners = main.chunks.map(name =>
    fs.readFileSync(path.join(main.buildDir, name), "utf8")
  ).filter(source => source.includes("cuaReplSurfaces:"));
  assert.equal(owners.length, 1);

  const source = owners[0];
  const patched = applyUnifiedComputerUsePatch(source);
  assert.notEqual(patched, source);
  assert.doesNotThrow(() => new vm.Script(patched));
  assert.equal(applyUnifiedComputerUsePatch(patched), patched);

  assert.match(patched,
    /\/\*codex-linux-current-unified-cua\*\/let codexLinuxCuaPlugin=[\w$]+\.T\(\{marketplaceName:[\w$]+,marketplaces:[\w$]+,pluginName:[\w$]+\.jr\}\),codexLinuxCuaPluginRoot=codexLinuxCuaPlugin\?\.plugin\.installed\?/u);
  assert.match(patched,
    /computerUsePaths:[\w$]+\.paths,cuaReplSurfaces:[\w$]+,codexLinuxCuaPluginRoot:codexLinuxCuaPluginRoot\}/u);
  assert.match(patched,
    /function [\w$]+\(\{browserBackends:[\w$]+,deferTools:[\w$]+,confirmationPolicyConfig:[\w$]+="\{\}",omitCuaConfirmationPolicyBySku:[\w$]+,surfaces:[\w$]+,nodeRepl:[\w$]+,sharedPlugin:[\w$]+=!1,codexLinuxCuaPluginRoot\}\)\{/u);
  assert.match(patched,
    /\.sky="linux"===process\.platform\?require\("node:path"\)\.join\(codexLinuxCuaPluginRoot,"scripts","native-service\.mjs"\):"@oai\/sky\/service"/u);
  assert.match(patched,
    /NODE_REPL_JS_BANNER:'await import\("@oai\/cua\/tinyskyAlt"\);await\(await import\('\+JSON\.stringify\(require\("node:path"\)\.join\(codexLinuxCuaPluginRoot,"scripts","native-client\.mjs"\)\)\+'\)\)\.installLinuxComputerUse\(cua\);'/u);
  const launches = [...patched.matchAll(
    /cuaReplSurfaces:[\w$]+\}=(?<selection>[\w$]+),[^;]+;[^;]+?nodeRepl:[\w$]+\?void 0:[\w$]+(?<root>,codexLinuxCuaPluginRoot:\k<selection>\.codexLinuxCuaPluginRoot)\};[^;]+?\?structuredClone\([\w$]+\):null/gu)];
  assert.equal(launches.length, 1, "expected the selection's installed root before the Work clone");
  const [launch] = launches;
  assert.match(patched, /\(\{\.\.\.[\w$]+,sharedPlugin:!0\}\)/u);
  assert.doesNotMatch(patched, /sharedPlugin:!0,codexLinuxCuaPluginRoot/u);
  assert.match(patched,
    /nodeRepl:[\w$]+,codexLinuxCuaPluginRoot:[\w$]+\.codexLinuxCuaPluginRoot\}\)/u);
  assert.doesNotMatch(patched, /codexLinuxCuaContext/u);

  for (const drifted of [
    patched.replace('"scripts","native-service.mjs"', '"scripts","changed-service.mjs"'),
    patched.replace(launch[0], launch[0].replace(launch.groups.root, "")),
    patched.replace(launch[0], launch[0].replace(launch.groups.root, ",codexLinuxCuaPluginRoot:wrong")),
    patched.replace("sharedPlugin:!0}", "sharedPlugin:!0,codexLinuxCuaPluginRoot:wrong}"),
    patched.replace("Linux Computer Use trusted plugin root is unavailable", "wrong"),
    patched.replace(/,codexLinuxCuaPluginRoot:[\w$]+\.codexLinuxCuaPluginRoot\}\)/u, "})"),
  ]) {
    assert.notEqual(drifted, patched);
    assert.throws(() => applyUnifiedComputerUsePatch(drifted), /contract drift/u);
  }
});
