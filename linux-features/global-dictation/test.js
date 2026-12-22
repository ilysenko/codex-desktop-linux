#!/usr/bin/env node
"use strict";

const assert = require("node:assert/strict");
const { execFileSync, spawn, spawnSync } = require("node:child_process");
const { once } = require("node:events");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const { loadLinuxFeaturePatchDescriptors } = require("../../scripts/lib/linux-features.js");
const { createPatchReport } = require("../../scripts/lib/patch-report.js");
const { findWebviewAssetsContaining } = require("../../scripts/patches/lib/assets.js");
const {
  applyMainBundlePatchDescriptors,
  applyMainProcessChunkPatchDescriptors,
  applyWebviewAssetPatchDescriptors,
  normalizePatchDescriptors,
} = require("../../scripts/patches/engine.js");
const {
  descriptors,
  applyLinuxGlobalDictationMainProcessPatch,
  applyLinuxGlobalDictationSettingsPatch,
  matchesLinuxGlobalDictationSettingsContract,
} = require("./patch.js");
const { applyHyprlandOverlayPatch } = require("./hyprland-overlay.js");

const hostPathEntries = (process.env.PATH ?? "")
  .split(path.delimiter)
  .filter((entry) => path.isAbsolute(entry));
const hostPath = [...new Set(hostPathEntries)].join(path.delimiter);
const X11_RELEASE_MONITOR_TEST_TIMEOUT_MS = 3000;

function findHostExecutable(name) {
  const executable = hostPathEntries
    .map((entry) => path.join(entry, name))
    .find((candidate) => {
      try {
        if (!fs.statSync(candidate).isFile()) return false;
        fs.accessSync(candidate, fs.constants.X_OK);
        return true;
      } catch {
        return false;
      }
    });
  assert.ok(executable, `required host executable is unavailable: ${name}`);
  return executable;
}

const hostBash = findHostExecutable("bash");

const {mainBundleFixture,applyPatchTwice,waylandPatchContext,fakeHelperChild}=require("../../scripts/patches/lib/global-shortcuts-portal.test-helpers.js");
const DICTATION_COMMAND_IDS = 'linuxCommandId:{"primary":"globalDictationHold","single-tap":"globalDictationSingleTap"}[';

function writeExecutable(filePath, body) {
  fs.writeFileSync(filePath, body, { mode: 0o755 });
}

// Behaves like uutils stdbuf (uutils/coreutils#13939): it makes a temporary
// directory in TMPDIR and execs its command, so nothing removes the directory.
const LEAKY_STDBUF = `#!${hostBash}\nmktemp -d "\${TMPDIR:-/tmp}/.tmpXXXXXX" >/dev/null || exit 125\nshift\nexec "$@"\n`;

// What the monitor's event dir and its stdbuf runs leave in TMPDIR.
function monitorLeftovers(tempDir) {
  return fs
    .readdirSync(tempDir)
    .filter((name) => name.startsWith("codex-global-dictation.") || name.startsWith(".tmp"));
}

// TMPDIR is the fixture here, so check it before the fixture's removal would
// hide a leftover.
function assertMonitorLeftNothing(tempDir) {
  assert.deepEqual(monitorLeftovers(tempDir), []);
}

function runX11ReleaseMonitor({
  accelerator,
  xmodmapLines,
  queryStateLines,
  testLines,
  timeout = X11_RELEASE_MONITOR_TEST_TIMEOUT_MS,
}) {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "global-dictation-x11-map-"));
  const binDir = path.join(tempDir, "bin");
  fs.mkdirSync(binDir);
  writeExecutable(path.join(binDir, "stdbuf"), LEAKY_STDBUF);
  writeExecutable(
    path.join(binDir, "xmodmap"),
    `#!${hostBash}\nprintf '%s\\n' ${xmodmapLines.map((line) => JSON.stringify(line)).join(" ")}\n`,
  );
  writeExecutable(
    path.join(binDir, "xinput"),
    [
      `#!${hostBash}`,
      "if [ \"$1\" = list ]; then printf '%s\\n' 'Virtual keyboard id=12 [slave  keyboard (3)]'; exit 0; fi",
      `if [ "$1" = query-state ]; then printf '%s\\n' ${queryStateLines
        .map((line) => JSON.stringify(line))
        .join(" ")}; exit 0; fi`,
      `if [ "$1" = test ]; then ${testLines.join("; ")}; exit 0; fi`,
      "exit 2",
    ].join("\n"),
  );

  try {
    const result = spawnSync(
      path.join(__dirname, "bin", "global-dictation-release-monitor"),
      ["--accelerator", accelerator],
      {
        encoding: "utf8",
        env: {
          ...process.env,
          DISPLAY: ":99",
          PATH: `${binDir}${path.delimiter}${hostPath}`,
          // The monitor keeps its event dir and stdbuf directory in the fixture.
          TMPDIR: tempDir,
        },
        timeout,
      },
    );
    assertMonitorLeftNothing(tempDir);
    return result;
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
}

