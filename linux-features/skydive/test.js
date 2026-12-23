#!/usr/bin/env node
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const {
  applyMainBundlePatch,
  applyRuntimeEntryPatch,
  applySettingsPatch,
  applySidebarButtonPatch,
  descriptors,
  rspackModules,
} = require("./patch.js");
const readAloud = require("../read-aloud/patch.js");

// Current official desktop fetch wrapper shape (26.1218 rspack main chunk).
const MAIN_FIXTURE =
  '"use strict";const tg={ZxX:"/codex/dictation-stream-connect-info"};class Ra{options;constructor(e){this.options=e}createHttpFetchService(e,t){return{fetch:(e,r,i,n)=>this.fetchHttp(e,r,i,n,t())}}async fetchHttp(e,t,r,i,n){"use owl ic1:s1234";if(t.url===tg.ZxX)return this.getDictationStreamConnectInfo(e,t,r);throw Error("HTTP requests must use the desktop network.")}async getDictationStreamConnectInfo(e,t,r){try{if(r.throwIfAborted(),"POST"!==t.method)throw Error("Dictation connection setup requires POST.");return{response:Response.json({websocketUrl:"wss://example.invalid/"})}}catch(t){return{type:"fetch-response",responseType:"error",requestId:e,status:r.aborted?499:432,error:t instanceof Error?t.message:"Failed to prepare dictation stream connection."}}}}';

function warnings(fn) {
  const original = console.warn;
  const seen = [];
  console.warn = (...args) => seen.push(args.join(" "));
  try {
    return { result: fn(), seen };
  } finally {
    console.warn = original;
  }
}

function twice(fn, source) {
  const patched = fn(source);
  assert.notEqual(patched, source);
  assert.equal(fn(patched), patched);
  return patched;
}

test("the feature is off unless the user turns it on", () => {
  // AGENTS.md: workflow features stay disabled in committed configuration.
  const feature = JSON.parse(fs.readFileSync(path.join(__dirname, "feature.json"), "utf8"));
  assert.equal(feature.id, "skydive");
  assert.equal(feature.defaultEnabled, false);
  assert.ok(fs.existsSync(path.join(__dirname, "README.md")));
  assert.deepEqual(new Set(descriptors.map((descriptor) => descriptor.ciPolicy)), new Set(["optional"]));
});

