"use strict";

const { literal } = require("../../scripts/patches/lib/global-shortcuts-portal.js");

const IDENT = "[A-Za-z_$][\\w$]*";
const OVERLAY_TITLE = "ChatGPT Community Dictation Overlay";
const OVERLAY_METHOD = "codexLinuxDictationPrepareHyprlandOverlay";
// The recorder places its hidden overlay through positionWindow before every
// show; createWindow spreads the same bounds constant into the window options.
const OVERLAY_WINDOW = new RegExp(
  `(?<position>positionWindow\\((?<window>${IDENT})\\)\\{)` +
    `(?=let ${IDENT}=${IDENT}\\.screen\\.getDisplayNearestPoint\\(${IDENT}\\.screen\\.getCursorScreenPoint\\(\\)\\)\\.workArea;\\k<window>\\.setBounds\\(\\{\\.\\.\\.(?<bounds>${IDENT}),)` +
    `(?<between>[\\s\\S]{0,600}?)` +
    `(?<creation>async createWindow\\(\\)\\{try\\{let ${IDENT}=await this\\.windowManager\\.createWindow\\(\\{title:${literal("Dictation")},\\.\\.\\.\\k<bounds>,)` +
    `(?=appearance:${literal("globalDictation")},appServerEvents:${literal("status-only")},show:!1,)`,
  "gu",
);

function codexLinuxDictationUsesHyprland() {
  return process.platform === "linux" && Boolean(
    process.env.CODEX_LINUX_DICTATION_HYPRLAND === "1" &&
      require("electron").app.commandLine.getSwitchValue("ozone-platform") === "wayland",
  );
}

function codexLinuxDictationPrepareHyprlandOverlay(title, bounds) {
  const appClass = require("electron").app.commandLine.getSwitchValue("class") ||
    process.env.CODEX_LINUX_APP_ID || "codex-desktop";
  if (!/^[A-Za-z0-9_.-]+$/.test(appClass)) return;
  const classPattern = appClass.replaceAll(".", "[.]");
  const script = `
    local monitor = hl.get_monitor_at_cursor()
    local reserved = monitor and monitor.reserved
    if not reserved then return end
    local workspace = hl.get_active_special_workspace(monitor) or hl.get_active_workspace(monitor)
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
      group = "barred deny",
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
        if window.group then
          window.group:remove(window)
        end
        if window.group then return end
        if not window.floating then
          hl.dispatch(hl.dsp.window.float({window = selector, action = "set"}))
          hl.dispatch(hl.dsp.window.resize({window = selector, x = ${bounds.width}, y = ${bounds.height}}))
        end
        if workspace and (not window.workspace or window.workspace.id ~= workspace.id) then
          local move = hl.dsp.window.move({window = selector, workspace = workspace, follow = false})
          local group_on_move = hl.get_config("group.group_on_movetoworkspace")
          if group_on_move then
            -- Hyprland can group even a floating window on a workspace move.
            -- Restore the user's setting in this same compositor call, even if the move errors.
            hl.config({group = {group_on_movetoworkspace = false}})
            local ok, err = pcall(hl.dispatch, move)
            hl.config({group = {group_on_movetoworkspace = group_on_move}})
            if not ok then error(err) end
          else
            hl.dispatch(move)
          end
        end
        local current = window.monitor
        if not current or not current.reserved then return end
        local width, height = current.width, current.height
        if current.transform % 2 == 1 then width, height = height, width end
        local edges = current.reserved
        hl.dispatch(hl.dsp.window.move({
          window = selector,
          x = math.floor(current.position.x + (width / current.scale - window.size.x + edges.left - edges.right) / 2 + 0.5),
          y = math.floor(current.position.y + height / current.scale - window.size.y - 16 - edges.bottom + 0.5),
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

  const [{ index, 0: original, groups: { position, bounds, between, creation } }] = matches;
  const title = JSON.stringify(OVERLAY_TITLE);
  const methods = [codexLinuxDictationUsesHyprland, codexLinuxDictationPrepareHyprlandOverlay]
    .map((method) => method.toString().replace(/\bfunction /, ""))
    .join("\n");
  // Placement runs while the window is still hidden, including right after creation.
  const prepare = `if(this.codexLinuxDictationUsesHyprland())this.${OVERLAY_METHOD}(${title},${bounds});`;
  const patched = `${methods}\n${position}${prepare}${between}${creation}` +
    `...(this.codexLinuxDictationUsesHyprland()?{title:${title},lockTitle:!0}:{}),`;
  return source.slice(0, index) + patched + source.slice(index + original.length);
}

module.exports = { applyHyprlandOverlayPatch };
