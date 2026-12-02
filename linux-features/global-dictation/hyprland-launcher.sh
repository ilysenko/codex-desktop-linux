#!/usr/bin/env bash

# Install the static window rule before Electron can map the recorder.
app_class="${CODEX_LINUX_APP_ID:-codex-desktop}"
for arg in "$@"; do
    case "$arg" in
        --class=*) app_class="${arg#--class=}" ;;
        --) break ;;
    esac
done
supported=0
if [[ "$app_class" =~ ^[A-Za-z0-9_.-]+$ ]] &&
   [ -n "${WAYLAND_DISPLAY:-}" ] && [ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ] &&
   command -v hyprctl >/dev/null 2>&1 && command -v timeout >/dev/null 2>&1; then
    class_pattern="${app_class//./[.]}"
    rule=$(cat <<LUA
        if type(hl.version) ~= "function" or type(hl.window_rule) ~= "function" then return end
        local major, minor = hl.version():match("^(%d+)%.(%d+)")
        if not major or (tonumber(major) == 0 and tonumber(minor) < 57) then return end
        local monitor = hl.get_monitor_at_cursor()
        if not monitor or not monitor.reserved then return end
        hl.window_rule({
          name = "$app_class-global-dictation-overlay",
          match = {class = "$class_pattern", initial_title = "ChatGPT Community Dictation Overlay", xwayland = false},
          float = true,
          group = "barred deny",
          no_blur = true,
          no_shadow = true,
          border_size = 0,
        })
        print("codex-dictation-window-rules")
LUA
    )
    result="$(timeout 0.4s hyprctl repl "$rule" 2>/dev/null)" &&
    [ "$result" = "codex-dictation-window-rules" ] && supported=1
fi
printf 'env CODEX_LINUX_DICTATION_HYPRLAND=%s\n' "$supported"