test("main bundle gets one route ahead of the dictation route, once", () => {
  const patched = twice(applyMainBundlePatch, MAIN_FIXTURE);
  assert.match(
    patched,
    /async fetchHttp\(e,t,r,i,n\)\{"use owl ic1:s1234";\/\*codex-linux-skydive-route\*\/if\("vscode:\/\/codex\/linux-skydive"===t\?\.url\)return codexLinuxSkydiveFetch\(e,t,r\);if\(t\.url===tg\.ZxX\)/,
  );
  assert.ok(patched.startsWith('"use strict";var codexLinuxSkydiveRuntime'));
  assert.ok(!patched.includes("\n"), "the injected runtime stays on one line");
  new Function(patched.replace('"use strict";', ""));
});

test("main bundle route coexists with read aloud in either order", () => {
  const source = `let c=require(\`electron\`);${MAIN_FIXTURE.replace('"use strict";', "")}`;
  for (const order of [
    [applyMainBundlePatch, readAloud.applyMainBundlePatch],
    [readAloud.applyMainBundlePatch, applyMainBundlePatch],
  ]) {
    const patched = order.reduce((text, apply) => apply(text), source);
    assert.equal(patched.split("/*codex-linux-skydive-route*/").length, 2);
    assert.equal(patched.split("/*codex-linux-read-aloud-route*/").length, 2);
    assert.equal(order.reduce((text, apply) => apply(text), patched), patched);
  }
});

test("main bundle patch fails closed when the fetch entry drifts", () => {
  for (const drifted of [
    MAIN_FIXTURE.replace("if(t.url===tg.ZxX)", "if(t.url!==tg.ZxX)"),
    MAIN_FIXTURE.replace('"use owl ic1:s1234";', ""),
    MAIN_FIXTURE.replace('"use owl ic1:s1234";', '"use owl ic1:s1234";otherCode();'),
    MAIN_FIXTURE.replace("{response:Response.json(", "{reply:Response.json("),
    `${MAIN_FIXTURE}/*codex-linux-skydive-route*/`,
  ]) {
    const { result, seen } = warnings(() => applyMainBundlePatch(drifted));
    assert.equal(result, drifted);
    assert.equal(seen.length, 1);
  }
});

// A stand-in for the helper: speaks the settings-socket protocol.
const FAKE_HELPER = `#!/usr/bin/env node
const net = require("node:net");
const socket = net.connect(process.env.SKYDIVE_SETTINGS_SOCKET, () => {
  socket.write(process.env.SKYDIVE_SETTINGS_TOKEN + "\\n");
  socket.write(JSON.stringify({ sequence: -1, visible: false, working: false, settingsReady: true, canReopen: true }) + "\\n");
});
let instructions = "old", buffer = "";
socket.setEncoding("utf8");
socket.on("data", (chunk) => {
  buffer += chunk;
  let end;
  while ((end = buffer.indexOf("\\n")) >= 0) {
    const message = JSON.parse(buffer.slice(0, end));
    buffer = buffer.slice(end + 1);
    if (message.sequence === 0) {
      if (message.open) socket.write(JSON.stringify({ sequence: -1, visible: true, working: false, settingsReady: true, canReopen: true }) + "\\n");
      if (message.hide) socket.write(JSON.stringify({ sequence: -1, visible: false, working: false, returning: true, settingsReady: true, canReopen: true }) + "\\n");
      continue;
    }
    if (message.id === "bad") { socket.write(JSON.stringify({ sequence: message.sequence, error: "This setting is no longer available." }) + "\\n"); continue; }
    if (message.id === "customInstructions") instructions = message.value;
    socket.write(JSON.stringify({ sequence: message.sequence, sections: [{ title: "Skydive", controls: [{ id: "customInstructions", kind: "text", value: instructions, args: process.argv.slice(2), codex: process.env.CODEX_CLI_PATH }] }] }) + "\\n");
  }
});
const stubborn = process.env.SKYDIVE_TEST_STUBBORN === "1";
const fs = require("node:fs");
const note = (line) => process.env.SKYDIVE_TEST_NOTES && fs.appendFileSync(process.env.SKYDIVE_TEST_NOTES, line + "\\n");
process.on("SIGTERM", () => {
  note("SIGTERM");
  if (!stubborn) process.exit(0);
});
if (stubborn) setInterval(() => {}, 1000);
socket.on("close", () => {
  note("closed");
  if (!stubborn) process.exit(0);
});
`;

// `ready`: Electron's whenReady resolves; `setup(root)` runs before the
// runtime loads.
async function withHost(run, env = {}, { ready = false, setup = () => {} } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-skydive-test-"));
  setup(root);
  const resources = path.join(root, "resources");
  fs.mkdirSync(path.join(resources, "native"), { recursive: true });
  fs.writeFileSync(path.join(resources, "native", "codex-skydive-linux"), FAKE_HELPER, { mode: 0o755 });
  const quit = [];
  const scripts = [];
  const quitting = { prevented: 0, requits: 0 };
  let requit = () => {};
  // Emits will-quit as Electron does: a handler may prevent it and call
  // app.quit() again later.
  const willQuit = () => {
    let prevented = false;
    for (const fn of quit) fn({ preventDefault: () => (prevented = true) });
    if (prevented) quitting.prevented += 1;
    return prevented;
  };
  const electron = {
    app: {
      on: (name, fn) => name === "will-quit" && quit.push(fn),
      whenReady: () => (ready ? Promise.resolve() : new Promise(() => {})),
      quit: () => {
        quitting.requits += 1;
        if (!willQuit()) requit();
      },
    },
    BrowserWindow: {
      getFocusedWindow: () => null,
      getAllWindows: () => [
        {
          isDestroyed: () => false,
          isVisible: () => true,
          isMinimized: () => false,
          show() {},
          focus() {},
          webContents: { executeJavaScript: (script) => (scripts.push(script), Promise.resolve()) },
        },
      ],
    },
  };
  const fakeProcess = {
    platform: "linux",
    type: "browser",
    resourcesPath: resources,
    env: { ...process.env, HOME: root, XDG_RUNTIME_DIR: root, XDG_STATE_HOME: path.join(root, "state"), XDG_CONFIG_HOME: path.join(root, "config"), ...env },
  };
  delete fakeProcess.env.CODEX_CLI_PATH;
  delete fakeProcess.env.CODEX_SKYDIVE_LINUX_HELPER;
  const patched = applyMainBundlePatch(MAIN_FIXTURE).replace('"use strict";', "");
  const { fetch, host } = new Function(
    "require",
    "process",
    `${patched};return{fetch:codexLinuxSkydiveFetch,host:codexLinuxSkydiveHost};`,
  )((name) => (name === "electron" ? electron : require(name)), fakeProcess);
  const call = async (body, method = "POST") => {
    const reply = await fetch("request-1", { method, body: JSON.stringify(body) }, new AbortController().signal);
    return reply.response ? reply.response.json() : reply;
  };
  const quitApp = () =>
    new Promise((resolve) => {
      requit = resolve;
      if (!willQuit()) resolve();
    });
  try {
    await run({ call, host, root, scripts, quitApp, quitting });
  } finally {
    await quitApp();
    fs.rmSync(root, { recursive: true, force: true });
  }
}

test("main runtime starts the helper and relays settings over the socket", async () => {
  await withHost(async ({ call, host, root }) => {
    assert.deepEqual(await call({ action: "state" }), {
      version: 0,
      installed: true,
      running: false,
      launcher: { visible: false, working: false, returning: false, settingsReady: false, canReopen: false },
    });
    const first = await call({ action: "settings", refresh: true });
    const [control] = first.sections[0].controls;
    assert.equal(control.value, "old");
    assert.deepEqual(control.args, ["run", "--background"]);
    assert.equal(control.codex, path.join(root, "resources", "codex"));
    const socketDir = host().state.dir;
    assert.equal(fs.statSync(socketDir).mode & 0o777, 0o700);

    const saved = await call({ action: "settings", id: "customInstructions", value: "Mod+T opens a terminal" });
    assert.equal(saved.sections[0].controls[0].value, "Mod+T opens a terminal");
    assert.deepEqual(await call({ action: "settings", id: "bad", value: "" }), {
      error: "This setting is no longer available.",
    });

    // The sidebar button waits on the version it has; the helper's report
    // of the shown composer answers it.
    const before = await call({ action: "state" });
    assert.equal(before.running, true);
    assert.equal(before.launcher.visible, false);
    const waiting = call({ action: "state", since: before.version });
    let answered = false;
    waiting.then(() => (answered = true));
    await new Promise((r) => setTimeout(r, 50));
    assert.equal(answered, false);
    assert.deepEqual(await call({ action: "open" }), { ok: true });
    const after = await waiting;
    assert.equal(after.launcher.visible, true);
    assert.ok(after.version > before.version);
    assert.equal((await call({ action: "state", since: before.version })).version, after.version);

    // The composer flying back to the button.
    assert.deepEqual(await call({ action: "hide" }), { ok: true });
    const back = await call({ action: "state", since: after.version });
    assert.deepEqual([back.launcher.visible, back.launcher.returning], [false, true]);

    assert.equal((await call({ action: "nope" })).error, "Unknown Skydive request");
    assert.equal((await call({ action: "state" }, "GET")).error, "Skydive requests require POST");
  });
});

test("main runtime trusts only the helper that knows the token", async () => {
  await withHost(async ({ call, host, scripts }) => {
    await call({ action: "settings", refresh: true });
    const state = host().state;
    const helper = state.client;
    const lines = (socket) =>
      new Promise((resolve) => {
        socket.on("close", () => resolve("closed"));
        setTimeout(() => resolve("open"), 150);
      });
    const stranger = net.connect(path.join(state.dir, "settings.sock"));
    stranger.write("guess\nopen-settings\n");
    assert.equal(await lines(stranger), "closed");
    assert.equal(state.client, helper);
    assert.deepEqual(scripts, []);

    // The helper asks for its settings page: Settings → Skydive opens.
    const friend = net.connect(path.join(state.dir, "settings.sock"));
    friend.write(`${state.token}\nopen-settings\n`);
    assert.equal(await lines(friend), "open");
    assert.equal(scripts.length, 1);
    assert.match(scripts[0], /navigate-to-route.*"\/settings\/native-companion"/);
    friend.destroy();
  });
});

test("main runtime lets the helper finish before ChatGPT quits", async () => {
  const notes = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "codex-skydive-notes-")), "notes");
  try {
    await withHost(async ({ call, host, quitApp, quitting }) => {
      await call({ action: "settings", refresh: true });
      const child = host().state.child;
      assert.equal(host().running(), true);
      await quitApp();
      // Quit waited for the helper: socket closed, SIGTERM, exit, then the
      // real quit.
      assert.equal(quitting.prevented, 1);
      assert.equal(quitting.requits, 1);
      assert.notEqual(child.exitCode ?? child.signalCode, null);
      assert.equal(host().state.dir, null);
      assert.equal(host().stop(), host().stop());
      assert.match((await call({ action: "settings", refresh: true })).error, /quitting/);
      await quitApp();
      assert.equal(quitting.prevented, 1);
    }, { SKYDIVE_TEST_NOTES: notes });
    assert.match(fs.readFileSync(notes, "utf8"), /SIGTERM|closed/);
  } finally {
    fs.rmSync(path.dirname(notes), { recursive: true, force: true });
  }
});

