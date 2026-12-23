#!/usr/bin/env node
"use strict";

const assert = require("node:assert/strict");
const { EventEmitter, once } = require("node:events");
const fs = require("node:fs");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { applyApp, applySettings, applySidebarButton, descriptors, rspackModules } = require("./patch.js");
const { start } = require("./app/main.js");

const APP = (file) => fs.readFileSync(path.join(__dirname, "app", file), "utf8");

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

test("the feature is off unless the user turns it on", () => {
  // AGENTS.md: workflow features stay disabled in committed configuration.
  const feature = JSON.parse(fs.readFileSync(path.join(__dirname, "feature.json"), "utf8"));
  assert.equal(feature.id, "skydive");
  assert.equal(feature.defaultEnabled, false);
  assert.ok(fs.existsSync(path.join(__dirname, "README.md")));
  assert.deepEqual(new Set(descriptors.map((descriptor) => descriptor.ciPolicy)), new Set(["optional"]));
});

// The places the app is loaded from, in the shapes of ChatGPT 26.1218.
const APP_FILES = {
  "package.json": JSON.stringify({ main: ".vite/build/early-bootstrap.js" }),
  ".vite/build/early-bootstrap.js": "(()=>{globalThis.booted=true})();\n//# sourceMappingURL=early-bootstrap.js.map",
  ".vite/build/preload.js": '(()=>{er.contextBridge.exposeInMainWorld("electronBridge",eS)})();\n//# sourceMappingURL=preload.js.map',
  "webview/index.html": '<!doctype html><html><head><title>ChatGPT</title></head><body><script type="module" src="/assets/1.js"></script></body></html>',
  "webview/assets/1.js": "",
};

