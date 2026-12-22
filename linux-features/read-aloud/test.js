#!/usr/bin/env node
"use strict";

const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const {
  applyAssistantRenderPatch,
  applyGeneralSettingsPatch,
  applyIndexRuntimePatch,
  applyMainBundlePatch,
  applyRuntimeEntryPatch,
  descriptors: featurePatches,
  matchesAssistantRuntimeContract,
  matchesGeneralSettingsPageContract,
} = require("./patch.js");
const {
  applyWebviewAssetPatchDescriptors,
  normalizePatchDescriptors,
} = require("../../scripts/patches/engine.js");
const { createPatchReport } = require("../../scripts/lib/patch-report.js");
const { requireName } = require("../../scripts/patches/lib/minified-js.js");

// Current official desktop fetch wrapper shape (26.1209 rspack main chunk):
// the per-window HTTP fetch service calls `fetchHttp`, whose first statement
// serves the dictation route inline with a `{response}` or error envelope.
const MAIN_FIXTURE = 'class Ra{options;constructor(e){this.options=e}createHttpFetchService(e,t){return{fetch:(e,r,i,n)=>this.fetchHttp(e,r,i,n,t())}}async fetchHttp(e,t,r,i,n){"use owl ic1:s1234";if(t.url===tg.ZxX)return this.getDictationStreamConnectInfo(e,t,r);throw Error("HTTP requests must use the desktop network.")}async getDictationStreamConnectInfo(e,t,r){try{if(r.throwIfAborted(),"POST"!==t.method)throw Error("Dictation connection setup requires POST.");return{response:Response.json({websocketUrl:"wss://example.invalid/"})}}catch(t){return{type:"fetch-response",responseType:"error",requestId:e,status:r.aborted?499:432,error:t instanceof Error?t.message:"Failed to prepare dictation stream connection."}}}}';
const MAIN_GLOBALS = "const tg={ZxX:\"/codex/dictation-stream-connect-info\"};";

function twice(fn, source) {
  const patched = fn(source);
  assert.equal(fn(patched), patched);
  return patched;
}

function captureWarnings(fn) {
  const originalWarn = console.warn;
  const warnings = [];
  console.warn = (...args) => warnings.push(args.join(" "));
  try {
    return { result: fn(), warnings };
  } finally {
    console.warn = originalWarn;
  }
}

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

function settlePromises() {
  return new Promise((resolve) => setImmediate(resolve));
}

test("language routing uses dominant letters and preserves explicit overrides", () => {
  const source = [
    "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
    MAIN_FIXTURE,
  ].join("");
  const patched = twice(applyMainBundlePatch, source);
  const env = {};
  const language = new Function("require", "process", `${patched};return codexLinuxReadAloudLanguage;`)(
    require, { platform: "linux", env },
  );
  for (const [text, expected] of [
    ["שלום עולם", "he"],
    ["This is a test.", "en"],
    ["A test with a label and a caption.", "en"],
    ["你好，这是中文测试。", "zh"],
    ["こんにちは世界", "ja"],
    ["안녕하세요", "ko"],
    ["Привет мир", "ru"],
    ["The Chinese greeting 你好 means hello.", "en"],
    ["The Russian greeting привет means hello.", "en"],
    ["The Japanese greeting こんにちは means hello.", "en"],
    ["The Korean greeting 안녕 means hello.", "en"],
    ["The Hebrew greeting שלום means hello.", "en"],
    ["中文说明应当使用中文音色，末尾包含 Python API 术语。", "zh"],
    ["今天は晴天です。", "ja"],
    ["这是中文说明，日语字符「あ」只是一个示例，请继续使用中文朗读。", "zh"],
    ["中文回答中提到日语问候语こんにちは，但这段话的主要内容仍然是中文。", "zh"],
    ["中中中aa", "en"],
    ["中中中中aa", "zh"],
    ["中中aabb", "en"],
    ["1234，。!? שלום!", "he"],
    ["1234!?", "en"],
    ["", "en"],
    ["𠀀𠀀𠀀𠀀a", "zh"],
    ["שָׁלוֹם", "he"],
  ]) assert.equal(language(text), expected, text);
  for (const explicit of ["es", "fr", "de", "it", "pt", "he"]) {
    env.CODEX_LINUX_READ_ALOUD_LANGUAGE = ` ${explicit.toUpperCase()} `;
    assert.equal(language("This is a test."), explicit);
  }
});