test("main runtime kills a helper that outlives the grace period", async () => {
  const notes = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "codex-skydive-notes-")), "notes");
  try {
    await withHost(async ({ call, host, quitApp, quitting }) => {
      await call({ action: "settings", refresh: true });
      const child = host().state.child;
      host().state.graceMs = 300;
      const started = Date.now();
      await quitApp();
      assert.ok(Date.now() - started >= 300);
      assert.equal(child.signalCode, "SIGKILL");
      assert.equal(quitting.prevented, 1);
    }, { SKYDIVE_TEST_STUBBORN: "1", SKYDIVE_TEST_NOTES: notes });
    assert.match(fs.readFileSync(notes, "utf8"), /SIGTERM/);
  } finally {
    fs.rmSync(path.dirname(notes), { recursive: true, force: true });
  }
});

test("main runtime starts the helper with ChatGPT unless Start with ChatGPT is off", async () => {
  // The helper writes the setting (config.rs); this side reads it at launch.
  const rust = fs.readFileSync(path.join(__dirname, "../../skydive-linux/src/config.rs"), "utf8");
  assert.match(rust, /"start_with_chatgpt"/);
  const settled = async (host) => {
    for (let i = 0; i < 100 && !host().running(); i++) await new Promise((r) => setTimeout(r, 20));
    return host().running();
  };
  await withHost(async ({ host }) => assert.equal(await settled(host), true), {}, { ready: true });
  await withHost(
    async ({ host }) => {
      await new Promise((r) => setTimeout(r, 100));
      assert.equal(host().running(), false);
      assert.equal(host().state.child, null);
    },
    {},
    {
      ready: true,
      setup: (root) => {
        fs.mkdirSync(path.join(root, "config", "codex-skydive-linux"), { recursive: true });
        fs.writeFileSync(path.join(root, "config", "codex-skydive-linux", "settings.json"), JSON.stringify({ start_with_chatgpt: false }));
      },
    },
  );
});

test("main runtime reports a missing helper", async () => {
  await withHost(async ({ call, root }) => {
    fs.rmSync(path.join(root, "resources", "native", "codex-skydive-linux"));
    assert.equal((await call({ action: "state" })).installed, false);
    assert.equal((await call({ action: "settings", refresh: true })).error, "The Skydive helper is not installed");
  });
});

function runtimeEntryFixture() {
  return 'var e,a,c,u={Gav4(e,a,c){let f="codex-host-chunked-message-v1"},GaA7(e,a,c){let d,f;c.r(a),c.d(a,{appHost:()=>d,appServices:()=>f},{setAppServices:function(e){f=e}})}};var v=function(e){return u[e]};export{v as __webpack_require__};\n//# sourceMappingURL=357055.09aab3f377.js.map';
}

test("webview runtime is appended to the runtime entry, once", () => {
  const patched = twice(applyRuntimeEntryPatch, runtimeEntryFixture());
  assert.match(patched, /return \(v\("GaA7"\)\)\?\.appServices\?\.httpFetch \?\? null;/);
  assert.ok(!patched.includes("__SERVICES__"));
  for (const drifted of [
    runtimeEntryFixture().replace("appServices:()=>f", "services:()=>f"),
    runtimeEntryFixture().replace("export{v as __webpack_require__};", ""),
  ]) {
    const { result, seen } = warnings(() => applyRuntimeEntryPatch(drifted));
    assert.equal(result, drifted);
    assert.equal(seen.length, 1);
  }
});

// Just enough DOM for the settings element.
function fakeDom() {
  class Element {
    constructor(tag) {
      this.tagName = tag;
      this.children = [];
      this.attributes = {};
      this.dataset = {};
      this.listeners = {};
      this.textContent = "";
      this.value = "";
    }
    setAttribute(name, value) {
      this.attributes[name] = String(value);
      if (name === "disabled") this.disabled = true;
      if (name === "hidden") this.hidden = true;
    }
    appendChild(child) {
      this.children.push(child);
      return child;
    }
    replaceChildren(...children) {
      this.children = children;
    }
    get childNodes() {
      return this.children;
    }
    addEventListener(name, fn) {
      this.listeners[name] = fn;
    }
    find(predicate) {
      if (predicate(this)) return this;
      for (const child of this.children) {
        const hit = child.find(predicate);
        if (hit) return hit;
      }
      return null;
    }
    text() {
      return [this.textContent, ...this.children.map((child) => child.text())].join(" ");
    }
  }
  const defined = {};
  const document = {
    head: new Element("head"),
    createElement: (tag) => new Element(tag),
    getElementById: () => null,
  };
  return { Element, defined, document, customElements: { get: (tag) => defined[tag], define: (tag, cls) => (defined[tag] = cls) } };
}

// Timers the test runs by hand: the page refetches every 2 s.
function fakeTimers() {
  let next = 0;
  const timers = new Map();
  return {
    setTimeout: (fn, ms = 0) => (timers.set(++next, { fn, ms }), next),
    clearTimeout: (id) => timers.delete(id),
    run(ms) {
      for (const [id, timer] of [...timers]) {
        if (timer.ms !== ms) continue;
        timers.delete(id);
        timer.fn();
      }
    },
    count: (ms) => [...timers.values()].filter((timer) => timer.ms === ms).length,
  };
}

function loadRuntime(services, extra = {}) {
  const dom = fakeDom();
  const timers = fakeTimers();
  const scope = { customElements: dom.customElements };
  const source = applyRuntimeEntryPatch(runtimeEntryFixture()).split("\n").at(-1);
  const posted = [];
  new Function("globalThis", "document", "customElements", "HTMLElement", "v", "TextEncoder", "window", "setTimeout", "clearTimeout", source)(
    scope, dom.document, dom.customElements, dom.Element, () => services, TextEncoder,
    { postMessage: (...args) => posted.push(args) }, timers.setTimeout, timers.clearTimeout, ...Object.values(extra),
  );
  return { dom, timers, scope, posted };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 5));