function withFiles(files, run) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-skydive-app-"));
  const read = (dir = root) =>
    Object.fromEntries(
      fs.readdirSync(dir, { recursive: true, withFileTypes: true })
        .filter((entry) => entry.isFile())
        .map((entry) => path.join(entry.parentPath ?? entry.path, entry.name))
        .map((file) => [path.relative(root, file), fs.readFileSync(file, "utf8")]),
    );
  try {
    for (const [name, text] of Object.entries(files)) {
      fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
      fs.writeFileSync(path.join(root, name), text);
    }
    return run({ root, read });
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

test("the app loads Skydive's own files, once", () => {
  withFiles(APP_FILES, ({ root, read }) => {
    assert.deepEqual(applyApp(root), { matched: true, changed: 1 });
    const patched = read();
    assert.deepEqual(applyApp(root), { matched: true, changed: 0 });
    assert.deepEqual(read(), patched);

    assert.equal(patched[".vite/build/codex-linux-skydive.js"], APP("main.js"));
    assert.equal(patched["webview/assets/codex-linux-skydive.js"], APP("webview.js"));
    assert.ok(patched[".vite/build/early-bootstrap.js"].startsWith('require("./codex-linux-skydive.js").start(require("electron"));\n(()=>{'));
    assert.ok(patched[".vite/build/preload.js"].endsWith(APP("preload.js")));
    assert.match(patched["webview/index.html"], /<script src="\/assets\/codex-linux-skydive\.js"><\/script><\/head>/);
    for (const name of [".vite/build/early-bootstrap.js", ".vite/build/preload.js"]) new Function("require", patched[name]);
  });
});

test("the app patch writes nothing when the app has changed", () => {
  for (const [name, from, to] of [
    ["package.json", ".vite/build/", "main/"],
    [".vite/build/preload.js", "electronBridge", "bridge"],
    ["webview/index.html", "</head>", ""],
  ]) {
    const drifted = { ...APP_FILES, [name]: APP_FILES[name].replace(from, to) };
    withFiles(drifted, ({ root, read }) => {
      const { result, seen } = warnings(() => applyApp(root));
      assert.equal(result.matched, false, name);
      assert.equal(seen.length, 1);
      assert.deepEqual(read(), drifted);
    });
  }
});

test("the page reaches the main process over Skydive's own channel", async () => {
  const exposed = {};
  const calls = [];
  const electron = {
    contextBridge: { exposeInMainWorld: (name, api) => (exposed[name] = api) },
    ipcRenderer: {
      invoke: async (...args) => (calls.push(args), "answer"),
      on: (channel, listener) => listener({ sender: "hidden" }, { channel }),
    },
  };
  new Function("require", APP("preload.js"))(() => electron);
  assert.deepEqual(Object.keys(exposed), ["codexLinuxSkydive"]);
  assert.equal(await exposed.codexLinuxSkydive.request({ action: "open" }), "answer");
  assert.deepEqual(calls, [["codex-linux-skydive", { action: "open" }]]);
  const events = [];
  exposed.codexLinuxSkydive.onEvent((...args) => events.push(args));
  assert.deepEqual(events, [[{ channel: "codex-linux-skydive" }]]);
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
const note = (line) => fs.appendFileSync(process.env.HOME + "/notes", line + "\\n");
if (process.env.SKYDIVE_TEST_TOKEN) note("token " + process.env.SKYDIVE_SETTINGS_TOKEN);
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

// Runs app/main.js against a stand-in for Electron. `window`: ChatGPT shows
// a window, `setup(root)` runs before it does.
async function withHost(run, env = {}, { window = false, setup = () => {}, graceMs } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-skydive-test-"));
  setup(root);
  const resources = path.join(root, "resources");
  const helperPath = path.join(resources, "native", "codex-skydive-linux");
  fs.mkdirSync(path.dirname(helperPath), { recursive: true });
  fs.writeFileSync(helperPath, FAKE_HELPER, { mode: 0o755 });

  const saved = { env: process.env, resourcesPath: process.resourcesPath };
  process.env = { ...saved.env, HOME: root, XDG_RUNTIME_DIR: root, XDG_STATE_HOME: path.join(root, "state"), XDG_CONFIG_HOME: path.join(root, "config"), ...env };
  delete process.env.CODEX_CLI_PATH;
  delete process.env.CODEX_SKYDIVE_LINUX_HELPER;
  process.resourcesPath = resources;

  const app = new EventEmitter();
  const quitting = { prevented: 0, requits: 0 };
  let finished = () => {};
  app.quit = () => {
    let prevented = false;
    app.emit("will-quit", { preventDefault: () => (prevented = true) });
    if (prevented) quitting.prevented += 1;
    else finished();
  };
  const quitApp = () => new Promise((resolve) => {
    finished = resolve;
    app.quit();
  });

  const page = new EventEmitter();
  page.mainFrame = { url: "app://-/index.html" };
  page.sent = [];
  page.send = (channel, message) => {
    assert.equal(channel, "codex-linux-skydive");
    page.sent.push(message);
    page.emit("sent");
  };
  const shown = [];
  const browserWindow = { webContents: page, isVisible: () => true, isMinimized: () => false, show: () => shown.push("show"), focus: () => shown.push("focus") };
  const menus = [];
  let handler;
  const helper = start({
    app,
    ipcMain: { handle: (channel, fn) => (assert.equal(channel, "codex-linux-skydive"), (handler = fn)) },
    BrowserWindow: { getFocusedWindow: () => null, getAllWindows: () => [browserWindow], fromWebContents: () => browserWindow },
    Menu: { buildFromTemplate: (items) => ({ popup: (options) => menus.push({ items, options }) }) },
  }, graceMs == null ? {} : { graceMs });
  if (window) app.emit("browser-window-created");

  const call = (message, senderFrame = page.mainFrame) => handler({ sender: page, senderFrame }, message);
  const until = async (predicate) => {
    while (!predicate()) await once(page, "sent");
  };
  try {
    await run({ call, helper, helperPath, root, page, menus, shown, browserWindow, until, quitApp, quitting });
  } finally {
    await quitApp();
    process.env = saved.env;
    process.resourcesPath = saved.resourcesPath;
    fs.rmSync(root, { recursive: true, force: true });
  }
}

test("the main process runs the helper and relays its settings and state", async () => {
  await withHost(async ({ call, helper, root, page, menus, browserWindow, until }) => {
    const closed = { visible: false, working: false, returning: false, settingsReady: false, canReopen: false };
    assert.deepEqual(await call({ action: "state" }), { state: { installed: true, ...closed } });
    assert.equal(helper.running, false);
    // No settings yet, no menu.
    await call({ action: "menu" });
    assert.deepEqual(menus, []);

    const first = await call({ action: "settings", refresh: true });
    const [control] = first.sections[0].controls;
    assert.equal(control.value, "old");
    assert.deepEqual(control.args, ["run", "--background"]);
    assert.equal(control.codex, path.join(root, "resources", "codex"));
    assert.equal(helper.running, true);
    assert.equal(fs.statSync(helper.dir).mode & 0o777, 0o700);

    const saved = await call({ action: "change", id: "customInstructions", value: "Mod+T opens a terminal" });
    assert.equal(saved.sections[0].controls[0].value, "Mod+T opens a terminal");
    assert.equal((await call({ action: "change", id: "bad", value: "" })).error, "This setting is no longer available.");

    // What the helper reports reaches the page by itself.
    await until(() => page.sent.at(-1)?.state.settingsReady);
    assert.deepEqual(await call({ action: "open" }), {});
    await until(() => page.sent.at(-1).state.visible);
    await call({ action: "hide" });
    await until(() => page.sent.at(-1).state.returning);
    assert.equal(page.sent.at(-1).state.visible, false);

    // The button's context menu opens the settings page.
    await call({ action: "menu" });
    const [{ items: [item], options }] = menus;
    assert.equal(item.label, "Skydive settings");
    assert.equal(options.window, browserWindow);
    item.click();
    assert.deepEqual(page.sent.at(-1), { openSettings: true });

    // A page that is gone gets nothing more.
    page.emit("destroyed");
    const count = page.sent.length;
    await call({ action: "open" });
    await call({ action: "settings" });
    assert.equal(page.sent.length, count);

    assert.equal((await call({ action: "nope" })).error, "Unknown Skydive request");
  });
});

test("the main process answers the app's own pages only", async () => {
  await withHost(async ({ call, helper, page }) => {
    const refused = { error: "Skydive answers ChatGPT only" };
    assert.deepEqual(await call({ action: "open" }, { url: "app://-/index.html" }), refused, "an embedded frame");
    page.mainFrame = { url: "https://example.com/" };
    assert.deepEqual(await call({ action: "open" }), refused, "another site");
    assert.equal(helper.running, false);
  });
});

test("the main process trusts only the helper that knows the token", async () => {
  // The stand-in helper leaves its token where the test can read it.
  await withHost(async ({ call, helper, page, shown, root }) => {
    await call({ action: "settings", refresh: true });
    const socket = path.join(helper.dir, "settings.sock");
    const outcome = (connection) => new Promise((resolve) => {
      connection.on("close", () => resolve("closed"));
      setTimeout(() => resolve("open"), 150);
    });
    const stranger = net.connect(socket);
    stranger.write("guess\nopen-settings\n");
    assert.equal(await outcome(stranger), "closed");
    assert.deepEqual([shown, page.sent], [[], []]);

    // The helper asks for its settings page: Settings → Skydive opens.
    const friend = net.connect(socket);
    friend.write(`${fs.readFileSync(path.join(root, "notes"), "utf8").match(/^token (.*)$/m)[1]}\nopen-settings\n`);
    assert.equal(await outcome(friend), "open");
    assert.deepEqual([shown, page.sent], [["show", "focus"], [{ openSettings: true }]]);
    friend.destroy();
  }, { SKYDIVE_TEST_TOKEN: "1" });
});

test("ChatGPT waits for the helper before it quits", async () => {
  await withHost(async ({ call, helper, root, quitApp, quitting }) => {
    await call({ action: "settings", refresh: true });
    const { child, dir } = helper;
    await quitApp();
    assert.equal(quitting.prevented, 1);
    assert.notEqual(child.exitCode ?? child.signalCode, null);
    assert.equal(fs.existsSync(dir), false);
    assert.match(fs.readFileSync(path.join(root, "notes"), "utf8"), /SIGTERM|closed/);
    assert.match((await call({ action: "settings", refresh: true })).error, /quitting/);
  });
  // Quitting while the helper is about to start: it does not.
  await withHost(async ({ call, helper, quitApp }) => {
    const asked = call({ action: "open" });
    await quitApp();
    assert.match((await asked).error, /quitting/);
    assert.deepEqual([helper.child, fs.existsSync(helper.dir)], [null, false]);
  });
  // Nothing to wait for.
  await withHost(async ({ quitApp, quitting }) => {
    await quitApp();
    assert.equal(quitting.prevented, 0);
  });
});

test("ChatGPT kills a helper that outlives the grace period", async () => {
  await withHost(async ({ call, helper, root, quitApp, quitting }) => {
    await call({ action: "settings", refresh: true });
    const started = Date.now();
    await quitApp();
    assert.ok(Date.now() - started >= 295);
    assert.equal(helper.child.signalCode, "SIGKILL");
    assert.equal(quitting.prevented, 1);
    assert.match(fs.readFileSync(path.join(root, "notes"), "utf8"), /SIGTERM/);
  }, { SKYDIVE_TEST_STUBBORN: "1" }, { graceMs: 300 });
});

test("the helper starts with ChatGPT's window unless Start with ChatGPT is off", async () => {
  // The helper writes the setting (config.rs); this side reads it at launch.
  const rust = fs.readFileSync(path.join(__dirname, "../../skydive-linux/src/config.rs"), "utf8");
  assert.match(rust, /"start_with_chatgpt"/);
  const running = async (helper) => {
    for (let i = 0; i < 10 && !helper.running; i++) await new Promise((resolve) => setTimeout(resolve, 20));
    return helper.running;
  };
  await withHost(async ({ helper }) => assert.equal(await running(helper), true), {}, { window: true });
  // A second ChatGPT, which hands over to the first, has no window.
  await withHost(async ({ helper }) => assert.equal(await running(helper), false));
  await withHost(async ({ helper }) => assert.equal(await running(helper), false), {}, {
    window: true,
    setup: (root) => {
      fs.mkdirSync(path.join(root, "config", "codex-skydive-linux"), { recursive: true });
      fs.writeFileSync(path.join(root, "config", "codex-skydive-linux", "settings.json"), JSON.stringify({ start_with_chatgpt: false }));
    },
  });
});

test("a missing helper is reported", async () => {
  await withHost(async ({ call, helperPath }) => {
    fs.rmSync(helperPath);
    assert.equal((await call({ action: "state" })).state.installed, false);
    assert.equal((await call({ action: "settings", refresh: true })).error, "The Skydive helper is not installed");
  });
});

// Just enough DOM for Skydive's elements.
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
    removeAttribute(name) {
      delete this.attributes[name];
    }
    togglePopover(open) {
      this.open = open;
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
  const document = { head: new Element("head"), createElement: (tag) => new Element(tag) };
  return { Element, defined, document, customElements: { define: (tag, cls) => (defined[tag] = cls) } };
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

// Loads app/webview.js with `request` in the main process's place.
function loadPage(request) {
  const dom = fakeDom();
  const timers = fakeTimers();
  const posted = [];
  let emit;
  const bridge = { request: async (message) => request(message), onEvent: (listener) => (emit = listener) };
  new Function("globalThis", "document", "customElements", "HTMLElement", "window", "setTimeout", "clearTimeout", APP("webview.js"))(
    { codexLinuxSkydive: bridge }, dom.document, dom.customElements, dom.Element,
    { postMessage: (...args) => posted.push(args) }, timers.setTimeout, timers.clearTimeout,
  );
  const element = (name) => new dom.defined[name](name);
  return { element, timers, posted, emit };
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
  const { element, timers } = loadPage(async (message) => {
    requests.push(message);
    if (hold) await hold;
    if (message.id != null && message.id === refuse) return { error: "No microphone" };
    if (message.id in values) values[message.id] = message.value;
    return { sections: sections() };
  });
  const root = element("codex-linux-skydive-settings");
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
  assert.deepEqual(requests.at(-1), { action: "settings", refresh: false });

  // A choice: a menu of labelled items with captions.
  const speed = row("mouseSpeed");
  const menu = speed.find((element) => element.attributes.role === "menu");
  assert.equal(menu.hidden, true);
  button(speed, "Balanced ▾").listeners.click();
  assert.equal(menu.hidden, false);
  const item = speed.find((element) => element.attributes.role === "menuitemradio" && element.text().includes("Fast"));
  item.listeners.click();
  await settle();
  assert.deepEqual(changed(), { action: "change", id: "mouseSpeed", value: "fast" });
  assert.ok(row("mouseSpeed").text().includes("Fast ▾"));

  // A choice's delete action sits beside it, not in a row of its own.
  assert.equal(row("forgetVoice"), null);
  const forgetVoice = row("voice").find((element) => element.attributes["data-action-id"] === "forgetVoice");
  assert.ok(forgetVoice.find((element) => element.className === "cls-sd-trash"));
  forgetVoice.listeners.click();
  await settle();
  assert.deepEqual(changed(), { action: "change", id: "forgetVoice", value: "" });

  // An action: its value as the label, a trash icon when it deletes.
  const forget = button(row("forgetScreenShare"), "Forget");
  assert.ok(forget.find((element) => element.className === "cls-sd-trash"));
  forget.listeners.click();
  await settle();
  assert.deepEqual(changed(), { action: "change", id: "forgetScreenShare", value: "" });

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
  assert.deepEqual(changed(), { action: "change", id: "resetMemory", value: "" });
  assert.equal(confirmDialog(), null);

  // A slider commits when the pointer lets go, or on key up or blur.
  const slider = row("zoom").find((element) => element.tagName === "input");
  assert.deepEqual([slider.attributes.min, slider.attributes.max, slider.attributes.step, slider.value], ["1", "3", "0.5", "1.5"]);
  slider.value = "2";
  slider.listeners.input();
  const before = requests.length;
  slider.listeners.keyup();
  await settle();
  assert.deepEqual(requests.slice(before).find((body) => "id" in body), { action: "change", id: "zoom", value: "2" });

  // A shortcut: recorded as an accelerator with the key's code, cleared
  // with an empty value.
  const recorder = button(row("launcherShortcut"), "Ctrl Alt S");
  recorder.listeners.click();
  assert.equal(recorder.textContent, "Press a shortcut…");
  recorder.listeners.keydown({ key: "Control", ctrlKey: true, code: "ControlLeft", preventDefault() {} });
  recorder.listeners.keydown({ key: "k", ctrlKey: true, shiftKey: true, code: "KeyK", preventDefault() {} });
  await settle();
  assert.deepEqual(changed(), { action: "change", id: "launcherShortcut", value: JSON.stringify({ accelerator: "Ctrl+Shift+K", code: "KeyK" }) });
  button(row("launcherShortcut"), "Clear").listeners.click();
  await settle();
  assert.deepEqual(changed(), { action: "change", id: "launcherShortcut", value: "" });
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
  assert.deepEqual(requests.find((body) => body.id === "opensWithVoice"), { action: "change", id: "opensWithVoice", value: "true" });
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
  assert.deepEqual(requests.findLast((body) => body.id === "customInstructions"), { action: "change", id: "customInstructions", value: "Mod+T opens a terminal." });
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
  const { element, timers } = loadPage((message) => {
    requests.push(message);
    if (failing) return { error: "The Skydive helper did not start" };
    return { sections: [{ title: "Skydive", controls: [{ id: "opensWithVoice", label: "Open with voice", kind: "toggle", value: "false", enabled: true }] }] };
  });
  const root = element("codex-linux-skydive-settings");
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

test("the sidebar button shows the helper's state and its click does the matching action", async () => {
  const requests = [];
  let refuse = null;
  let state = { installed: false };
  const { element, timers, posted, emit } = loadPage((message) => {
    requests.push(message.action);
    if (message.action === refuse) return { error: "No display" };
    return message.action === "state" ? { state } : {};
  });
  const root = element("codex-linux-skydive-button");
  root.connectedCallback();
  const [button, tip] = root.children;
  await settle();
  // No helper installed: no button.
  assert.deepEqual([requests, root.hidden], [["state"], true]);

  const report = (launcher) => emit({ state: { installed: true, visible: false, working: false, returning: false, ...launcher } });
  const shown = () => [button.attributes["data-skydive-state"], button.attributes["aria-label"], button.attributes["aria-expanded"]];
  const click = async () => {
    button.listeners.click();
    await settle();
    return requests.at(-1);
  };
  for (const [launcher, look, action] of [
    [{}, ["closed", "Open Skydive", "false"], "open"],
    [{ visible: true }, ["visible", "Hide Skydive", "true"], "hide"],
    [{ returning: true }, ["returning", "Open Skydive", "false"], "open"],
    // Working wins over everything else.
    [{ visible: true, working: true, returning: true }, ["working", "Stop Skydive", undefined], "stop"],
  ]) {
    report(launcher);
    assert.equal(root.hidden, false);
    assert.deepEqual(shown(), look);
    assert.equal(await click(), action);
  }

  // The label is the tooltip.
  assert.equal(tip.open, false);
  button.listeners.pointerenter();
  assert.deepEqual([tip.open, tip.textContent], [true, "Stop Skydive"]);
  button.listeners.pointerleave();
  assert.equal(tip.open, false);

  // A failure stays in it for a while, hovered or not.
  refuse = "stop";
  await click();
  assert.deepEqual([tip.open, tip.textContent], [true, "Couldn’t stop Skydive: No display"]);
  timers.run(4000);
  assert.deepEqual([tip.open, tip.textContent], [false, "Stop Skydive"]);

  // The context menu is the main process's.
  let prevented = false;
  button.listeners.contextmenu({ preventDefault: () => (prevented = true) });
  assert.deepEqual([prevented, requests.at(-1)], [true, "menu"]);
  emit({ openSettings: true });
  assert.deepEqual(posted, [[{ type: "navigate-to-route", path: "/settings/native-companion" }, "*"]]);

  // A button that left the page is not drawn again.
  root.disconnectedCallback();
  report({});
  assert.equal(shown()[0], "working");
});

// A cut-down unpacked webview with the upstream sites the two webview
// patches change, in the shapes of ChatGPT 26.1218.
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
    assert.deepEqual(applySettings(root), { matched: true, changed: 6 });
    const patched = read();
    assert.deepEqual(applySettings(root), { matched: true, changed: 0 });
    assert.deepEqual(read(), patched);

    for (const name of ["async/39532.js", "async/837981.js"]) {
      assert.match(patched[name], /"native-companion":\{id:"settings\.nav\.skydive",defaultMessage:"Skydive"\},family:c,/);
    }
    assert.match(patched["async/563437.js"], /case"native-companion":return\{visible:!0,pending:!1\};case"appshots"/);
    assert.match(patched["async/829970.js"], /\{slug:"appshots"\},\{slug:"native-companion"\},\{slug:"git-settings"\}/);
    assert.match(patched["async/276681.js"], /c=\{"native-companion":i\.e\(async\(\)=>\(await Promise\.all\(\[n\.e\(4635\),n\.e\(526419\)\]\)\.then\(\(\)=>n\("WBaX"\)\)\)\.codexLinuxSkydiveSettingsPage\),gateways:/);
    for (const text of Object.values(patched)) new Function(text.replace("export const ", "const "));

    // The icon is Skydive's element. The navigation asks `16 in component`,
    // which throws for a bare element name.
    const icons = runModule(patched["async/563437.js"], "rhfy", { YTz9: jsxRuntime, Oswc: { A: "fallback" } }).Q;
    assert.deepEqual(icons["native-companion"].component, { 16: "codex-linux-skydive-icon-16", 20: "codex-linux-skydive-icon-20" });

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
      const { result, seen } = warnings(() => applySettings(root));
      assert.equal(result.matched, false, `${name}: ${to}`);
      assert.equal(seen.length, 1);
      assert.deepEqual(read(), drifted);
    });
  }
});

test("the sidebar footer gets the Skydive button right of the profile, once", () => {
  withWebview(UPSTREAM_ASSETS, ({ root, read }) => {
    assert.deepEqual(applySidebarButton(root), { matched: true, changed: 1 });
    const patched = read();
    assert.deepEqual(applySidebarButton(root), { matched: true, changed: 0 });
    assert.deepEqual(read(), patched);
    const footer = runModule(patched["async/276681.js"], "FTWy", { YTz9: jsxRuntime, ztkB: { j: "FooterRow" } }).vw({ profile: "profile", usage: "usage" });
    assert.equal(footer.props.leading, "profile");
    assert.deepEqual(footer.props.trailing.props.children, ["usage", null, { type: "codex-linux-skydive-button", props: {} }]);
  });
});

test("the sidebar button patch writes nothing when the footer has changed", () => {
  const drifted = { ...UPSTREAM_ASSETS, "async/276681.js": UPSTREAM_ASSETS["async/276681.js"].replace("leading:c,", "") };
  withWebview(drifted, ({ root, read }) => {
    const { result, seen } = warnings(() => applySidebarButton(root));
    assert.equal(result.matched, false);
    assert.equal(seen.length, 1);
    assert.deepEqual(read(), drifted);
  });
});
