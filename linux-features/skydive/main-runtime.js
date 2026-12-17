/* Skydive on Linux, main-process side: starts the helper, serves the
   settings socket of the macOS helper protocol, answers the webview. This
   file is injected into the main bundle as text; it has no line comments
   and every statement ends with a semicolon or a brace. */
var codexLinuxSkydiveRuntime = null;
function codexLinuxSkydiveIdle() {
  return { visible: false, working: false, returning: false, settingsReady: false, canReopen: false };
}
function codexLinuxSkydiveHost() {
  if (codexLinuxSkydiveRuntime) return codexLinuxSkydiveRuntime;
  const net = require(`node:net`);
  const fs = require(`node:fs`);
  const path = require(`node:path`);
  const os = require(`node:os`);
  const crypto = require(`node:crypto`);
  const childProcess = require(`node:child_process`);
  const state = {
    dir: null,
    token: null,
    server: null,
    client: null,
    child: null,
    starting: null,
    sequence: 0,
    pending: new Map(),
    waiters: [],
    launcher: codexLinuxSkydiveIdle(),
    version: 0,
    watchers: new Set(),
    stopping: null,
    graceMs: 30000,
  };
  function changed() {
    state.version += 1;
    for (const wake of state.watchers) wake();
  }
  function home() {
    return process.env.HOME || os.homedir();
  }
  function helperPath() {
    return process.env.CODEX_SKYDIVE_LINUX_HELPER || path.join(process.resourcesPath || ``, `native`, `codex-skydive-linux`);
  }
  function installed() {
    try {
      fs.accessSync(helperPath(), fs.constants.X_OK);
      return true;
    } catch {
      return false;
    }
  }
  function startsWithChatGPT() {
    try {
      const file = path.join(process.env.XDG_CONFIG_HOME || path.join(home(), `.config`), `codex-skydive-linux`, `settings.json`);
      return JSON.parse(fs.readFileSync(file, `utf8`)).start_with_chatgpt !== false;
    } catch {
      return true;
    }
  }
  function openSettings() {
    try {
      const { BrowserWindow } = require(`electron`);
      const windows = BrowserWindow.getAllWindows().filter((candidate) => !candidate.isDestroyed());
      const target = BrowserWindow.getFocusedWindow() || windows.find((candidate) => candidate.isVisible()) || windows[0];
      if (!target) return;
      if (target.isMinimized()) target.restore();
      target.show();
      target.focus();
      target.webContents
        .executeJavaScript(`window.postMessage({type:"navigate-to-route",path:"/settings/native-companion"},"*");void 0`)
        .catch(() => {});
    } catch {}
  }
  function onLine(line) {
    if (line === `open-settings`) {
      openSettings();
      return;
    }
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    if (message == null || typeof message !== `object`) return;
    if (message.sequence === -1) {
      const launcher = {
        visible: message.visible === true,
        working: message.working === true,
        returning: message.returning === true,
        settingsReady: message.settingsReady === true,
        canReopen: message.canReopen === true,
      };
      if (JSON.stringify(launcher) !== JSON.stringify(state.launcher)) {
        state.launcher = launcher;
        changed();
      }
      return;
    }
    const waiting = state.pending.get(message.sequence);
    if (!waiting) return;
    state.pending.delete(message.sequence);
    clearTimeout(waiting.timer);
    waiting.resolve(message);
  }
  function accept(socket) {
    let buffer = ``;
    let trusted = false;
    socket.setEncoding(`utf8`);
    const gone = () => {
      if (state.client !== socket) return;
      state.client = null;
      state.launcher = codexLinuxSkydiveIdle();
      changed();
      for (const [sequence, waiting] of state.pending) {
        clearTimeout(waiting.timer);
        waiting.reject(Error(`The Skydive helper stopped`));
        state.pending.delete(sequence);
      }
    };
    socket.on(`close`, gone);
    socket.on(`error`, gone);
    socket.on(`data`, (chunk) => {
      buffer += chunk;
      let end;
      while ((end = buffer.indexOf(`\n`)) >= 0) {
        const line = buffer.slice(0, end);
        buffer = buffer.slice(end + 1);
        if (trusted) {
          onLine(line);
          continue;
        }
        if (line !== state.token) {
          socket.destroy();
          return;
        }
        trusted = true;
        if (state.client && state.client !== socket) state.client.destroy();
        state.client = socket;
        changed();
        for (const wake of state.waiters.splice(0)) wake();
      }
    });
  }
  function listen() {
    return new Promise((resolve, reject) => {
      state.dir = fs.mkdtempSync(path.join(process.env.XDG_RUNTIME_DIR || os.tmpdir(), `codex-skydive-`));
      fs.chmodSync(state.dir, 0o700);
      state.token = crypto.randomBytes(24).toString(`hex`);
      const server = net.createServer(accept);
      server.once(`error`, reject);
      server.listen(path.join(state.dir, `settings.sock`), () => {
        state.server = server;
        resolve();
      });
    });
  }
  function spawnHelper() {
    if (!installed()) throw Error(`The Skydive helper is not installed`);
    const logDir = path.join(process.env.XDG_STATE_HOME || path.join(home(), `.local`, `state`), `codex-skydive-linux`);
    fs.mkdirSync(logDir, { recursive: true });
    const log = fs.openSync(path.join(logDir, `helper.log`), `a`);
    try {
      const child = childProcess.spawn(helperPath(), [`run`, `--background`], {
        env: {
          ...process.env,
          SKYDIVE_SETTINGS_SOCKET: path.join(state.dir, `settings.sock`),
          SKYDIVE_SETTINGS_TOKEN: state.token,
          CODEX_CLI_PATH: process.env.CODEX_CLI_PATH || path.join(process.resourcesPath || ``, `codex`),
        },
        stdio: [`ignore`, log, log],
      });
      state.child = child;
      const ended = () => {
        if (state.child === child) state.child = null;
      };
      child.on(`exit`, ended);
      child.on(`error`, ended);
    } finally {
      fs.closeSync(log);
    }
  }
  function ensure() {
    if (state.stopping) return Promise.reject(Error(`ChatGPT is quitting`));
    if (state.client) return Promise.resolve();
    if (!state.starting) {
      state.starting = (async () => {
        if (!state.server) await listen();
        if (!state.child) spawnHelper();
        await new Promise((resolve, reject) => {
          const timer = setTimeout(() => reject(Error(`The Skydive helper did not start`)), 8000);
          state.waiters.push(() => {
            clearTimeout(timer);
            resolve();
          });
        });
      })().finally(() => {
        state.starting = null;
      });
    }
    return state.starting;
  }
  async function tell(message) {
    await ensure();
    state.client.write(JSON.stringify({ sequence: 0, ...message }) + `\n`);
    return { ok: true };
  }
  /* As macOS: 10 s for a read, 120 s for a change, which may wait on the
     desktop's own dialogs. */
  async function ask(message, timeoutMs) {
    await ensure();
    const sequence = ++state.sequence;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        state.pending.delete(sequence);
        reject(Error(`The Skydive helper did not answer`));
      }, timeoutMs);
      state.pending.set(sequence, { resolve, reject, timer });
      state.client.write(JSON.stringify({ sequence, ...message }) + `\n`);
    });
  }
  function snapshot() {
    return { version: state.version, installed: installed(), running: state.client != null, launcher: state.launcher };
  }
  /* The sidebar button asks with the version it has and gets an answer when
     that is no longer the current one, or after 20 s. */
  function changedSince(version, signal) {
    if (version !== state.version || signal?.aborted) return Promise.resolve();
    return new Promise((resolve) => {
      const done = () => {
        clearTimeout(timer);
        state.watchers.delete(done);
        signal?.removeEventListener?.(`abort`, done);
        resolve();
      };
      const timer = setTimeout(done, 20000);
      state.watchers.add(done);
      signal?.addEventListener?.(`abort`, done);
    });
  }
  async function handle(body, signal) {
    switch (body.action) {
      case `state`:
        if (typeof body.since === `number`) await changedSince(body.since, signal);
        return snapshot();
      case `settings`: {
        const message = { refresh: body.refresh === true };
        if (typeof body.id === `string`) {
          message.id = body.id;
          message.value = String(body.value ?? ``);
        }
        const reply = await ask(message, message.id == null ? 10000 : 120000);
        return typeof reply.error === `string` ? { error: reply.error } : { sections: reply.sections ?? [] };
      }
      case `open`:
        return tell({ open: true });
      case `hide`:
        return tell({ hide: true });
      case `stop`:
        return tell({ stop: true });
      default:
        throw Error(`Unknown Skydive request`);
    }
  }
  function shutdown() {
    try {
      state.client?.destroy();
    } catch {}
    try {
      state.child?.kill();
    } catch {}
    try {
      state.server?.close();
    } catch {}
    state.server = null;
    try {
      if (state.dir) fs.rmSync(state.dir, { recursive: true, force: true });
    } catch {}
    state.dir = null;
  }
  function running() {
    const child = state.child;
    return child != null && child.exitCode == null && child.signalCode == null;
  }
  /* Quitting with the helper running: close the socket, ask the helper to
     stop, and kill it if it is still there after the grace period. Once
     only; every later call gets the same promise. */
  function stop() {
    if (state.stopping) return state.stopping;
    state.stopping = (async () => {
      const child = running() ? state.child : null;
      try {
        state.client?.end();
      } catch {}
      if (child) {
        const exited = new Promise((resolve) => {
          if (child.exitCode != null || child.signalCode != null) resolve();
          else child.once(`exit`, () => resolve());
        });
        const waitFor = (ms) => {
          let timer;
          return Promise.race([
            exited.then(() => true),
            new Promise((resolve) => {
              timer = setTimeout(() => resolve(false), ms);
            }),
          ]).finally(() => clearTimeout(timer));
        };
        try {
          child.kill(`SIGTERM`);
        } catch {}
        if (!(await waitFor(state.graceMs))) {
          try {
            child.kill(`SIGKILL`);
          } catch {}
          await waitFor(2000);
        }
      }
      shutdown();
    })();
    return state.stopping;
  }
  codexLinuxSkydiveRuntime = { ensure, handle, installed, running, shutdown, startsWithChatGPT, state, stop };
  return codexLinuxSkydiveRuntime;
}
async function codexLinuxSkydiveFetch(requestId, request, signal) {
  try {
    signal?.throwIfAborted?.();
    if (request?.method !== `POST`) throw Error(`Skydive requests require POST`);
    let body;
    try {
      body = typeof request?.body === `string` && request.body.length > 0 ? JSON.parse(request.body) : {};
    } catch {
      throw Error(`Invalid Skydive request`);
    }
    const answer = await codexLinuxSkydiveHost().handle(body && typeof body === `object` && !Array.isArray(body) ? body : {}, signal);
    return { response: Response.json(answer ?? null) };
  } catch (error) {
    return {
      type: `fetch-response`,
      responseType: `error`,
      requestId,
      status: signal?.aborted ? 499 : 500,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}
function codexLinuxSkydiveBoot() {
  try {
    if (process.platform !== `linux` || process.type !== `browser`) return;
    const { app } = require(`electron`);
    if (!app?.whenReady) return;
    let released = false;
    app.on(`will-quit`, (event) => {
      const host = codexLinuxSkydiveRuntime;
      if (host == null) return;
      if (released || (!host.running() && host.state.stopping == null)) {
        host.shutdown();
        return;
      }
      event?.preventDefault?.();
      if (host.state.stopping) return;
      host.stop().finally(() => {
        released = true;
        app.quit();
      });
    });
    app.whenReady().then(() => {
      const host = codexLinuxSkydiveHost();
      if (host.installed() && host.startsWithChatGPT()) host.ensure().catch(() => {});
    });
  } catch {}
}
codexLinuxSkydiveBoot();