function all(root, predicate) {
  const hits = [];
  const walk = (element) => {
    if (predicate(element)) hits.push(element);
    element.children.forEach(walk);
  };
  walk(root);
  return hits;
}

test("settings element draws every control kind the way macOS does", async () => {
  const requests = [];
  const values = {
    launcherShortcut: "Ctrl+Alt+S",
    customInstructions: "This is niri.",
    mouseSpeed: "balanced",
    opensWithVoice: "false",
    voice: "Ember",
    zoom: "1.5",
  };
  let refuse = null;
  let hold = null;
  const sections = () => [
    {
      title: "Skydive",
      controls: [
        { id: "launcherShortcut", label: "Open Skydive", kind: "shortcut", value: values.launcherShortcut, shortcutLabel: values.launcherShortcut ? "Ctrl Alt S" : null, shortcutAction: "clear", enabled: true },
        { id: "stopShortcut", label: "Stop Skydive", kind: "info", value: "Set in System Settings", enabled: true },
        { id: "customInstructions", label: "Custom instructions", hint: "What Skydive should know", kind: "text", value: values.customInstructions, enabled: true, maximum: 32 },
        {
          id: "mouseSpeed", label: "Mouse speed", kind: "choice", value: values.mouseSpeed, enabled: true,
          choices: [{ value: "deliberate", label: "Deliberate", caption: "Slow and steady" }, { value: "balanced", label: "Balanced" }, { value: "fast", label: "Fast" }],
        },
        { id: "voice", label: "Voice", kind: "choice", value: values.voice, enabled: true, clearActionID: "forgetVoice", choices: [{ value: "Ember", label: "Ember" }] },
        { id: "forgetVoice", label: "Forget voice", kind: "action", value: "Forget", isDeleteAction: true, enabled: true },
        { id: "opensWithVoice", label: "Open with voice", kind: "toggle", value: values.opensWithVoice, enabled: true },
        { id: "zoom", label: "Zoom", kind: "slider", value: values.zoom, minimum: 1, maximum: 3, step: 0.5, enabled: true },
      ],
    },
    {
      title: "Memory",
      controls: [{
        id: "resetMemory", label: "Reset Skydive's memory", kind: "action", value: "Reset", isDeleteAction: true, enabled: true,
        confirm: { title: "Reset Skydive's memory?", message: "This permanently deletes shared notes.", button: "Reset" },
      }],
    },
    { title: "Screen sharing", controls: [{ id: "forgetScreenShare", label: "Screen sharing permission", kind: "action", value: "Forget", isDeleteAction: true, enabled: true }] },
  ];
  const services = {
    appServices: {
      httpFetch: {
        fetch: async (id, request) => {
          const body = JSON.parse(request.body);
          requests.push(body);
          if (hold) await hold;
          if (body.id != null && body.id === refuse) return { response: Response.json({ error: "No microphone" }) };
          if (body.id in values) values[body.id] = body.value;
          return { response: Response.json({ sections: sections() }) };
        },
      },
    },
  };
  const { dom, timers } = loadRuntime(services);
  const root = new dom.defined["codex-linux-skydive-settings"]("codex-linux-skydive-settings");
  root.connectedCallback();
  root.connectedCallback();
  await settle();
  assert.deepEqual(requests, [{ action: "settings", refresh: true }]);

  // Every titled section has its header.
  assert.deepEqual(all(root, (element) => element.className === "cls-sd-title").map((element) => element.textContent), ["Skydive", "Memory", "Screen sharing"]);
  for (const text of ["Open Skydive", "Ctrl Alt S", "Set in System Settings", "Custom instructions", "What Skydive should know", "Slow and steady", "Balanced ▾"]) {
    assert.ok(root.text().includes(text), text);
  }
  const row = (id) => root.find((element) => element.attributes["data-settings-search-entry"] === id);
  // Every change is followed by a refetch; the change is the last request
  // with an id.
  const changed = () => requests.findLast((body) => "id" in body);
  const button = (scope, label) => scope.find((element) => element.tagName === "button" && element.text().trim() === label);

  // The page refetches every 2 s while it is shown, without refresh.
  assert.equal(timers.count(2000), 1);
  timers.run(2000);
  await settle();
  assert.deepEqual(requests.at(-1), { action: "settings" });

  // A choice: a menu of labelled items with captions.
  const speed = row("mouseSpeed");
  const menu = speed.find((element) => element.attributes.role === "menu");
  assert.equal(menu.hidden, true);
  button(speed, "Balanced ▾").listeners.click();
  assert.equal(menu.hidden, false);
  const item = speed.find((element) => element.attributes.role === "menuitemradio" && element.text().includes("Fast"));
  item.listeners.click();
  await settle();
  assert.deepEqual(changed(), { action: "settings", id: "mouseSpeed", value: "fast" });
  assert.ok(row("mouseSpeed").text().includes("Fast ▾"));

  // A choice's delete action sits beside it, not in a row of its own.
  assert.equal(row("forgetVoice"), null);
  const forgetVoice = row("voice").find((element) => element.attributes["data-action-id"] === "forgetVoice");
  assert.ok(forgetVoice.find((element) => element.className === "cls-sd-trash"));
  forgetVoice.listeners.click();
  await settle();
  assert.deepEqual(changed(), { action: "settings", id: "forgetVoice", value: "" });

  // An action: its value as the label, a trash icon when it deletes.
  const forget = button(row("forgetScreenShare"), "Forget");
  assert.ok(forget.find((element) => element.className === "cls-sd-trash"));
  forget.listeners.click();
  await settle();
  assert.deepEqual(changed(), { action: "settings", id: "forgetScreenShare", value: "" });

  // An action with a confirmation asks first; Cancel sends nothing.
  const confirmDialog = () => root.find((element) => element.attributes.role === "alertdialog");
  const sent = requests.length;
  button(row("resetMemory"), "Reset").listeners.click();
  assert.ok(confirmDialog().text().includes("Reset Skydive's memory?"));
  assert.ok(confirmDialog().text().includes("This permanently deletes shared notes."));
  button(confirmDialog(), "Cancel").listeners.click();
  await settle();
  assert.equal(confirmDialog(), null);
  assert.equal(requests.slice(sent).some((body) => "id" in body), false);
  button(row("resetMemory"), "Reset").listeners.click();
  // A refetch while it asks keeps it open.
  timers.run(2000);
  await settle();
  button(confirmDialog(), "Reset").listeners.click();
  await settle();
  assert.deepEqual(changed(), { action: "settings", id: "resetMemory", value: "" });
  assert.equal(confirmDialog(), null);

  // A slider commits when the pointer lets go, or on key up or blur.
  const slider = row("zoom").find((element) => element.tagName === "input");
  assert.deepEqual([slider.attributes.min, slider.attributes.max, slider.attributes.step, slider.value], ["1", "3", "0.5", "1.5"]);
  slider.value = "2";
  slider.listeners.input();
  const before = requests.length;
  slider.listeners.keyup();
  await settle();
  assert.deepEqual(requests.slice(before).find((body) => "id" in body), { action: "settings", id: "zoom", value: "2" });

  // A shortcut: recorded as an accelerator with the key's code, cleared
  // with an empty value.
  const recorder = button(row("launcherShortcut"), "Ctrl Alt S");
  recorder.listeners.click();
  assert.equal(recorder.textContent, "Press a shortcut…");
  recorder.listeners.keydown({ key: "Control", ctrlKey: true, code: "ControlLeft", preventDefault() {} });
  recorder.listeners.keydown({ key: "k", ctrlKey: true, shiftKey: true, code: "KeyK", preventDefault() {} });
  await settle();
  assert.deepEqual(changed(), { action: "settings", id: "launcherShortcut", value: JSON.stringify({ accelerator: "Ctrl+Shift+K", code: "KeyK" }) });
  button(row("launcherShortcut"), "Clear").listeners.click();
  await settle();
  assert.deepEqual(changed(), { action: "settings", id: "launcherShortcut", value: "" });
  assert.ok(row("launcherShortcut").text().includes("Record Shortcut"));

  // A change in flight disables every control.
  let release;
  hold = new Promise((resolve) => (release = resolve));
  row("opensWithVoice").find((element) => element.attributes.role === "switch").listeners.click();
  await settle();
  assert.equal(row("opensWithVoice").find((element) => element.attributes.role === "switch").disabled, true);
  assert.equal(button(row("forgetScreenShare"), "Forget").disabled, true);
  hold = null;
  release();
  await settle();
  assert.deepEqual(requests.find((body) => body.id === "opensWithVoice"), { action: "settings", id: "opensWithVoice", value: "true" });
  assert.equal(row("opensWithVoice").find((element) => element.attributes.role === "switch").attributes["aria-checked"], "true");

  // A refused change: a red alert with the reason and Dismiss.
  refuse = "opensWithVoice";
  row("opensWithVoice").find((element) => element.attributes.role === "switch").listeners.click();
  await settle();
  const alert = root.find((element) => element.attributes.role === "alert");
  assert.ok(alert.text().includes("No microphone"));
  button(alert, "Dismiss").listeners.click();
  assert.equal(root.find((element) => element.attributes.role === "alert"), null);
  refuse = null;

  // Text: Edit… opens an editor page titled by the label.
  button(row("customInstructions"), "Edit…").listeners.click();
  const area = root.find((element) => element.tagName === "textarea");
  assert.equal(area.attributes.rows, "13");
  assert.ok(root.text().includes("Custom instructions") && root.text().includes("What Skydive should know"));
  const save = () => button(root, "Save");
  assert.equal(area.value, "This is niri.");
  assert.equal(save().disabled, true);
  area.value = "é".repeat(17);
  area.listeners.input();
  assert.equal(save().disabled, true, "34 bytes is over the limit");
  area.value = "Mod+T opens a terminal.";
  area.listeners.input();
  assert.equal(save().disabled, false);

  // Back with unsaved changes asks first.
  const dialog = root.find((element) => element.attributes.role === "alertdialog");
  assert.equal(dialog.hidden, true);
  button(root, "Back").listeners.click();
  assert.equal(dialog.hidden, false);
  for (const text of ["Discard changes?", "You have unsaved changes. If you leave now, your changes will be lost.", "Keep editing", "Discard changes"]) {
    assert.ok(dialog.text().includes(text), text);
  }
  button(dialog, "Keep editing").listeners.click();
  assert.equal(dialog.hidden, true);

  // A refresh while editing leaves the editor alone.
  timers.run(2000);
  await settle();
  assert.equal(root.find((element) => element.tagName === "textarea"), area);

  save().listeners.click();
  await settle();
  assert.deepEqual(requests.findLast((body) => body.id === "customInstructions"), { action: "settings", id: "customInstructions", value: "Mod+T opens a terminal." });
  assert.equal(root.find((element) => element.tagName === "textarea"), null);
  assert.ok(row("customInstructions"));

  // Discarding drops the draft.
  button(row("customInstructions"), "Edit…").listeners.click();
  const again = root.find((element) => element.tagName === "textarea");
  assert.equal(again.value, "Mod+T opens a terminal.");
  again.value = "draft";
  again.listeners.input();
  button(root, "Back").listeners.click();
  button(root.find((element) => element.attributes.role === "alertdialog"), "Discard changes").listeners.click();
  assert.equal(root.find((element) => element.tagName === "textarea"), null);
  assert.equal(values.customInstructions, "Mod+T opens a terminal.");

  // Leaving the page stops the refetching.
  root.disconnectedCallback();
  timers.run(2000);
  const count = requests.length;
  await settle();
  assert.equal(requests.length, count);
});

