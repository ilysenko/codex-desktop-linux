"use strict";

// Skydive on Linux, main-process side: runs the helper, speaks the macOS
// helper protocol with it over a socket, and answers the page over one IPC
// channel. The app's entry script calls `start` before anything else.

const childProcess = require("node:child_process");
const crypto = require("node:crypto");
const fs = require("node:fs");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");

const CHANNEL = "codex-linux-skydive";
const IDLE = { visible: false, working: false, returning: false, settingsReady: false, canReopen: false };

const START_TIMEOUT = 8000;
// As macOS: 10 s for a read, 120 s for a change, which may wait on the
// desktop's own dialogs.
const READ_TIMEOUT = 10000;
const CHANGE_TIMEOUT = 120000;

function home() {
  return process.env.HOME || os.homedir();
}

function helperPath() {
  return process.env.CODEX_SKYDIVE_LINUX_HELPER || path.join(process.resourcesPath, "native", "codex-skydive-linux");
}

function installed() {
  try {
    fs.accessSync(helperPath(), fs.constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

// The helper owns this setting (skydive-linux/src/config.rs).
function startsWithChatGPT() {
  try {
    const config = process.env.XDG_CONFIG_HOME || path.join(home(), ".config");
    return JSON.parse(fs.readFileSync(path.join(config, "codex-skydive-linux", "settings.json"), "utf8")).start_with_chatgpt !== false;
  } catch {
    return true;
  }
}

// The helper process and its settings socket. `onLauncher` runs when what
// the sidebar button shows may have changed, `onOpenSettings` when the
// helper asks for its settings page.
class Helper {
  launcher = IDLE;
  child = null;
  dir = null;
  #token = crypto.randomBytes(24).toString("hex");
  #server = null;
  #client = null;
  #starting = null;
  #stopping = null;
  #connected = () => {};
  #sequence = 0;
  #pending = new Map();
  #onLauncher;
  #onOpenSettings;
  #graceMs;

  constructor({ onLauncher, onOpenSettings, graceMs = 30000 }) {
    this.#onLauncher = onLauncher;
    this.#onOpenSettings = onOpenSettings;
    this.#graceMs = graceMs;
  }

  get running() {
    return this.child != null && this.child.exitCode == null && this.child.signalCode == null;
  }

  async tell(message) {
    await this.ensure();
    this.#send({ sequence: 0, ...message });
  }

  async ask(message, timeoutMs) {
    await this.ensure();
    const sequence = ++this.#sequence;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.#pending.delete(sequence);
        reject(Error("The Skydive helper did not answer"));
      }, timeoutMs);
      this.#pending.set(sequence, { resolve, reject, timer });
      this.#send({ sequence, ...message });
    });
  }

  async ensure() {
    if (this.#stopping) throw Error("ChatGPT is quitting");
    if (this.#client) return;
    this.#starting ??= this.#start().finally(() => {
      this.#starting = null;
    });
    await this.#starting;
  }

  // Close the socket, ask the helper to stop, and kill it if it is still
  // there after the grace period.
  stop() {
    this.#stopping ??= this.#stop();
    return this.#stopping;
  }

  #send(message) {
    this.#client.write(`${JSON.stringify(message)}\n`);
  }

  async #start() {
    if (!this.#server) await this.#listen();
    if (this.#stopping) throw Error("ChatGPT is quitting");
    let timer;
    const connected = new Promise((resolve, reject) => {
      this.#connected = resolve;
      timer = setTimeout(() => reject(Error("The Skydive helper did not start")), START_TIMEOUT);
    });
    try {
      if (!this.running) this.#spawn();
      await connected;
    } finally {
      clearTimeout(timer);
    }
  }

  async #listen() {
    this.dir ??= fs.mkdtempSync(path.join(process.env.XDG_RUNTIME_DIR || os.tmpdir(), "codex-skydive-"));
    const server = net.createServer((socket) => this.#accept(socket));
    await new Promise((resolve, reject) => {
      server.once("error", reject);
      server.listen(path.join(this.dir, "settings.sock"), resolve);
    });
    this.#server = server;
    if (this.#stopping) server.close();
  }

  #spawn() {
    if (!installed()) throw Error("The Skydive helper is not installed");
    const logDir = path.join(process.env.XDG_STATE_HOME || path.join(home(), ".local", "state"), "codex-skydive-linux");
    fs.mkdirSync(logDir, { recursive: true });
    const log = fs.openSync(path.join(logDir, "helper.log"), "a");
    try {
      this.child = childProcess.spawn(helperPath(), ["run", "--background"], {
        env: {
          ...process.env,
          SKYDIVE_SETTINGS_SOCKET: path.join(this.dir, "settings.sock"),
          SKYDIVE_SETTINGS_TOKEN: this.#token,
          CODEX_CLI_PATH: process.env.CODEX_CLI_PATH || path.join(process.resourcesPath, "codex"),
        },
        stdio: ["ignore", log, log],
      });
      this.child.on("error", () => {
        this.child = null;
      });
    } finally {
      fs.closeSync(log);
    }
  }

  // The first line of a connection is the token; whoever does not know it
  // is dropped.
  #accept(socket) {
    let buffer = "";
    let trusted = false;
    socket.setEncoding("utf8");
    socket.on("error", () => {});
    socket.on("close", () => this.#gone(socket));
    socket.on("data", (chunk) => {
      buffer += chunk;
      let end;
      while ((end = buffer.indexOf("\n")) >= 0) {
        const line = buffer.slice(0, end);
        buffer = buffer.slice(end + 1);
        if (trusted) {
          this.#receive(line);
        } else if (line === this.#token) {
          trusted = true;
          const previous = this.#client;
          this.#client = socket;
          previous?.destroy();
          this.#connected();
        } else {
          socket.destroy();
          return;
        }
      }
    });
  }

  #gone(socket) {
    if (this.#client !== socket) return;
    this.#client = null;
    this.launcher = IDLE;
    this.#onLauncher();
    for (const { reject, timer } of this.#pending.values()) {
      clearTimeout(timer);
      reject(Error("The Skydive helper stopped"));
    }
    this.#pending.clear();
  }

  #receive(line) {
    if (line === "open-settings") return this.#onOpenSettings();
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    if (message?.sequence === -1) {
      this.launcher = Object.fromEntries(Object.keys(IDLE).map((key) => [key, message[key] === true]));
      this.#onLauncher();
      return;
    }
    const waiting = this.#pending.get(message?.sequence);
    if (!waiting) return;
    this.#pending.delete(message.sequence);
    clearTimeout(waiting.timer);
    waiting.resolve(message);
  }

  async #stop() {
    this.#client?.end();
    if (this.running) {
      const { child } = this;
      const exited = new Promise((resolve) => child.once("exit", resolve));
      const kill = setTimeout(() => child.kill("SIGKILL"), this.#graceMs);
      child.kill("SIGTERM");
      await exited;
      clearTimeout(kill);
    }
    this.#client?.destroy();
    this.#server?.close();
    if (this.dir) fs.rmSync(this.dir, { recursive: true, force: true });
  }
}