test("global dictation stays disabled until selected", () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "global-dictation-feature-"));
  const configPath = path.join(tempDir, "features.json");
  const featuresRoot = path.resolve(__dirname, "..");
  const previous = process.env.CODEX_LINUX_FEATURES_CONFIG;

  try {
    process.env.CODEX_LINUX_FEATURES_CONFIG = configPath;
    fs.writeFileSync(configPath, '{"enabled":[]}\n');
    assert.deepEqual(loadLinuxFeaturePatchDescriptors({ featuresRoot }), []);

    fs.writeFileSync(configPath, '{"enabled":["global-dictation"]}\n');
    const loaded = loadLinuxFeaturePatchDescriptors({ featuresRoot });
    assert.deepEqual(loaded.map((descriptor) => descriptor.id), [
      "feature:global-dictation:linux-global-dictation-main-process",
      "feature:global-dictation:linux-global-dictation-hyprland-overlay",
      "feature:global-dictation:linux-global-dictation-settings",
    ]);
    assert.equal(loaded[0].ciPolicy, "optional");
  } finally {
    if (previous == null) delete process.env.CODEX_LINUX_FEATURES_CONFIG;
    else process.env.CODEX_LINUX_FEATURES_CONFIG = previous;
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

// Recorder shape from the signed Linux 26.1209.21633 main-process chunk.
const overlayFixture = `class Recorder {
  positionWindow(e){let t=th.screen.getDisplayNearestPoint(th.screen.getCursorScreenPoint()).workArea;e.setBounds({...bounds,x:Math.round(t.x+(t.width-bounds.width)/2),y:Math.max(t.y,t.y+t.height-bounds.height-16)},!1)}async createWindow(){try{let e=await this.windowManager.createWindow({title:"Dictation",...bounds,appearance:"globalDictation",appServerEvents:"status-only",show:!1,initialRoute:route,focusable:!1});return e.setAlwaysOnTop(!0,"floating"),this.positionWindow(e),e}catch{return null}}
}`;

test("the launcher opts into the Hyprland title only when Lua window rules are available", (t) => {
  const bin = fs.mkdtempSync(path.join(os.tmpdir(), "dictation-hyprland-launcher-"));
  t.after(() => fs.rmSync(bin, { recursive: true, force: true }));
  writeExecutable(path.join(bin, "hyprctl"), `#!${hostBash}
    [[ "$1" == repl && "$2" == *'tonumber(minor) < 57'* && "$2" == *'monitor.reserved'* ]] || exit 1
    [[ "$2" == *'class = "org[.]custom[.]ChatGPT"'* && "$2" == *'float = true'* && "$2" == *'group = "barred deny"'* ]] || exit 1
    printf '%s\n' "$PROBE_RESULT"
    exit "$PROBE_STATUS"
  `);
  const hook = path.join(__dirname, "hyprland-launcher.sh");
  const capable = "codex-dictation-window-rules";
  for (const [display, reply, status, expected] of [
    ["wayland-1", capable, "0", 1],
    ["wayland-1", "", "0", 0],
    ["wayland-1", capable, "1", 0],
    ["", capable, "0", 0],
  ]) {
    const output = execFileSync(hostBash, [hook, "--class=org.custom.ChatGPT"], {
      encoding: "utf8",
      env: { ...process.env, PATH: `${bin}:${hostPath}`, WAYLAND_DISPLAY: display,
        HYPRLAND_INSTANCE_SIGNATURE: "session", PROBE_RESULT: reply, PROBE_STATUS: status },
    });
    assert.equal(output, `env CODEX_LINUX_DICTATION_HYPRLAND=${expected}\n`);
  }
});

test("Hyprland placement is scoped to native Wayland and does not delay recording", async () => {
  const title = "ChatGPT Community Dictation Overlay";
  const source = applyHyprlandOverlayPatch(overlayFixture);
  assert.notEqual(source, overlayFixture);
  assert.equal(applyHyprlandOverlayPatch(source), source);
  assert.throws(() => applyHyprlandOverlayPatch(overlayFixture.repeat(2)), /Ambiguous/);

  const commands = [];
  let ozonePlatform = "wayland";
  const process = { platform: "linux", pid: 42, env: {
    CODEX_LINUX_DICTATION_HYPRLAND: "1",
    CODEX_LINUX_APP_ID: "org.example.ChatGPT",
  } };
  const Recorder = vm.runInNewContext(`${source};Recorder`, {
    bounds: { width: 720, height: 180 },
    route: "/dictation",
    th: { screen: {
      getCursorScreenPoint: () => ({ x: 10, y: 10 }),
      getDisplayNearestPoint: () => ({ workArea: { x: 0, y: 0, width: 1920, height: 1080 } }),
    } },
    process,
    require(name) {
      if (name === "electron") {
        return { app: { commandLine: { getSwitchValue(key) {
          return { "ozone-platform": ozonePlatform, class: "org.custom.ChatGPT" }[key] ?? "";
        } } } };
      }
      assert.equal(name, "node:child_process");
      return { execFile(command, args, options, done) {
        commands.push({ command, args, timeout: options.timeout, done });
      } };
    },
  });
  const recorder = new Recorder();
  recorder.windowManager = { createWindow: async (options) => ({ options, webContents: { id: 1 },
    setAlwaysOnTop() {}, setBounds(bounds) { this.bounds = bounds; } }) };
  const window = await recorder.createWindow();
  assert.equal(window.options.title, title);
  assert.equal(window.options.lockTitle, true);
  assert.equal(window.options.show, false);
  assert.equal(window.options.focusable, false);
  assert.equal(commands.length, 1, "prepare placement while the window is still hidden");

  // Placement is fire-and-forget: the overlay is positioned while compositor IPC is pending.
  window.bounds = null;
  recorder.positionWindow(window);
  assert.equal(window.bounds.y, 1080 - 180 - 16, "positioning must not wait for the compositor");
  recorder.positionWindow(window);
  assert.equal(commands.length, 3, "refresh the scoped rule when the overlay opens again");
  for (const { command, args, timeout, done } of commands) {
    assert.equal(command, "hyprctl");
    assert.equal(args[0], "eval");
    assert.equal(timeout, 400);
    assert.match(args[1], /class = "org\[\.\]custom\[\.\]ChatGPT"/);
    assert.match(args[1], /initial_title = "ChatGPT Community Dictation Overlay"/);
    assert.match(args[1], /xwayland = false/);
    assert.match(args[1], /monitor_h-window_h-/);
    assert.match(args[1], /no_blur = true/);
    assert.match(args[1], /border_size = 0/);
    assert.match(args[1], /group = "barred deny"/);
    assert.match(args[1], /window\.pid == 42/);
    assert.match(args[1], /if not window\.floating then[\s\S]*?window\.float\([\s\S]*?window\.resize\(\{window = selector, x = 720, y = 180\}\)/);
    assert.match(args[1], /hl\.get_active_special_workspace\(monitor\) or hl\.get_active_workspace\(monitor\)/);
    assert.match(args[1], /window\.workspace\.id ~= workspace\.id/);
    assert.match(args[1], /window\.group:remove\(window\)/);
    assert.match(args[1], /workspace = workspace, follow = false/);
    assert.match(args[1], /local group_on_move = hl\.get_config\("group\.group_on_movetoworkspace"\)/);
    assert.match(args[1], /group_on_movetoworkspace = false\}\}\)\s+local ok, err = pcall\(hl\.dispatch, move\)\s+hl\.config\(\{group = \{group_on_movetoworkspace = group_on_move\}\}\)/);
    done(new Error("Compositor IPC timed out"));
  }

  ozonePlatform = "x11";
  const xwayland = await recorder.createWindow();
  recorder.positionWindow(xwayland);
  assert.equal(xwayland.options.title, "Dictation");
  assert.equal(xwayland.options.lockTitle, undefined);
  assert.equal(commands.length, 3);

  ozonePlatform = "wayland";
  process.env.CODEX_LINUX_DICTATION_HYPRLAND = "0";
  const otherDesktop = await recorder.createWindow();
  recorder.positionWindow(otherDesktop);
  assert.equal(otherDesktop.options.title, "Dictation");
  assert.equal(otherDesktop.options.lockTitle, undefined);
  assert.equal(commands.length, 3);
});

const [overlayDescriptor] = normalizePatchDescriptors([
  {
    ...descriptors.find(({ apply }) => apply === applyHyprlandOverlayPatch),
    id: "feature:global-dictation:linux-global-dictation-hyprland-overlay",
    sourceKind: "feature",
    featureId: "global-dictation",
  },
]);