test("settings element retries a failed load once, then offers Retry", async () => {
  let failing = true;
  const requests = [];
  const services = {
    appServices: {
      httpFetch: {
        fetch: async (id, request) => {
          requests.push(JSON.parse(request.body));
          if (failing) return { type: "fetch-response", responseType: "error", error: "The Skydive helper did not start" };
          return { response: Response.json({ sections: [{ title: "Skydive", controls: [{ id: "opensWithVoice", label: "Open with voice", kind: "toggle", value: "false", enabled: true }] }] }) };
        },
      },
    },
  };
  const { dom, timers } = loadRuntime(services);
  const root = new dom.defined["codex-linux-skydive-settings"]("codex-linux-skydive-settings");
  root.connectedCallback();
  await settle();
  assert.equal(root.find((element) => element.attributes.role === "alert"), null);
  timers.run(1000);
  await settle();
  assert.equal(requests.length, 2);
  const alert = root.find((element) => element.attributes.role === "alert");
  assert.ok(alert.text().includes("The Skydive helper did not start"));
  assert.equal(timers.count(2000), 0);
  failing = false;
  alert.find((element) => element.tagName === "button" && element.textContent === "Retry").listeners.click();
  await settle();
  assert.deepEqual(requests.at(-1), { action: "settings", refresh: true });
  assert.equal(root.find((element) => element.attributes.role === "alert"), null);
  assert.ok(root.text().includes("Open with voice"));
  root.disconnectedCallback();
});

