#!/usr/bin/env bash

# Probe before Electron starts so compositor IPC never delays a recording gesture.
supported=0
if [ -n "${WAYLAND_DISPLAY:-}" ] && [ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ] &&
   command -v hyprctl >/dev/null 2>&1 && command -v timeout >/dev/null 2>&1; then
    result="$(timeout 0.4s hyprctl repl '
        if type(hl.version) ~= "function" or type(hl.window_rule) ~= "function" then return end
        local major, minor = hl.version():match("^(%d+)%.(%d+)")
        if not major or (tonumber(major) == 0 and tonumber(minor) < 57) then return end
        local monitor = hl.get_monitor_at_cursor()
        if monitor and monitor.reserved then print("codex-dictation-window-rules") end
    ' 2>/dev/null)" &&
    [ "$result" = "codex-dictation-window-rules" ] && supported=1
fi
printf 'env CODEX_LINUX_DICTATION_HYPRLAND=%s\n' "$supported"
