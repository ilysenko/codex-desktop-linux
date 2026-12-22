"use strict";

const PATCH_MARKER = "codex-linux-global-dictation-v3";
const { webviewAssetPatch } = require("../../scripts/patches/descriptor.js");
const { applyHyprlandOverlayPatch } = require("./hyprland-overlay.js");
const {
  insertBeforeRegistration,
  installPortalBackend,
  literal,
  platformIs,
  registrationContract,
  replaceInRegistrationModule,
} = require("../../scripts/patches/lib/global-shortcuts-portal.js");
const IDENT = "[A-Za-z_$][\\w$]*";

const DICTATION_SCOPE_NEEDLES = [
  ".data?.platform;return\"linux\"===",
  "dictation.composer",
  "dictation.chatgpt",
  "dictation.global",
  "os-global",
];
const DICTATION_SETTINGS_PATCH_MARKER = "codex-linux-global-dictation-settings-v1";
const DICTATION_SCOPE_SELECTOR = new RegExp(
  `return${literal("linux")}===(?<platform>${IDENT})\\?` +
    `(?<get>${IDENT})\\((?<capability>${IDENT}\\.${IDENT}),\\{name:${literal("dictation.composer")}\\}\\)\\.isCapable\\|\\|` +
    `\\k<get>\\(\\k<capability>,\\{name:${literal("dictation.chatgpt")}\\}\\)\\.isCapable\\?${literal("app")}:null:` +
    `${IDENT}\\.${IDENT}\\(\\k<platform>,${literal("darwin")},${literal("win32")}\\)&&` +
    `(?<globalCapability>\\k<get>\\(\\k<capability>,\\{name:${literal("dictation.global")}\\}\\)\\.isCapable)\\?${literal("os-global")}:null`,
  "gu",
);

function matchesLinuxGlobalDictationSettingsContract(source) {
  return [...source.matchAll(DICTATION_SCOPE_SELECTOR)].length === 1;
}

function applyLinuxGlobalDictationSettingsPatch(source) {
  const matches = [...source.matchAll(DICTATION_SCOPE_SELECTOR)];
  const markerCount = source.split(DICTATION_SETTINGS_PATCH_MARKER).length - 1;
  if (markerCount > 1 || (markerCount === 1 && matches.length > 0)) {
    throw new Error("Ambiguous patched dictation shortcut scope selector");
  }
  if (markerCount === 1) return source;
  if (matches.length > 1) {
    throw new Error("Ambiguous dictation shortcut scope selector");
  }
  if (matches.length === 0) return source;

  const { index, groups: { platform, globalCapability } } = matches[0];
  // Keep the upstream in-app fallback when the global service is unavailable.
  return source.slice(0, index) +
    `return"linux"===${platform}/*${DICTATION_SETTINGS_PATCH_MARKER}*/&&${globalCapability}?"os-global":` +
    source.slice(index + "return".length);
}

function applyLinuxGlobalDictationSettingsAssetPatch(source) {
  const matches = [...source.matchAll(DICTATION_SCOPE_SELECTOR)];
  const markerCount = source.split(DICTATION_SETTINGS_PATCH_MARKER).length - 1;
  if (markerCount === 1 && matches.length === 0) return source;
  if (matches.length !== 1 || markerCount !== 0) {
    throw new Error(
      `Expected exactly one dictation shortcut scope selector in matched asset; found ${matches.length}`,
    );
  }
  return applyLinuxGlobalDictationSettingsPatch(source);
}

function warn(message) {
  console.warn(`WARN: ${message} - skipping Linux global dictation patch`);
}