test("sidebar button state follows the helper and its click does the matching action", async () => {
  const requests = [];
  const states = [];
  let answer = null;
  let refuse = null;
  const reply = (body) => ({ response: Response.json(body) });
  const services = {
    appServices: {
      httpFetch: {
        fetch: (id, request) => {
          const body = JSON.parse(request.body);
          requests.push(body);
          if (body.action === refuse) return Promise.resolve({ type: "fetch-response", responseType: "error", error: "No display" });
          if (body.action !== "state") return Promise.resolve(reply({ ok: true }));
          // The main process answers a state request once the version moves.
          return new Promise((resolve) => {
            answer = (state) => resolve(reply(state));
            if (states.length > 0) answer(states.shift());
          });
        },
      },
    },
  };
  const { scope, posted, timers } = loadRuntime(services);
  const launcher = scope.codexLinuxSkydiveLauncher;
  assert.equal(launcher.snapshot(), null);
  let renders = 0;
  const report = (version, launcherState, installed = true) => {
    answer({ version, installed, running: true, launcher: { settingsReady: true, canReopen: true, ...launcherState } });
  };
  const unsubscribe = launcher.subscribe(() => renders++);
  try {
    await settle();
    assert.deepEqual(requests.at(-1), { action: "state", since: -1 });
    report(1, { visible: false, working: false });
    await settle();
    let shown = launcher.snapshot();
    assert.equal(shown.state, "closed");
    assert.equal(shown.label, "Open Skydive");
    assert.equal(shown.expanded, false);
    for (const layer of ["sd-blossom", "sd-chevron", "sd-stop"]) assert.ok(shown.icon.includes(layer), layer);
    assert.match(shown.icon, /M5 7\.5 10 12\.5 15 7\.5/);
    assert.match(shown.icon, /M10 1\.25a8\.75 8\.75/);
    assert.deepEqual(requests.at(-1), { action: "state", since: 1 });
    assert.ok(renders > 0);

    await shown.activate();
    assert.ok(requests.some((body) => body.action === "open"));
    report(2, { visible: true, working: false });
    await settle();
    shown = launcher.snapshot();
    assert.equal(shown.state, "visible");
    assert.equal(shown.label, "Hide Skydive");
    assert.equal(shown.expanded, true);
    await shown.activate();
    assert.ok(requests.some((body) => body.action === "hide"));

    report(3, { visible: false, working: false, returning: true });
    await settle();
    shown = launcher.snapshot();
    assert.deepEqual([shown.state, shown.label, shown.expanded], ["returning", "Open Skydive", false]);

    // Working wins over everything else.
    report(4, { visible: true, working: true, returning: true });
    await settle();
    shown = launcher.snapshot();
    assert.equal(shown.state, "working");
    assert.equal(shown.label, "Stop Skydive");
    assert.equal(shown.expanded, undefined);
    await shown.activate();
    assert.ok(requests.some((body) => body.action === "stop"));

    // A failed stop: the bundle's danger toast when it has one.
    refuse = "stop";
    const toasts = [];
    await shown.activate((title, description) => toasts.push([title, description]));
    assert.deepEqual(toasts, [["Couldn’t stop Skydive", "No display"]]);
    assert.equal(launcher.snapshot().label, "Stop Skydive");
    // Without one, the label says so for a while.
    await shown.activate({ type: "click" });
    assert.equal(launcher.snapshot().label, "Couldn’t stop Skydive");
    timers.run(4000);
    assert.equal(launcher.snapshot().label, "Stop Skydive");
    refuse = null;

    // The context menu opens Settings → Skydive.
    assert.deepEqual(shown.menu.map((entry) => entry.message.defaultMessage), ["Skydive settings"]);
    shown.menu[0].onSelect();
    assert.deepEqual(posted, [[{ type: "navigate-to-route", path: "/settings/native-companion" }, "*"]]);

    // Only once the helper's settings are ready.
    report(5, { visible: false, working: false, settingsReady: false });
    await settle();
    assert.deepEqual(launcher.snapshot().menu, []);

    // No helper installed: no button.
    report(6, { visible: false, working: false }, false);
    await settle();
    assert.equal(launcher.snapshot(), null);
  } finally {
    unsubscribe();
    report(7, { visible: false, working: false });
  }
});

// A cut-down unpacked webview with the upstream sites the two webview
// patches change, in the shapes of ChatGPT 26.1212.
const LABEL_MODULE = (name) =>
  `${name}(e,t,n){var a=n("WO5N");let c=a.z({id:"settings.nav.general-settings",defaultMessage:"General"}),u=a.Y({accessibility:{id:"settings.nav.accessibility",defaultMessage:"Accessibility"},"native-companion":c,family:c,billing:{id:"settings.nav.billing",defaultMessage:"Billing"}});n.d(t,{},{u})}`;