test("Hyprland overlay reports a missing lifecycle anchor as an optional skip", (t) => {
  const chunks = [
    { name: "unrelated.js", source: "class Unrelated {}" },
    { name: "overlay.js", source: overlayFixture.replace("positionWindow(e){", "placeWindow(e){") },
  ];
  t.mock.method(console, "warn", () => {});
  const report = createPatchReport();
  assert.deepEqual(applyMainProcessChunkPatchDescriptors(chunks, [overlayDescriptor], {}, report), chunks);
  assert.equal(report.patches.length, 1);
  assert.equal(report.patches[0].status, "skipped-optional");
  assert.equal(report.patches[0].enforceWhenEnabled, false);
  assert.match(report.patches[0].reason, /Global dictation window lifecycle anchor was not found/);

  const alreadyPatched = [...chunks, { name: "patched.js", source: applyHyprlandOverlayPatch(overlayFixture) }];
  const patchedReport = createPatchReport();
  assert.deepEqual(applyMainProcessChunkPatchDescriptors(alreadyPatched, [overlayDescriptor], {}, patchedReport), alreadyPatched);
  assert.equal(patchedReport.patches[0].status, "already-applied");
});

test("Hyprland overlay patch finds exactly one signed dictation window", {
  skip: !process.env.CODEX_SIGNED_EXTRACTED_APP,
}, () => {
  const buildDir = path.join(process.env.CODEX_SIGNED_EXTRACTED_APP, ".vite/build");
  const chunks = fs.readdirSync(buildDir)
    .filter((name) => /^early-bootstrap(?:-\d+-[0-9a-f]{16})?\.js$/.test(name))
    .map((name) => ({ name, source: fs.readFileSync(path.join(buildDir, name), "utf8") }));
  const report = createPatchReport();
  const patched = applyMainProcessChunkPatchDescriptors(chunks, [overlayDescriptor], {}, report);
  assert.equal(report.patches[0].status, "applied");
  const changed = patched.filter((chunk, index) => chunk.source !== chunks[index].source);
  assert.equal(changed.length, 1, changed.map(({ name }) => name).join(","));
  const [{ name, source }] = changed;
  assert.doesNotThrow(() => new vm.Script(source, { filename: name }));
  assert.equal(applyHyprlandOverlayPatch(source), source);
});

test("main patch installs into exactly one signed main-process chunk", { skip: !process.env.CODEX_SIGNED_EXTRACTED_APP }, () => {
  const buildDir = path.join(process.env.CODEX_SIGNED_EXTRACTED_APP, ".vite/build");
  const chunks = fs.readdirSync(buildDir).filter((name) => /^early-bootstrap(?:-\d+-[0-9a-f]{16})?\.js$/.test(name));
  assert.ok(chunks.length > 1);
  const patchedChunks = [];
  const previousWarn = console.warn;
  console.warn = () => {};
  try {
    for (const name of chunks) {
      const source = fs.readFileSync(path.join(buildDir, name), "utf8");
      const patched = applyLinuxGlobalDictationMainProcessPatch(source);
      if (patched === source) continue;
      patchedChunks.push(name);
      assert.equal(applyLinuxGlobalDictationMainProcessPatch(patched), patched, name);
      assert.doesNotThrow(() => new vm.Script(patched, { filename: name }), name);
      for (const marker of [DICTATION_COMMAND_IDS,
        "codexLinuxGlobalDictationReleaseWatcher(", "await codexLinuxGlobalDictationPasteX11()",
        "Modifier-only shortcuts are not supported for global dictation on Linux.", "codex-linux-global-shortcuts-portal-v1"]) {
        assert.ok(patched.includes(marker), `${name}: ${marker}`);
      }
      // Injected helpers share the owning module's scope instead of the chunk prologue.
      assert.ok(patched.startsWith(source.slice(0, 200)), name);
    }
  } finally {
    console.warn = previousWarn;
  }
  assert.equal(patchedChunks.length, 1, patchedChunks.join(","));
});

