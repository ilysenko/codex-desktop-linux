"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const path = require("node:path");
const vm = require("node:vm");
const fs = require("node:fs");
const { applyWaylandGlobalShortcutsPatch } = require("./patch.js");
const { mainBundleFixture, applyFeatures } = require("../../scripts/patches/lib/global-shortcuts-portal.test-helpers.js");
const { loadEnabledLinuxFeatures } = require("../../scripts/lib/linux-features.js");

// Appshots tags only its chat destination, through a conditional ID.
function commandIds(source) {
  return Array.from(source.matchAll(/linuxCommandId:(?:"chat"===[A-Za-z_$][\w$]*\?)?"([^"]+)"/g), (m) => m[1]);
}

for (const dictation of [false, true]) {
  for (const shortcuts of [false, true]) {
    test(`independent feature selection: dictation=${dictation}, shortcuts=${shortcuts}`, () => {
      const source = mainBundleFixture();
      const patched = applyFeatures(source, { dictation, shortcuts });
      assert.doesNotThrow(() => new vm.Script(patched));
      assert.equal(applyFeatures(patched, { dictation, shortcuts }), patched);
      const ids = commandIds(patched);
      assert.equal(patched.includes('linuxCommandId:{"primary":"globalDictationHold","single-tap":"globalDictationSingleTap"}[r]'), dictation);
      assert.deepEqual(ids.filter((id) => !id.startsWith("globalDictation")).sort(), shortcuts
        ? ["appshots", "hotkeyWindow", "meetings", "openAvatarOverlay", "realtimeVoice"] : []);
      assert.equal(patched.includes("codex-linux-global-dictation-v3"), dictation);
      assert.equal(patched.includes("codex-linux-wayland-global-shortcuts-v1"), shortcuts);
      assert.equal((patched.match(/codexLinuxGlobalShortcutsPortalQueue=Promise.resolve\(\)/g) ?? []).length, dictation || shortcuts ? 1 : 0);
      const enabled = loadEnabledLinuxFeatures({ featuresRoot: path.resolve(__dirname, ".."),
        enabledFeatureIds: [...(dictation ? ["global-dictation"] : []), ...(shortcuts ? ["wayland-global-shortcuts"] : [])] });
      assert.deepEqual(enabled.map(feature => feature.id).sort(),
        [...(dictation ? ["global-dictation"] : []), ...(shortcuts ? ["wayland-global-shortcuts"] : [])]);
    });
  }
}

test("Quick Chat shortcut routing preserves the upstream callback guard", () => {
  const source = mainBundleFixture();
  const callback = source.match(/onPressed:\(\)=>\{enabled&&[^{}?]*\?e\(\)\.catch[\s\S]*?:a\(\)\}/)?.[0];
  assert.ok(callback);
  const patched = applyWaylandGlobalShortcutsPatch(source);
  assert.ok(patched.includes('linuxCommandId:"openAvatarOverlay"'));
  assert.ok(patched.includes(callback));
});

test("Quick Chat shortcut routing rejects a callback missing the upstream guard", () => {
  const source = mainBundleFixture().replace("enabled&&", "");
  assert.equal(applyWaylandGlobalShortcutsPatch(source), source);
});

test("Appshots routes only the chat destination through the portal", () => {
  const source = mainBundleFixture();
  const patched = applyWaylandGlobalShortcutsPatch(source);
  assert.ok(patched.includes('eA(t,{linuxCommandId:"chat"===e?"appshots":void 0,onRegistrationChanged:"dot"===e?'));
  assert.equal(patched.split('linuxCommandId:"chat"===').length, 2);
});

for (const [name, from, to] of [
  ["destination guard", '"dot"===e?this.#df()', '"other"===e?this.#df()'],
  ["destination argument", "this.#dw(e)", "this.#dw()"],
  ["bare modifier trigger", "{bareModifierTrigger:r})}#df", "{})}#df"],
]) {
  test(`Appshots registration drift (${name}) leaves its input unchanged`, () => {
    const source = mainBundleFixture().replace(from, to);
    assert.notEqual(source, mainBundleFixture());
    assert.equal(applyWaylandGlobalShortcutsPatch(source), source);
  });
}

test("Quick Chat shortcut routing rejects the retired indirect access call", () => {
  const source = mainBundleFixture().replace("enabled&&tq.gn()", "enabled&&(0,tq.gn)()");
  assert.notEqual(source, mainBundleFixture());
  assert.equal(applyWaylandGlobalShortcutsPatch(source), source);
});

test("app shortcut drift leaves its input unchanged", () => {
  const source = mainBundleFixture().replace("this.toggle()", "this.unknownSpotlightHandler()");
  assert.equal(applyFeatures(source, { dictation: false, shortcuts: true }), source);
});

const signedApp = process.env.CODEX_SIGNED_EXTRACTED_APP;
test("signed main-process chunks route every app shortcut through one chunk", { skip: !signedApp }, () => {
  const directory = path.join(signedApp, ".vite/build");
  const changed = [];
  const originalWarn = console.warn;
  console.warn = () => {};
  try {
    for (const name of fs.readdirSync(directory).filter((file) => /^early-bootstrap(?:-\d+-[0-9a-f]{16})?\.js$/.test(file))) {
      const source = fs.readFileSync(path.join(directory, name), "utf8");
      const patched = applyWaylandGlobalShortcutsPatch(source);
      if (patched !== source) changed.push({ source, patched });
    }
  } finally {
    console.warn = originalWarn;
  }
  assert.equal(changed.length, 1);
  const [{ source, patched }] = changed;
  assert.equal(applyWaylandGlobalShortcutsPatch(patched), patched);
  assert.doesNotThrow(() => new vm.Script(patched));
  assert.deepEqual(commandIds(patched).sort(),
    ["appshots", "hotkeyWindow", "meetings", "openAvatarOverlay", "realtimeVoice"]);
  const both = applyFeatures(source, { dictation: true, shortcuts: true });
  assert.notEqual(both, source);
  assert.equal((both.match(/codexLinuxGlobalShortcutsPortalQueue=Promise.resolve\(\)/g) ?? []).length, 1);
});