const UPSTREAM_ASSETS = {
  "async/39532.js": `export const __webpack_modules__={${LABEL_MODULE("vMi8")}};`,
  "async/829970.js":
    'export const __webpack_modules__={m4Hc(e,t,n){let H=[{slug:"profile"},{slug:"voice"},{slug:"chronicle"},{slug:"appshots"},{slug:"git-settings"},{slug:"connections"}];n.d(t,{},{H})}};',
  "async/837981.js": `export const __webpack_modules__={${LABEL_MODULE("qUa1")}};`,
  "async/563437.js":
    'export const __webpack_modules__={rhfy(e,t,n){var ec=n("YTz9"),eM=n("Oswc");let eQ={"native-companion":{component:eM.A},gateways:{component:{16:1,20:2}},rosalind:{component:function(e){return(0,ec.jsx)("svg",{className:e.className})}}};n.d(t,{},{Q:eQ})},' +
    'Vis1(e,t,n){var Z=n("GaA7");function f(e,t$,tJ,t1,t0){switch(e.slug){case"family":return{visible:!1,error:!1,pending:!1};case"native-companion":return{visible:t$&&tJ?.settingsReady===!0,pending:Z.appServices?.nightlyCompanion!=null&&(t1||t$&&null==tJ)};case"appshots":return{visible:t0,pending:t1}}}n.d(t,{},{f})}};',
  "async/276681.js":
    'export const __webpack_modules__={n74t(e,t,n){var i=n("v4LA");let o=i.e(async()=>(await Promise.all([n.e(4635),n.e(526419)]).then(()=>n("WBaX"))).GeneralSettings),c={"native-companion":o,gateways:i.e(async()=>(await n.e(978336).then(()=>n("xlEW"))).GatewaysSettings)};n.d(t,{},{c})},' +
    'FTWy(e,t,n){var r=n("YTz9"),d=n("AVZA"),vx=n("IOau"),t9=n("lIR5"),l5=n("rmk3"),te=n("WO5N"),vS=n("ztkB"),c=n("fo2r"),s=n("RqCy"),p=n("OWtl"),rG=n("SGsN");' +
    // Toasts as the footer module raises them.
    'function vT(e){let g=s.g(p.u),h=c.g(p.u);return()=>{g.get(rG.I).danger("a",{description:e}),g.get(rG.I).danger("b",{}),h.get(rG.I).danger("c",{})}}' +
    'function vI(e){let t,h,k,[o]=(0,d.useState)(0),n=e.label,w=e.onClick,_=!1,T=null;t=t9.m,h="top",k=n;let f=(0,r.jsx)(v_,{children:(0,r.jsx)(vx.i,{pill:!0,"aria-label":n,disabled:_,"aria-busy":_,onClick:w,children:T})});return(0,r.jsx)(t,{side:h,content:k,children:f})}' +
    'function v_(e){let t,{children:s}=e,l=c.g(p.u);t=te.m(l);return(0,r.jsx)(l5.t,{items:t,children:s})}' +
    'function vw(e){let{profile:c,usage:d}=e,h=null;return(0,r.jsx)(vS,{alignTrailingWithRows:!0,leading:c,trailing:(0,r.jsxs)(r.Fragment,{children:[d,h]})})}' +
    "n.d(t,{},{vw})}};",
  "async/526419.js":
    'export const __webpack_modules__={WBaX(e,t,a){a.d(t,{$:()=>aC,GeneralSettings:()=>ah});var s=a("YTz9"),ey=a("jxU8"),eT=a("pkoQ"),m=a("Z6be");' +
    'function ah(){let t=(0,s.jsx)(m.A,{id:"settings.overview.general-settings",defaultMessage:"Set your app language and other preferences"}),l=(0,s.jsx)(eT.s,{slug:"general-settings"});return(0,s.jsxs)(ey.P,{overview:t,title:l,children:[(0,s.jsx)(m.A,{id:"settings.general.groupTitle"})]})}function aC(){}}};',
};

function withWebview(assets, run) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-skydive-webview-"));
  try {
    for (const [name, text] of Object.entries(assets)) {
      const file = path.join(root, "webview", "assets", name);
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, text);
    }
    const read = () => Object.fromEntries(Object.keys(assets).map((name) => [name, fs.readFileSync(path.join(root, "webview", "assets", name), "utf8")]));
    return run({ root, read });
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

// Runs one module factory of a patched asset with stand-in imports.
function runModule(source, id, imports) {
  const module = rspackModules(source).find((entry) => entry.id === id);
  const header = source.slice(0, module.start).match(/\(([\w$,]*)\)$/)[1].split(",");
  const exported = {};
  const require = (name) => imports[name] ?? {};
  require.d = (_target, getters, extra) => Object.assign(exported, ...[getters, extra].filter(Boolean).map((map) => Object.fromEntries(Object.entries(map).map(([key, value]) => [key, typeof value === "function" && value.length === 0 ? value() : value]))));
  require.e = () => Promise.resolve();
  new Function(...header, source.slice(module.start + 1, module.end - 1))({}, {}, require);
  return exported;
}

const jsxRuntime = { jsx: (type, props) => ({ type, props }), jsxs: (type, props) => ({ type, props }), Fragment: "Fragment" };