test("main patch enables Linux and preserves the other platform gates", () => {
  const patched = applyPatchTwice(mainBundleFixture());
  assert.match(
    patched,
    /function W7\(\)\{return"darwin"===process\.platform\|\|"win32"===process\.platform\|\|"linux"===process\.platform\}/,
  );
  assert.match(patched, /return;case"linux":if\(codexLinuxGlobalShortcutsUsesWayland\(\)\)/);
  assert.match(patched, /return;case"aix":case"android":case"cygwin":case"freebsd":case"haiku":case"netbsd":case"openbsd":case"sunos":throw Error\("Global dictation paste is not supported on this OS\."\)/);
  assert.match(
    patched,
    /await codexLinuxGlobalDictationPasteX11\(\)/,
  );
  assert.doesNotMatch(patched, /return _A\(n,t\)/);
  assert.doesNotMatch(patched, /await k7\(`xdotool`/);
});

test("main patch accepts the verified Windows-first registration and validation layout", () => {
  const patched = applyPatchTwice(mainBundleFixture());
  assert.match(patched, /function fA\(e\)\{if\("linux"===process\.platform&&uV\(e\)\)return"Modifier-only shortcuts/u);
  assert.match(patched, /codexLinuxGlobalShortcutsPortalRegistration/u);
});

test("modifier validation is scoped to the registration function", () => {
  const source = "function unrelated(e){if(unrelatedCheck(e)||otherCheck(e))return;}" + mainBundleFixture();
  const patched = applyPatchTwice(source);
  assert.match(patched, /"linux"===process\.platform&&uV\(e\)\)return"Modifier-only shortcuts/u);
  assert.doesNotMatch(patched, /"linux"===process\.platform&&unrelatedCheck\(e\)/);
});

test("dictation registration failures clean up only their own action", () => {
  const ctx = waylandPatchContext([]);
  const controller = vm.runInNewContext("new H7()", ctx);
  const removed = [];
  controller.unregisterHotkey = () => removed.push("hold");
  controller.unregisterToggleHotkey = () => removed.push("toggle");
  controller.deactivateLifecycle = () => assert.fail("failure must be scoped to one action");
  controller.handleLinuxHotkeyUnavailable("hold", new Error("denied"));
  controller.handleLinuxHotkeyUnavailable("toggle", new Error("denied"));
  assert.deepEqual(removed, ["hold", "toggle"]);
});

test("main patch rejects retired, partial, duplicate, and ambiguous gesture registrations", () => {
  const current = 'registerGesture(e,t,r){return eA(e,{onRegistrationChanged:()=>this.publishShortcutRecovery(),onPressed:()=>{this.setupWindowFocused||(this.ensureHotkeyReleaseWatchers(),this.shortcutGestures.press("primary"===r&&this.hasSharedHotkey()?"shared":r,Wl(e)||"win32"===process.platform&&oP(e)))},onReleased:()=>{this.setupWindowFocused||this.shortcutGestures.release(r)},onCancelled:()=>{this.setupWindowFocused||this.shortcutGestures.cancelPress(r)}},{ownership:t,bareModifierTrigger:"cancellablePress"})}';
  const retired = 'registerGesture(e,t,r){return eA(e,{onPressed:()=>{this.shortcutGestures.press(r)}},{ownership:t,bareModifierTrigger:"cancellablePress"})}';
  const fixture = mainBundleFixture();
  assert.ok(fixture.includes(current));
  const variants = {
    retired: fixture.replace(current, retired),
    partial: fixture.replace(",onCancelled:()=>{this.setupWindowFocused||this.shortcutGestures.cancelPress(r)}", ""),
    duplicate: fixture.replace(current, `${current}${current.replace("registerGesture(", "registerGestureAgain(")}`),
    ambiguous: fixture + `class Duplicate{${current}}`,
    "unknown gesture": fixture.replace('this.registerGesture(e,t,"single-tap")', 'this.registerGesture(e,t,"double-tap")'),
    "extra caller": fixture.replace("deactivateLifecycle(){", 'deactivateLifecycle(){this.registerGesture(e,t,r);'),
  };

  for (const [name, source] of Object.entries(variants)) {
    assert.notEqual(source, fixture, name);
    assert.equal(applyLinuxGlobalDictationMainProcessPatch(source), source, name);
  }
});

test("main patch handles dollar signs in minified identifiers", () => {
  const source = mainBundleFixture()
    .replace(/\beA\b/g, () => "e$A")
    .replace(/\bLk\b/g, () => "L$k");
  const patched = applyPatchTwice(source);
  assert.match(patched, /function e\$A\(e,t,r\)/);
  assert.ok(patched.includes(`registerGesture(e,t,r){return e$A(e,{${DICTATION_COMMAND_IDS}r],onRegistrationChanged:`));
  assert.match(patched, /uV\(e\)\)return"Modifier-only shortcuts/);
});

test("main patch fails closed when the ownership release alias drifts", () => {
  const source = mainBundleFixture()
    .replace(
      "onReleased:null==s?void 0:()=>{i.isOwner()&&s()}",
      "onReleased:null==s?void 0:()=>{i.isOwner()&&q()}",
    );
  assert.notEqual(source, mainBundleFixture());
  assert.equal(applyLinuxGlobalDictationMainProcessPatch(source), source);
  assert.doesNotMatch(source, /codex-linux-global-dictation-v3/);
});

test("X11 paste uses xdotool with fixed arguments", async () => {
  const calls = [];
  const context = waylandPatchContext([]);
  context.process.env = { DISPLAY: ":1", XDG_SESSION_TYPE: "x11" };
  context.__execFile = (file, args, options, callback) => {
    calls.push([file, args, options]);
    callback();
  };

  await context.P7();
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [
    ["xdotool", ["key", "--clearmodifiers", "ctrl+v"], { windowsHide: true }],
  ]);
});

test("X11 paste propagates xdotool failures", async () => {
  const context = waylandPatchContext([]);
  context.process.env = { DISPLAY: ":1", XDG_SESSION_TYPE: "x11" };
  context.__execFile = (_file, _args, _options, callback) => {
    callback(new Error("xdotool failed"));
  };

  await assert.rejects(context.P7(), /xdotool failed/);
});

test("X11 hold mode starts the bounded release watcher", () => {
  const patched = applyPatchTwice(mainBundleFixture());
  assert.match(patched, /function codexLinuxGlobalDictationReleaseWatcher\(/);
  assert.match(patched, /return r\}case"linux":\{let n=codexLinuxGlobalDictationReleaseWatcher\(e,t\);if\(null==n\)throw Error\("Global dictation hotkey release watching is not supported\."\);return n\}case"win32":case"aix":/);
  assert.doesNotMatch(patched, /case"haiku":case"linux":/);
  assert.match(
    patched,
    /"linux"===process\.platform&&uV\(e\)\)return"Modifier-only shortcuts are not supported for global dictation on Linux\."/,
  );
});

test("X11 hold watcher exposes a disposable and releases once", async () => {
  const firstChild = fakeHelperChild();
  const secondChild = fakeHelperChild();
  const context = waylandPatchContext([firstChild, secondChild]);
  context.process.env = { DISPLAY: ":1", XDG_SESSION_TYPE: "x11" };
  let releases = 0;

  const completed = context.pA("Ctrl+Space", () => releases++);
  assert.equal(typeof completed.dispose, "function");
  firstChild.emit("exit", 0);
  firstChild.emit("error", new Error("late error"));
  await new Promise(setImmediate);
  assert.equal(releases, 1);

  const cancelled = context.pA("Ctrl+Space", () => releases++);
  cancelled.dispose();
  secondChild.emit("exit", 0);
  await new Promise(setImmediate);
  assert.equal(secondChild.killed, true);
  assert.equal(releases, 1);
});

test("feature descriptors cover shortcuts, the Hyprland window, and renderer settings", () => {
  assert.deepEqual(descriptors.map(({ phase }) => phase), ["main-bundle", "main-bundle", "webview-asset"]);
});

const dictationScopeSelector =
  'return"linux"===platform?get(capabilities.G,{name:"dictation.composer"}).isCapable||' +
  'get(capabilities.G,{name:"dictation.chatgpt"}).isCapable?"app":null:' +
  'supported.on(platform,"darwin","win32")&&get(capabilities.G,{name:"dictation.global"}).isCapable?"os-global":null';

test("settings prefer supported global dictation on Linux and preserve the in-app fallback", () => {
  const patched = applyLinuxGlobalDictationSettingsPatch(dictationScopeSelector);
  assert.notEqual(patched, dictationScopeSelector);
  assert.equal(applyLinuxGlobalDictationSettingsPatch(patched), patched);
  const scope = vm.runInNewContext(`(function(platform,get,capabilities,supported){${patched}})`);
  const resolveScope = (platform, ...enabled) =>
    scope(
      platform,
      (_, { name }) => ({ isCapable: enabled.includes(name) }),
      { G: null },
      { on: (candidate, ...supported) => supported.includes(candidate) },
    );

  assert.equal(resolveScope("linux", "dictation.global", "dictation.composer"), "os-global");
  assert.equal(resolveScope("linux", "dictation.global"), "os-global");
  assert.equal(resolveScope("linux", "dictation.composer"), "app");
  assert.equal(resolveScope("linux", "dictation.chatgpt"), "app");
  assert.equal(resolveScope("linux"), null);
  assert.equal(resolveScope("darwin", "dictation.global"), "os-global");
  assert.equal(resolveScope("win32", "dictation.global"), "os-global");
  assert.equal(resolveScope("darwin", "dictation.composer"), null);
  assert.equal(resolveScope("web", "dictation.global", "dictation.composer"), null);
});

test("settings patch leaves drifted selectors alone and rejects ambiguous matches", () => {
  const drifted = dictationScopeSelector.replace("dictation.global", "dictation.unknown");
  assert.equal(applyLinuxGlobalDictationSettingsPatch(drifted), drifted);
  assert.equal(matchesLinuxGlobalDictationSettingsContract(dictationScopeSelector), true);
  assert.equal(matchesLinuxGlobalDictationSettingsContract(drifted), false);
  assert.equal(
    matchesLinuxGlobalDictationSettingsContract(
      'let capabilities=["dictation.composer","dictation.chatgpt","dictation.global","os-global"]',
    ),
    false,
  );
  assert.throws(
    () => applyLinuxGlobalDictationSettingsPatch(`${dictationScopeSelector};${dictationScopeSelector}`),
    /Ambiguous dictation shortcut scope selector/,
  );
});

const [settingsDescriptor] = normalizePatchDescriptors([
  {
    ...descriptors.find(({ id }) => id === "linux-global-dictation-settings"),
    id: "feature:global-dictation:linux-global-dictation-settings",
    sourceKind: "feature",
    featureId: "global-dictation",
  },
]);

function withDictationSettingsAssets(files, run) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "global-dictation-settings-"));
  const assets = path.join(root, "webview", "assets", "async");
  fs.mkdirSync(assets, { recursive: true });
  for (const [name, source] of Object.entries(files)) {
    fs.writeFileSync(path.join(assets, name), source);
  }
  try {
    return run(root, assets);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

test("settings descriptor patches every semantic owner and remains idempotent", () => {
  withDictationSettingsAssets({
    "101.aaaaaaaaaa.js": `function first(platform,get,capabilities,supported){metadata.data?.platform;${dictationScopeSelector}}`,
    "202.bbbbbbbbbb.js": `function second(platform,get,capabilities,supported){metadata.data?.platform;${dictationScopeSelector}}`,
  }, (root, assets) => {
    const report = createPatchReport();
    applyWebviewAssetPatchDescriptors(root, [settingsDescriptor], {}, report);
    assert.equal(report.patches[0].status, "applied");
    for (const name of fs.readdirSync(assets)) {
      const patched = fs.readFileSync(path.join(assets, name), "utf8");
      assert.match(patched, /codex-linux-global-dictation-settings-v1/);
    }

    const secondReport = createPatchReport();
    applyWebviewAssetPatchDescriptors(root, [settingsDescriptor], {}, secondReport);
    assert.equal(secondReport.patches[0].status, "already-applied");
  });
});

test("settings descriptor fails closed without partially patching ambiguous owners", (t) => {
  const decoy =
    `const platformContract='.data?.platform;return"linux"===';` +
    `const capabilities=["dictation.composer","dictation.chatgpt","dictation.global","os-global"];`;
  withDictationSettingsAssets({
    "101.aaaaaaaaaa.js": `function owner(platform,get,capabilities,supported){metadata.data?.platform;${dictationScopeSelector}}`,
    "202.bbbbbbbbbb.js": decoy,
  }, (root, assets) => {
    t.mock.method(console, "warn", () => {});
    const report = createPatchReport();
    applyWebviewAssetPatchDescriptors(root, [settingsDescriptor], {}, report);
    assert.equal(report.patches[0].status, "skipped-optional");
    assert.match(report.patches[0].reason, /Expected exactly one dictation shortcut scope selector/);
    assert.doesNotMatch(
      fs.readFileSync(path.join(assets, "101.aaaaaaaaaa.js"), "utf8"),
      /codex-linux-global-dictation-settings-v1/,
    );
    assert.equal(fs.readFileSync(path.join(assets, "202.bbbbbbbbbb.js"), "utf8"), decoy);
  });
});

test("settings patch reaches every signed dictation scope owner", {
  skip: !process.env.CODEX_SIGNED_EXTRACTED_APP,
}, () => {
  const root = process.env.CODEX_SIGNED_EXTRACTED_APP;
  const names = findWebviewAssetsContaining(root, [
    ".data?.platform;return\"linux\"===",
    "dictation.composer",
    "dictation.chatgpt",
    "dictation.global",
    "os-global",
  ]).filter((name) => {
    const source = fs.readFileSync(path.join(root, "webview", "assets", name), "utf8");
    return matchesLinuxGlobalDictationSettingsContract(source);
  });
  assert.ok(names.length > 0);
  const patchedNames = [];
  for (const name of names) {
    const source = fs.readFileSync(path.join(root, "webview", "assets", name), "utf8");
    const patched = applyLinuxGlobalDictationSettingsPatch(source);
    if (patched === source) continue;
    patchedNames.push(name);
    assert.equal(applyLinuxGlobalDictationSettingsPatch(patched), patched, name);
    const check = spawnSync(process.execPath, ["--input-type=module", "--check"], {
      input: patched,
      encoding: "utf8",
    });
    assert.equal(check.status, 0, name);
  }
  assert.deepEqual(patchedNames.sort(), names.sort(), "Every semantic selector owner must patch exactly once");
});

test("X11 release watcher exits when a required modifier is released", () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "global-dictation-x11-"));
  const binDir = path.join(tempDir, "bin");
  const stateFile = path.join(tempDir, "state");
  fs.mkdirSync(binDir);
  writeExecutable(path.join(binDir, "stdbuf"), LEAKY_STDBUF);
  fs.writeFileSync(stateFile, "0\n");
  fs.writeFileSync(
    path.join(binDir, "xmodmap"),
    `#!${hostBash}\nprintf '%s\\n' 'keycode 37 = Control_L' 'keycode 65 = space' 'keycode 105 = Control_R'\n`,
    { mode: 0o755 },
  );
  fs.writeFileSync(
    path.join(binDir, "xinput"),
    [
      `#!${hostBash}`,
      "if [ \"$1\" = list ]; then",
      "  printf '%s\\n' 'Virtual keyboard id=12 [slave  keyboard (3)]'",
      "  exit 0",
      "fi",
      "if [ \"$1\" = query-state ]; then",
      "  count=$(cat \"$STATE_FILE\")",
      "  printf '%s\\n' 'key[37]=down' 'key[65]=down'",
      "  echo $((count + 1)) > \"$STATE_FILE\"",
      "  exit 0",
      "fi",
      "if [ \"$1\" = test ]; then sleep 0.05; printf '%s\\n' 'key release 37'; exit 0; fi",
      "exit 2",
    ].join("\n"),
    { mode: 0o755 },
  );

  try {
    const result = spawnSync(
      path.join(__dirname, "bin", "global-dictation-release-monitor"),
      ["--accelerator", "CommandOrControl+Space"],
      {
        encoding: "utf8",
        env: {
          ...process.env,
          DISPLAY: ":99",
          PATH: `${binDir}${path.delimiter}${hostPath}`,
          // The monitor keeps its event dir and stdbuf directory in the fixture.
          TMPDIR: tempDir,
          STATE_FILE: stateFile,
        },
        timeout: 2000,
      },
    );
    assert.equal(result.status, 0, result.stderr);
    assertMonitorLeftNothing(tempDir);
    assert.equal(Number(fs.readFileSync(stateFile, "utf8")), 1);
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

test("X11 release watcher exits when the primary key is released while the modifier stays down", () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "global-dictation-primary-release-"));
  const binDir = path.join(tempDir, "bin");
  fs.mkdirSync(binDir);
  writeExecutable(path.join(binDir, "stdbuf"), LEAKY_STDBUF);
  fs.writeFileSync(
    path.join(binDir, "xmodmap"),
    `#!${hostBash}\nprintf '%s\\n' 'keycode 37 = Control_L' 'keycode 65 = space'\n`,
    { mode: 0o755 },
  );
  fs.writeFileSync(
    path.join(binDir, "xinput"),
    [
      `#!${hostBash}`,
      "if [ \"$1\" = list ]; then printf '%s\\n' 'Virtual keyboard id=12 [slave  keyboard (3)]'; exit 0; fi",
      "if [ \"$1\" = query-state ]; then printf '%s\\n' 'key[37]=down' 'key[65]=down'; exit 0; fi",
      "if [ \"$1\" = test ]; then sleep 0.05; printf '%s\\n' 'key release 65'; exec sleep 10; fi",
      "exit 2",
    ].join("\n"),
    { mode: 0o755 },
  );

  try {
    const result = spawnSync(
      path.join(__dirname, "bin", "global-dictation-release-monitor"),
      ["--accelerator", "Ctrl+Space"],
      {
        encoding: "utf8",
        env: {
          ...process.env,
          DISPLAY: ":99",
          PATH: `${binDir}${path.delimiter}${hostPath}`,
          // The monitor keeps its event dir and stdbuf directory in the fixture.
          TMPDIR: tempDir,
        },
        timeout: X11_RELEASE_MONITOR_TEST_TIMEOUT_MS,
      },
    );
    assert.equal(result.status, 0, result.stderr);
    assertMonitorLeftNothing(tempDir);
    assert.equal(result.signal, null);
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

test("X11 release watcher prefers resolved keycodes over fallback codes", () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "global-dictation-remap-"));
  const binDir = path.join(tempDir, "bin");
  fs.mkdirSync(binDir);
  writeExecutable(path.join(binDir, "stdbuf"), LEAKY_STDBUF);
  fs.writeFileSync(
    path.join(binDir, "xmodmap"),
    `#!${hostBash}\nprintf '%s\\n' 'keycode 90 = Control_L' 'keycode 38 = a A'\n`,
    { mode: 0o755 },
  );
  fs.writeFileSync(
    path.join(binDir, "xinput"),
    [
      `#!${hostBash}`,
      "if [ \"$1\" = list ]; then printf '%s\\n' 'Remapped keyboard id=12 [slave  keyboard (3)]'; exit 0; fi",
      "if [ \"$1\" = query-state ]; then printf '%s\\n' 'key[90]=up' 'key[37]=down' 'key[38]=down'; exit 0; fi",
      "if [ \"$1\" = test ]; then exec sleep 10; fi",
      "exit 2",
    ].join("\n"),
    { mode: 0o755 },
  );

  try {
    const result = spawnSync(
      path.join(__dirname, "bin", "global-dictation-release-monitor"),
      ["--accelerator", "Ctrl+A"],
      {
        encoding: "utf8",
        env: {
          ...process.env,
          DISPLAY: ":99",
          PATH: `${binDir}${path.delimiter}${hostPath}`,
          // The monitor keeps its event dir and stdbuf directory in the fixture.
          TMPDIR: tempDir,
        },
        timeout: X11_RELEASE_MONITOR_TEST_TIMEOUT_MS,
      },
    );
    assert.equal(result.status, 0, result.stderr);
    assertMonitorLeftNothing(tempDir);
    assert.equal(result.signal, null);
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

test("X11 release watcher resolves Electron punctuation aliases case-insensitively", () => {
  const result = runX11ReleaseMonitor({
    accelerator: "Ctrl+Plus",
    xmodmapLines: ["keycode 37 = Control_L", "keycode 21 = equal plus"],
    queryStateLines: ["key[37]=down", "key[21]=down"],
    testLines: ["sleep 0.05", "printf '%s\\n' 'key release 21'", "exec sleep 10"],
  });

  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.signal, null);
});

