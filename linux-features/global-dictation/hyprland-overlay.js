"use strict";

const { literal } = require("../../scripts/patches/lib/global-shortcuts-portal.js");

const IDENT = "[A-Za-z_$][\\w$]*";
const OVERLAY_TITLE = "ChatGPT Community Dictation Overlay";
const OVERLAY_METHOD = "codexLinuxDictationPrepareHyprlandOverlay";
const OVERLAY_WINDOW = new RegExp(
  `(?<creation>async createWindow\\(\\)\\{try\\{let ${IDENT}=await this\\.windowManager\\.createWindow\\(\\{title:${literal("Dictation")},\\.\\.\\.${IDENT},)` +
    `(?=appearance:${literal("globalDictation")},appServerEvents:${literal("status-only")},show:!1,)` +
    `(?<initialization>[\\s\\S]{0,2200}?)(?<wait>async waitForRenderer\\((?<window>${IDENT})\\)\\{)` +
    `(?=this\\.rendererReadyWebContentsId!==\\k<window>\\.webContents\\.id&&await this\\.rendererReadyPromise)`,
  "gu",
);

function codexLinuxDictationUsesHyprland() {
  return process.platform === "linux" && Boolean(
    process.env.WAYLAND_DISPLAY && process.env.HYPRLAND_INSTANCE_SIGNATURE,
  );
}

async function codexLinuxDictationPrepareHyprlandOverlay(title) {
  const appClass = process.env.CODEX_LINUX_APP_ID || "codex-desktop";
  if (!/^[A-Za-z0-9_.-]+$/.test(appClass)) return;
  const classPattern = appClass.replaceAll(".", "[.]");
  const script = `
    local monitor = hl.get_monitor_at_cursor()
    local reserved = monitor and monitor.reserved
    local offset = reserved and (reserved.left - reserved.right) / 2 or 0
    local margin = 16 + (reserved and reserved.bottom or 0)
    hl.window_rule({
      name = ${JSON.stringify(`${appClass}-global-dictation-overlay`)},
      match = {
        class = ${JSON.stringify(classPattern)},
        initial_title = ${JSON.stringify(title)},
        xwayland = false,
      },
      monitor = monitor and monitor.name .. " silent" or nil,
      float = true,
      move = {"(monitor_w-window_w)/2+(" .. offset .. ")", "monitor_h-window_h-" .. margin},
      no_blur = true,
      no_shadow = true,
      border_size = 0,
    })`;
  try {
    const { execFile } = require("node:child_process");
    await new Promise((resolve) => {
      execFile("hyprctl", ["eval", script], { timeout: 400, maxBuffer: 32 * 1024 }, () => resolve());
    });
  } catch {
    // A missing or incompatible hyprctl must not prevent recording.
  }
}

function applyHyprlandOverlayPatch(source) {
  if (source.includes(OVERLAY_METHOD)) return source;
  const matches = [...source.matchAll(OVERLAY_WINDOW)];
  if (matches.length > 1) throw new Error("Ambiguous global dictation window lifecycle");
  if (matches.length === 0) {
    console.warn("WARN: Global dictation window lifecycle anchor was not found - skipping Hyprland overlay patch");
    return source;
  }

  const [{ index, 0: original, groups: { creation, initialization, wait } }] = matches;
  const title = JSON.stringify(OVERLAY_TITLE);
  const methods = [codexLinuxDictationUsesHyprland, codexLinuxDictationPrepareHyprlandOverlay]
    .map((method) => method.toString().replace(/\bfunction /, ""))
    .join("\n");
  const patched = `${creation}...(this.codexLinuxDictationUsesHyprland()?{title:${title},lockTitle:!0}:{}),` +
    `${initialization}${methods}\n${wait}` +
    `if(this.codexLinuxDictationUsesHyprland())await this.${OVERLAY_METHOD}(${title});`;
  return source.slice(0, index) + patched + source.slice(index + original.length);
}

module.exports = { applyHyprlandOverlayPatch };