function escapeRegexLiteral(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function codexLinuxGlobalDictationReleaseWatcher(accelerator, onReleased) {
  const helperPath = codexLinuxGlobalShortcutsNativePath("global-dictation-release-monitor");
  if (helperPath == null) return null;
  const child = require("node:child_process").spawn(helperPath, ["--accelerator", accelerator], {
    stdio: "ignore",
    windowsHide: true,
  });
  let finished = false;
  const finish = (error) => {
    if (finished) return;
    finished = true;
    if (error != null) {
      console.warn("[linux-global-dictation] Hotkey release watcher failed", error);
    }
    onReleased();
  };
  child.once("error", finish);
  child.once("exit", () => finish());
  return {
    get isActive() {
      return !finished;
    },
    dispose: () => {
      finished = true;
      child.kill();
    },
  };
}

function codexLinuxGlobalDictationPasteX11() {
  return new Promise((resolve, reject) => {
    try {
      require("node:child_process").execFile(
        "xdotool",
        ["key", "--clearmodifiers", "ctrl+v"],
        { windowsHide: true },
        (error) => (error ? reject(error) : resolve()),
      );
    } catch (error) {
      reject(error);
    }
  });
}

function helperSource() {
  return [
    `var codexLinuxGlobalDictationPatch=${JSON.stringify(PATCH_MARKER)};`,
    codexLinuxGlobalDictationReleaseWatcher,
    codexLinuxGlobalDictationPasteX11,
  ].map(String).join("");
}

const UNSUPPORTED_RELEASE_WATCHING = "Global dictation hotkey release watching is not supported.";
const UNSUPPORTED_PASTE = "Global dictation paste is not supported on this OS.";

// A switch-case label run such as case"win32":case"aix":...case"linux":...
// that ends in the upstream "not supported" throw.
function unsupportedPlatformCases(message) {
  const label = `case(?:"[a-z0-9]+"|\`[a-z0-9]+\`):`;
  return new RegExp(
    `(?<before>(?:${label})*)case${literal("linux")}:(?<after>(?:${label})*)throw Error\\(${literal(message)}\\)`,
    "u",
  );
}

// Hold-to-talk ("primary") and toggle ("single-tap") share one gesture
// registration method; both callers must stay the only two gestures.
const GESTURE_COMMANDS = { primary: ["globalDictationHold", "hold"], "single-tap": ["globalDictationSingleTap", "toggle"] };

function gestureRegistration(registerFunction) {
  return new RegExp(
    `(?<header>(?<method>${IDENT})\\((?<accelerator>${IDENT}),(?<ownership>${IDENT}),(?<gesture>${IDENT})\\)\\{return )` +
      `${escapeRegexLiteral(registerFunction)}\\(\\k<accelerator>,\\{(?<callbacks>(?:(?!\\},\\{)[\\s\\S]){0,1200}?` +
      `shortcutGestures\\.press\\(${literal("primary")}===\\k<gesture>&&this\\.hasSharedHotkey\\(\\)\\?${literal("shared")}:\\k<gesture>,[\\s\\S]{0,300}?` +
      `shortcutGestures\\.release\\(\\k<gesture>\\)[\\s\\S]{0,300}?` +
      `shortcutGestures\\.cancelPress\\(\\k<gesture>\\)[\\s\\S]{0,120}?)\\},` +
      `\\{ownership:\\k<ownership>,bareModifierTrigger:${literal("cancellablePress")}\\}\\)`,
    "u",
  );
}

function assertGestureCallers(source, method) {
  const callers = [...source.matchAll(new RegExp(`this\\.${escapeRegexLiteral(method)}\\(${IDENT},${IDENT},(?<gesture>"[^"]*"|\`[^\`]*\`)\\)`, "gu"))]
    .map((match) => match.groups.gesture.slice(1, -1)).sort();
  const expected = Object.keys(GESTURE_COMMANDS).sort();
  const total = source.split(`this.${method}(`).length - 1;
  if (total !== expected.length || JSON.stringify(callers) !== JSON.stringify(expected)) {
    throw new Error(`dictation gesture registration callers drifted: ${callers.join(",") || "none"}`);
  }
}

function normalizeCurrentQuitLifecycle(source) {
  const header = new RegExp(
    `function\\(\\{(?<before>[^{}]{1,500}?)globalDictationLifecycleManager:(?<dictation>${IDENT}),` +
      `(?<after>[^{}]{1,500}?)flushAndDisposeContext:${IDENT},(?<tail>[^{}]{1,500}?)disposables:${IDENT}`,
    "u",
  ).exec(source);
  if (header == null || header.groups.before.includes("hotkeyWindowLifecycleManager:")) return source;
  const call = `globalDictationLifecycleManager:`;
  const callIndex = source.indexOf(call, header.index + header[0].length);
  if (callIndex < 0 || source.indexOf(call, callIndex + call.length) >= 0) return source;
  const disposal = `${header.groups.dictation}.dispose(),Promise.allSettled([`;
  if (source.split(disposal).length !== 3) return source;
  let normalized = source.slice(0, callIndex) +
    `hotkeyWindowLifecycleManager:{dispose(){}},${source.slice(callIndex)}`;
  normalized = normalized.replace(
    `globalDictationLifecycleManager:${header.groups.dictation},`,
    `hotkeyWindowLifecycleManager:codexLinuxNoopHotkeyLifecycle,globalDictationLifecycleManager:${header.groups.dictation},`,
  );
  return normalized.replaceAll(
    disposal,
    `codexLinuxNoopHotkeyLifecycle.dispose(),${disposal}`,
  );
}

function normalizeCurrentCaptureOwner(source) {
  const pattern = new RegExp(
    `beginCapture\\(\\)\\{if\\(this\\.origin\\.isDestroyed\\(\\)\\)return null;let (${IDENT})=this\\.getFocusedOwnerWindow\\(\\);` +
      `return null==\\1\\?null:new (${IDENT})\\(this\\.origin,\\1\\)\\}` +
      `(?=getFocusedOwnerWindow\\(\\)\\{let ${IDENT}=(${IDENT})\\.BrowserWindow\\.getFocusedWindow\\(\\);)`,
    "u",
  );
  const match = pattern.exec(source);
  if (match == null) return source;
  if (pattern.exec(source.slice(match.index + match[0].length)) != null) return source;
  const replacement = `beginCapture(){if(this.origin.isDestroyed())return null;let ${match[1]}=${match[3]}.BrowserWindow.fromWebContents(this.origin);` +
    `return null!=${match[1]}&&${match[1]}.isFocused()?new ${match[2]}(this.origin,${match[1]}):null}`;
  return source.slice(0, match.index) + replacement + source.slice(match.index + match[0].length);
}

// Current upstream centralizes platform support in a tiny resolver whose
// unsupported values map to null.  Give Linux its own semantic branch before
// extending the two switches below; the map and resolver must be unique.
function normalizeCurrentPlatformResolver(source) {
  const map = new RegExp(
    `let (?<map>${IDENT})=\\{(?=[^{}]{0,500}?darwin:${literal("darwin")})(?=[^{}]{0,500}?win32:${literal("win32")})` +
      `(?<before>[^{}]{0,500}?)linux:null(?<after>[^{}]{0,500}?)\\};` +
      `function (?<resolver>${IDENT})\\(\\)\\{return \\k<map>\\[process\\.platform\\]\\}`,
    "u",
  );
  const matches = [...source.matchAll(new RegExp(map.source, "gu"))];
  if (matches.length === 0) return { source, resolver: null };
  if (matches.length !== 1) throw new Error(`global dictation platform resolver matched ${matches.length} times`);
  const match = matches[0];
  return {
    source: source.slice(0, match.index) + match[0].replace("linux:null", 'linux:"linux"') +
      source.slice(match.index + match[0].length),
    resolver: match.groups.resolver,
  };
}

function applyLinuxGlobalDictationMainProcessPatch(source) {
  if (source.includes(PATCH_MARKER)) {
    return source;
  }
  if (!source.includes(UNSUPPORTED_RELEASE_WATCHING)) {
    warn("release watcher sentinel was not found");
    return source;
  }

  try {
    const { name: registerFunction, bareModifier: bareModifierTestFunction } = registrationContract(source);
    const normalizedPlatform = normalizeCurrentPlatformResolver(source);
    let patched = insertBeforeRegistration(normalizedPlatform.source, helperSource());
    const replace = (pattern, replacement, description) => {
      patched = replaceInRegistrationModule(patched, pattern, replacement, description);
    };

    replace(
      new RegExp(
        `function (${IDENT})\\((${IDENT})\\)\\{(?=[\\s\\S]{0,160}?if\\(${platformIs("win32")}&&${IDENT}\\(\\2\\)\\)return[\\s\\S]{0,220}?;let ${IDENT}=${IDENT}\\(\\2,process\\.platform,\\{allowUnmodified:!0\\}\\))`,
        "u",
      ),
      (_original, functionName, accelerator) =>
        `function ${functionName}(${accelerator}){if("linux"===process.platform&&${bareModifierTestFunction}(${accelerator}))return"Modifier-only shortcuts are not supported for global dictation on Linux.";`,
      "Linux modifier-only validation",
    );

    if (normalizedPlatform.resolver == null) {
      replace(
        new RegExp(
          `(?<header>function ${IDENT}\\((?<accelerator>${IDENT}),(?<onReleased>${IDENT})\\)\\{switch\\(process\\.platform\\)\\{case${literal("darwin")}:[\\s\\S]{0,1500}?)` +
            unsupportedPlatformCases(UNSUPPORTED_RELEASE_WATCHING).source,
          "u",
        ),
        (...args) => {
          const { header, accelerator, onReleased, before, after } = args.at(-1);
          return `${header}case"linux":{let n=codexLinuxGlobalDictationReleaseWatcher(${accelerator},${onReleased});if(null==n)throw Error(${JSON.stringify(UNSUPPORTED_RELEASE_WATCHING)});return n}${before}${after}throw Error(${JSON.stringify(UNSUPPORTED_RELEASE_WATCHING)})`;
        },
        "Linux release watcher platform branch",
      );
    } else {
      replace(
        new RegExp(
          `(?<header>function ${IDENT}\\((?<accelerator>${IDENT}),(?<onReleased>${IDENT}),${IDENT}\\)\\{` +
            `switch\\(${escapeRegexLiteral(normalizedPlatform.resolver)}\\(\\)\\)\\{case${literal("darwin")}:[\\s\\S]{0,1800}?)` +
            `case${literal("win32")}:case null:throw Error\\(${literal(UNSUPPORTED_RELEASE_WATCHING)}\\)`,
          "u",
        ),
        (...args) => {
          const { header, accelerator, onReleased } = args.at(-1);
          return `${header}case"linux":{let n=codexLinuxGlobalDictationReleaseWatcher(${accelerator},${onReleased});if(null==n)throw Error(${JSON.stringify(UNSUPPORTED_RELEASE_WATCHING)});return n}case"win32":case null:throw Error(${JSON.stringify(UNSUPPORTED_RELEASE_WATCHING)})`;
        },
        "Linux release watcher platform branch",
      );
    }

    replace(
      new RegExp(`function (${IDENT})\\(\\)\\{return ?${platformIs("darwin")}\\|\\|${platformIs("win32")}\\}`, "u"),
      (original) => `${original.slice(0, -1)}||"linux"===process.platform}`,
      "global dictation platform capability",
    );

    if (normalizedPlatform.resolver == null) {
      replace(
        unsupportedPlatformCases(UNSUPPORTED_PASTE),
        (...args) => {
          const { before, after } = args.at(-1);
          return `case"linux":if(codexLinuxGlobalShortcutsUsesWayland()){await codexLinuxGlobalShortcutsPaste();return}await codexLinuxGlobalDictationPasteX11();return;${before}${after}throw Error(${JSON.stringify(UNSUPPORTED_PASTE)})`;
        },
        "Linux global dictation paste branch",
      );
    } else {
      replace(
        new RegExp(
          `(?<header>switch\\((?:${IDENT}\\?\\.${IDENT}\\(\\),)?${escapeRegexLiteral(normalizedPlatform.resolver)}\\(\\)\\)\\{case${literal("darwin")}:[\\s\\S]{0,8000}?case${literal("win32")}:[\\s\\S]{0,2500}?)` +
            `case null:throw Error\\(${literal(UNSUPPORTED_PASTE)}\\)`,
          "u",
        ),
        (...args) => `${args.at(-1).header}case"linux":if(codexLinuxGlobalShortcutsUsesWayland()){await codexLinuxGlobalShortcutsPaste();return}await codexLinuxGlobalDictationPasteX11();return;case null:throw Error(${JSON.stringify(UNSUPPORTED_PASTE)})`,
        "Linux global dictation paste branch",
      );
    }

    const gesture = gestureRegistration(registerFunction).exec(patched);
    if (gesture != null) assertGestureCallers(patched, gesture.groups.method);
    replace(
      gestureRegistration(registerFunction),
      (...args) => {
        const { header, accelerator, callbacks, ownership, gesture: kind } = args.at(-1);
        const commands = (index) => `{${Object.entries(GESTURE_COMMANDS).map(([name, value]) => `${JSON.stringify(name)}:${JSON.stringify(value[index])}`).join(",")}}[${kind}]`;
        return `${header}${registerFunction}(${accelerator},{linuxCommandId:${commands(0)},${callbacks},onUnavailable:n=>{this.handleLinuxHotkeyUnavailable(${commands(1)},n)}},{ownership:${ownership},bareModifierTrigger:"cancellablePress"})`;
      },
      "dictation gesture hotkey registration",
    );

    replace(
      /unregisterHotkey\(\)\{/u,
      'handleLinuxHotkeyUnavailable(e,t){console.warn(`[linux-global-dictation] ${e} hotkey backend became unavailable`,t);if("hold"===e)this.unregisterHotkey();else this.unregisterToggleHotkey()}unregisterHotkey(){',
      "hotkey failure cleanup method",
    );
    return installPortalBackend(normalizeCurrentCaptureOwner(normalizeCurrentQuitLifecycle(patched)));
  } catch (error) {
    warn(error instanceof Error ? error.message : String(error));
    return source;
  }
}

const descriptors = [
  {
    id: "linux-global-dictation-main-process",
    phase: "main-bundle",
    order: 145,
    apply: applyLinuxGlobalDictationMainProcessPatch,
  },
  {
    id: "linux-global-dictation-hyprland-overlay",
    phase: "main-bundle",
    order: 146,
    enforceWhenEnabled: false,
    apply: applyHyprlandOverlayPatch,
  },
  webviewAssetPatch({
    id: "linux-global-dictation-settings",
    phase: "webview-asset",
    order: 20_150,
    ciPolicy: "optional",
    assetNeedles: DICTATION_SCOPE_NEEDLES,
    missingDescription: "dictation shortcut scope bundle",
    skipDescription: "Linux global dictation settings",
    apply: applyLinuxGlobalDictationSettingsAssetPatch,
  }),
];

module.exports = {
  applyLinuxGlobalDictationMainProcessPatch,
  applyLinuxGlobalDictationSettingsPatch,
  descriptors,
  matchesLinuxGlobalDictationSettingsContract,
};