test("X11 release watcher resolves media and numpad aliases", () => {
  const media = runX11ReleaseMonitor({
    accelerator: "Ctrl+VolumeUp",
    xmodmapLines: ["keycode 37 = Control_L", "keycode 123 = XF86AudioRaiseVolume"],
    queryStateLines: ["key[37]=down", "key[123]=down"],
    testLines: ["sleep 0.05", "printf '%s\\n' 'key release 123'", "exec sleep 10"],
  });
  assert.equal(media.status, 0, media.stderr);
  assert.equal(media.signal, null);

  const numpad = runX11ReleaseMonitor({
    accelerator: "Ctrl+NumAdd",
    xmodmapLines: ["keycode 37 = Control_L", "keycode 86 = KP_Add"],
    queryStateLines: ["key[37]=down", "key[86]=down"],
    testLines: ["sleep 0.05", "printf '%s\\n' 'key release 86'", "exec sleep 10"],
  });
  assert.equal(numpad.status, 0, numpad.stderr);
  assert.equal(numpad.signal, null);
});

test("main patch warns when the release watcher sentinel is missing", () => {
  const source = mainBundleFixture().replaceAll(
    "Global dictation hotkey release watching is not supported.",
    "Global dictation release watcher changed.",
  );
  const warnings = [];
  const previousWarn = console.warn;
  console.warn = (message) => warnings.push(message);

  try {
    assert.equal(applyLinuxGlobalDictationMainProcessPatch(source), source);
  } finally {
    console.warn = previousWarn;
  }

  assert.deepEqual(warnings, [
    "WARN: release watcher sentinel was not found - skipping Linux global dictation patch",
  ]);
});