function start({ app, BrowserWindow, ipcMain, Menu }, options = {}) {
  // The pages that show the button; each gets the state when it changes.
  const watching = new Set();
  const helper = new Helper({
    ...options,
    onLauncher: () => {
      for (const page of watching) page.send(CHANNEL, { state: state() });
    },
    onOpenSettings: () => {
      const windows = BrowserWindow.getAllWindows();
      const window = BrowserWindow.getFocusedWindow() ?? windows.find((candidate) => candidate.isVisible()) ?? windows[0];
      if (!window) return;
      if (window.isMinimized()) window.restore();
      window.show();
      window.focus();
      openSettings(window.webContents);
    },
  });

  function state() {
    return { installed: installed(), ...helper.launcher };
  }

  function openSettings(page) {
    page.send(CHANNEL, { openSettings: true });
  }

  function watch(page) {
    if (watching.has(page)) return;
    watching.add(page);
    page.once("destroyed", () => watching.delete(page));
  }

  async function answer(page, message) {
    switch (message?.action) {
      case "state":
        watch(page);
        return { state: state() };
      case "settings": {
        const { sections, error } = await helper.ask({ refresh: message.refresh === true }, READ_TIMEOUT);
        return { sections, error };
      }
      case "change": {
        const { sections, error } = await helper.ask({ refresh: false, id: String(message.id), value: String(message.value) }, CHANGE_TIMEOUT);
        return { sections, error };
      }
      case "open":
      case "hide":
      case "stop":
        await helper.tell({ [message.action]: true });
        return {};
      case "menu":
        if (helper.launcher.settingsReady) {
          Menu.buildFromTemplate([{ label: "Skydive settings", click: () => openSettings(page) }]).popup({
            window: BrowserWindow.fromWebContents(page) ?? undefined,
          });
        }
        return {};
      default:
        throw Error("Unknown Skydive request");
    }
  }

  // Only the app's own pages, not what they embed. Errors are answers: a
  // rejected handler reaches the page wrapped in Electron's own words.
  ipcMain.handle(CHANNEL, async (event, message) => {
    try {
      const { sender, senderFrame } = event;
      if (senderFrame !== sender.mainFrame || !senderFrame.url.startsWith("app://")) throw Error("Skydive answers ChatGPT only");
      return await answer(sender, message);
    } catch (error) {
      return { error: error instanceof Error ? error.message : String(error) };
    }
  });

  // A window means that this is the ChatGPT that stays: a second launch
  // hands over to the first one and leaves without any.
  app.once("browser-window-created", () => {
    if (installed() && startsWithChatGPT()) helper.ensure().catch(() => {});
  });

  // ChatGPT waits for a running helper before it quits.
  app.on("will-quit", (event) => {
    const wait = helper.running;
    const stopped = helper.stop();
    if (!wait) return;
    event.preventDefault();
    stopped.finally(() => app.quit());
  });

  return helper;
}

module.exports = { start };
