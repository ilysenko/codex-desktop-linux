# Linux Computer Use

Linux Computer Use is an opt-in UI surface backed by a native Rust MCP backend,
`codex-computer-use-linux`. The official Linux package is the baseline, and the
community integration is disabled until the `computer-use-linux` feature is
explicitly enabled. Enabling it stages the Linux backend/plugin and the
feature-owned UI descriptors; none of them are default core patches.

In Settings → Computer use, **Any App**
controls native access independently of browser access. Use that row to install
or enable native access on a fresh profile.

The backend's capabilities are listed below. The in-app API exposes a subset;
see [supported operations](../linux-features/computer-use-linux/README.md#supported-operations)
for its limitations.

It supports:

- app listing and accessibility trees through AT-SPI
- screenshots through pixelflux when configured, then GNOME Shell DBus, the
  Codex GNOME Shell extension, XDG Desktop Portal, native X11 or
  `gnome-screenshot`, and through `grim` in Hyprland background mode
- window listing and focusing on GNOME, KWin/Plasma 5 and 6, Hyprland, Niri,
  Umbriel, COSMIC, i3 and Sway, labwc with Selkies IPC, other wlroots compositors through
  wlr-foreign-toplevel-management, and generic X11/EWMH window managers; GNOME
  extension and X11 windows can also be moved and resized (on X11, the size is
  the client area and decorations add to it)
- keyboard, text, click, scroll, and drag input through pixelflux when
  configured, `/dev/uinput`, the XDG RemoteDesktop portal, `xdotool` on X11,
  `wtype`, KDE clipboard paste, or `ydotool`
- pointer-direction feedback for the built-in V2 pet after successful click,
  scroll, and drag actions

The in-app adapter returns a compact accessibility projection and suppresses an
unchanged compact projection on repeated reads. Use `disableDiffing: true` for a
fresh compact tree, or `compact: false` for complete backend metadata.
`maxNodes`/`maxDepth` bound accessibility traversal; screenshot calls accept
`maxWidth`, `maxHeight`, `maxBytes`, `scale`, `format`, and `quality`. Screenshot
methods already emit the image and should not be emitted a second time.

X11 xdotool text dispatch warns that non-US XKB layouts (reported with Brazilian `br`/ABNT2) or changing keymap state can silently substitute symbols even with `ok: true`. The backend monitors XKB layout replacements, persistent mapping/group changes, keyboard grabs, and focus transitions across each dispatch. A detected change returns an error after text may already have been sent; input is never replayed. If monitoring cannot start, dispatch still proceeds with an explicit warning that layout and interception detection are unavailable. These guards do not prove field contents or detect every stable-map loss. Inspect the actual text before pressing Enter, submitting it, or treating it as delivered. Use `include_tree: true` when AT-SPI exposes the text, or `screenshot_after: true`; neither automatically compares the field with the request. Do not retry blindly.

PointerRoot focus cannot be monitored because pointer motion can redirect
keyboard input without a focus event. It follows the same single-dispatch path
with an explicit monitoring warning. A no-fixed-focus session can still dispatch
without that PointerRoot warning.

The embedded backend tracks Computer Use 0.7.78. `click`, `scroll`, `press_key` and `type_text` with a window target check the focus again right before input is sent, and refuse with `Nothing was sent` when another window took it. Text through the portal, xdotool or ydotool is checked again every 32 characters, and the error says how many characters were sent. `get_app_state` reports `typing`: the focused text field, a browser's address bar, the page's own fields, and the `target` that text belongs in when no field was named. Focus `target` first when it is not `focused`. It is absent when several fields could be meant, the tree was truncated or a browser window shows no page, and it is never the address bar or an unfocused password field. On GNOME Wayland and KDE Plasma Wayland (KWin 6.3 and later), background `click`, `drag` and `scroll` go through a virtual pen and touchscreen, so the user's mouse pointer does not move; a tap still focuses the window, and apps without tablet support never see the pen. Background `click` and `scroll` take `relative: true` with a window target: the point is measured from the window screenshot and checked like any background point. Background `scroll` also works on a rotated or flipped monitor. The KWin tablet check also reads the environment of KWin's wrapper, its Xwayland child or its systemd unit when KWin's own is unreadable, as on distributions that give `kwin_wayland` file capabilities. The in-app adapter sends `click` and `scroll` this way by default; see the [feature README](../linux-features/computer-use-linux/README.md). `type_text` and `press_key` with `delivery: "background"` reach an AT-SPI element, a DevTools browser tab (`CODEX_COMPUTER_USE_DEVTOOLS`, standalone alias `COMPUTER_USE_LINUX_DEVTOOLS`, a loopback port or a `DevToolsActivePort` path) or a terminal by tty without moving the user's keyboard focus. On X11 and sway 1.10 and later the agent gets its own seat for whole-window keys, and `click` and `scroll` with `delivery: "background"` use its pointer; Hyprland uses `sendkeystate`. GNOME, KDE Plasma, COSMIC, niri, labwc and river run one seat and have no agent-seat route. The first background call per session that no route can serve sends nothing and explains why; a retry uses normal focused input. On a Wayland compositor that implements wlr-screencopy (Sway, Hyprland, niri, river, labwc), screenshots come from `grim` ahead of the DBus routes when it is installed. On niri, a `screenshot` or `screenshot_after: "window"` for a window without usable bounds (tiled windows on niri 26.04) captures it by id through niri's `screenshot-window` action unless a screenshot backend is forced; that action shows a desktop notification and replaces the clipboard, which is restored only when it still holds the captured PNG; when it was not, `screenshot` reports `clipboard_note` and a post-action screenshot adds the same text to `notes`. Read-only `get_app_state` still refuses a window target without bounds. `type_text` takes an opt-in `paste_fallback` on GNOME Wayland that uses the portal clipboard when no AT-SPI edit is possible. On Umbriel, screenshots capture every output through `dms screenshot all` when DMS is installed, or through `grim -` at the greatest output scale, so layouts whose outputs use different scales get window bounds too; the uinput pointer covers the whole output layout when a capture is one output of several. On Umbriel, a `screenshot` with `raise_window: false` captures an unfocused, covered or hidden-workspace window through `grim -T` (source `umbriel-grim-toplevel`) without raising it, scaled to the window's bounds so `relative: true` input maps as from a desktop crop; when `grim -T` fails (grim before 1.5), a visible window is still cropped from the desktop capture. A `screenshot` with `monitor` (a 0-based index in reading order) captures one monitor at its own resolution and reports its origin as `monitor_x`/`monitor_y`. WebKitGTK AT-SPI socket children are resolved through their well-known bus names, and bounded indexed action reads avoid stalled `GetActions` calls. Native action matching uses stable machine-readable `GetName` values, including for Qt controls. Failed desktop actions and intentional refusals map to MCP `isError: true`; a successful action remains successful when only its post-action observation fails.

Explicit `x/y` clicks use screenshot capture pixels by default. On KWin Wayland, `coordinate_space: "atspi"` accepts a global AT-SPI screen point together with `element_index` or a semantic selector. Unsupported backends and ambiguous window ownership return an error before pointer input. An already-running desktop portal does not need an activation service file.

On Hyprland, `CODEX_COMPUTER_USE_HYPRLAND_BACKGROUND=1` (standalone alias `COMPUTER_USE_LINUX_HYPRLAND_BACKGROUND=1`) lets targeted `type_text`, `press_key`, `get_app_state` and `screenshot` work on a window without focusing it, including one on a hidden workspace: keys go through `send_key_state` on the control socket (never in a process's arguments) and the window is captured alone with `grim -T`. The focused window is the one `hyprctl activewindow` names. With none, for example on an empty workspace, `get_app_state` and `screenshot` with `raise_window: false` refuse a window's picture outside this mode. The indicator shows the input, masked unless the target field is confirmed non-secret. Text must be printable US-layout ASCII, tab or newline, and the active keymap must be US; anything else is refused before anything is sent, and so is a modifier-only chord such as `Ctrl+Shift`. An unfocused Chromium ignores browser accelerators. When a batch stops between a key's down and up events, or its outcome is unknown, the backend sends a release that waits at most a second, and the error says whether the release went through.

MCP discovery probes are supported before initialization, including metadata-bearing discovery requests. Agent activity appears through the native GNOME indicator or the Wayland overlay helper. Captures hide the indicator before reading the screen. Portal captures clean new Pictures files and preserve existing images. Set `CODEX_COMPUTER_USE_INDICATOR=0` to disable action indicators; capture exclusion remains active. `CODEX_COMPUTER_USE_AGENT_NAME` (standalone alias `COMPUTER_USE_LINUX_AGENT_NAME`) overrides the agent name the indicator shows. GNOME extension version 3 supports Shell 45 through 51. Existing Shell sessions need a logout and login to load refreshed extension files.

## Runtime Dependencies

After semantic target recovery, cached indices are invalidated. Observe a fresh
`get_app_state` result before using `element_index` again. Recovery retains the
original process identity or verifies an observed exact window against its PID;
name-only matches cannot rebind an app after its owner disappears.

The embedded backend supports scoped AT-SPI trees and native actions, compositor
window targeting, keyboard and pointer input backends, and bounded screenshots. Setup verifies
GNOME's saved toolkit-accessibility key even when
runtime AT-SPI is ready, and warns when the saved key cannot be verified.
Other accessibility tools can change the key later; setup does not hold it on.

`get_app_state` returns screenshots as a structured image content block followed
by the JSON report. The JSON `screenshot` value contains dimensions, scale,
format, and byte counts without an inline base64 `data_url`; callers should read
the image block for pixels. Mutating tools (`click`, `type_text`, `press_key`,
`scroll`, `drag`, `perform_action`, `set_value`, `activate_window`,
`move_window`, and `resize_window`) also accept optional `screenshot_after`
(`true`, `"screen"`, or `"window"`) and `include_tree=true` to return
post-action observation in the same result.

Since the v0.7.52 sync, `screenshot`, `get_app_state` and every
`screenshot_after` capture also take `screenshot_file_path`, an absolute path
where the image is saved instead of returned as image content. The result
keeps the screenshot metadata and adds `file_path`: in the caption for
`screenshot`, and as `screenshot.file_path` for the other tools. The parent directory must
exist, and the extension must match `format` (`.png`, or `.jpg`/`.jpeg`).
File output only creates a new file: an existing entry is refused, and the
image moves into place from a temp file in the same directory. A bad path is
refused before any capture or input. A failed write is the `screenshot`
error, `screenshot_error` on `get_app_state`, and `screenshot_error` with `ok`
kept on a mutating tool; the image is never returned inline instead. Over
HTTP (`mcp --listen`) the parameter is refused. The in-app adapter does not
pass it.

Since the v0.7.52 sync, GNOME `type_text` no longer refuses text only because
one keyboard layout group lacks a key for a character, such as Latin text with
`us` and `il` groups. The portal route still refuses it. The text then goes
into the focused editable field of the verified target window through AT-SPI
EditableText, and that window must be active. The call reports `ok: true` only
when the field reads back the inserted text and the rest of its text
unchanged; the message then starts with "Typed through AT-SPI EditableText".
Password fields, focus outside an editable field, and text with a newline, tab
or other control character keep the refusal.

`doctor` reports an XDG portal interface only when the portal exports its
methods: Screenshot needs `Screenshot`, ScreenCast needs `CreateSession`,
`SelectSources`, and `Start`, and InputCapture needs `GetZones`, `Enable`, and
`ConnectToEIS`. `busctl introspect` exits 0 with only a header line for a
missing interface, so exit status alone was a false positive. Readiness reports
`can_capture_screenshots` and a blocker when no screenshot route is detected;
that is detection, not a test capture.

On a native X11 session (never XWayland), screenshots can use one root-window
`GetImage` after GNOME Shell, the Codex GNOME Shell extension, and the portal,
and before `gnome-screenshot`. Pixels are device pixels, the space xdotool input
uses. `doctor` reports it as `platform.x11_display` and the `x11`
screenshot capability; `CODEX_COMPUTER_USE_SCREENSHOT_BACKEND=x11` (standalone
alias `COMPUTER_USE_LINUX_SCREENSHOT_BACKEND`) pins it.
X11/EWMH window origins come from the X server instead of `wmctrl -lG`, which
counts the frame offset twice, so window crops and relative clicks line up
with the client area.

Native X11 connections and replies share a transport deadline; a stalled server
closes the query connection instead of leaving a blocked worker behind. Unix
sockets, literal IP addresses, and `localhost` need no resolver helper. A remote
hostname in `DISPLAY` requires `getent ahosts` for bounded name resolution;
missing or failed resolution reports the X11 route as unavailable.

Since the v0.7.48 sync, every tree result carries a `snapshot_id`:
`get_app_state`, an `include_tree` observation and `get_tree_page`. The backend
caches one tree, and each new tree replaces it. `click`, `scroll`,
`perform_action` and `set_value` take the `snapshot_id` with an
`element_index` (or, except on `scroll`, a selector), and `get_tree_page`
takes it too. A call that names a replaced snapshot is refused before any
window is raised or input is sent, since the index could name another element
by then. Without `snapshot_id`, the element resolves in the latest tree. An
`element_identifier` and a full capture-space `x`/`y` point are not checked; a
`coordinate_space: "atspi"` click is, since it maps through the element. Each
backend process has its own id prefix, so an id from before a restart is
refused. The host bridge pages a large tree with the snapshot's id, so a tree
replaced while it is paged comes back marked partial instead of mixing two
trees.

Element-targeted `click`, `scroll`, `perform_action` and `set_value` refuse an
`element_index` or `element_identifier` from another app or window and ask for
a snapshot of the target. When the snapshot was narrowed to one window of an
app that shares a pid across windows (Chromium), a target that names a
different window of that app is refused too. A narrowed snapshot that recorded
no window, or one another window backend listed, cannot show which window it
holds, so an exact window target is refused. A post-action tree records the
window it was taken for, so its indices pass the check on that window.
`window_id` values are integers up to 2^53-1, which JavaScript clients carry
exactly; a larger value is refused with a prompt to re-run `list_windows`.
`perform_action`, `set_value`, and Hyprland background `type_text` and
`press_key` do not raise the target, so they refuse `screenshot_after:
"window"` for an unfocused window; use `"screen"` or the `screenshot` tool. On
tiling layouts this also refuses a visible window beside the focused one.
When the window listing is unavailable, as on GNOME without the Codex Shell
extension, `perform_action` and `set_value` with a window target and a `pid`
check ownership by the pid; without a `pid` they refuse. On GNOME
Wayland with a scaled monitor, portal pointer input multiplies the stream point
by the monitor scale, matching mutter's logical layout mode. After targeted
typing, focus feedback reports an incomplete search or an app without an AT-SPI
tree instead of a false "no focused element" warning. Chromium can mark a
`document web` focused alongside the ChatGPT composer; the focus probe keeps
searching that document and reports the composer, and a non-editable focus no
longer claims the typed text went nowhere.

On Wayland, portal `press_key` sends modifiers and named keys as keysyms
resolved by the compositor's active keymap, so Ctrl shortcuts still work when
Caps Lock and Control are swapped. Letters and digits retain physical US
keycodes so shortcuts also work under non-Latin layouts. KDE Plasma retains
physical keycodes for all portal chords. Without ydotool, when the session bus
answers that no RemoteDesktop portal exists (wlroots compositors with
`xdg-desktop-portal-wlr`), chords go through `wtype` if it is installed and
the desktop is not GNOME, KDE or COSMIC. The portal stays
preferred when it exists, when a portal keyboard session is already active, or
with `CODEX_COMPUTER_USE_FORCE_PORTAL_KEYBOARD=1` (standalone alias
`COMPUTER_USE_LINUX_FORCE_PORTAL_KEYBOARD=1`); the `*_FORCE_YDOTOOL_KEYBOARD=1`
names also skip `wtype`, and so do the `*_FORCE_XDOTOOL_KEYBOARD=1` names when
`xdotool` is installed and `DISPLAY` is set. A failed or denied portal request
is never replayed through `wtype`. A `wtype` or `xdotool` on `PATH` without an
execute bit is not selected, so input takes the next route. A selected `wtype`
that cannot start (a missing interpreter, a `noexec` mount) makes `type_text`
fall back to ydotool, since nothing was typed.

On X11, `type_text` keeps xdotool's 12 ms per-character delay so XTEST events
stay ordered. `CODEX_COMPUTER_USE_XDOTOOL_TYPE_DELAY_MS` overrides it; the
standalone `COMPUTER_USE_LINUX_XDOTOOL_TYPE_DELAY_MS` name remains an alias.

For an explicit foreground hold-open, run `codex-computer-use-linux guard-accessibility`.
It holds a passive AT-SPI listener and watches/reasserts the saved toolkit setting
for the current user. It is never started by MCP, setup, or observation. Stop
with Ctrl-C or SIGTERM before disabling accessibility. Stop cancels pending
work and releases the listener without disabling other clients or restoring
an old setting. Applications launched during a reset/reassertion interval may
still need restarting.

`get_app_state` returns compact tree nodes by default: null, empty and default
fields are left out and actions are listed by name. `verbose=true` returns full
nodes and the full diagnostics dump. `interactive_only=true` keeps only nodes
with an action, editable text or a value, plus headings, status and live
regions, windows and dialogs, with the same `element_index` values as the full
tree. A `title` or `window_id` target narrows an app with several windows under
one AT-SPI root (Chromium, GTK 4) to that window's subtree, keeping the app's
popups and dialogs. A compositor title that decorates the frame name, such as
`PlanetScale - Chromium (Profile 1)` for the frame `PlanetScale - Chromium`,
narrows to that frame.

`visible_only=true` reads, below a web page, only the controls and headings that
are on screen and the page's text fields, through AT-SPI Collection queries. It
is much faster on a long page. Page text is left to the screenshot, and pages of
apps without that query are walked as before. Buttons with the AT-SPI role
`push button menu` are left out: the query cannot ask for them. `wake_page=true` asks a Chrome,
Chromium or Electron window that shows no page for it, the way a screen reader
does. The app's accessibility then stays on until it exits and slows pages that
change a lot, so both options are off by default.

Scope `get_app_state` with `app_name_or_bundle_identifier` or a window target
(`window_id`, `pid`, `app_id`, `wm_class`, `title`). Without one it returns the
whole desktop AT-SPI tree, reports `tree_scoped=false`, and appends a warning to
`message`, which can exhaust a small context window. `app_id` matching is
case-insensitive and accepts a full reverse-DNS desktop ID or its final
dot-separated segment. Exact matches take precedence, ambiguous aliases are
rejected, and an unresolved explicit `app_id` returns an empty scoped tree
rather than falling back to the desktop. An app name selects the application
that has it as a word of its AT-SPI name, then one that has it inside another
word. Only when no application has it do window titles count: the tree then leaves
out the app's other windows but keeps its dialogs, popups and unnamed windows,
and `message` names the application found. A
window whose process owns no AT-SPI application, such as a Flatpak app behind
xdg-dbus-proxy, or that has no pid is found by a window with exactly its title,
or by its class when it has no title. Without a match the tree is empty.
`accessibility_tree_truncated=true`
means the node, depth, read, or time budget stopped traversal with unread
elements left; recover by scoping to a narrower target and raising `max_nodes`
or `max_depth` (hard caps 10000 and 64), not by lowering `max_nodes`. A large
page in the embedded browser can use up the default budget before the
composer. A snapshot stops reading at 10 seconds and returns what it read,
marked truncated. When a result would pass 32,000 bytes, the tree comes back
as its leading nodes plus `accessibility_tree_spill`: a private JSON file
(under `$XDG_RUNTIME_DIR/codex-computer-use-linux/trees`, or `~/.cache`)
holding the whole tree with the same `element_index` values. `get_tree_page`
pages through the same cached tree for hosts that cannot read files. The file
lasts until the next snapshot or until the server exits.

Plain left element/selector clicks prefer a native AT-SPI `click`, `press`, or
`toggle` action, resolved by name against the live action list. Entry `activate`
and slider `jump` actions are not substituted for pointer clicks. This avoids guessing a
GTK toolkit-to-pointer scale. Explicit coordinates, right clicks, and multiple
clicks retain pointer semantics. Relative coordinates use the clipped screenshot
crop origin in coordinate pixels: divide preview pixels by the returned scale.
Raw GDK surface coordinates and widget-local coordinates are not that origin.
This does not qualify every GNOME X11 EWMH move/resize or mixed-monitor mapping.

On KDE Wayland, element clicks that need pointer dispatch match their AT-SPI
frame to a unique same-PID KWin window using frame and client geometry. Input
uses physical capture pixels for uinput and global logical coordinates for the
portal. Verified uniform fractional scaling, actual decoration offsets, and
negative output origins are supported. Ambiguous ownership, unknown desktop
visibility, overlapping outputs, mixed or unknown output scales, and stale
pointer dimensions fail before input. Explicit coordinates and relative clicks
retain their coordinate contract. Real KDE desktop validation remains pending;
the geometry and failure paths have fixture coverage. Successful dispatch does
not verify UI activation.

A semantic `perform_action` whose cached AT-SPI owner disappears during query or
revalidation can refresh the original scoped snapshot once. Recovery must prove
the same app scope and resolve a new object identity. Numeric indexes, explicit
identifiers, unscoped snapshots, and actions already dispatched are never
retried automatically.

For editable text, `set_value` reads the complete contents back within a bounded
deadline. `verified: true` means an exact match; mismatches and readback errors
or timeouts return `ok: false` without replaying the mutation. Password fields
return `verified: false` because masked contents cannot prove the write. Numeric
writes and failures before editable-text verification omit `verified`. Re-observe
after any mismatch because the contents may have changed.

Set `CODEX_COMPUTER_USE_NOTIFY_ON_COMPLETE=1` in the MCP server environment
to expose `complete_interaction`, a parameter-free completion notification.
The standalone `COMPUTER_USE_LINUX_NOTIFY_ON_COMPLETE` alias is accepted only
when the Codex variable is unset; an explicit Codex value of `0` disables it.
The tool uses `notify-send` with bounded execution and cleanup. Missing services,
failures, and timeouts skip the cue without failing the task. It does not grant
exclusive desktop ownership and is disabled by default.

Install `ydotool` 1.0.3 or newer when you need the fallback input path. The
backend probes the exact absolute move, wheel move, click, delayed key, and
stdin typing command shapes it emits. Earlier or incompatible CLIs are rejected
even if `ydotoold` and its socket are present.

```bash
# Debian / Ubuntu
sudo apt install ydotool
sudo apt install ydotoold   # on Ubuntu releases that split the daemon

# Fedora
sudo dnf install ydotool

# Arch / Manjaro
sudo pacman -S ydotool

# openSUSE
sudo zypper install ydotool
```

The preferred coordinate input path opens `/dev/uinput` directly, but that
device provides pointer input only. Keyboard readiness still requires an XDG
RemoteDesktop portal with keyboard support, `xdotool` on X11, or a compatible
`ydotool` daemon and socket. Portal pointer support also requires the
RemoteDesktop pointer methods, a monitor-capable ScreenCast source, and the
matching advertised device types. ScreenCast v2 and newer must also advertise
the hidden cursor mode that the runtime requests; v1 uses that mode by default.

For `ydotool`, run a daemon and make sure your user can access the socket:

```bash
sudo systemctl enable --now ydotoold
sudo usermod -a -G input "$USER"
```

Then log out and back in.

On X11, install `xdotool` for layout-correct XTEST keyboard/text input and
coordinate clicks, scrolls and MCP drags, and `wmctrl` plus `xprop` for generic
EWMH window listing,
focus, move, and resize. `xdotool` is preferred only with a nonempty `DISPLAY`;
pointer input reports an error when xdotool is unavailable or fails, without
using a system-wide input fallback. Keyboard input keeps its existing fallback.
Override
keyboard selection with `COMPUTER_USE_LINUX_FORCE_YDOTOOL_KEYBOARD=1` or
`CODEX_COMPUTER_USE_FORCE_YDOTOOL_KEYBOARD=1`; the corresponding
`*_FORCE_XDOTOOL_KEYBOARD=1` names force XTEST when available. Set
`COMPUTER_USE_LINUX_FORCE_YDOTOOL_POINTER=1` or
`CODEX_COMPUTER_USE_FORCE_YDOTOOL_POINTER=1` to skip native-X11 xdotool clicks,
scrolls and MCP drags. Native X11 scroll sends XTEST wheel buttons (4 up, 5 down, 6 left,
7 right) through xdotool, because GTK 3 drops the single wheel event that
follows ydotool's absolute move.

MCP drags through XTEST, uinput and the portal send paced intermediate motion.
Portal endpoints must be shared; intermediate points are clamped to the nearest
shared monitor across gaps. Press or motion failures attempt release, and a
partially dispatched gesture is not replayed. Native X11 input stays on `DISPLAY`
and does not initialize uinput.

labwc window listing uses the Selkies IPC patch's `labwc.sock` when it exists.
The IPC and Wayland sockets must belong to the same compositor. Stock labwc and
other wlroots compositors without a dedicated backend (phoc, river-classic) use
`zwlr_foreign_toplevel_manager_v1` instead, which reports no pids or bounds.
Activation requires a unique app-id/title match. Window IDs include the title,
fit JavaScript integers, and require a fresh list after title changes. Bounds
are omitted until output scaling can be verified.

The i3 backend lists and focuses windows through `i3-msg`, or `swaymsg` when
i3 is not installed, over the i3 or Sway IPC socket. The socket is the first
of `I3SOCK` and `SWAYSOCK` that names a socket file, then the newest i3
socket, then the newest `sway-ipc.*.sock` in `XDG_RUNTIME_DIR`. On Sway it
covers native Wayland and Xwayland windows, with pids from the tree. Sway
reports bounds in layout coordinates; when every active output has the same
scale they are scaled to capture pixels (never below 1, as grim captures)
with edges rounded outward. With mixed scales, or when the outputs cannot be
read, bounds are left out, so window crops and window-relative clicks are
refused. X11
windows keep their X11 id; a native Wayland window gets 2^32 plus its Sway
container id, so the two never collide. On i3, pids come from the optional
`xprop`; without it the window reports no pid, and an element action on it
needs a snapshot taken for that window. A window counts as hidden while it
sits in the scratchpad. Without `i3-msg` or `swaymsg`, or without a reachable
socket, Sway windows come from wlr-foreign-toplevel, with no pids or bounds.

The Wayland RemoteDesktop portal asks for consent on every new process by
default. Set `CODEX_COMPUTER_USE_PERSIST_REMOTE_DESKTOP=1` (standalone alias
`COMPUTER_USE_LINUX_PERSIST_REMOTE_DESKTOP=1`) to request `persist_mode=2` on
`SelectDevices` and reuse the single-use restore token that `Start` returns.
Tokens are stored per device kind, mode `0600`, under
`$XDG_STATE_HOME/codex-computer-use-linux/` or
`~/.local/state/codex-computer-use-linux/`. The first grant still shows the
dialog; later processes restore until the desktop revokes the grant. This needs
RemoteDesktop interface version 2.

Since the v0.7.69 sync, the direct MCP server has `reset_portal_session`. It
closes the portal session and deletes its saved token, so the next action
through the portal opens a new dialog. A session that shares only some
monitors no longer needs a restart to share another one, and the refusal names
the tool. `devices` picks `pointer` (default), `keyboard` (the keyboard and
keyboard+clipboard sessions) or `all`; the `js` REPL has it as
`desktop.resetPortalSession(devices?)`. Since the v0.7.68 sync, a click,
scroll or drag the portal route refuses for its coordinate keeps the session,
since nothing was sent, so an "Allow once" grant is not asked for again; it is
still closed when the monitors changed since it started.

Some distros name the unit `ydotool.service` instead of `ydotoold.service`, and
some install `/usr/bin/ydotoold` without a service unit. If the system unit path
is awkward, a user-session service that binds `%t/.ydotool_socket` is also
valid.

Portal packages are needed when your desktop relies on XDG Desktop Portal input
or screenshots:

- KDE Plasma: `xdg-desktop-portal-kde`
- sway/wlroots: `xdg-desktop-portal-wlr`
- Hyprland: `xdg-desktop-portal-hyprland`
- GNOME: usually available by default

`doctor` evaluates pointer and keyboard portal capability independently. A
keyboard-only or pointer-only RemoteDesktop implementation remains useful when
its supported modality is complete, but pointer-only support does not make
keyboard readiness green. The keyboard check is reported as
`portals.remote_desktop_keyboard`. `doctor` does not list `wtype` as an input
backend when keyboard input goes elsewhere: with `*_FORCE_PORTAL_KEYBOARD=1`, or
with `*_FORCE_XDOTOOL_KEYBOARD=1` when `xdotool` and `DISPLAY` are available.

Niri window listing and exact focus prefer `niri msg` and fall back to direct
JSON IPC over the active session socket. The Computer Use backend hydrates
`NIRI_SOCKET` for GUI starts. If it is unset, socket discovery requires a
unique socket matching `WAYLAND_DISPLAY`; ambiguous or stale sockets are
refused. The `niri` binary is optional when the direct socket is reachable.
Portal pointer input on niri maps coordinates with niri's logical output
layout, read the same way, before it falls back to wlr-output-management.
Window positions account for output origin, window offsets and a uniform known
scale. If niri omits a position or output scaling is unknown or mixed, bounds
are absent or keep null coordinates rather than guessing. Listing and exact
focus remain available in those cases; use fresh full-screen screenshot
coordinates for input.

Umbriel window listing and exact focus use the `umbriel` CLI (`umbriel
windows --json`, `umbriel msg window-focus`), which needs `UMBRIEL_SOCKET`. The
backend reads it from the session's environment for GUI starts, or finds
`umbriel-$WAYLAND_DISPLAY.sock` in `XDG_RUNTIME_DIR`. Windows carry pids and
workspaces (Umbriel 1.1 names such as `ws-3` or `eDP-1:ws-3` give the index);
a minimized window or one on a workspace that is not shown is `hidden`. With one
enabled output, bounds are scaled to capture pixels with `umbriel outputs
--json`. With several, bounds are scaled by the greatest output scale while
captures cover every output, through `dms screenshot all` or `grim -`, so
mixed-DPI layouts work too. Without either, the Umbriel portal captures one
output, so where a window sits in the capture is unknown and bounds are left
out; `doctor` warns about that on a multi-output session. Listing and exact
focus still work.

The former `x11-ewmh-computer-use` alternative has been retired. The retained
`computer-use-linux` backend owns generic X11/EWMH support on both official
architectures, so the x86-only duplicate no longer belongs in package builds.

## Verify Readiness

After enabling `computer-use-linux`, rebuilding, and reinstalling ChatGPT
Community, ask Codex:

> Check whether Linux Computer Use is ready

You can also run the backend directly:

```bash
./codex-app/resources/plugins/openai-bundled/plugins/unified-computer-use/bin/codex-computer-use-linux doctor
./codex-app/resources/plugins/openai-bundled/plugins/unified-computer-use/bin/codex-computer-use-linux setup
./codex-app/resources/plugins/openai-bundled/plugins/unified-computer-use/bin/codex-computer-use-linux apps
./codex-app/resources/plugins/openai-bundled/plugins/unified-computer-use/bin/codex-computer-use-linux windows
./codex-app/resources/plugins/openai-bundled/plugins/unified-computer-use/bin/codex-computer-use-linux screenshot
```

`codex-computer-use-linux --help` lists every command but the `abs-test`
development probe. Every command prints its own help with `-h` or `--help` and
exits without touching the desktop. The whole command line is checked before
anything runs: an unknown command, flag or argument count exits 2. `--` ends
flags, so `state -- -name` reads the app named `-name`. Since the v0.7.45 sync,
`setup --help` no longer runs setup and `setup-window-targeting --help` no
longer installs the extension.

Since the v0.7.46 sync, the `codex-computer-use-cosmic` and
`codex-computer-use-indicator` helpers check their command line the same way.
The backend starts both. The COSMIC helper takes its five commands, and
`activate-window` takes `--window-id ID`. The indicator takes no arguments.
Both print help on `-h` or `--help`, and anything else exits 2 before the
helper connects to the compositor.

`setup-window-targeting` and the `setup_window_targeting` tool install the
Codex GNOME Shell extension and set `requires_shell_reload` when GNOME Shell
must load it again, which takes a log out and back in. While the extension
is enabled, or its state cannot be read, a changed `extension.js` needs one,
and so does a changed `metadata.json` field GNOME Shell acts on, such as
`shell-version`. Since the v0.7.46 sync, a change only
to the display fields `name`, `description`, `url`, `version-name` or
`donations` does not.

Since the v0.7.69 sync, the extension answers its `WindowControl` methods
only for callers of the same user whose executable file name starts with
`codex-computer-use-` (`codex-computer-use-linux`,
`codex-computer-use-indicator`, `codex-computer-use-cosmic`). Other programs
on the session bus, such as `gdbus`, get `AccessDenied`. The recorder of
Record & Replay and Chronicle (`SkyLinuxComputerUseClient`,
`codex-record-replay-linux`) may call only `ListWindows` and
`CaptureScreenshot`. The extension reads
the caller's executable from `/proc/PID/exe` and, where the bus passes a
pidfd, checks that the pid was not reused. This is defense in depth: a process
of the same user can still run or copy an allowed binary, so the Unix account
is the boundary. The doctor's extension probe calls from the backend itself
instead of through `gdbus`. A build that renames its binaries sets the prefix
with `CUL_CALLER_EXECUTABLE_PREFIX` at compile time. The changed
`extension.js` asks for one new login after `setup_window_targeting`. A
backend from before this sync probes through `gdbus`, so with the new
extension loaded its doctor reports the extension as not working; run
`setup_window_targeting` from the new backend if an older one ran it after the
update.

Since the v0.7.73 sync, screenshots go to a private directory that only version
5 of the extension accepts. While an older extension is still loaded, captures
fall back to the other routes, and `doctor` reports the extension's screenshot
route as unavailable with the fix: run `setup_window_targeting`, then log out and
back in. The older file name is not used again, because those versions leave
the capture readable by other users until it is deleted.

Since the v0.7.47 sync, setup writes the user copy of the extension to
`$XDG_DATA_HOME/gnome-shell/extensions`, where GNOME Shell loads user
extensions, and to `~/.local/share/gnome-shell/extensions` only when
`XDG_DATA_HOME` is unset or empty. When GNOME Shell already loaded a user
copy, setup updates the copy the Shell reports, since the Shell can run with
another `XDG_DATA_HOME` than the app. The backend inherits the launcher's
environment through the host bridge, including `XDG_DATA_HOME`. A bridge that
an earlier launch started keeps that launch's environment.

The direct MCP server also exposes `run_shell` only when explicitly started
with `CODEX_COMPUTER_USE_ENABLE_SHELL=1`. The standalone
`COMPUTER_USE_LINUX_ENABLE_SHELL=1` alias is used only when the Codex variable
is unset; an explicit Codex value of `0` keeps it disabled. The in-app native
adapter does not expose this tool. It runs `/bin/sh -c` with the current user's
host permissions, without a sandbox or login profiles. The host must approve
the requested command. Ambient credentials and agent sockets are removed from
the environment; additional variables must be supplied explicitly. Execution
defaults to 30 seconds (maximum 120), and returned output is bounded. An audit
digest is written to backend stderr without logging command text.

Since the v0.7.61 sync, the direct MCP server has `run_batch`, which runs 1 to
100 desktop tool calls in order in one call (never `run_shell`, `js` or
itself). `js` and `js_reset`, a persistent Node.js REPL with a `desktop` API,
appear only on stdio with `CODEX_COMPUTER_USE_ENABLE_REPL=1`, or
`CODEX_COMPUTER_USE_REPL_ONLY=1` for only those two tools; the standalone
`COMPUTER_USE_LINUX_*` names are used only when the Codex variable is unset, and
`CODEX_COMPUTER_USE_NODE_BIN` picks the Node.js binary. Enabling it lets the
model run code as the user, like `run_shell`; the worker's empty environment
and Node permission flag are defence in depth, not a sandbox. It is never
registered over HTTP, and the in-app adapter does not use it.
`get_app_state`, `get_tree_page` and post-action `include_tree` take
`tree_detail` (`minimal`, `compact` or `full`), `max_tree_bytes` caps the
inline tree, `get_tree_page` searches the cached snapshot by `query`, `role` and
`within`, and `accessibility_tree_partial: true` marks a result that holds only
the leading nodes.

Since the v0.7.51 sync, `codex-computer-use-linux mcp --listen ADDR:PORT`
serves the direct MCP server over streamable HTTP at `/mcp`. The app and its
host bridge do not use it; they start the backend over stdio. The listener
needs a bearer token from the file named by
`CODEX_COMPUTER_USE_MCP_TOKEN_FILE` or from `CODEX_COMPUTER_USE_MCP_TOKEN`.
The standalone `COMPUTER_USE_LINUX_MCP_TOKEN_FILE` and
`COMPUTER_USE_LINUX_MCP_TOKEN` names are aliases, used when the Codex name is
unset. Set one source only. The server removes all four variables after it
reads the token, so its children do not inherit it. It is plain HTTP: bind
loopback or a private address, and name every hostname clients use with
`--allowed-host NAME` for a non-loopback bind. A request with an `Origin`
header is refused. The listener refuses to start while `run_shell` is
enabled, since every HTTP client would get it. Over HTTP, an element call by
`element_index` or selector, and `get_tree_page`, must pass `snapshot_id`,
because several clients can replace the cached tree. Without `--listen` the server opens no socket.

## Enable The In-App UI

Use the optional-feature wizard and enable `computer-use-linux`:

```bash
make setup-native
make install-native
```

Or edit the gitignored feature configuration directly:

```bash
cp -n linux-features/features.example.json linux-features/features.json
# Add "computer-use-linux" to the enabled array, then:
make install-native
```

`make install-native` builds the required `codex-computer-use-linux` and
`codex-computer-use-cosmic` and `codex-computer-use-indicator` release helpers once before staging the app.
Updater rebuilds consume those retained prebuilt helpers rather than compiling
Rust for every OpenAI package update. To opt out, remove the feature ID and
rebuild/reinstall.

Nix:

```bash
nix run github:ilysenko/codex-desktop-linux#codex-desktop-computer-use-ui
```

Combined with a Linux feature output:

```bash
nix run github:ilysenko/codex-desktop-linux#codex-desktop-computer-use-ui-remote-mobile-control
```

COSMIC window queries wait for compositor focus state and verify activation.
Native X11 text input sends LF and CRLF as Return. Focused terminals are valid
keyboard targets without an EditableText interface.

## Manual isolated X11 regression

The opt-in typing guard regression runs in its own Xvfb display and private
D-Bus session. It requires Python 3, Xvfb, xterm, xdotool, xkbcomp, setxkbmap,
libX11 and dbus-run-session. It checks stable text delivery, restored layout
and focus changes, keyboard grabs, no fixed focus and PointerRoot monitoring.

```bash
cargo build --locked -p codex-computer-use-linux
python3 computer-use-linux/scripts/x11_type_guard_test.py \
  target/debug/codex-computer-use-linux
```

The tree scoping regression checks that `get_app_state` returns only the app or
window it was asked for. It runs GTK 4 apps in its own Xvfb display and private
D-Bus session, and requires Python 3 with GTK 4 PyGObject, Xvfb, openbox, wmctrl,
at-spi2-core and dbus-run-session.

```bash
/usr/bin/python3 computer-use-linux/scripts/tree_scope_test.py \
  target/debug/codex-computer-use-linux
```

These are manual checks; the scripts are not run by the default CI jobs.

The v0.7.28 through v0.7.31 sync reports an unavailable window backend accurately,
reuses desktop diagnostics for up to 30 seconds while refreshing accessibility
on every observation, and wakes immediately when short commands exit. Failed
actions and observations invalidate cached readiness; `doctor` always probes.

The v0.7.40 sync takes standalone's versions of the input-safety and focus
fixes this copy carried first. The uinput button release, the portal release
guards and the KDE paste restore behave as before. Focus verification before
targeted input gives each focused-window query up to 5 s and runs one more
query after the 1 s transition allowance, so a slow backend such as Hyprland is
not cut off, while queries that keep reporting another window fail after about
1 s instead of 11 s. A failed uinput move before a scroll drops the device, so
the next action builds a fresh one.

Since the v0.7.48 sync, a coordinate scroll on Wayland sends the wheel from
the uinput absolute pointer, the device that moved the pointer. Before, the
wheel went through ydotool's own device 35 ms after the move, and GNOME could
route it to a stale pointer position, so XWayland windows did not scroll. The
route no longer needs a ydotool daemon; an untargeted scroll still sends its
wheel through ydotool, or the portal without the daemon. `left` and `right`
now send a negative and a positive `REL_HWHEEL`, the kernel's signs, on the
uinput and ydotool routes; both had them swapped.

Since the v0.7.41 sync, the uinput absolute pointer follows the latest
screenshot. When a later capture reports a different desktop size, the next
click, coordinate scroll or drag replaces the device with one sized to that
capture; a device sized for an earlier desktop would scale every point. The
replacement uses the cached capture size and takes no new screenshot. If it
fails, the action is not sent and is not replayed through another backend. A
matching device clamps an off-screen coordinate to the desktop edge, and the
click or scroll result says where it landed. uinput clicks and scrolls carry
that clamp note instead of the off-screen warning the portal, ydotool and X11
xdotool routes add. A KWin element click keeps the uinput clamp note and
appends the KWin coordinate mapping. An untargeted scroll whose portal could not start falls back to ydotool; if
that fails too, the result reports the ydotool error followed by the portal
error, which may be a denied consent.

Since the v0.7.43 sync, a click, scroll or drag point between monitors gets a
warning too. The server reads the monitor layout once per screenshot: from the
portal session when one is cached, then KWin, then the compositor (the Codex
GNOME Shell extension, Hyprland, kscreen, Sway, COSMIC, niri or wlr output
management). It runs xrandr only on X11, since an X client could start
Xwayland. Each new screenshot resets the layout, and the check takes no
screenshot. Without a layout that fits the screenshot, only its outer
rectangle is checked. The warning says what the route did with the point. The
portal sends nothing. On X11 the X server keeps the pointer on the screen, so
a point off the screenshot lands at an edge. On X11 and the uinput pointer, a
point between monitors lands at a monitor edge or on no visible pixel. A
failed X11 dispatch gets no warning. A KWin element click gets no off-screen
or gap warning on either route, since KWin mapped its point onto an output;
the portal route no longer adds the off-screen warning it had at v0.7.41. A
drag gets one warning per endpoint,
naming the start or end coordinate, and a uinput drag carries the clamp note
for each clamped endpoint. A portal drag with an endpoint off the shared
monitors still sends nothing, and its error names each endpoint that stopped
it. When a stale uinput device cannot be replaced, the result says the device
was removed and where a retry goes: a new device from a fresh screenshot,
then the portal, ydotool, or a refusal on Wayland.

On COSMIC Wayland, pointer input uses per-monitor portal streams instead of
uinput absolute coordinates. EIS input waits for its devices to resume. Portal
consent preserves the receiving target and focus is verified again before
targeted input. Window crops use COSMIC window geometry and logical output
origins. Mixed-monitor mapping has fixture coverage; physical mixed-monitor
validation remains pending. GNOME Introspect verifies existing app focus without
opening the overview; exact activation needs the GNOME extension.