test("Skydive gets a settings section of its own, once", () => {
  withWebview(UPSTREAM_ASSETS, ({ root, read }) => {
    assert.deepEqual(applySettingsPatch(root), { matched: true, changed: 6 });
    const patched = read();
    assert.deepEqual(applySettingsPatch(root), { matched: true, changed: 0 });
    assert.deepEqual(read(), patched);

    for (const name of ["async/39532.js", "async/837981.js"]) {
      assert.match(patched[name], /"native-companion":\{id:"settings\.nav\.skydive",defaultMessage:"Skydive"\},family:c,/);
    }
    assert.match(patched["async/563437.js"], /case"native-companion":return\{visible:!0,pending:!1\};case"appshots"/);
    assert.match(patched["async/829970.js"], /\{slug:"appshots"\},\{slug:"native-companion"\},\{slug:"git-settings"\}/);
    assert.match(patched["async/276681.js"], /c=\{"native-companion":i\.e\(async\(\)=>\(await Promise\.all\(\[n\.e\(4635\),n\.e\(526419\)\]\)\.then\(\(\)=>n\("WBaX"\)\)\)\.codexLinuxSkydiveSettingsPage\),gateways:/);
    for (const text of Object.values(patched)) new Function(text.replace("export const ", "const "));

    // The icon renders the blossom.
    const icons = runModule(patched["async/563437.js"], "rhfy", { YTz9: jsxRuntime, Oswc: { A: "fallback" } }).Q;
    const icon = icons["native-companion"].component({ className: "size-5" });
    assert.equal(icon.type, "svg");
    assert.equal(icon.props.className, "size-5");
    assert.match(icon.props.dangerouslySetInnerHTML.__html, /stroke="currentColor"/);

    // The page is the settings frame titled by the slug, around the element.
    const general = runModule(patched["async/526419.js"], "WBaX", { YTz9: jsxRuntime, jxU8: { P: "Page" }, pkoQ: { s: "Title" } });
    assert.equal(typeof general.GeneralSettings, "function");
    assert.deepEqual(general.codexLinuxSkydiveSettingsPage(), {
      type: "Page",
      props: {
        title: { type: "Title", props: { slug: "native-companion" } },
        children: { type: "codex-linux-skydive-settings", props: {} },
      },
    });
  });
});

test("the settings section is all or nothing", () => {
  for (const [name, from, to] of [
    ["async/276681.js", ".GeneralSettings),c=", ".GeneralPage),c="],
    ["async/563437.js", 'case"native-companion":return{visible:', 'case"native-companion":return{shown:'],
    ["async/563437.js", '"native-companion":{component:eM.A}', '"native-companion":{icon:eM.A}'],
    ["async/837981.js", '"native-companion":c,family:c', '"native-companion":c,parents:c'],
    ["async/526419.js", 'slug:"general-settings"', 'slug:"general"'],
    ["async/829970.js", '{slug:"appshots"},', ""],
  ]) {
    const drifted = { ...UPSTREAM_ASSETS, [name]: UPSTREAM_ASSETS[name].replace(from, to) };
    withWebview(drifted, ({ root, read }) => {
      const { result, seen } = warnings(() => applySettingsPatch(root));
      assert.equal(result.matched, false, `${name}: ${to}`);
      assert.equal(seen.length, 1);
      assert.deepEqual(read(), drifted);
    });
  }
});

test("the sidebar footer gets the Skydive button right of the profile, once", () => {
  withWebview(UPSTREAM_ASSETS, ({ root, read }) => {
    assert.deepEqual(applySidebarButtonPatch(root), { matched: true, changed: 1 });
    const patched = read();
    assert.deepEqual(applySidebarButtonPatch(root), { matched: true, changed: 0 });
    assert.deepEqual(read(), patched);
    assert.match(patched["async/276681.js"], /children:\[d,h,\(0,r\.jsx\)\(codexLinuxSkydiveLauncher,\{\}\)\]/);

    const imports = {
      YTz9: jsxRuntime,
      AVZA: { useState: (value) => [value, () => {}], useSyncExternalStore: (subscribe, snapshot) => (subscribe(() => {})(), snapshot()) },
      IOau: { i: "IconButton" },
      lIR5: { m: "Tooltip" },
      rmk3: { t: "ContextMenu" },
      ztkB: { j: "FooterRow" },
      RqCy: { g: (store) => ({ get: (key) => ({ danger: (title, options) => toasts.push([store, key, title, options]) }) }) },
      OWtl: { u: "store" },
      SGsN: { I: "toasts" },
    };
    const toasts = [];
    const footer = runModule(patched["async/276681.js"], "FTWy", imports).vw({ profile: "profile", usage: "usage" });
    const [, , launcher] = footer.props.trailing.props.children;
    assert.equal(footer.props.leading, "profile");

    // Without the webview runtime the button draws nothing.
    delete globalThis.codexLinuxSkydiveLauncher;
    assert.equal(launcher.type(), null);

    const activated = [];
    const activate = (...args) => activated.push(args);
    const menu = [{ id: "skydive-settings" }];
    globalThis.codexLinuxSkydiveLauncher = {
      subscribe: () => () => {},
      snapshot: () => ({ state: "returning", label: "Open Skydive", expanded: false, pending: false, menu, icon: "<path/>", activate }),
    };
    try {
      const tree = launcher.type();
      assert.equal(tree.type, "ContextMenu");
      assert.equal(tree.props.items, menu);
      const tooltip = tree.props.children.props.children;
      assert.deepEqual([tooltip.type, tooltip.props.side, tooltip.props.content], ["Tooltip", "top", "Open Skydive"]);
      const button = tooltip.props.children;
      assert.equal(button.type, "IconButton");
      assert.equal(button.props["aria-label"], "Open Skydive");
      assert.equal(button.props["data-skydive-launcher"], true);
      assert.equal(button.props.pill, true);
      assert.equal(button.props["aria-expanded"], false);
      const svg = button.props.children;
      assert.equal(svg.props.dangerouslySetInnerHTML.__html, "<path/>");
      assert.equal(svg.props.style.scale, "0.666667");
      assert.equal(svg.props["data-skydive-state"], "returning");
      assert.equal(svg.props["data-returning"], "true");
      // A failure reaches the footer's own danger toast.
      button.props.onClick({ type: "click" });
      assert.equal(activated.length, 1);
      activated[0][0]("Couldn\u2019t open Skydive", "No display");
      assert.deepEqual(toasts, [["store", "toasts", "Couldn\u2019t open Skydive", { description: "No display" }]]);
    } finally {
      delete globalThis.codexLinuxSkydiveLauncher;
    }
  });
});

test("the sidebar button falls back to its label when the footer has no toasts", () => {
  const drifted = { ...UPSTREAM_ASSETS, "async/276681.js": UPSTREAM_ASSETS["async/276681.js"].replace(/\.danger\(/g, ".warning(") };
  withWebview(drifted, ({ root, read }) => {
    assert.deepEqual(applySidebarButtonPatch(root), { matched: true, changed: 1 });
    const patched = read()["async/276681.js"];
    assert.ok(!patched.includes("skydiveToasts"));
    const imports = {
      YTz9: jsxRuntime,
      AVZA: { useSyncExternalStore: (subscribe, snapshot) => (subscribe(() => {})(), snapshot()) },
      IOau: { i: "IconButton" },
      lIR5: { m: "Tooltip" },
      rmk3: { t: "ContextMenu" },
    };
    const footer = runModule(patched, "FTWy", imports).vw({ profile: "profile", usage: "usage" });
    const [, , launcher] = footer.props.trailing.props.children;
    const activated = [];
    globalThis.codexLinuxSkydiveLauncher = {
      subscribe: () => () => {},
      snapshot: () => ({ state: "closed", label: "Open Skydive", expanded: false, pending: false, menu: [], icon: "", activate: (...args) => activated.push(args) }),
    };
    try {
      launcher.type().props.children.props.children.props.children.props.onClick({ type: "click" });
      assert.deepEqual(activated, [[]]);
    } finally {
      delete globalThis.codexLinuxSkydiveLauncher;
    }
  });
});

test("the sidebar button patch fails closed when the footer drifts", () => {
  for (const [from, to] of [
    ["alignTrailingWithRows:!0,leading:c,", "leading:c,"],
    ["(0,r.jsx)(t,{side:h,content:k,children:f})", "f"],
    ['t=t9.m,h="top",k=n', 't=t9.m,h="bottom",k=n'],
    ["(0,r.jsx)(l5.t,{items:t,children:s})", "s"],
    ["t=te.m(l)", "t=[]"],
  ]) {
    const drifted = { ...UPSTREAM_ASSETS, "async/276681.js": UPSTREAM_ASSETS["async/276681.js"].replace(from, to) };
    withWebview(drifted, ({ root, read }) => {
      const { result, seen } = warnings(() => applySidebarButtonPatch(root));
      assert.equal(result.matched, false, to);
      assert.equal(seen.length, 1);
      assert.deepEqual(read(), drifted);
    });
  }
});