test("main patch reports a missing release watcher sentinel as an optional skip", () => {
  const source = mainBundleFixture().replaceAll(
    "Global dictation hotkey release watching is not supported.",
    "Global dictation release watcher changed.",
  );
  const report = createPatchReport();
  const [descriptor] = normalizePatchDescriptors([
    {
      ...descriptors[0],
      id: "feature:global-dictation:linux-global-dictation-main-process",
      sourceKind: "feature",
      featureId: "global-dictation",
    },
  ]);

  const result = applyMainBundlePatchDescriptors(source, [descriptor], {}, report);

  assert.equal(result.patchedSource, source);
  assert.deepEqual(report.patches, [
    {
      name: "feature:global-dictation:linux-global-dictation-main-process",
      status: "skipped-optional",
      reason: "WARN: release watcher sentinel was not found - skipping Linux global dictation patch",
      phase: "main-bundle",
      targetSummary: "all-linux",
      ciPolicy: "optional",
      enforceWhenEnabled: true,
      sourceKind: "feature",
      featureId: "global-dictation",
      warnings: ["WARN: release watcher sentinel was not found - skipping Linux global dictation patch"],
    },
  ]);
});

for (const signal of ["SIGTERM", "SIGINT", "SIGHUP"]) {
  test(`X11 release watcher removes its event and stdbuf directories on ${signal}`, { timeout: 15_000 }, async (t) => {
    const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "global-dictation-signal-"));
    t.after(() => fs.rmSync(tempDir, { recursive: true, force: true }));
    const binDir = path.join(tempDir, "bin");
    const started = path.join(tempDir, "started");
    fs.mkdirSync(binDir);
    writeExecutable(path.join(binDir, "stdbuf"), LEAKY_STDBUF);
    writeExecutable(
      path.join(binDir, "xmodmap"),
      `#!${hostBash}\nprintf '%s\\n' 'keycode 37 = Control_L' 'keycode 65 = space'\n`,
    );
    // Two keyboards: one stdbuf run, and one stdbuf directory, each.
    writeExecutable(
      path.join(binDir, "xinput"),
      [
        `#!${hostBash}`,
        "if [ \"$1\" = list ]; then printf '%s\\n' 'Keyboard A id=12 [slave  keyboard (3)]' 'Keyboard B id=13 [slave  keyboard (3)]'; exit 0; fi",
        "if [ \"$1\" = query-state ]; then printf '%s\\n' 'key[37]=down' 'key[65]=down'; exit 0; fi",
        "if [ \"$1\" = test ]; then echo \"$2\" >> \"$STARTED_FILE\"; exec sleep 30; fi",
        "exit 2",
      ].join("\n"),
    );

    const monitor = spawn(
      path.join(__dirname, "bin", "global-dictation-release-monitor"),
      ["--accelerator", "Ctrl+Space"],
      {
        env: {
          ...process.env,
          DISPLAY: ":99",
          PATH: `${binDir}${path.delimiter}${hostPath}`,
          STARTED_FILE: started,
          TMPDIR: tempDir,
        },
        stdio: ["ignore", "ignore", "pipe"],
        // Its own process group, so cleanup reaches the keyboard and watchdog
        // children too if the test fails early.
        detached: true,
      },
    );
    t.after(() => {
      try {
        process.kill(-monitor.pid, "SIGKILL");
      } catch (error) {
        if (error.code !== "ESRCH") throw error;
      }
    });
    const exited = once(monitor, "exit");
    const deadline = Date.now() + 5_000;
    const startedKeyboards = () =>
      fs.existsSync(started) ? fs.readFileSync(started, "utf8").trim().split("\n").length : 0;
    while (startedKeyboards() < 2) {
      assert.ok(Date.now() < deadline, "the monitor never started both keyboards");
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    // While it runs, both stdbuf directories sit inside the event dir.
    const [eventDir] = monitorLeftovers(tempDir);
    assert.match(eventDir, /^codex-global-dictation\./);
    assert.equal(fs.readdirSync(path.join(tempDir, eventDir, "stdbuf")).length, 2);

    // Only the monitor gets the signal, as when the app stops it.
    monitor.kill(signal);
    const [code, exitSignal] = await exited;
    assert.ok(code !== 0 || exitSignal !== null, "the monitor exited 0 on a signal");
    assertMonitorLeftNothing(tempDir);
  });
}