test("main bundle patch adds a Linux read aloud handler", () => {
  const source = [
    "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
    MAIN_FIXTURE,
  ].join("");
  const patched = twice(applyMainBundlePatch, source);
  assert.equal(patched.split("/*codex-linux-read-aloud-route*/").length - 1, 1);
  assert.match(patched, /async fetchHttp\(e,t,r,i,n\)\{"use owl ic1:s1234";\/\*codex-linux-read-aloud-route\*\/if\("vscode:\/\/codex\/linux-read-aloud"===t\?\.url\)return codexLinuxReadAloudFetch\(e,t,r\);if\(t\.url===tg\.ZxX\)/);
  assert.doesNotMatch(patched, /"get-global-state"|"set-global-state"/);
  assert.match(patched, /function codexLinuxReadAloudSpeak\(input,options=\{\}\)/);
  assert.match(patched, /options\?\.requireEnabled!==!1/);
  assert.match(patched, /function codexLinuxReadAloudConfig/);
  assert.match(patched, /function codexLinuxReadAloudSetup/);
  assert.match(patched, /function codexLinuxReadAloudNativeFallbackEnabled/);
  assert.match(patched, /function codexLinuxReadAloudSetupResult/);
  assert.match(patched, /codex-linux-read-aloud-kokoro-model/);
  assert.match(patched, /codex-linux-read-aloud-kokoro-python/);
  assert.match(patched, /codex-linux-read-aloud-kokoro-speed/);
  assert.match(patched, /codex-linux-read-aloud-kokoro-voices/);
  assert.match(patched, /CODEX_LINUX_READ_ALOUD_KOKORO_LANGUAGE_VOICE/);
  assert.match(patched, /CODEX_LINUX_SETTINGS_FILE/);
  assert.match(patched, /CODEX_LINUX_APP_ID/);
  assert.match(patched, /CODEX_LINUX_READ_ALOUD_KOKORO_SPEED/);
  assert.match(patched, /kokoro-unavailable/);
  assert.match(patched, /piper-unavailable/);
  assert.match(patched, /not-explicit/);
  assert.match(patched, /action===`setup`/);
  assert.match(patched, /source===`button`/);
  assert.match(patched, /codexLinuxReadAloudSpeak\(e\.text,\{requireEnabled:!1\}\)/);
  assert.match(patched, /constants\.X_OK/);
  assert.match(patched, /require\(`node:child_process`\)\.spawn/);
  assert.match(patched, /kokoro-stdin/);
  assert.match(patched, /kokoro-v1\.0\.onnx/);
  assert.match(patched, /huggingface\.co\/zijuncheng\/kokoro_model_v1\.0\/resolve\/main\/kokoro-v1\.0\.onnx/);
  assert.match(patched, /huggingface\.co\/zijuncheng\/kokoro_model_v1\.0\/resolve\/main\/voices-v1\.0\.bin/);
  assert.match(patched, /download too small/);
  assert.match(patched, /User-Agent/);
  assert.doesNotMatch(patched, /readd-stdin/);
  assert.doesNotMatch(patched, /\|\|\s*`female1`/);
  assert.match(patched, /spd-say/);
  assert.match(patched, /espeak-ng/);
  assert.match(patched, /let espeakVoice=voice\|\|\(language===`en`\?`en-us`:nativeLanguage\);/);
  assert.doesNotThrow(() => new Function("require", "process", patched));
});

test("main route answers read aloud requests from the per-window HTTP fetch service", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-route-"));
  try {
    const patched = twice(applyMainBundlePatch, MAIN_FIXTURE);
    const Ra = new Function("require", "process", `${MAIN_GLOBALS}${patched};return Ra;`)(require, {
      platform: "linux",
      env: { HOME: root, XDG_CONFIG_HOME: path.join(root, "config") },
    });
    const service = new Ra({}).createHttpFetchService({}, () => null);
    const signal = new AbortController().signal;
    const request = (requestId, body, method = "POST") => service.fetch(requestId, {
      url: "vscode://codex/linux-read-aloud",
      method,
      headers: { "Content-Type": "application/json" },
      body: typeof body === "string" ? body : JSON.stringify(body),
    }, signal);
    const json = async (reply) => {
      assert.ok("response" in reply, JSON.stringify(reply));
      assert.equal(reply.response.status, 200);
      assert.match(reply.response.headers.get("content-type"), /application\/json/);
      return reply.response.json();
    };

    assert.deepEqual(await json(await request("r1", { action: "get-setting", key: "codex-linux-read-aloud-enabled" })), { value: false });
    assert.deepEqual(await json(await request("r2", { action: "set-setting", key: "codex-linux-read-aloud-enabled", value: true })), { success: true, value: true });
    assert.deepEqual(await json(await request("r3", { action: "set-setting", key: "codex-linux-read-aloud-kokoro-speed", value: 9 })), { success: true, value: 1.4 });
    assert.deepEqual(await json(await request("r4", { action: "get-setting", key: "codex-linux-read-aloud-kokoro-speed" })), { value: 1.4 });
    const errors = [
      await request("r5", { action: "set-setting", key: "codex-linux-read-aloud-kokoro-model", value: "/tmp/x" }),
      await request("r6", "{"),
      await request("r7", { action: "config" }, "GET"),
    ];
    assert.deepEqual(errors.map(({ type, responseType, requestId, status }) => [type, responseType, requestId, status]), [
      ["fetch-response", "error", "r5", 500],
      ["fetch-response", "error", "r6", 500],
      ["fetch-response", "error", "r7", 500],
    ]);
    assert.match(errors[0].error, /Unsupported read aloud setting/);
    assert.match(errors[1].error, /Invalid read aloud request/);
    assert.match(errors[2].error, /require POST/);
    const aborted = new AbortController();
    aborted.abort();
    const cancelled = await service.fetch("r8", { url: "vscode://codex/linux-read-aloud", method: "POST", body: "{}" }, aborted.signal);
    assert.deepEqual([cancelled.responseType, cancelled.status], ["error", 499]);
    assert.deepEqual(
      JSON.parse(fs.readFileSync(path.join(root, "config", "codex-desktop", "settings.json"), "utf8")),
      { "codex-linux-read-aloud-enabled": true, "codex-linux-read-aloud-kokoro-speed": 1.4 },
    );

    const dictation = await service.fetch("d1", { url: "/codex/dictation-stream-connect-info", method: "POST" }, signal);
    assert.deepEqual(await dictation.response.json(), { websocketUrl: "wss://example.invalid/" });
    await assert.rejects(
      service.fetch("x1", { url: "https://example.invalid/", method: "GET" }, signal),
      /HTTP requests must use the desktop network/,
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("main route fails closed on missing, duplicate or drifted fetch entries", () => {
  const missing = MAIN_FIXTURE.replace("return this.getDictationStreamConnectInfo(e,t,r);", "return this.other(e,t,r);");
  const duplicate = `${MAIN_FIXTURE}${MAIN_FIXTURE.replace("class Ra", "class Rb")}`;
  const noResponseObject = MAIN_FIXTURE.replace("{response:Response.json(", "{body:Response.json(");
  const noErrorEnvelope = MAIN_FIXTURE.replace('{type:"fetch-response",responseType:"error",', '{type:"failure",');
  const directiveFree = MAIN_FIXTURE.replace('"use owl ic1:s1234";', "");
  const retiredViewFetch = 'class Ra{async handleRequest(e,t){if("/codex/dictation-stream-connect-info"===t.url)return void await this.handleDictationStreamConnectInfoRequest(e,t)}}';
  for (const source of [missing, duplicate, noResponseObject, noErrorEnvelope, directiveFree, retiredViewFetch]) {
    const { result, warnings } = captureWarnings(() => applyMainBundlePatch(source));
    assert.equal(result, source);
    assert.match(warnings.join("\n"), /unique desktop fetch request entry/);
  }
  const patched = applyMainBundlePatch(MAIN_FIXTURE);
  const partial = patched.replace("/*codex-linux-read-aloud-route*/", "");
  const { result, warnings } = captureWarnings(() => applyMainBundlePatch(partial));
  assert.equal(result, partial);
  assert.match(warnings.join("\n"), /partial or duplicate read aloud fetch route/);
});

test("main route composes with other Linux fetch routes in the same request entry", () => {
  const foreignRoute = '/*codex-linux-start-minimized-to-tray-route*/if("vscode://codex/codex-linux-start-minimized-to-tray"===t?.url)return codexLinuxTrayFetch(e,t,r);';
  const routed = MAIN_FIXTURE.replace('"use owl ic1:s1234";', `"use owl ic1:s1234";${foreignRoute}`);
  const patched = applyMainBundlePatch(routed);
  assert.notEqual(patched, routed);
  assert.equal(applyMainBundlePatch(patched), patched);
  assert.ok(patched.includes(`async fetchHttp(e,t,r,i,n){"use owl ic1:s1234";/*codex-linux-read-aloud-route*/`));
  assert.ok(patched.includes(`${foreignRoute}if(t.url===tg.ZxX)`));
  // Either application order keeps both routes and the official dictation route.
  const readAloudFirst = applyMainBundlePatch(MAIN_FIXTURE);
  const trayAfter = readAloudFirst.replace('"use owl ic1:s1234";', `"use owl ic1:s1234";${foreignRoute}`);
  assert.equal(applyMainBundlePatch(trayAfter), trayAfter);
  assert.ok(trayAfter.includes(`${foreignRoute}/*codex-linux-read-aloud-route*/`));
  const unknownPrefix = MAIN_FIXTURE.replace('"use owl ic1:s1234";', '"use owl ic1:s1234";otherCode();');
  const { result, warnings } = captureWarnings(() => applyMainBundlePatch(unknownPrefix));
  assert.equal(result, unknownPrefix);
  assert.match(warnings.join("\n"), /unique desktop fetch request entry/);
});

test("main handler does not capture a function-local child-process alias from another feature", () => {
  const source = [
    'function injectedFeature(){let __codexChild=require(`node:child_process`);return __codexChild}',
    'let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);',
    MAIN_FIXTURE,
  ].join("");
  const patched = applyMainBundlePatch(source);

  assert.match(patched, /require\(`node:child_process`\)\.spawn\(command,args/);
  assert.doesNotMatch(patched, /let child=__codexChild\.spawn\(command,args/);
});

for (const [label, prefix] of [
  ["Record & Replay helper", require("../record-and-replay/patch.js").recordReplayHelperSource({
    fsVar: "require(`node:fs`)", pathVar: "require(`node:path`)",
  }) + 'let f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);'],
  ["nested builtin aliases", 'function injectedFeature(){let nestedFs=require(`node:fs`),nestedPath=require(`node:path`),nestedOs=require(`node:os`);return [nestedFs,nestedPath,nestedOs]}'],
  ["local-name collisions", 'let e=require(`node:fs`),n=require(`node:path`),t=require(`node:os`);'],
  ["no existing builtin aliases", ""],
]) {
  test(`main helper resolves builtins independently of ${label}`, () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-alias-"));
    try {
      const source = prefix + MAIN_FIXTURE;
      const patched = twice(applyMainBundlePatch, source);
      const runtime = new Function("require", "process", `${patched};return {
        home:codexLinuxReadAloudHome,
        settingsPath:codexLinuxReadAloudSettingsPath,
        writeSettings:codexLinuxReadAloudWriteSettings,
        settings:codexLinuxReadAloudSettings,
        model:codexLinuxReadAloudKokoroModel,
        python:codexLinuxReadAloudKokoroPython
      };`)(name => name === "node:os" ? { homedir: () => root } : require(name), {
        platform: "linux", env: {},
      });
      assert.equal(runtime.home(), root);
      assert.equal(runtime.settingsPath(), path.join(root, ".config", "codex-desktop", "settings.json"));
      runtime.writeSettings({ "codex-linux-read-aloud-enabled": true });
      assert.deepEqual(runtime.settings(), { "codex-linux-read-aloud-enabled": true });
      assert.equal(runtime.model(), path.join(root, ".local", "share", "kokoro", "kokoro-v1.0.onnx"));
      assert.equal(runtime.python(), path.join(root, ".local", "share", "codex-desktop", "read-aloud", "kokoro-venv", "bin", "python"));
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
}

test("main bundle helper preserves the official Electron binding across patch reruns", () => {
  const source = [
    '"use strict";',
    'let c=require("electron"),e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);',
    MAIN_FIXTURE,
  ].join("");
  const patched = applyMainBundlePatch(source);

  assert.equal(requireName(patched, "electron"), "c");
  assert.match(patched, /electronApi=c/);
  assert.doesNotMatch(patched, /electronApi=require\(`electron`\)/);
  assert.equal(applyMainBundlePatch(patched), patched);
});

test("webview runtime appends only once", () => {
  const patched = twice(applyIndexRuntimePatch, "console.log(`index`);");
  assert.match(patched, /codexLinuxReadAloudClick/);
  assert.match(patched, /url:"vscode:\/\/codex\/"\+method,method:"POST"/);
  assert.match(patched, /globalThis\.codexLinuxReadAloudServices\)\?\.appServices\?\.httpFetch/);
  assert.doesNotMatch(patched, /type:"fetch"|"fetch-response"/);
  assert.match(patched, /function getSetting\(key\)\{return post\(\{action:"get-setting",key\}\)/);
  assert.match(patched, /function setSetting\(key,value\)\{return post\(\{action:"set-setting",key,value\}\)/);
  assert.match(patched, /globalThis\.codexLinuxReadAloudMountSettings=mountSettings/);
  assert.doesNotMatch(patched, /get-global-state|set-global-state/);
  assert.match(patched, /codex-message-from-view/);
  assert.match(patched, /__codexForwardedViaBridge/);
  assert.match(patched, /Starting voice/);
  assert.match(patched, /kokoro-explicit-v7/);
  assert.match(patched, /codexLinuxConversationIsSpeaking/);
  assert.match(patched, /codexLinuxConversationStopSpeaking/);
  assert.match(patched, /speechSynthesis\?\.cancel/);
  assert.match(patched, /action:"speak",source:"button",text/);
  assert.match(patched, /codexLinuxReadAloudSetup/);
  assert.match(patched, /action:"setup",mode/);
  assert.match(patched, /9e5/);
  assert.match(applyIndexRuntimePatch("globalThis.codexLinuxReadAloudClick=()=>{};"), /kokoro-explicit-v7/);
  assert.doesNotMatch(patched, /SpeechSynthesisUtterance/);
  assert.doesNotMatch(patched, /browser speech/);
  assert.doesNotMatch(patched, /no-voices/);
  assert.doesNotMatch(patched, /completed===false/);
  assert.doesNotThrow(() => new Function("window", "localStorage", patched));
});

test("kokoro stdin runner compiles and makes a bounded first streaming chunk", (t) => {
  const python = spawnSync("python3", ["--version"], { encoding: "utf8" });
  if (python.error) {
    t.skip("python3 not available");
    return;
  }

  const runner = path.join(__dirname, "bin", "kokoro_stdin.py");
  const compile = spawnSync(
    "python3",
    [
      "-c",
      [
        "import pathlib, py_compile, sys, tempfile",
        "runner = pathlib.Path(sys.argv[1])",
        "with tempfile.NamedTemporaryFile(suffix='.pyc') as out:",
        "    py_compile.compile(str(runner), cfile=out.name, doraise=True)",
      ].join("\n"),
      runner,
    ],
    { encoding: "utf8" },
  );
  assert.equal(compile.status, 0, compile.stderr);

  const chunkCheck = spawnSync(
    "python3",
    [
      "-c",
      [
        "import importlib.util, sys",
        "sys.dont_write_bytecode = True",
        "runner = sys.argv[1]",
        "spec = importlib.util.spec_from_file_location('kokoro_stdin', runner)",
        "mod = importlib.util.module_from_spec(spec)",
        "spec.loader.exec_module(mod)",
        "text = ('streamingword ' * 40).strip()",
        "chunks = mod.split_for_streaming(text)",
        "assert chunks, chunks",
        "assert len(chunks[0]) <= 50, chunks[0]",
        "assert all(len(chunk) <= 100 for chunk in chunks[1:]), chunks",
      ].join("\n"),
      runner,
    ],
    {
      encoding: "utf8",
      env: {
        ...process.env,
        CODEX_LINUX_READ_ALOUD_KOKORO_FIRST_CHARS: "50",
        CODEX_LINUX_READ_ALOUD_KOKORO_CHUNK_CHARS: "100",
      },
    },
  );
  assert.equal(chunkCheck.status, 0, chunkCheck.stderr);
});

test("kokoro stdin runner waits for first PCM before launching aplay", (t) => {
  const python = spawnSync("python3", ["--version"], { encoding: "utf8" });
  if (python.error) {
    t.skip("python3 not available");
    return;
  }

  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-kokoro-"));
  try {
    const binDir = path.join(root, "bin");
    fs.mkdirSync(binDir, { recursive: true });
    const eventsPath = path.join(root, "events.log");
    const pcmPath = path.join(root, "audio.pcm");

    fs.writeFileSync(
      path.join(root, "kokoro_onnx.py"),
      [
        "import os",
        "import time",
        "from pathlib import Path",
        "",
        "def event(name):",
        "    with open(os.environ['KOKORO_TEST_EVENTS'], 'a', encoding='utf8') as handle:",
        "        handle.write(name + '\\n')",
        "",
        "class Kokoro:",
        "    def __init__(self, model, voices):",
        "        self.model = model",
        "        self.voices = voices",
        "",
        "    def create(self, chunk, voice, speed, lang):",
        "        event('create-start')",
        "        time.sleep(0.05)",
        "        event('create-end')",
        "        import numpy as np",
        "        return np.array([0.25, -0.25]), 24000",
      ].join("\n") + "\n",
    );
    fs.writeFileSync(
      path.join(root, "numpy.py"),
      [
        "class Array:",
        "    def __init__(self, values):",
        "        self.values = values",
        "",
        "    def __mul__(self, scalar):",
        "        return Array([value * scalar for value in self.values])",
        "",
        "    def astype(self, dtype):",
        "        return self",
        "",
        "    def tobytes(self):",
        "        return b'\\x01\\x00\\xff\\xff'",
        "",
        "def array(values):",
        "    return Array(values)",
        "",
        "def clip(samples, low, high):",
        "    return samples",
      ].join("\n") + "\n",
    );

    const fakeAplay = path.join(binDir, "aplay");
    fs.writeFileSync(
      fakeAplay,
      [
        "#!/usr/bin/env python3",
        "import os",
        "import sys",
        "from pathlib import Path",
        "",
        "def event(name):",
        "    with open(os.environ['KOKORO_TEST_EVENTS'], 'a', encoding='utf8') as handle:",
        "        handle.write(name + '\\n')",
        "",
        "event('aplay-start:' + ' '.join(sys.argv[1:]))",
        "data = sys.stdin.buffer.read()",
        "Path(os.environ['KOKORO_TEST_PCM']).write_bytes(data)",
        "event('aplay-bytes:' + str(len(data)))",
      ].join("\n") + "\n",
    );
    fs.chmodSync(fakeAplay, 0o755);

    const runner = path.join(__dirname, "bin", "kokoro_stdin.py");
    const result = spawnSync("python3", [runner], {
      encoding: "utf8",
      input: "First sentence for playback. ".repeat(12),
      env: {
        ...process.env,
        CODEX_LINUX_READ_ALOUD_KOKORO_MODEL: path.join(root, "model.onnx"),
        CODEX_LINUX_READ_ALOUD_KOKORO_VOICES: path.join(root, "voices.bin"),
        KOKORO_TEST_EVENTS: eventsPath,
        KOKORO_TEST_PCM: pcmPath,
        PATH: `${binDir}${path.delimiter}${process.env.PATH || ""}`,
        PYTHONDONTWRITEBYTECODE: "1",
        PYTHONPATH: root,
      },
    });
    assert.equal(result.status, 0, result.stderr);

    const events = fs.readFileSync(eventsPath, "utf8").trim().split("\n");
    const firstCreateEnd = events.indexOf("create-end");
    const aplayStart = events.findIndex((line) => line.startsWith("aplay-start:"));
    assert.notEqual(firstCreateEnd, -1, events);
    assert.notEqual(aplayStart, -1, events);
    assert.ok(firstCreateEnd < aplayStart, events.join("\n"));
    assert.match(events[aplayStart], /--buffer-time=500000/);
    assert.match(events[aplayStart], /--period-time=100000/);
    assert.ok(events.filter((line) => line === "create-start").length > 1, events);
    assert.ok(fs.statSync(pcmPath).size > 0);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("main handler stores a chosen Kokoro model folder", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-main-"));
  try {
    const configHome = path.join(root, "config");
    const modelDir = path.join(root, "kokoro");
    fs.mkdirSync(modelDir, { recursive: true });
    fs.writeFileSync(path.join(modelDir, "kokoro-v1.0.onnx"), "");
    fs.writeFileSync(path.join(modelDir, "voices-v1.0.bin"), "");
    const resourcesPath = path.join(root, "resources");
    const runner = path.join(resourcesPath, "read-aloud", "kokoro-stdin");
    fs.mkdirSync(path.dirname(runner), { recursive: true });
    fs.writeFileSync(runner, "");
    fs.chmodSync(runner, 0o755);
    const python = path.join(root, ".local", "share", "codex-desktop", "read-aloud", "kokoro-venv", "bin", "python");
    fs.mkdirSync(path.dirname(python), { recursive: true });
    fs.writeFileSync(python, "");
    fs.chmodSync(python, 0o755);

    const source = [
      "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
      MAIN_FIXTURE,
    ].join("");
    const patched = twice(applyMainBundlePatch, source);
    assert.doesNotMatch(patched, /\bo=o\.createWriteStream\b/);
    assert.doesNotMatch(patched, /let n=[^;]*,r=p\.join\(n,[^;]*,p=p\.join/);

    const requireStub = (name) => {
      if (name === "node:child_process") {
        return {
          spawnSync: (command, args) => ({
            status: command === "which" && args?.[0] === "aplay" ? 0 : 1,
          }),
        };
      }
      if (name === "node:fs") return fs;
      if (name === "node:path") return path;
      if (name === "node:os") return { homedir: () => root };
      if (name === "electron") {
        return {
          dialog: {
            showOpenDialog: async () => ({ canceled: false, filePaths: [modelDir] }),
          },
        };
      }
      return require(name);
    };
    const processStub = {
      platform: "linux",
      env: { HOME: root, XDG_CONFIG_HOME: configHome },
      resourcesPath,
    };
    const result = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"setup",mode:"choose-folder"});`,
    )(requireStub, processStub);

    assert.equal(result.ok, true);
    const settings = JSON.parse(
      fs.readFileSync(path.join(configHome, "codex-desktop", "settings.json"), "utf8"),
    );
    assert.equal(settings["codex-linux-read-aloud-kokoro-model"], path.join(modelDir, "kokoro-v1.0.onnx"));
    assert.equal(settings["codex-linux-read-aloud-kokoro-voices"], path.join(modelDir, "voices-v1.0.bin"));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("main handler reports when a chosen Kokoro model folder is not speakable yet", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-main-"));
  try {
    const configHome = path.join(root, "config");
    const modelDir = path.join(root, "kokoro");
    fs.mkdirSync(modelDir, { recursive: true });
    fs.writeFileSync(path.join(modelDir, "kokoro-v1.0.onnx"), "");
    fs.writeFileSync(path.join(modelDir, "voices-v1.0.bin"), "");

    const source = [
      "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
      MAIN_FIXTURE,
    ].join("");
    const patched = twice(applyMainBundlePatch, source);
    const requireStub = (name) => {
      if (name === "node:child_process") {
        return { spawnSync: () => ({ status: 1 }) };
      }
      if (name === "node:fs") return fs;
      if (name === "node:path") return path;
      if (name === "node:os") return { homedir: () => root };
      if (name === "electron") {
        return {
          dialog: {
            showOpenDialog: async () => ({ canceled: false, filePaths: [modelDir] }),
          },
        };
      }
      return require(name);
    };
    const processStub = {
      platform: "linux",
      env: { HOME: root, XDG_CONFIG_HOME: configHome },
      resourcesPath: path.join(root, "resources"),
    };
    const result = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"setup",mode:"choose-folder"});`,
    )(requireStub, processStub);

    assert.equal(result.ok, false);
    assert.equal(result.reason, "voice-unavailable");
    assert.deepEqual(result.config.kokoro.missing.sort(), ["aplay", "python", "runner"].sort());
    const settings = JSON.parse(
      fs.readFileSync(path.join(configHome, "codex-desktop", "settings.json"), "utf8"),
    );
    assert.equal(settings["codex-linux-read-aloud-kokoro-model"], path.join(modelDir, "kokoro-v1.0.onnx"));
    assert.equal(settings["codex-linux-read-aloud-kokoro-voices"], path.join(modelDir, "voices-v1.0.bin"));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("main handler honors Linux app-specific settings paths", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-main-"));
  try {
    const configHome = path.join(root, "config");
    const modelDir = path.join(root, "kokoro");
    fs.mkdirSync(modelDir, { recursive: true });
    fs.writeFileSync(path.join(modelDir, "kokoro-v1.0.onnx"), "");
    fs.writeFileSync(path.join(modelDir, "voices-v1.0.bin"), "");
    const resourcesPath = path.join(root, "resources");
    const runner = path.join(resourcesPath, "read-aloud", "kokoro-stdin");
    fs.mkdirSync(path.dirname(runner), { recursive: true });
    fs.writeFileSync(runner, "");
    fs.chmodSync(runner, 0o755);
    const python = path.join(root, ".local", "share", "codex-desktop", "read-aloud", "kokoro-venv", "bin", "python");
    fs.mkdirSync(path.dirname(python), { recursive: true });
    fs.writeFileSync(python, "");
    fs.chmodSync(python, 0o755);

    const source = [
      "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
      MAIN_FIXTURE,
    ].join("");
    const patched = twice(applyMainBundlePatch, source);
    const requireStub = (name) => {
      if (name === "node:child_process") {
        return {
          spawnSync: (command, args) => ({
            status: command === "which" && args?.[0] === "aplay" ? 0 : 1,
          }),
        };
      }
      if (name === "node:fs") return fs;
      if (name === "node:path") return path;
      if (name === "node:os") return { homedir: () => root };
      if (name === "electron") {
        return {
          dialog: {
            showOpenDialog: async () => ({ canceled: false, filePaths: [modelDir] }),
          },
        };
      }
      return require(name);
    };
    const processStub = {
      platform: "linux",
      env: { HOME: root, XDG_CONFIG_HOME: configHome, CODEX_LINUX_APP_ID: "codex-desktop-5" },
      resourcesPath,
    };
    const result = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"setup",mode:"choose-folder"});`,
    )(requireStub, processStub);

    assert.equal(result.ok, true);
    assert.equal(
      fs.existsSync(path.join(configHome, "codex-desktop-5", "settings.json")),
      true,
    );
    assert.equal(fs.existsSync(path.join(configHome, "codex-desktop", "settings.json")), false);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("main handler reports missing Python during download setup", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-main-"));
  try {
    const source = [
      "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
      MAIN_FIXTURE,
    ].join("");
    const patched = twice(applyMainBundlePatch, source);
    const requireStub = (name) => {
      if (name === "node:child_process") {
        return { spawnSync: () => ({ status: 1 }) };
      }
      if (name === "node:fs") return fs;
      if (name === "node:path") return path;
      if (name === "node:os") return { homedir: () => root };
      return require(name);
    };
    const processStub = {
      platform: "linux",
      env: { HOME: root },
      resourcesPath: path.join(root, "resources"),
    };
    const result = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"setup",mode:"download"});`,
    )(requireStub, processStub);

    assert.equal(result.ok, false);
    assert.equal(result.reason, "python-unavailable");
    assert.match(result.message, /Python 3\.10-3\.13/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("main handler reads and clamps stored Kokoro pace", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-main-"));
  try {
    const configHome = path.join(root, "config");
    const settingsDir = path.join(configHome, "codex-desktop");
    fs.mkdirSync(settingsDir, { recursive: true });
    fs.writeFileSync(
      path.join(settingsDir, "settings.json"),
      JSON.stringify({ "codex-linux-read-aloud-kokoro-speed": 9 }, null, 2),
    );

    const source = [
      "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
      MAIN_FIXTURE,
    ].join("");
    const patched = twice(applyMainBundlePatch, source);
    const requireStub = (name) => {
      if (name === "node:child_process") {
        return { spawnSync: () => ({ status: 1 }) };
      }
      if (name === "node:fs") return fs;
      if (name === "node:path") return path;
      if (name === "node:os") return { homedir: () => root };
      return require(name);
    };
    const processStub = {
      platform: "linux",
      env: { HOME: root, XDG_CONFIG_HOME: configHome },
      resourcesPath: path.join(root, "resources"),
    };
    const result = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"config"});`,
    )(requireStub, processStub);

    assert.equal(result.kokoro.speed, 1.4);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("main handler enables native fallback by default but allows explicit disable", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-main-"));
  try {
    const source = [
      "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
      MAIN_FIXTURE,
    ].join("");
    const patched = twice(applyMainBundlePatch, source);
    const requireStub = (name) => {
      if (name === "node:child_process") {
        return { spawnSync: () => ({ status: 1 }) };
      }
      if (name === "node:fs") return fs;
      if (name === "node:path") return path;
      if (name === "node:os") return { homedir: () => root };
      return require(name);
    };

    const defaultConfig = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"config"});`,
    )(requireStub, {
      platform: "linux",
      env: { HOME: root },
      resourcesPath: path.join(root, "resources"),
    });
    const disabledConfig = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"config"});`,
    )(requireStub, {
      platform: "linux",
      env: { HOME: root, CODEX_LINUX_READ_ALOUD_NATIVE_FALLBACK: "0" },
      resourcesPath: path.join(root, "resources"),
    });

    assert.equal(defaultConfig.nativeFallback, true);
    assert.equal(disabledConfig.nativeFallback, false);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("main handler treats the message button as an explicit speech request", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-main-"));
  try {
    const source = [
      "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
      MAIN_FIXTURE,
    ].join("");
    const patched = twice(applyMainBundlePatch, source);
    const spawned = [];
    const requireStub = (name) => {
      if (name === "node:child_process") {
        return {
          spawnSync: (command, args) => ({
            status: command === "which" && args?.[0] === "spd-say" ? 0 : 1,
          }),
          spawn: (command, args, options) => {
            spawned.push({ command, args, options });
            return {
              on: () => {},
              unref: () => {},
            };
          },
        };
      }
      if (name === "node:fs") return fs;
      if (name === "node:path") return path;
      if (name === "node:os") return { homedir: () => root };
      return require(name);
    };
    const processStub = {
      platform: "linux",
      env: { HOME: root },
      resourcesPath: path.join(root, "resources"),
    };

    const buttonResult = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"speak",source:"button",text:"hello"});`,
    )(requireStub, processStub);
    assert.equal(buttonResult.spoken, true);
    assert.equal(buttonResult.engine, "spd-say");
    assert.ok(spawned.some((entry) => entry.command === "spd-say" && entry.args.includes("--")));

    const directResult = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudSpeak("hello");`,
    )(requireStub, processStub);
    assert.equal(directResult.spoken, false);
    assert.equal(directResult.reason, "disabled");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("main handler passes the configured Kokoro Python to the runner", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-main-"));
  try {
    const resourcesPath = path.join(root, "resources");
    const runner = path.join(resourcesPath, "read-aloud", "kokoro-stdin");
    fs.mkdirSync(path.dirname(runner), { recursive: true });
    fs.writeFileSync(runner, "");
    fs.chmodSync(runner, 0o755);
    const python = path.join(root, "venv", "bin", "python");
    fs.mkdirSync(path.dirname(python), { recursive: true });
    fs.writeFileSync(python, "");
    fs.chmodSync(python, 0o755);
    const model = path.join(root, "kokoro", "kokoro-v1.0.onnx");
    const voices = path.join(root, "kokoro", "voices-v1.0.bin");
    fs.mkdirSync(path.dirname(model), { recursive: true });
    fs.writeFileSync(model, "");
    fs.writeFileSync(voices, "");

    const source = [
      "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
      MAIN_FIXTURE,
    ].join("");
    const patched = twice(applyMainBundlePatch, source);
    const spawned = [];
    const requireStub = (name) => {
      if (name === "node:child_process") {
        return {
          spawnSync: (command, args) => ({
            status: command === "which" && args?.[0] === "aplay" ? 0 : 1,
          }),
          spawn: (command, args, options) => {
            spawned.push({ command, args, options });
            return {
              on: () => {},
              unref: () => {},
              stdin: { end: () => {} },
            };
          },
        };
      }
      if (name === "node:fs") return fs;
      if (name === "node:path") return path;
      if (name === "node:os") return { homedir: () => root };
      return require(name);
    };
    const result = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"speak",source:"button",text:"hello"});`,
    )(requireStub, {
      platform: "linux",
      env: {
        HOME: root,
        CODEX_LINUX_READ_ALOUD_ENABLED: "1",
        CODEX_LINUX_READ_ALOUD_KOKORO_PYTHON: python,
        CODEX_LINUX_READ_ALOUD_KOKORO_MODEL: model,
        CODEX_LINUX_READ_ALOUD_KOKORO_VOICES: voices,
      },
      resourcesPath,
    });

    assert.equal(result.spoken, true);
    assert.equal(result.engine, "kokoro");
    assert.equal(spawned[0]?.command, runner);
    assert.equal(spawned[0]?.options?.env?.CODEX_LINUX_READ_ALOUD_KOKORO_PYTHON, python);

    const chineseResult = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"speak",source:"button",text:"你好，这是中文朗读测试。"});`,
    )(requireStub, {
      platform: "linux",
      env: {
        HOME: root,
        CODEX_LINUX_READ_ALOUD_ENABLED: "1",
        CODEX_LINUX_READ_ALOUD_KOKORO_PYTHON: python,
        CODEX_LINUX_READ_ALOUD_KOKORO_MODEL: model,
        CODEX_LINUX_READ_ALOUD_KOKORO_VOICES: voices,
      },
      resourcesPath,
    });
    assert.equal(chineseResult.spoken, true);
    assert.equal(chineseResult.lang, "cmn");
    assert.equal(chineseResult.voice, "zf_xiaobei");
    assert.equal(spawned[1]?.options?.env?.CODEX_LINUX_READ_ALOUD_KOKORO_MODEL, model);
    assert.equal(spawned[1]?.options?.env?.CODEX_LINUX_READ_ALOUD_KOKORO_VOICES, voices);
    assert.equal(spawned[1]?.options?.env?.CODEX_LINUX_READ_ALOUD_KOKORO_LANG, "cmn");
    for (const text of ["The Chinese greeting 你好 means hello.", "The Russian greeting привет means hello."]) {
      const mixed = new Function("require", "process", "text", `${patched};return codexLinuxReadAloudHandle({action:"speak",source:"button",text});`)(requireStub, {
        platform: "linux",
        env: {
          HOME: root,
          CODEX_LINUX_READ_ALOUD_KOKORO_PYTHON: python,
          CODEX_LINUX_READ_ALOUD_KOKORO_MODEL: model,
          CODEX_LINUX_READ_ALOUD_KOKORO_VOICES: voices,
        },
        resourcesPath,
      }, text);
      assert.equal(mixed.language, "en");
      assert.equal(mixed.voice, "bm_george");
      assert.equal(mixed.lang, "en-us");
      assert.equal(spawned.at(-1).options.env.CODEX_LINUX_READ_ALOUD_KOKORO_VOICE, "bm_george");
    }

    for (const text of ["שלום עולם", "Привет мир", "안녕하세요"]) {
      const overridden = new Function("require", "process", "text", `${patched};return codexLinuxReadAloudHandle({action:"speak",source:"button",text});`)(requireStub, {
        platform: "linux",
        env: {
          HOME: root,
          CODEX_LINUX_READ_ALOUD_KOKORO_PYTHON: python,
          CODEX_LINUX_READ_ALOUD_KOKORO_MODEL: model,
          CODEX_LINUX_READ_ALOUD_KOKORO_VOICES: voices,
          CODEX_LINUX_READ_ALOUD_KOKORO_VOICE: "af_heart",
          CODEX_LINUX_READ_ALOUD_KOKORO_LANG: "en-us",
          CODEX_LINUX_READ_ALOUD_NATIVE_FALLBACK: "0",
        },
        resourcesPath,
      }, text);
      assert.equal(overridden.spoken, true);
      assert.equal(overridden.engine, "kokoro");
      assert.equal(overridden.voice, "af_heart");
      assert.equal(overridden.lang, "en-us");
    }

    for (const [overrides, expectedVoice, expectedLang] of [
      [{ CODEX_LINUX_READ_ALOUD_LANGUAGE: "en" }, "bm_george", "en-us"],
      [{ CODEX_LINUX_READ_ALOUD_KOKORO_VOICE: "af_heart", CODEX_LINUX_READ_ALOUD_KOKORO_LANG: "en-us" }, "af_heart", "en-us"],
      [{ CODEX_LINUX_READ_ALOUD_KOKORO_VOICE: "af_heart", CODEX_LINUX_READ_ALOUD_KOKORO_LANGUAGE_VOICE: "zf_xiaoni" }, "zf_xiaoni", "cmn"],
    ]) {
      const overridden = new Function(
        "require", "process",
        `${patched};return codexLinuxReadAloudHandle({action:"speak",source:"button",text:"你好，这是中文测试。"});`,
      )(requireStub, {
        platform: "linux",
        env: {
          HOME: root,
          CODEX_LINUX_READ_ALOUD_KOKORO_PYTHON: python,
          CODEX_LINUX_READ_ALOUD_KOKORO_MODEL: model,
          CODEX_LINUX_READ_ALOUD_KOKORO_VOICES: voices,
          ...overrides,
        },
        resourcesPath,
      });
      assert.equal(overridden.voice, expectedVoice);
      assert.equal(overridden.lang, expectedLang);
      assert.equal(spawned.at(-1).options.env.CODEX_LINUX_READ_ALOUD_KOKORO_VOICE, expectedVoice);
      assert.equal(spawned.at(-1).options.env.CODEX_LINUX_READ_ALOUD_KOKORO_LANG, expectedLang);
    }

  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("main handler falls back to native speech without forcing spd-say voice type", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-main-"));
  try {
    const source = [
      "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
      MAIN_FIXTURE,
    ].join("");
    const patched = twice(applyMainBundlePatch, source);
    const spawned = [];
    const requireStub = (name) => {
      if (name === "node:child_process") {
        return {
          spawnSync: (command, args) => ({
            status: command === "which" && args?.[0] === "spd-say" ? 0 : 1,
          }),
          spawn: (command, args, options) => {
            spawned.push({ command, args, options });
            return {
              on: () => {},
              unref: () => {},
            };
          },
        };
      }
      if (name === "node:fs") return fs;
      if (name === "node:path") return path;
      if (name === "node:os") return { homedir: () => root };
      return require(name);
    };
    const result = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"speak",source:"button",text:"hello"});`,
    )(requireStub, {
      platform: "linux",
      env: { HOME: root, CODEX_LINUX_READ_ALOUD_ENABLED: "1" },
      resourcesPath: path.join(root, "resources"),
    });

    assert.equal(result.spoken, true);
    assert.equal(result.engine, "spd-say");
    const speakCall = spawned.find((entry) => entry.command === "spd-say" && entry.args.includes("--"));
    assert.ok(speakCall);
    assert.equal(speakCall.args.includes("-t"), false);

    const chineseResult = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"speak",source:"button",text:"你好，这是中文测试。"});`,
    )(requireStub, {
      platform: "linux",
      env: { HOME: root, CODEX_LINUX_READ_ALOUD_ENABLED: "1" },
      resourcesPath: path.join(root, "resources"),
    });
    assert.equal(chineseResult.spoken, true);
    assert.equal(chineseResult.engine, "spd-say");
    const chineseCall = spawned.find(
      (entry) => entry.command === "spd-say" && entry.args.includes("cmn"),
    );
    assert.ok(chineseCall);
    const hebrewResult = new Function(
      "require", "process",
      `${patched};return codexLinuxReadAloudHandle({action:"speak",source:"button",text:"שלום עולם"});`,
    )(requireStub, {
      platform: "linux",
      env: { HOME: root, CODEX_LINUX_READ_ALOUD_ENABLED: "1" },
      resourcesPath: path.join(root, "resources"),
    });
    assert.equal(hebrewResult.language, "he");
    assert.ok(spawned.some(({ command, args }) => command === "spd-say" && args.includes("he")));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("native espeak fallback preserves English defaults and configured voices", () => {
  const source = [
    "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
    MAIN_FIXTURE,
  ].join("");
  const patched = twice(applyMainBundlePatch, source);
  for (const [text, overrides, expectedVoice] of [
    ["This is a test.", {}, "en-us"],
    ["你好，这是中文测试。", {}, "cmn"],
    ["שלום עולם", {}, "he"],
    ["test", { CODEX_LINUX_READ_ALOUD_LANGUAGE: "hi" }, "hi"],
    ["שלום עולם", { CODEX_LINUX_READ_ALOUD_VOICE: "configured-voice" }, "configured-voice"],
  ]) {
    const spawned = [];
    const requireStub = (name) => {
      if (name === "node:fs") return { existsSync: () => false, accessSync() { throw Error("missing"); }, constants: fs.constants };
      if (name === "node:child_process") return {
        spawnSync: (command, args) => ({ status: command === "which" && args[0] === "espeak-ng" ? 0 : 1 }),
        spawn: (command, args) => { spawned.push({ command, args }); return { on() {}, unref() {} }; },
      };
      return require(name);
    };
    const result = new Function("require", "process", "text", `${patched};return codexLinuxReadAloudHandle({action:"speak",source:"button",text});`)(
      requireStub, { platform: "linux", env: overrides, resourcesPath: "/missing" }, text,
    );
    assert.equal(result.engine, "espeak-ng");
    assert.equal(spawned.at(-1).args[1], expectedVoice);
  }
});

test("main handler exposes Hugging Face Kokoro download defaults", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-main-"));
  try {
    const source = [
      "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
      MAIN_FIXTURE,
    ].join("");
    const patched = twice(applyMainBundlePatch, source);
    const requireStub = (name) => {
      if (name === "node:child_process") {
        return { spawnSync: () => ({ status: 1 }) };
      }
      if (name === "node:fs") return fs;
      if (name === "node:path") return path;
      if (name === "node:os") return { homedir: () => root };
      return require(name);
    };
    const processStub = {
      platform: "linux",
      env: { HOME: root },
      resourcesPath: path.join(root, "resources"),
    };
    const result = await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudHandle({action:"config"});`,
    )(requireStub, processStub);

    assert.equal(
      result.kokoro.modelUrl,
      "https://huggingface.co/zijuncheng/kokoro_model_v1.0/resolve/main/kokoro-v1.0.onnx",
    );
    assert.equal(
      result.kokoro.voicesUrl,
      "https://huggingface.co/zijuncheng/kokoro_model_v1.0/resolve/main/voices-v1.0.bin",
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("main handler downloads setup files atomically", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-main-"));
  try {
    const source = [
      "let e=require(`node:child_process`),f=require(`node:fs`),p=require(`node:path`),o=require(`node:os`);",
      MAIN_FIXTURE,
    ].join("");
    const patched = twice(applyMainBundlePatch, source);
    const target = path.join(root, "kokoro", "sample.bin");
    let observedHeaders = null;
    const requireStub = (name) => {
      if (name === "node:child_process") {
        return { spawnSync: () => ({ status: 1 }) };
      }
      if (name === "node:fs") return fs;
      if (name === "node:path") return path;
      if (name === "node:os") return { homedir: () => root };
      if (name === "node:https") {
        return {
          get: (_url, options, callback) => {
            const { EventEmitter } = require("node:events");
            const { PassThrough } = require("node:stream");
            const request = new EventEmitter();
            observedHeaders = options?.headers;
            process.nextTick(() => {
              const response = new PassThrough();
              response.statusCode = 200;
              response.headers = {};
              callback(response);
              response.end(Buffer.from("downloaded voice bytes"));
            });
            return request;
          },
        };
      }
      return require(name);
    };
    const processStub = {
      platform: "linux",
      env: { HOME: root },
      resourcesPath: path.join(root, "resources"),
    };
    await new Function(
      "require",
      "process",
      `${patched};return codexLinuxReadAloudDownloadFile("https://huggingface.co/test.bin", ${JSON.stringify(target)}, 10);`,
    )(requireStub, processStub);

    assert.equal(fs.readFileSync(target, "utf8"), "downloaded voice bytes");
    assert.equal(fs.existsSync(`${target}.part`), false);
    assert.equal(observedHeaders?.["User-Agent"], "codex-desktop-read-aloud");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

// Current primary thread shape: one assistant render call whose turn-specific
// props come from a spread ternary chosen between source-turn and live-turn.
function assistantRenderFixture({ jsxVar = "s", component = "eA.F" } = {}) {
  const propsTernary = "n=c?{assistantCopyText:a??void 0,sourceTurnId:T}:{assistantCopyText:w,initialReplySnapshot:H,readerActivation:Z,isTurnInProgress:eu,turnId:T,isReadOnly:ro,getVisualizeTurnTriggerType:m,additionalActions:ce,persistentAdditionalActions:de}";
  const renderCall = `(0,${jsxVar}.jsx)(${component},{...n,item:o,alwaysShowActions:ge,responseUpdateTurnId:U,savedContentResponseId:E,autoReviewStats:L,hookStats:R,completedThreadGoal:te,after:A,conversationId:p,cwd:b,hostId:x,reportEntityType:S,markdownMediaCacheKey:e,projectlessOutputDirectory:Ee,outputFileLinks:O,forceCodeBlockWordWrap:Ye,hasArtifacts:De,onAddResponseTextAnnotation:i,onNavigateResponseTextAnnotation:qe,onFileLinkOpen:I,onFork:ie,renderCodeBlocksAsWritingBlocks:Ye,renderAnswerReply:Y,showActionRow:_e,trailingActions:fe,renderUsedSkillsDetails:re})`;
  const prefix = "export const __rspack_esm_id=366297;export const __rspack_esm_ids=[366297];const partition={collapsibleUnits:[],persistentUnits:[]}";
  return {
    prefix,
    propsTernary,
    renderCall,
    source: `${prefix};let ${propsTernary};let d=void 0;l=${renderCall}`,
  };
}

test("assistant render patch atomically adds one button to the current spread render call", () => {
  const fixture = assistantRenderFixture();
  const patched = twice(applyAssistantRenderPatch, fixture.source);
  assert.equal((patched.match(/codex-linux-read-aloud-button/g) ?? []).length, 1);
  assert.equal((patched.match(/codex-linux-read-aloud-icon/g) ?? []).length, 1);
  assert.equal((patched.match(/viewBox:"0 0 24 24"/g) ?? []).length, 1);
  assert.doesNotMatch(patched, /children:"Read aloud"/);
  assert.match(
    patched,
    /globalThis\.codexLinuxReadAloudClick\?\.\(o,n\.assistantCopyText,p,codexLinuxReadAloudEvent\.currentTarget\)/,
  );
  assert.ok(patched.includes(`l=(0,s.jsxs)(s.Fragment,{children:[${fixture.renderCall},`));
  assert.equal(matchesAssistantRuntimeContract(patched), true);
});

test("assistant render button reads the copy text of either turn branch", () => {
  const fixture = assistantRenderFixture();
  const patched = applyAssistantRenderPatch(fixture.source);
  const clicks = [];
  const body = patched.slice(fixture.prefix.length + 1);
  const render = (sourceTurn) => {
    const bindings = {
      s: {
        Fragment: "Fragment",
        jsx: (type, props) => ({ type, props }),
        jsxs: (type, props) => ({ type, props }),
      },
      eA: { F: "AssistantMessage" },
      globalThis: { codexLinuxReadAloudClick: (...args) => clicks.push(args) },
      c: sourceTurn,
      a: "source copy",
      w: "live copy",
      o: { id: "item" },
      p: "thread-1",
    };
    // Every other free minified name in the fixture reads as undefined.
    const scope = new Proxy(bindings, { has: () => true, get: (target, key) => target[key] });
    return new Function("scope", `with(scope){${body};return l}`)(scope);
  };
  for (const [sourceTurn, copy] of [[true, "source copy"], [false, "live copy"]]) {
    const tree = render(sourceTurn);
    assert.equal(tree.type, "Fragment");
    const [message, row] = tree.props.children;
    assert.equal(message.type, "AssistantMessage");
    assert.equal(message.props.assistantCopyText, copy);
    const button = row.props.children;
    const target = {};
    button.props.onClick({ stopPropagation() {}, currentTarget: target });
    assert.deepEqual(clicks.at(-1), [{ id: "item" }, copy, "thread-1", target]);
  }
});

test("assistant render patch ignores normalized assistant items without render props", () => {
  const source = "case`agentMessage`:{let s=e.status===`inProgress`&&d>=0&&t===d,l=s&&Spt(i.content);a.push({type:`assistant-message`,content:m,completed:!s,renderPlaceholderWhileStreaming:l});break}";
  const { result: patched, warnings } = captureWarnings(() => applyAssistantRenderPatch(source));

  assert.equal(patched, source);
  assert.deepEqual(warnings, []);
});

test("assistant render patch still warns when an assistant render candidate drifts", () => {
  const source = "return (0,Q.jsx)(Ov,{...r,item:n,conversationId:o,renderCodeBlocksAsWritingBlocks:V})";
  const { result: patched, warnings } = captureWarnings(() => applyAssistantRenderPatch(source));

  assert.equal(patched, source);
  assert.equal(warnings.length, 1);
  assert.match(warnings[0], /Could not find complete assistant message render call set/);
});

test("assistant render patch ignores the current shared component definition", () => {
  const source = "function Bzn({item:e,assistantCopyText:n,conversationId:l,renderCodeBlocksAsWritingBlocks:C=!1}){return e.completed&&n!=null?l:null}";
  const { result: patched, warnings } = captureWarnings(() => applyAssistantRenderPatch(source));

  assert.equal(patched, source);
  assert.deepEqual(warnings, []);
});

test("assistant render patch preserves the current JSX runtime alias", () => {
  const patched = twice(applyAssistantRenderPatch, assistantRenderFixture({ jsxVar: "Q" }).source);

  assert.equal((patched.match(/Q\.Fragment/g) ?? []).length, 1);
  assert.equal((patched.match(/\(0,Q\.jsx\)\("button"/g) ?? []).length, 1);
});

test("assistant render patch ignores unrelated JSX calls beside the current render call", () => {
  const fixture = assistantRenderFixture();
  const unrelated = `(0,$.jsx)(Other,{item:q,label:"Preview",conversationId:s})`;
  const direct = `(0,$.jsx)(Parent,{item:q,assistantCopyText:r,conversationId:s})`;
  const source = `${fixture.source};${unrelated};${direct}`;
  const patched = applyAssistantRenderPatch(source);

  assert.equal((patched.match(/codex-linux-read-aloud-button/g) ?? []).length, 1);
  assert.equal(patched.endsWith(`${unrelated};${direct}`), true);
});

test("assistant render patch rejects a missing current render call without modifying the asset", () => {
  const fixture = assistantRenderFixture();
  const source = `${fixture.prefix};let ${fixture.propsTernary}`;
  const { result, warnings } = captureWarnings(() => applyAssistantRenderPatch(source));

  assert.equal(result, source);
  assert.equal(matchesAssistantRuntimeContract(source), false);
  assert.equal(warnings.length, 1);
});

test("assistant render patch rejects drifted turn props without modifying the asset", () => {
  const fixture = assistantRenderFixture();
  const variants = {
    missingTernary: fixture.source.replace(`let ${fixture.propsTernary};`, ""),
    duplicateTernary: `${fixture.source};let ${fixture.propsTernary}`,
    otherSpread: fixture.source.replace("{...n,item:o", "{...r,item:o"),
    missingLiveProp: fixture.source.replace(",isTurnInProgress:eu", ""),
    missingSharedProp: fixture.source.replace(",onFork:ie", ""),
    distantTernary: fixture.source.replace(";let d=void 0;", `;let d="${"x".repeat(5000)}";`),
  };
  for (const [name, source] of Object.entries(variants)) {
    const { result, warnings } = captureWarnings(() => applyAssistantRenderPatch(source));
    assert.equal(result, source, name);
    assert.equal(matchesAssistantRuntimeContract(source), false, name);
    assert.equal(warnings.length, 1, name);
  }
});

test("assistant render patch rejects an additional assistant-shaped spread call without modifying the asset", () => {
  const fixture = assistantRenderFixture();
  const source = `${fixture.source};(0,$.jsx)(Other,{...n,item:q,conversationId:s})`;
  const { result, warnings } = captureWarnings(() => applyAssistantRenderPatch(source));

  assert.equal(result, source);
  assert.equal(matchesAssistantRuntimeContract(source), false);
  assert.equal(warnings.length, 1);
});

test("assistant render patch rejects partial and altered patches without modifying the asset", () => {
  const fixture = assistantRenderFixture();
  const patched = applyAssistantRenderPatch(fixture.source);
  const variants = {
    strayHelper: `${fixture.source};globalThis.codexLinuxReadAloudClick?.(o)`,
    alteredButton: patched.replace("n.assistantCopyText", "w"),
    duplicateHelper: `${patched};globalThis.codexLinuxReadAloudClick?.(o)`,
  };
  for (const [name, source] of Object.entries(variants)) {
    const { result, warnings } = captureWarnings(() => applyAssistantRenderPatch(source));
    assert.equal(result, source, name);
    assert.equal(matchesAssistantRuntimeContract(source), false, name);
    assert.equal(warnings.length, 1, name);
  }
});

test("assistant runtime descriptor targets the current assistant render chunk by content", () => {
  const descriptor = featurePatches.find((patch) => patch.id === "assistant-runtime");
  assert.ok(descriptor);
  assert.equal(descriptor.pattern, undefined);
  assert.equal(descriptor.assetPattern, undefined);
  assert.deepEqual(descriptor.assetNeedles, ["assistantCopyText:", "readerActivation:", "showActionRow:"]);
  assert.equal(descriptor.assetMatch(assistantRenderFixture({ jsxVar: "Q" }).source), true);
  assert.equal(descriptor.assetMatch(assistantRenderFixture({ component: "Vb" }).source), true);
  assert.equal(descriptor.assetMatch("const unrelated=true"), false);
});

// Current rspack runtime entry: the chunked host-message module, the module
// exporting the desktop app services, and the exported require binding.
function runtimeEntryFixture(id = 348410) {
  return `var e,a,c,u={Gav4(e,a,c){let f="codex-host-chunked-message-v1"},GaA7(e,a,c){let d,f;c.r(a),c.d(a,{appHost:()=>d,appServices:()=>f},{setAppServices:function(e){f=e}})}};import*as k from"./782259.9dd29a0a62.js";p.C(k);var O=p.O(void 0,["782259"],()=>p("R2r9"));p.O(O);export{v as __webpack_require__};\n//# sourceMappingURL=${id}.09aab3f377.js.map`;
}

test("webview runtime descriptor targets rspack runtime entries by content", () => {
  const descriptor = featurePatches.find((patch) => patch.id === "webview-runtime");
  assert.ok(descriptor);
  assert.equal(descriptor.pattern, undefined);
  assert.deepEqual(descriptor.assetNeedles, ["codex-host-chunked-message-v1", "as __webpack_require__}"]);
  const patched = twice(applyRuntimeEntryPatch, runtimeEntryFixture());
  assert.equal(patched.split("kokoro-explicit-v7").length - 1, 1);
  assert.ok(patched.startsWith(runtimeEntryFixture()));
  assert.match(patched, /function httpFetch\(\)\{try\{return\(v\("GaA7"\)\)\?\.appServices\?\.httpFetch\?\?null\}catch\{return null\}\}/);
  const unrelated = 'export const __rspack_esm_id=1;let f="codex-host-chunked-message-v1"';
  const fixture = runtimeEntryFixture();
  for (const source of [
    unrelated,
    fixture.replace("appServices:()=>f", "services:()=>f"),
    fixture.replace("GaA7(e,a,c){", "GaA7(e,a,c){let x;c.d(a,{appServices:()=>x})},GaA8(e,a,c){"),
    fixture.replace("export{v as __webpack_require__};", ""),
  ]) {
    const { result, warnings } = captureWarnings(() => applyRuntimeEntryPatch(source));
    assert.equal(result, source);
    assert.match(warnings.join("\n"), /rspack webview runtime entry contract/);
  }
});

test("webview runtime descriptor patches every rspack runtime entry once", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-entry-"));
  try {
    const assetsDir = path.join(root, "webview", "assets");
    fs.mkdirSync(path.join(assetsDir, "async"), { recursive: true });
    const entries = ["348410.09aab3f377.js", "357055.8ef98feffe.js"];
    for (const [index, name] of entries.entries()) {
      fs.writeFileSync(path.join(assetsDir, name), runtimeEntryFixture(348410 + index));
    }
    fs.writeFileSync(path.join(assetsDir, "async", "24191.7b05d5cf83.js"), "export const __rspack_esm_id=24191;");
    const descriptor = featurePatches.find((patch) => patch.id === "webview-runtime");
    const descriptors = normalizePatchDescriptors([{ ...descriptor, featureId: "read-aloud", sourceKind: "feature" }]);
    const firstReport = createPatchReport();
    const secondReport = createPatchReport();
    applyWebviewAssetPatchDescriptors(root, descriptors, {}, firstReport);
    applyWebviewAssetPatchDescriptors(root, descriptors, {}, secondReport);
    for (const name of entries) {
      assert.equal(fs.readFileSync(path.join(assetsDir, name), "utf8").split("kokoro-explicit-v7").length - 1, 1);
    }
    assert.doesNotMatch(fs.readFileSync(path.join(assetsDir, "async", "24191.7b05d5cf83.js"), "utf8"), /kokoro/);
    assert.equal(firstReport.patches[0].status, "applied");
    assert.equal(secondReport.patches[0].status, "already-applied");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("assistant runtime descriptor fails soft and atomically when the current render contract drifts", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-drift-"));
  try {
    const assetsDir = path.join(root, "webview", "assets");
    fs.mkdirSync(assetsDir, { recursive: true });
    const assetPath = path.join(
      assetsDir,
      "sites-end-resource-current.js",
    );
    const source = "console.log(`assistant render contract moved`);";
    fs.writeFileSync(assetPath, source);
    const descriptor = featurePatches.find((patch) => patch.id === "assistant-runtime");
    const descriptors = normalizePatchDescriptors([
      { ...descriptor, featureId: "read-aloud", sourceKind: "feature" },
    ]);
    const report = createPatchReport();

    applyWebviewAssetPatchDescriptors(root, descriptors, {}, report);

    assert.equal(fs.readFileSync(assetPath, "utf8"), source);
    assert.equal(report.patches.length, 1);
    assert.equal(report.patches[0].status, "skipped-optional");
    assert.match(report.patches[0].reason, /current primary thread assistant bundle/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("assistant runtime descriptor reports applied then already-applied for the current contract", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-current-"));
  try {
    const assetsDir = path.join(root, "webview", "assets");
    fs.mkdirSync(assetsDir, { recursive: true });
    const assetPath = path.join(
      assetsDir,
      "sites-end-resource-current.js",
    );
    fs.writeFileSync(assetPath, assistantRenderFixture({ jsxVar: "DX", component: "Jft" }).source);
    const descriptor = featurePatches.find((patch) => patch.id === "assistant-runtime");
    const descriptors = normalizePatchDescriptors([
      { ...descriptor, featureId: "read-aloud", sourceKind: "feature" },
    ]);
    const firstReport = createPatchReport();
    const secondReport = createPatchReport();

    applyWebviewAssetPatchDescriptors(root, descriptors, {}, firstReport);
    applyWebviewAssetPatchDescriptors(root, descriptors, {}, secondReport);

    const patched = fs.readFileSync(assetPath, "utf8");
    assert.equal((patched.match(/codex-linux-read-aloud-button/g) ?? []).length, 1);
    assert.doesNotMatch(patched, /codexLinuxReadAloudVersion/);
    assert.equal(firstReport.patches[0].status, "applied");
    assert.equal(secondReport.patches[0].status, "already-applied");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

function generalSettingsFixture({ page = "s=(0,n.jsxs)(eG.P,{title:t,children:[e,r,a]})", extra = "" } = {}) {
  return [
    "export const __rspack_esm_id=572868;export const __rspack_esm_ids=[572868];export const __webpack_modules__={qBpP(e,t,a){",
    'var n=a("ABep"),r=a("QosV");',
    "function aG(){let e,t,a,s,i=(0,r.c)(7);return e=(0,n.jsx)(aR,{}),",
    't=(0,n.jsx)(eH.s,{slug:"general-settings"}),',
    'a=(0,n.jsx)(j.m,{name:"toys",children:(0,n.jsx)(tW,{})}),',
    `${page},s}`,
    'function aR(){return(0,n.jsx)(x.A,{id:"settings.general.groupTitle",defaultMessage:"General",description:"Heading for the general settings group"})}',
    extra,
    "}};",
  ].join("");
}

function evaluateGeneralSettingsPage(source, globals) {
  const factory = source.match(/qBpP\(e,t,a\)\{([\s\S]*)\}\};$/)[1];
  const element = (type, props) => ({ type, props });
  const modules = { ABep: { jsx: element, jsxs: element }, QosV: { c: () => [] } };
  const stubs = { eH: { s: "Title" }, j: { m: "Toys" }, tW: "tW", eG: { P: "Page" }, x: { A: "Message" } };
  return new Function("a", "globalThis", ...Object.keys(stubs), `${factory};return aG();`)(
    (id) => modules[id],
    globals,
    ...Object.values(stubs),
  );
}

test("general settings patch mounts the read aloud section into the current General page", () => {
  const source = generalSettingsFixture();
  assert.equal(matchesGeneralSettingsPageContract(source), true);
  const patched = twice(applyGeneralSettingsPatch, source);
  assert.equal(matchesGeneralSettingsPageContract(patched), true);
  assert.equal(patched.split("codex-linux-read-aloud-settings-mount").length - 1, 1);
  assert.match(
    patched,
    /children:\[e,\(0,n\.jsx\)\("div",\{className:"codex-linux-read-aloud-settings-mount",ref:codexLinuxReadAloudSettingsRoot=>\{codexLinuxReadAloudSettingsRoot&&globalThis\.codexLinuxReadAloudMountSettings\?\.\(codexLinuxReadAloudSettingsRoot\)\}\}\),r,a\]/,
  );

  const mounted = [];
  const page = evaluateGeneralSettingsPage(patched, { codexLinuxReadAloudMountSettings: (root) => mounted.push(root) });
  assert.equal(page.type, "Page");
  const [content, mount, secondary, toys] = page.props.children;
  assert.equal(content.type.name, "aR");
  assert.equal(toys.type, "Toys");
  assert.equal(typeof secondary.c, "function");
  assert.equal(mount.type, "div");
  assert.equal(mount.props.className, "codex-linux-read-aloud-settings-mount");
  const root = { id: "root" };
  mount.props.ref(root);
  mount.props.ref(null);
  assert.deepEqual(mounted, [root]);
  // Without the runtime the host element stays empty instead of throwing.
  const withoutRuntime = evaluateGeneralSettingsPage(patched, {});
  assert.doesNotThrow(() => withoutRuntime.props.children[1].props.ref({}));
});

test("general settings mount composes with leading marked Linux page rows in either order", () => {
  // community-features-in-gui-settings leads the page children with its own
  // self-contained component; it inserts at `children:[` in either order.
  const community = "(0,n.jsx)(codexLinuxCommunityFeaturesInGuiSettings,{}),";
  const addCommunity = (source) => source.includes(community) ? source : source.replace("title:t,children:[", `title:t,children:[${community}`);
  const mount = '(0,n.jsx)("div",{className:"codex-linux-read-aloud-settings-mount",ref:codexLinuxReadAloudSettingsRoot=>{codexLinuxReadAloudSettingsRoot&&globalThis.codexLinuxReadAloudMountSettings?.(codexLinuxReadAloudSettingsRoot)}})';
  for (const order of [[applyGeneralSettingsPatch, addCommunity], [addCommunity, applyGeneralSettingsPatch]]) {
    const apply = (source) => order.reduce((current, patch) => {
      const { result, warnings } = captureWarnings(() => patch(current));
      assert.deepEqual(warnings, []);
      return result;
    }, source);
    const patched = apply(generalSettingsFixture());
    assert.equal(apply(patched), patched);
    assert.ok(patched.includes(`children:[${community}e,${mount},r,a]`));
    assert.equal(matchesGeneralSettingsPageContract(patched), true);
  }
  // Unmarked leading children remain upstream drift.
  const drifted = generalSettingsFixture({ page: "s=(0,n.jsxs)(eG.P,{title:t,children:[(0,n.jsx)(Other,{}),e,r,a]})" });
  assert.equal(matchesGeneralSettingsPageContract(drifted), false);
});

test("general settings patch fails closed when the General page contract drifts", () => {
  const sources = [
    generalSettingsFixture({ page: "s=(0,n.jsxs)(eG.P,{title:t,children:[e,a]})" }),
    generalSettingsFixture({ page: "s=(0,n.jsx)(eG.P,{title:t,children:e})" }),
    generalSettingsFixture({
      extra: 'function aH(){let t=(0,n.jsx)(eH.s,{slug:"general-settings"});return(0,n.jsxs)(eG.P,{title:t,children:[e,r,a]})}',
    }),
    generalSettingsFixture({ extra: 'const stale="codex-linux-read-aloud-settings-mount";' }),
  ];
  for (const source of sources) {
    assert.equal(matchesGeneralSettingsPageContract(source), false);
    const { result, warnings } = captureWarnings(() => applyGeneralSettingsPatch(source));
    assert.equal(result, source);
    assert.match(warnings.join("\n"), /unique General settings page contract/);
  }
});

test("settings descriptor selects the General page chunk by content and reports idempotently", () => {
  const descriptor = featurePatches.find((patch) => patch.id === "settings-toggle");
  assert.equal(descriptor.phase, "webview-asset");
  assert.deepEqual(descriptor.assetNeedles, ['slug:"general-settings"', '"settings.general.groupTitle"']);
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-read-aloud-settings-"));
  try {
    const asyncDir = path.join(root, "webview", "assets", "async");
    fs.mkdirSync(asyncDir, { recursive: true });
    const pagePath = path.join(asyncDir, "572868.36a6c86221.js");
    const localePath = path.join(asyncDir, "13229.4f98ce1bef.js");
    const accountPath = path.join(asyncDir, "696466.df4f8bc083.js");
    fs.writeFileSync(pagePath, generalSettingsFixture());
    const locale = 'export const __rspack_esm_id=13229;export const __webpack_modules__={l(e){e.exports={"settings.general.groupTitle":"Allgemein"}}};';
    const account = 'export const __rspack_esm_id=696466;export const __webpack_modules__={m(e,t,a){var n=a("ABep");"settings.general.groupTitle";(0,n.jsx)(T.X.Header,{title:(0,n.jsx)(j.s,{slug:"general-settings"})})}};';
    fs.writeFileSync(localePath, locale);
    fs.writeFileSync(accountPath, account);
    const descriptors = normalizePatchDescriptors([{ ...descriptor, featureId: "read-aloud", sourceKind: "feature" }]);
    const firstReport = createPatchReport();
    const secondReport = createPatchReport();
    applyWebviewAssetPatchDescriptors(root, descriptors, {}, firstReport);
    applyWebviewAssetPatchDescriptors(root, descriptors, {}, secondReport);
    assert.equal(firstReport.patches[0].status, "applied");
    assert.equal(secondReport.patches[0].status, "already-applied");
    assert.equal(fs.readFileSync(pagePath, "utf8").split("codex-linux-read-aloud-settings-mount").length - 1, 1);
    assert.equal(fs.readFileSync(localePath, "utf8"), locale);
    assert.equal(fs.readFileSync(accountPath, "utf8"), account);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

function fakeDocument() {
  class FakeElement {
    constructor(tagName) {
      this.tagName = tagName;
      this.children = [];
      this.attributes = {};
      this.dataset = {};
      this.listeners = {};
      this.hidden = false;
      this.disabled = false;
      this.textContent = "";
      this.className = "";
      this.value = "";
    }
    setAttribute(name, value) {
      this.attributes[name] = String(value);
      if (name === "value") this.value = String(value);
    }
    getAttribute(name) {
      return this.attributes[name] ?? null;
    }
    appendChild(child) {
      this.children.push(child);
      return child;
    }
    replaceChildren(...children) {
      this.children = children;
    }
    addEventListener(type, listener) {
      (this.listeners[type] ??= []).push(listener);
    }
    fire(type) {
      for (const listener of this.listeners[type] ?? []) listener({ currentTarget: this });
    }
    find(predicate) {
      if (predicate(this)) return this;
      for (const child of this.children) {
        const found = child.find?.(predicate);
        if (found) return found;
      }
      return null;
    }
  }
  const head = new FakeElement("head");
  return {
    FakeElement,
    document: {
      head,
      createElement: (tagName) => new FakeElement(tagName),
      getElementById: (id) => head.children.find((child) => child.id === id) ?? null,
    },
  };
}

// Fake per-window desktop HTTP fetch service: answers like the patched main
// route (`{response}` on success, a fetch-response error envelope on failure)
// and counts released reply handles.
function fakeHttpFetch(host) {
  const requests = [];
  const released = { count: 0 };
  const cancelled = [];
  const disposable = (value) => Object.assign(value, { [Symbol.dispose]: () => { released.count += 1; } });
  const service = {
    fetch(requestId, request) {
      assert.equal(request.url, "vscode://codex/linux-read-aloud");
      assert.equal(request.method, "POST");
      const body = JSON.parse(request.body);
      requests.push(body);
      return disposable(Promise.resolve()
        .then(() => host(body))
        .then(
          (value) => disposable({ response: Response.json(value ?? null) }),
          (error) => disposable({ type: "fetch-response", responseType: "error", requestId, status: 500, error: error.message }),
        ));
    },
    cancel: async (requestId) => { cancelled.push(requestId); },
  };
  return { service, requests, released, cancelled };
}

function createSettingsRuntime(host) {
  const { FakeElement, document } = fakeDocument();
  const listeners = {};
  const http = fakeHttpFetch(host);
  const requests = http.requests;
  const window = {
    addEventListener: (type, listener) => (listeners[type] ??= []).push(listener),
    dispatchEvent() {},
    electronBridge: { sendMessageFromView: async () => {} },
  };
  class CustomEvent {
    constructor(type, options) {
      this.type = type;
      this.detail = options?.detail;
    }
  }
  const globals = { codexLinuxReadAloudServices: { appServices: { httpFetch: http.service } } };
  new Function("window", "document", "globalThis", "CustomEvent", "setTimeout", "clearTimeout", applyIndexRuntimePatch(""))(
    window, document, globals, CustomEvent, () => 0, () => {},
  );
  const root = new FakeElement("div");
  const controller = globals.codexLinuxReadAloudMountSettings(root);
  assert.equal(globals.codexLinuxReadAloudMountSettings(root), undefined);
  return {
    controller,
    http,
    requests,
    toggle: root.find((node) => node.attributes.role === "switch"),
    range: root.find((node) => node.attributes.type === "range"),
    error: root.find((node) => node.className === "codex-linux-read-aloud-settings-error"),
    setupControls: root.find((node) => node.children.some((child) => child.textContent === "Choose folder")),
  };
}

function settingsHost({ enabled = false, speed = 1.05, failRead = null } = {}) {
  const writes = [];
  const host = (body) => {
    if (body.action === "get-setting") {
      if (body.key === failRead) throw new Error(`cannot read ${body.key}`);
      return { value: body.key === "codex-linux-read-aloud-enabled" ? enabled : speed };
    }
    assert.equal(body.action, "set-setting");
    const request = deferred();
    writes.push({ ...body, request });
    return request.promise;
  };
  return { host, writes };
}

function loadHostRuntime(services, timers = { setTimeout: () => 0, clearTimeout() {} }) {
  const globals = { codexLinuxReadAloudServices: services };
  const window = { addEventListener() {}, dispatchEvent() {}, electronBridge: { sendMessageFromView: async () => {} } };
  class CustomEvent {}
  new Function("window", "document", "globalThis", "CustomEvent", "setTimeout", "clearTimeout", applyIndexRuntimePatch(""))(
    window, fakeDocument().document, globals, CustomEvent, timers.setTimeout, timers.clearTimeout,
  );
  return globals;
}

test("runtime host requests use the desktop HTTP fetch service and release reply handles", async () => {
  const http = fakeHttpFetch((body) => {
    if (body.key === "codex-linux-read-aloud-kokoro-model") throw new Error("Unsupported read aloud setting");
    return { value: true };
  });
  const runtime = loadHostRuntime({ appServices: { httpFetch: http.service } });
  assert.equal(await runtime.codexLinuxReadAloudGetSetting("codex-linux-read-aloud-enabled"), true);
  await assert.rejects(runtime.codexLinuxReadAloudGetSetting("codex-linux-read-aloud-kokoro-model"), /Unsupported read aloud setting/);
  await settlePromises();
  assert.deepEqual(http.requests, [
    { action: "get-setting", key: "codex-linux-read-aloud-enabled" },
    { action: "get-setting", key: "codex-linux-read-aloud-kokoro-model" },
  ]);
  // Each request releases its reply and its call handle.
  assert.equal(http.released.count, 4);

  const missing = loadHostRuntime(undefined);
  await assert.rejects(missing.codexLinuxReadAloudGetSetting("codex-linux-read-aloud-enabled"), /HTTP fetch service is unavailable/);

  let fire;
  const pending = { fetch: () => new Promise(() => {}), cancel: async (requestId) => cancelled.push(requestId) };
  const cancelled = [];
  const stalled = loadHostRuntime({ appServices: { httpFetch: pending } }, { setTimeout: (callback) => { fire = callback; return 1; }, clearTimeout() {} });
  const request = stalled.codexLinuxReadAloudGetSetting("codex-linux-read-aloud-enabled");
  fire();
  await assert.rejects(request, /timeout/);
  assert.equal(cancelled.length, 1);
  assert.match(cancelled[0], /^codex-linux-read-aloud-/);
});

test("runtime settings section loads stored values and writes explicit settings", async () => {
  const { host, writes } = settingsHost({ enabled: false, speed: 1.2 });
  const settings = createSettingsRuntime(host);
  assert.equal(settings.toggle.disabled, true);
  await settings.controller.load;
  assert.deepEqual(settings.requests, [
    { action: "get-setting", key: "codex-linux-read-aloud-enabled" },
    { action: "get-setting", key: "codex-linux-read-aloud-kokoro-speed" },
  ]);
  assert.equal(settings.toggle.getAttribute("aria-checked"), "false");
  assert.equal(settings.toggle.disabled, false);
  assert.equal(settings.setupControls.hidden, true);
  assert.equal(settings.range.value, "1.2");

  settings.toggle.fire("click");
  assert.equal(settings.toggle.getAttribute("aria-checked"), "true");
  assert.equal(settings.setupControls.hidden, false);
  await settlePromises();
  assert.deepEqual(writes.map(({ action, key, value }) => [action, key, value]), [
    ["set-setting", "codex-linux-read-aloud-enabled", true],
  ]);
  writes[0].request.resolve({ success: true, value: true });
  await settlePromises();
  assert.equal(settings.error.hidden, true);

  settings.range.value = "2";
  settings.range.fire("change");
  await settlePromises();
  assert.deepEqual(writes.slice(1).map(({ key, value }) => [key, value]), [["codex-linux-read-aloud-kokoro-speed", 1.4]]);
});

test("runtime settings section keeps successful independent reads", async () => {
  const { host } = settingsHost({ enabled: true, speed: 0.8, failRead: "codex-linux-read-aloud-enabled" });
  const settings = createSettingsRuntime(host);
  await settings.controller.load;
  assert.equal(settings.toggle.getAttribute("aria-checked"), "false");
  assert.equal(settings.controller.state.speed, 0.8);
  assert.equal(settings.error.hidden, false);
  assert.match(settings.error.textContent, /cannot read codex-linux-read-aloud-enabled/);
});

test("runtime settings section rolls failed writes back to the last confirmed value", async () => {
  const { host, writes } = settingsHost({ enabled: false });
  const settings = createSettingsRuntime(host);
  await settings.controller.load;
  settings.toggle.fire("click");
  await settlePromises();
  writes[0].request.resolve({ success: true, value: true });
  await settlePromises();
  settings.toggle.fire("click");
  await settlePromises();
  writes[1].request.reject(new Error("disk full"));
  await settlePromises();
  await settlePromises();
  assert.equal(settings.toggle.getAttribute("aria-checked"), "true");
  assert.match(settings.error.textContent, /disk full/);
  assert.equal(settings.error.hidden, false);
});

test("runtime settings section ignores superseded write failures", async () => {
  const { host, writes } = settingsHost({ speed: 1.05 });
  const settings = createSettingsRuntime(host);
  await settings.controller.load;
  const first = settings.controller.write("speed", 0.9);
  const second = settings.controller.write("speed", 1.3);
  await settlePromises();
  writes[0].request.reject(new Error("stale failure"));
  await settlePromises();
  writes[1].request.resolve({ success: true, value: 1.3 });
  await Promise.all([first, second]);
  assert.equal(settings.controller.state.speed, 1.3);
  assert.equal(settings.error.hidden, true);
  assert.deepEqual(writes.map(({ value }) => value), [0.9, 1.3]);
});

test("runtime settings section treats an unsuccessful host answer as a failed write", async () => {
  const { host, writes } = settingsHost({ enabled: false });
  const settings = createSettingsRuntime(host);
  await settings.controller.load;
  const write = settings.controller.write("enabled", true);
  await settlePromises();
  writes[0].request.resolve({ success: false });
  await write;
  assert.equal(settings.controller.state.enabled, false);
  assert.match(settings.error.textContent, /Could not save setting/);
});

test(
  "every read aloud contract resolves uniquely in the signed official app",
  { skip: process.env.CODEX_SIGNED_EXTRACTED_APP == null },
  () => {
    const root = process.env.CODEX_SIGNED_EXTRACTED_APP;
    const { findMainProcessChunks, findWebviewAssetsContaining } = require("../../scripts/patches/lib/assets.js");
    const { buildDir, chunks } = findMainProcessChunks(root);
    const routed = [];
    for (const chunk of chunks) {
      const source = fs.readFileSync(path.join(buildDir, chunk), "utf8");
      const { result } = captureWarnings(() => applyMainBundlePatch(source));
      if (result === source) continue;
      routed.push(chunk);
      assert.equal(applyMainBundlePatch(result), result);
      new Function("exports", "require", "module", result);
    }
    assert.equal(routed.length, 1);

    const assetsDir = path.join(root, "webview", "assets");
    for (const descriptor of featurePatches.filter((patch) => patch.phase === "webview-asset")) {
      const candidates = findWebviewAssetsContaining(root, descriptor.assetNeedles);
      const targets = descriptor.assetMatch == null
        ? candidates
        : candidates.filter((name) => descriptor.assetMatch(fs.readFileSync(path.join(assetsDir, name), "utf8"), name));
      assert.ok(targets.length >= 1, descriptor.id);
      if (descriptor.assetMatch != null) assert.equal(targets.length, 1, descriptor.id);
      for (const name of targets) {
        const source = fs.readFileSync(path.join(assetsDir, name), "utf8");
        const { result, warnings } = captureWarnings(() => descriptor.apply(source));
        assert.deepEqual(warnings, [], `${descriptor.id} ${name}`);
        assert.notEqual(result, source, `${descriptor.id} ${name}`);
        assert.equal(descriptor.apply(result), result, `${descriptor.id} ${name}`);
      }
    }
  },
);
