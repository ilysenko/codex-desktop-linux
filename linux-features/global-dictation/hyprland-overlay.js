"use strict";

const { literal } = require("../../scripts/patches/lib/global-shortcuts-portal.js");

const IDENT = "[A-Za-z_$][\\w$]*";
const OVERLAY_TITLE = "ChatGPT Community Dictation Overlay";
const OVERLAY_METHOD = "codexLinuxDictationPrepareHyprlandOverlay";
const OVERLAY_WINDOW = new RegExp(
  `(?<create>async createWindow\\(\\)\\{try\\{)(?<creation>let ${IDENT}=await this\\.windowManager\\.createWindow\\(\\{title:${literal("Dictation")},\\.\\.\\.(?<bounds>${IDENT}),)` +
    `(?=appearance:${literal("globalDictation")},appServerEvents:${literal("status-only")},show:!1,)` +
    `(?<initialization>[\\s\\S]{0,2200}?)(?<wait>async waitForRenderer\\((?<window>${IDENT})\\)\\{)` +
    `(?=this\\.rendererReadyWebContentsId!==\\k<window>\\.webContents\\.id&&await this\\.rendererReadyPromise)`,
  "gu",
);

function codexLinuxDictationUsesHyprland() {
  return process.platform === "linux" && Boolean(
    process.env.WAYLAND_DISPLAY && process.env.HYPRLAND_INSTANCE_SIGNATURE &&
      require("electron").app.commandLine.getSwitchValue("ozone-platform") === "wayland",
  );
}

function codexLinuxDictationPrepareHyprlandOverlay(title, bounds) {
  const appClass = require("electron").app.commandLine.getSwitchValue("class") ||
    process.env.CODEX_LINUX_APP_ID || "codex-desktop";
  if (!/^[A-Za-z0-9_.-]+$/.test(appClass)) return;
  const classPattern = appClass.replaceAll(".", "[.]");
  const script = `
    if type(hl.version) ~= "function" then return end
    local major, minor = hl.version():match("^(%d+)%.(%d+)")
    if not major or tonumber(major) == 0 and tonumber(minor) < 57 then return end
    local monitor = hl.get_monitor_at_cursor()
    local reserved = monitor and monitor.reserved
    if not reserved then return end
    local offset = (reserved.left - reserved.right) / 2
    local margin = 16 + reserved.bottom
    hl.window_rule({
      name = ${JSON.stringify(`${appClass}-global-dictation-overlay`)},
      match = {
        class = ${JSON.stringify(classPattern)},
        initial_title = ${JSON.stringify(title)},
        xwayland = false,
      },
      monitor = monitor.name .. " silent",
      float = true,
      move = {"(monitor_w-window_w)/2+(" .. offset .. ")", "monitor_h-window_h-" .. margin},
      no_blur = true,
      no_shadow = true,
      border_size = 0,
    })

    -- If recording opened the window first, apply the same position to it now.
    for _, window in ipairs(hl.get_windows()) do
      if window.pid == ${process.pid} and window.class == ${JSON.stringify(appClass)} and
          window.initial_title == ${JSON.stringify(title)} and not window.xwayland then
        local selector = "address:" .. window.address
        if not window.floating then
          hl.dispatch(hl.dsp.window.float({window = selector, action = "set"}))
          hl.dispatch(hl.dsp.window.resize({window = selector, x = ${bounds.width}, y = ${bounds.height}}))
        end
        local width, height = monitor.width, monitor.height
        if monitor.transform % 2 == 1 then width, height = height, width end
        if window.monitor and window.monitor.name ~= monitor.name then
          hl.dispatch(hl.dsp.window.move({window = selector, monitor = monitor.name, follow = false}))
        end
        hl.dispatch(hl.dsp.window.move({
          window = selector,
          x = math.floor(monitor.position.x + (width / monitor.scale - window.size.x) / 2 + offset + 0.5),
          y = math.floor(monitor.position.y + height / monitor.scale - window.size.y - margin + 0.5),
        }))
      end
    end`;
  try {
    const { execFile } = require("node:child_process");
    // The gesture must continue even while the compositor is busy.
    execFile("hyprctl", ["eval", script], { timeout: 400, maxBuffer: 32 * 1024 }, () => {});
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

  const [{ index, 0: original, groups: { create, creation, bounds, initialization, wait } }] = matches;
  const title = JSON.stringify(OVERLAY_TITLE);
  const methods = [codexLinuxDictationUsesHyprland, codexLinuxDictationPrepareHyprlandOverlay]
    .map((method) => method.toString().replace(/\bfunction /, ""))
    .join("\n");
  const prepare = `if(this.codexLinuxDictationUsesHyprland())this.${OVERLAY_METHOD}(${title},${bounds});`;
  const patched = `${create}${prepare}${creation}...(this.codexLinuxDictationUsesHyprland()?{title:${title},lockTitle:!0}:{}),` +
    `${initialization}${methods}\n${wait}${prepare}`;
  return source.slice(0, index) + patched + source.slice(index + original.length);
}

module.exports = { applyHyprlandOverlayPatch };