// Live processes whose environment sets TMPDIR to dir or to a directory under
// it, such as the stream's stdbuf directory: what a watcher run with that
// TMPDIR left behind. Zombies are skipped.
function processesWithTmpdir(dir) {
  const markers = [`\0TMPDIR=${dir}\0`, `\0TMPDIR=${dir}/`];
  const found = [];
  for (const entry of fs.readdirSync("/proc")) {
    if (!/^\d+$/.test(entry)) continue;
    try {
      const environ = `\0${fs.readFileSync(`/proc/${entry}/environ`, "latin1")}`;
      if (!markers.some((marker) => environ.includes(marker))) continue;
      const stat = fs.readFileSync(`/proc/${entry}/stat`, "utf8");
      if (stat.slice(stat.lastIndexOf(")") + 2).split(" ")[0] !== "Z") found.push(Number(entry));
    } catch {}
  }
  return found;
}

// Ends whatever a watcher run left, stopped processes included.
function killProcessesWithTmpdir(dir) {
  for (const pid of processesWithTmpdir(dir)) {
    for (const signal of ["SIGCONT", "SIGKILL"]) {
      try {
        process.kill(pid, signal);
      } catch {}
    }
  }
}

// The parent check runs sleep 1 in a loop. Here its sleep ignores SIGTERM and
// lasts 0.4 s, and pkill takes 1 s after it signals, so the loop forks its next
// sleep after pkill -P has listed the children and before kill reaches the
// subshell. That sleep must not outlive its helper.
test("X11 release watcher leaves no child that a helper forks during cleanup", { timeout: 20_000 }, async (t) => {
  let realPkill;
  try {
    realPkill = findHostExecutable("pkill");
  } catch {
    t.skip("pkill is unavailable");
    return;
  }
  const realSleep = findHostExecutable("sleep");
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "global-dictation-cleanup-race-"));
  const sleepLog = path.join(tempDir, "sleeps");
  t.after(() => {
    killProcessesWithTmpdir(tempDir);
    fs.rmSync(tempDir, { recursive: true, force: true });
  });
  const binDir = path.join(tempDir, "bin");
  fs.mkdirSync(binDir);
  writeExecutable(
    path.join(binDir, "xmodmap"),
    `#!${hostBash}\nprintf '%s\\n' 'keycode 37 = Control_L' 'keycode 65 = space'\n`,
  );
  writeExecutable(
    path.join(binDir, "xinput"),
    [
      `#!${hostBash}`,
      "if [ \"$1\" = list ]; then printf '%s\\n' 'Virtual keyboard id=12 [slave  keyboard (3)]'; exit 0; fi",
      "if [ \"$1\" = query-state ]; then printf '%s\\n' 'key[37]=down' 'key[65]=down'; exit 0; fi",
      `if [ "$1" = test ]; then ${realSleep} 0.5; printf '%s\\n' 'key release 37'; exec ${realSleep} 30; fi`,
      "exit 2",
    ].join("\n"),
  );
  writeExecutable(
    path.join(binDir, "pkill"),
    `#!${hostBash}\n${realPkill} "$@"\nstatus=$?\n${realSleep} 1\nexit "$status"\n`,
  );
  writeExecutable(
    path.join(binDir, "sleep"),
    [
      `#!${hostBash}`,
      'echo "$1" >> "$SLEEP_LOG"',
      `[ "$1" = 1 ] || exec ${realSleep} "$@"`,
      // Outlives SIGTERM, and reports when the helper that started it died first.
      "trap '' TERM",
      "helper=$PPID",
      `${realSleep} 0.4`,
      'kill -0 "$helper" 2>/dev/null || echo outlived >> "$SLEEP_LOG"',
    ].join("\n"),
  );

  const result = spawnSync(
    path.join(__dirname, "bin", "global-dictation-release-monitor"),
    ["--accelerator", "Ctrl+Space"],
    {
      encoding: "utf8",
      env: {
        ...process.env,
        DISPLAY: ":99",
        PATH: `${binDir}${path.delimiter}${hostPath}`,
        SLEEP_LOG: sleepLog,
        TMPDIR: tempDir,
      },
      timeout: 15_000,
    },
  );
  assert.equal(result.status, 0, result.stderr);
  // Every parent-check sleep has ended 0.4 s after it started.
  await new Promise((resolve) => setTimeout(resolve, 600));
  const sleeps = fs.readFileSync(sleepLog, "utf8").split("\n");
  assert.ok(sleeps.filter((arg) => arg === "1").length > 1, "the parent check never looped");
  assert.ok(!sleeps.includes("outlived"), "a parent-check sleep outlived its helper");
  assert.deepEqual(processesWithTmpdir(tempDir), []);
  assertMonitorLeftNothing(tempDir);
});

// A second SIGTERM while cleanup waits on a slow pkill used to run the exit
// trap at once, which left the helpers and their sleeps running.
test("X11 release watcher finishes its cleanup when a second SIGTERM arrives", { timeout: 20_000 }, async (t) => {
  let realPkill;
  try {
    realPkill = findHostExecutable("pkill");
  } catch {
    t.skip("pkill is unavailable");
    return;
  }
  const realSleep = findHostExecutable("sleep");
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "global-dictation-second-signal-"));
  t.after(() => {
    killProcessesWithTmpdir(tempDir);
    fs.rmSync(tempDir, { recursive: true, force: true });
  });
  const binDir = path.join(tempDir, "bin");
  const started = path.join(tempDir, "started");
  fs.mkdirSync(binDir);
  writeExecutable(
    path.join(binDir, "xmodmap"),
    `#!${hostBash}\nprintf '%s\\n' 'keycode 37 = Control_L' 'keycode 65 = space'\n`,
  );
  writeExecutable(
    path.join(binDir, "xinput"),
    [
      `#!${hostBash}`,
      "if [ \"$1\" = list ]; then printf '%s\\n' 'Virtual keyboard id=12 [slave  keyboard (3)]'; exit 0; fi",
      "if [ \"$1\" = query-state ]; then printf '%s\\n' 'key[37]=down' 'key[65]=down'; exit 0; fi",
      `if [ "$1" = test ]; then : > "${started}"; exec ${realSleep} 30; fi`,
      "exit 2",
    ].join("\n"),
  );
  writeExecutable(
    path.join(binDir, "pkill"),
    `#!${hostBash}\n${realPkill} "$@"\nstatus=$?\n${realSleep} 1.3\nexit "$status"\n`,
  );

  const monitor = spawn(
    path.join(__dirname, "bin", "global-dictation-release-monitor"),
    ["--accelerator", "Ctrl+Space"],
    {
      env: { ...process.env, DISPLAY: ":99", PATH: `${binDir}${path.delimiter}${hostPath}`, TMPDIR: tempDir },
      stdio: ["ignore", "ignore", "pipe"],
    },
  );
  const exited = once(monitor, "exit");
  const deadline = Date.now() + 5_000;
  while (!fs.existsSync(started)) {
    assert.ok(Date.now() < deadline, "the keyboard stream never started");
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  monitor.kill("SIGTERM");
  await new Promise((resolve) => setTimeout(resolve, 400));
  monitor.kill("SIGTERM");
  await exited;
  assert.deepEqual(processesWithTmpdir(tempDir), []);
  assertMonitorLeftNothing(tempDir);
});

test("X11 release watcher fails closed without a display or modifier", () => {
  const monitor = path.join(__dirname, "bin", "global-dictation-release-monitor");
  const withoutDisplay = spawnSync(monitor, ["--accelerator", "Ctrl+Space"], {
    encoding: "utf8",
    env: { ...process.env, DISPLAY: "", PATH: hostPath },
  });
  assert.equal(withoutDisplay.status, 1);
  assert.match(withoutDisplay.stderr, /X11 display is unavailable/);

  const withoutModifier = spawnSync(monitor, ["--accelerator", "Space"], {
    encoding: "utf8",
    env: { ...process.env, DISPLAY: ":99", PATH: hostPath },
  });
  assert.notEqual(withoutModifier.status, 0);
});

test("stage hook accepts a verified prebuilt helper", () => {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "global-dictation-stage-"));
  try {
    const helper = path.join(tempDir, "helper");
    writeExecutable(helper, "#!/bin/sh\nexit 0\n");
    execFileSync(path.join(__dirname, "stage.sh"), {
      cwd: path.resolve(__dirname, "../.."),
      env: {
        ...process.env,
        CODEX_GLOBAL_DICTATION_LINUX_SOURCE: helper,
        INSTALL_DIR: tempDir,
        SCRIPT_DIR: path.resolve(__dirname, "../.."),
      },
      stdio: "pipe",
    });
    const target = path.join(tempDir, "resources", "native", "codex-global-dictation-linux");
    assert.equal(fs.statSync(target).mode & 0o777, 0o755);
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

test("stage hook requires a release artifact and never invokes Cargo", () => {
  const stage = fs.readFileSync(path.join(__dirname, "../../scripts/lib/stage-global-shortcuts.sh"), "utf8");
  assert.doesNotMatch(stage, /cargo\s+(?:build|install)/);
  assert.match(stage, /global-dictation-linux\/target\/release\/codex-global-dictation-linux/);

  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "global-dictation-missing-release-"));
  try {
    assert.throws(
      () => execFileSync(path.join(__dirname, "stage.sh"), {
        cwd: "/",
        env: {
          ...process.env,
          CODEX_GLOBAL_DICTATION_LINUX_SOURCE: path.join(tempDir, "missing-helper"),
          INSTALL_DIR: path.join(tempDir, "install"),
          SCRIPT_DIR: path.resolve(__dirname, "../.."),
        },
        stdio: "pipe",
      }),
      /Command failed/,
    );
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});
