# Changelog

All notable changes to this project are documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/).

## [Unreleased]

- `community-profile-isolation` no longer breaks Node REPL and Computer Use,
  which start its CLI wrapper without `CODEX_LINUX_APP_DIR`. The wrapper then
  uses the app directory it is staged in (#1795).
- The `global-dictation` and `pet-overlay` helpers use zbus 5.19.2, like the
  workspace. It fixes RUSTSEC-2026-0724 and RUSTSEC-2026-0740, and zvariant
  5.15.2 fixes RUSTSEC-2026-0741.
- Sync Computer Use 0.7.78. On Hyprland, `get_app_state` returned a crop of
  the wallpaper as a hidden window's screenshot when no window had the focus,
  for example on an empty workspace. No window counts as focused then, and the
  picture is refused, also of a window that is still visible. Hyprland
  background mode captures the window itself. zbus 5.19.2 in the workspace fixes
  RUSTSEC-2026-0724, where a D-Bus message with an unknown header field could
  cut the server off from the bus.
- Computer Use: `wake_page` has one time limit for the whole step, so an app that
  does not answer no longer uses up the time for the tree, and a window that did
  not take the request is asked again on the next call. When only a window title
  has the requested app name, the message says that the app's dialogs, popups and
  unnamed windows stay in the tree. The `visible_only` description names the
  buttons it leaves out.
- Sync Computer Use 0.7.77, which fixes two cases where `get_app_state` returned
  windows the caller did not ask for (GHSA-jg8m-8268-jxh7,
  GHSA-wq3v-frg5-rjq7). A window target of a GTK 4 app leaves out the app's
  other windows. An app name selects the application that has it as a word of
  its name, then one that has it inside another word. Window titles count only
  when no application has the name, and the tree then leaves out the app's other
  named windows. A window that its process does not tie to an application is
  found by its exact title, or by its class when it has no title. Without a
  match the tree is empty.
- Sync Computer Use 0.7.76. `get_app_state` takes `visible_only` to read only
  the controls and headings of a web page that are on screen and its text
  fields, and `wake_page` to ask a Chromium or Electron window for its page.
  `typing.target` is absent when a browser window shows no page, where it could
  be the address bar. The GNOME extension answers a call also when its caller
  check throws. The macro copied from cosmic-protocols carries its MIT notice.
- Computer Use says when the loaded GNOME extension is from before version 5.
  Since the 0.7.73 sync such an extension refuses the private directory that
  captures go to, so screenshots fall back to the other routes, which can flash
  and play the shutter sound. `doctor` no longer lists that route as available,
  and both the check and the error name the fix: run `setup_window_targeting`,
  then log out and back in.

- Sync Computer Use 0.7.75. Input with a window target checks the focus again
  right before it is sent, so a dialog that opens in between is not clicked or
  typed into: `click`, `scroll`, `press_key` and `type_text` refuse and name
  the window that has the focus. Portal, xdotool and ydotool text is checked
  again every 32 characters. Reading the accessibility tree no longer crashes
  the web process of WebKitGTK apps on a page with HTML table headers.

- Sync Computer Use 0.7.74. `get_app_state` reports `typing`: the focused text
  field, a browser's address bar, the page's own fields, and the `target` that
  text belongs in when the request names none. The target is never the address
  bar or an unfocused password field.

- Sync Computer Use 0.7.73. GNOME Wayland verifies element positions against
  window and monitor geometry before clicking or scrolling. Screenshots try
  the Shell extension first and use a private directory for each capture.

- Nix: the NixOS and Home Manager modules expose a read-only
  `programs.codexDesktopLinux.bundledCliPackage`, the Codex CLI bundled in the
  Desktop build the module selects. With custom `linuxFeatures`, Home Manager's
  `programs.codex.package` can follow that build instead of the `codex-cli`
  flake output, which pulled in a second, default Desktop derivation.
- Sync the embedded Computer Use backend to standalone v0.7.72. The crate is
  0.7.72. Umbriel layouts whose outputs use different scales now work: `grim -`
  captures all outputs at the greatest output scale, so window bounds,
  per-monitor screenshots and the uinput pointer use that capture space, and
  bounds are published before the first screenshot when `grim` is installed,
  not only with `dms`. Umbriel 1.1 workspace names (`ws-<index>` and
  `<output>:ws-<index>`) give the window's workspace index. On Umbriel,
  `screenshot` with `raise_window=false` captures an unfocused, covered or
  hidden-workspace window through `grim -T` (source `umbriel-grim-toplevel`)
  without raising it, scaled to the window's bounds; when `grim -T` fails
  (grim before 1.5), a visible window is still cropped from the desktop
  capture. `doctor` names the Umbriel window backend and warns on a
  multi-output Umbriel session when only the single-output portal can capture.
- Computer Use: Work can drive the built-in browser when `computer-use-linux`
  and Any App are enabled. Work clones its executor launch config from the original object,
  which never received the verified plugin root, so staging the shared Browser
  and Computer Use plugin failed with "Linux Computer Use trusted plugin root is
  unavailable" and the Work REPL had no trusted browser service. The success
  branch now clones the config with the root published on the selection, and
  the patch fails closed when the Work clone does not match. Reported with a
  tested fix in #1761.
- Sync the embedded Computer Use backend to standalone v0.7.71. The crate is
  0.7.71. A targeted screenshot on niri no longer fails when niri reports no
  usable window bounds, as niri 26.04 does for tiled windows. With no forced
  screenshot backend (`CODEX_COMPUTER_USE_SCREENSHOT_BACKEND` or
  `COMPUTER_USE_LINUX_SCREENSHOT_BACKEND`), `screenshot` and
  `screenshot_after="window"` capture the window by id through niri's
  `screenshot-window` action. That action shows a desktop notification and
  replaces the clipboard, so the backend saves the clipboard first and a hidden
  `codex-computer-use-linux` helper restores it when it still holds the
  captured PNG; the restore waits up to 500 ms for niri to set the selection.
  When the restore is skipped, `screenshot` carries a `clipboard_note` and a
  post-action screenshot adds the same text to `notes`. Read-only
  `get_app_state` still refuses a window target without bounds.
- Sync the embedded Computer Use backend to standalone v0.7.70. The crate is
  0.7.70. A click, scroll or drag through the uinput pointer at the point of
  the previous one moves the pointer there again: the kernel drops an absolute
  event that repeats the axis's last value, so the press landed wherever the
  physical mouse had moved. A repeated position now goes one unit off in its
  own frame, then to the target; a drag step that repeats the previous one
  sends nothing.
- Sync the embedded Computer Use backend to standalone v0.7.69 (with v0.7.68).
  The crate is 0.7.69.
  - Security: the Codex GNOME Shell extension answers its `WindowControl`
    D-Bus methods only for callers of the same user whose executable file
    name starts with `codex-computer-use-`; others, such as `gdbus`, get
    `AccessDenied`. The doctor's extension probe calls from the backend over
    zbus instead of `gdbus`. `CUL_CALLER_EXECUTABLE_PREFIX` sets the prefix
    at build time. The changed `extension.js` asks for one new login after
    `setup_window_targeting`.
  - New `reset_portal_session` tool (`desktop.resetPortalSession(devices?)`
    in the `js` REPL) closes the RemoteDesktop portal session and deletes its
    saved grant (`CODEX_COMPUTER_USE_PERSIST_REMOTE_DESKTOP=1`), so a session
    that shares only some monitors can share another without a restart.
  - The readiness block of `get_app_state` and `doctor` reports
    `last_screenshot_capture` (`ok`, `source`, `age_seconds`), and a
    `get_app_state` with `include_screenshot: false` says it skipped capture.
  - `press_key` chords on COSMIC go out as physical keycodes, so modifiers
    stay held. A window `app_id` target matches a reverse-DNS id with or
    without `.desktop`.
  - A coordinate the portal route refuses keeps the portal session. Portal
    clicks on COSMIC desktops with monitors at different scales map when the
    capture is the logical whole desktop.
  - Licensing: the COSMIC helper no longer links the GPL-3.0-only
    `cosmic-protocols` crate; its bindings are generated in-tree from the
    MIT protocol XML files.
- Sync the embedded Computer Use backend to v0.7.67. On GNOME Wayland, `type_text` now preserves newlines and types CRLF as a single Return.

### Fixed

- Record & Replay and Chronicle can list windows and take screenshots through
  the Codex GNOME extension again. Since the 0.7.69 sync it refused their
  recorder with `AccessDenied`. The recorder gets only these two methods. Run
  `setup_window_targeting`, then log out and back in, to load the changed
  extension ([#1796](https://github.com/ilysenko/codex-desktop-linux/issues/1796)).
- `ui-tweaks` selected-text More details no longer breaks ChatGPT sends on
  26.1123.91003: its trace helper is declared in the dispatch module that calls
  it, not in the separate exported sender module, where every traced dispatch
  threw a `ReferenceError`. The Quick Chat contract now accepts only the
  current upstream shapes.
- `community-features-in-gui-settings` native package hooks read the packaged
  catalog from `resources/webview.asar`, where the official package now ships
  the renderer, instead of `resources/app.asar`.
- Synchronize the embedded Computer Use backend through standalone v0.7.66.
  MCP initialization reports 0.7.66. Screenshots come from `grim` ahead of the DBus routes on a
  Wayland session whose compositor implements wlr-screencopy (Sway, Hyprland,
  niri, river, labwc) when grim is installed;
  `CODEX_COMPUTER_USE_SCREENSHOT_BACKEND=grim` (standalone alias
  `COMPUTER_USE_LINUX_SCREENSHOT_BACKEND`) forces it and `doctor` reports it
  as a screenshot route. `press_key` chords reach wtype when the portal
  answers `CreateSession` with response code 2 before any consent dialog and
  ydotool is absent; a cancelled portal dialog stays final. The server tries
  the activity indicator again on a later action when its binary was missing.
- Synchronize the embedded Computer Use backend to standalone v0.7.64 (including
  the v0.7.63 test fixture fix). The crate is 0.7.64. `type_text` takes an
  opt-in `paste_fallback` on GNOME Wayland: it tries verified AT-SPI insertion
  first, then uses the Remote Desktop portal clipboard when no AT-SPI edit is
  possible, restoring every offered clipboard MIME type and leaving a newer
  owner unchanged. The DevTools background-input fixture also launches Chromium
  with `--password-store=basic` to avoid a GNOME keyring unlock prompt.

### Added

- Synchronize the embedded Computer Use backend to standalone v0.7.62. The
  crate is 0.7.62. Background `scroll` works on a rotated or flipped monitor:
  the touch pan's device values undo the turn the compositor gives the
  virtual touchscreen (mutter by the whole output transform, KWin by the
  rotation without the flip). On KDE an output rotation `kscreen-doctor -j`
  cannot give is no route (the notice, then focused input) instead of an
  error on every call.
- Synchronize the embedded Computer Use backend to standalone v0.7.61 (and
  the v0.7.60 fix). The crate is 0.7.61, the standalone version; the server
  version now comes from the crate, so `server.rs` has no literal to bump.
  `get_app_state`, `get_tree_page` and post-action `include_tree` take
  `tree_detail` (`minimal`, `compact` or `full`) and `max_tree_bytes`,
  `get_tree_page` searches the cached snapshot (`query`, `role`, `within`),
  and `accessibility_tree_partial: true` marks a result that holds only the
  leading nodes. Background `click` and `scroll` take `relative: true` with a
  window target. `run_batch` runs up to 100 desktop calls in one. `js` and
  `js_reset`, a persistent Node.js REPL, are opt-in on stdio with
  `CODEX_COMPUTER_USE_ENABLE_REPL=1` or `CODEX_COMPUTER_USE_REPL_ONLY=1`
  (`CODEX_COMPUTER_USE_NODE_BIN` picks Node; standalone `COMPUTER_USE_LINUX_*`
  names apply only when the Codex name is unset) and never over HTTP. On KDE
  Plasma the KWin tablet check reads KWin's wrapper, Xwayland child or systemd
  unit when KWin's own environment is unreadable.
- The in-app Computer Use adapter sends `click` and `scroll` with
  `delivery: "background"`, so on GNOME and KDE Plasma Wayland (virtual pen
  and touchscreen) and on X11 and sway (agent seat) they no longer move the
  user's pointer. Where no background route exists, the backend's one-time
  notice reaches the agent as an error and nothing is sent or replayed;
  repeating the call uses normal focused input. A background refusal says to
  pass `background: false`, which sends that call through focused input. The
  host validator accepts `delivery: "background"` only.
- Synchronize the embedded Computer Use backend to standalone v0.7.59. The
  crate and the `server.rs` literal are 0.7.59, the standalone version. KDE
  Plasma Wayland (KWin 6.3 and later) gets the virtual pen and touchscreen for
  `click`, `drag` and `scroll` with `delivery: "background"`, as routes
  `kwin-pen` and `kwin-touch`: KWin maps the devices through
  `org.kde.KWin.InputDevice`, the point is checked against KWin's stacking
  order on the current desktop and activity, Show Desktop and full-screen
  effects refuse the call, and the server removes what KWin wrote for these
  devices into `kcminputrc` once they are gone. On GNOME 48 and later a
  background right click no longer arrives as a middle click (and the other
  way round): the server sets the stylus button actions for its own pen. A
  background scroll right after a background click or drag now pans: the pen
  leaves proximity at the end of each action instead of hovering for 8 seconds.
- Synchronize the embedded Computer Use backend to standalone v0.7.58. The
  crate and the `server.rs` literal are 0.7.58, the standalone version. On
  GNOME Wayland, `click`, `drag` and `scroll` with `delivery: "background"`
  and a window target go through a virtual pen and touchscreen, so the user's
  mouse pointer stays where it is: left, right and middle clicks are a pen tap
  and the upper and lower barrel buttons, a drag is a pen stroke inside one
  window, and a scroll is a one-finger touch pan. The point must be on the
  target window with no window above it, checked through the Codex GNOME Shell
  extension; a locked screen or an open overview refuses the call. A tap or a
  touch still focuses the window, apps without tablet support never see the
  pen, and the pen hovers for 8 seconds. `drag` takes `delivery` and a window
  target. Results name the route `gnome-pen` or `gnome-touch`, `doctor`
  reports `capabilities.background_pointer`, and a successful pen or touch
  action moves the avatar cursor. The devices are named
  `codex-computer-use-linux virtual pen` and `... virtual touch`.
- Synchronize the embedded Computer Use backend to standalone v0.7.57. The
  crate and the `server.rs` literal are 0.7.57, the standalone version.
  `type_text` and `press_key` take `delivery: "background"`, which reaches the
  target without moving the user's keyboard focus: an element from
  `get_app_state` through AT-SPI EditableText or its action, a browser tab over
  DevTools when `CODEX_COMPUTER_USE_DEVTOOLS` (or the standalone
  `COMPUTER_USE_LINUX_DEVTOOLS`) names a loopback port or a
  `DevToolsActivePort` file, and a terminal by tty through kitty remote control,
  `wezterm cli`, tmux, GNU screen, TIOCSTI or the pty master. Where the desktop
  ships a second seat (an XInput 2 master on X11, an `ext-transient-seat-v1`
  seat on sway 1.10 and later, `sendkeystate` on Hyprland), a whole window
  takes keys through the agent's own seat, and `click` and `scroll` take
  `delivery: "background"` for the agent pointer on sway and on X11 without a
  window manager; a successful agent-seat click or scroll moves the avatar
  cursor. The X11 agent master is named `codex-computer-use-linux agent <id>`.
  The first background call in a session that no route can serve sends nothing
  and explains why; repeating it goes through normal focused input. `doctor`
  reports `capabilities.background_input` and `capabilities.background_seat`.
  `press_key` accepts `KP_Enter`.
- Synchronize the embedded Computer Use backend to standalone v0.7.56. The
  crate and the `server.rs` literal are 0.7.56, the standalone version. On
  Umbriel, screenshots capture every output with `dms screenshot all` when the
  DMS shell is installed and fall back to the portal;
  `CODEX_COMPUTER_USE_SCREENSHOT_BACKEND=dms` (or the standalone
  `COMPUTER_USE_LINUX_SCREENSHOT_BACKEND`) selects the route. With an
  all-output capture the Umbriel backend reports window bounds on multi-output
  layouts, and the server reads them again for each capture before cropping.
  `doctor` reports `platform.dms_screenshot`. `screenshot` with `monitor` is
  refused on a capture of one output of several. The uinput pointer no longer
  lands off target on multi-output Umbriel: when a capture is one output of
  several, the device covers the whole layout and coordinates are offset by the
  captured output's position, and the device is replaced when the layout
  changes.
- Synchronize the embedded Computer Use backend to standalone v0.7.55.
  `screenshot` takes `monitor`, a 0-based index in reading order (monitors
  whose vertical ranges overlap form a row; rows go top to bottom and each row
  left to right), and captures that one monitor at its own resolution instead
  of shrinking a multi-monitor span to fit `max_width`. The caption adds
  `monitor`, `monitor_count`, `monitor_x` and `monitor_y`, the monitor's origin
  in full-desktop coordinates. It is refused with a window target and when the
  capture's monitor layout cannot be read.
- Synchronize the embedded Computer Use backend to standalone v0.7.54. It adds
  an Umbriel window backend: `list_windows`, `focused_window` and exact
  `activate_window` through the `umbriel` CLI (`umbriel windows --json`,
  `umbriel msg window-focus`), with pids, workspaces and, with one enabled
  output, bounds in capture pixels. With several enabled outputs bounds are
  left out, because the portal captures one output. It answers ahead of the
  generic wlr-foreign-toplevel backend, and the backend reads `UMBRIEL_SOCKET`
  from the session's environment when the launcher did not pass it.
- Synchronize the embedded Computer Use backend to standalone v0.7.53. The
  crate and the `server.rs` literal are 0.7.53, the standalone version. The
  standalone release replaces `libxkbcommon` in the GNOME `type_text` keymap
  preflight with the pure-Rust `kbvm` crate so its static musl builds can run
  the check. The embedded copy keeps the `libxkbcommon` preflight: `kbvm`
  needs Rust 1.95, the pinned nixpkgs builds with Rust 1.93, and the packaged
  app always has the library. The musl release builds and their CI job have no
  counterpart here. The HTTP listener integration test kills and reaps its
  server when an assertion fails, as in the standalone release.
- Synchronize the embedded Computer Use backend to standalone v0.7.52.
  `screenshot`, `get_app_state` and the `screenshot_after` capture of every
  mutating tool take `screenshot_file_path`, an absolute path where the image
  is saved instead of returned as MCP image content. File output creates a
  new file and never replaces one. A bad path is refused before any capture or
  input. Over HTTP (`mcp --listen`) the parameter is refused. The in-app
  adapter does not pass it, so the app still gets its images inline.
- Synchronize the embedded Computer Use backend to standalone v0.7.51.
  `codex-computer-use-linux mcp --listen ADDR:PORT` serves MCP over
  streamable HTTP at `/mcp`. It needs a bearer token from
  `CODEX_COMPUTER_USE_MCP_TOKEN_FILE` or `CODEX_COMPUTER_USE_MCP_TOKEN` (the
  standalone `COMPUTER_USE_LINUX_MCP_TOKEN_FILE` and
  `COMPUTER_USE_LINUX_MCP_TOKEN` names are aliases). It refuses requests with
  an `Origin` header or a `Host` outside `--allowed-host`, and refuses to start
  with `CODEX_COMPUTER_USE_ENABLE_SHELL=1`. Over HTTP, element calls by index
  or selector, and `get_tree_page`, must pass `snapshot_id`. Without `--listen` the server is
  unchanged and opens no socket. The app and its host bridge still start the
  backend over stdio.
- Synchronize the embedded Computer Use backend to standalone v0.7.48.
  `get_app_state`, `include_tree` observations and `get_tree_page` return a
  `snapshot_id`. `click`, `scroll`, `perform_action`, `set_value` and
  `get_tree_page` take it, and a call that picks its element by
  `element_index` or selector and names a replaced snapshot is refused before
  any window is raised or input is sent. A coordinate scroll on Wayland sends
  the wheel from the uinput absolute pointer that moved the pointer, so GNOME
  no longer drops it for XWayland windows, and the route needs no ydotool
  daemon. `left` and `right` scroll the way they say on the uinput and
  ydotool routes. `scroll` checks the target app's ownership of an
  `element_index` when the call passes only `x` or only `y`. The host bridge
  pages a large tree with its `snapshot_id`, so a tree replaced while it is
  paged comes back marked partial instead of mixing two trees.
- Synchronize the embedded Computer Use backend to standalone v0.7.47.
  `setup_window_targeting` and `setup-window-targeting` install the user copy
  of the Codex GNOME Shell extension in `$XDG_DATA_HOME/gnome-shell/extensions`,
  where GNOME Shell loads user extensions, and fall back to `~/.local/share`
  only when `XDG_DATA_HOME` is unset or empty, as GLib does. When GNOME Shell
  already loaded a user copy, setup updates the copy the Shell reports. Before,
  setup always wrote under `~/.local/share`, so with `XDG_DATA_HOME` set
  elsewhere the Shell never loaded that copy, and the new login setup asked for
  did not help. The backend inherits the launcher's environment through the
  host bridge, so `XDG_DATA_HOME` reaches it without a forwarding list. The
  `setup-window-targeting` help names all five display-only metadata fields.
  The crate's tests no longer leave D-Bus sockets in `/tmp`: each private bus
  listens in its own fixture directory, which the test removes, and has no
  service directories. A lint test fails on `unix:tmpdir`, the session config,
  or a bus started without its own config.
  `codex-computer-use-indicator` starts its error messages with its own name
  instead of the standalone `computer-use-linux-indicator`. The remote desktop
  persistence warnings use the `[codex-computer-use]` prefix, and the GNOME
  window, monitor and outdated-extension errors name the Codex GNOME Shell
  extension, as the other messages of this copy do.
- Synchronize the embedded Computer Use backend to standalone v0.7.46.
  `codex-computer-use-cosmic` and `codex-computer-use-indicator` check their
  command line before they do anything, as `codex-computer-use-linux` does
  since the v0.7.45 sync. Both print help on `-h` or `--help` and exit 0. The
  indicator takes no arguments, and the COSMIC helper takes only its five
  commands and `--window-id`. Anything else prints an error on stderr and
  exits 2. The indicator used to start on `--help` or any flag: it took its
  lock files in `XDG_RUNTIME_DIR` and connected to the compositor. The COSMIC
  helper exited 1 on a bad line, and `probe --help` failed instead of printing
  help. The backend starts both as before. `setup_window_targeting` and
  `setup-window-targeting` no longer ask for a new login when only the Codex
  GNOME Shell extension's display metadata changed (`name`, `description`,
  `url`, `version-name`, `donations`), such as the `url` the v0.7.45 sync
  added. While the extension is enabled, or its state cannot be read, a
  changed `extension.js` or a change to any other `metadata.json` field, such
  as `shell-version`, still sets `requires_shell_reload`. The
  `press_key` description and the `type_text` sentence of the MCP instructions
  name pixelflux, `setup --help` says when setup requests `IsEnabled`, and the
  `terminal_command`, `pid`, click `x` and `y`, and `set_value` `value` docs
  match the code.
- Synchronize the embedded Computer Use backend to standalone v0.7.45, which
  includes v0.7.44. `codex-computer-use-linux` validates the whole command
  line before anything runs. Every command prints its own help on `-h` or
  `--help` and exits 0 without touching the desktop. Before, `setup --help`
  ran setup and `setup-window-targeting --help` installed the GNOME Shell
  extension. An unknown command, flag or argument count exits 2, `--` ends
  flags, and `abs-test` needs integer coordinates. The top-level usage lists
  every command but that development probe. AppShots passes `--` before an
  app lookup candidate that starts with `-`, such as a terminal titled
  `-zsh`, which the strict parser would refuse as a flag. The crate's
  `codex-chrome-extension-host` binary, which no package ships, follows the
  same rule: `--help` prints its usage, and a flag or a second argument exits
  2 before it binds its socket. The MCP instructions, tool descriptions and
  parameter docs now say what the code does: the screenshot routes, including
  the Codex GNOME Shell extension, and the pointer route order; that on
  Wayland a pointer position never goes through ydotool; which results warn
  about off-screen windows and points; that `move_window` and `resize_window`
  work only through the Codex GNOME Shell extension or X11/EWMH, where a
  resize sets the client area; and the order in which window-target fields
  resolve. The crate declares `rust-version = "1.89"`, and the Codex GNOME
  Shell extension metadata links this repository.
- Synchronize the embedded Computer Use backend to standalone v0.7.43, which
  includes v0.7.42. A click, scroll or drag coordinate between monitors now
  gets a warning. Monitors of different heights or offset rows leave parts of
  the screenshot that no monitor shows, and a point there used to pass as
  on-screen. The server reads the monitor layout once per screenshot, from the
  portal session, KWin or the compositor, and from RandR only on X11, so it
  never starts Xwayland. Without a layout that fits the screenshot, only its
  outer rectangle is checked, as before. Off-screen warnings say what the
  route did with the point: the portal sends nothing, the X server keeps the
  pointer on the screen, and the uinput device clamps it. A KWin element
  click gets no off-screen or gap warning, since KWin mapped its point onto
  an output; its portal route drops the off-screen warning v0.7.41 kept. A
  drag gets these
  warnings for each endpoint, a uinput drag says where an off-screen endpoint
  was clamped to, and a portal drag error names each endpoint that stopped it.
  When a stale uinput device cannot be replaced, the result names the route a
  retry takes, and a KWin element click reports that device failure instead
  of a mapping failure. Socket test fixtures, Rust and Python, stay under the
  Unix path limit when `TMPDIR` is long.
- Synchronize the embedded Computer Use backend to standalone v0.7.41. When a
  later screenshot reports a different desktop size, the next click,
  coordinate scroll or drag replaces the uinput absolute pointer with one
  sized to that screenshot, as KWin element clicks already did. A device
  sized for an earlier desktop scaled every point to the wrong place. With a
  matching device, an off-screen coordinate is clamped to the desktop edge and
  the click or scroll result says where it landed. If the replacement fails,
  the action is not sent and the result says why. A KWin element click keeps
  the note of its route, the uinput clamp note or the portal off-screen
  warning, with the KWin mapping appended. An untargeted scroll whose portal could not start and
  whose ydotool fallback then failed reports both errors.
- Synchronize the embedded Computer Use backend to standalone v0.7.40.
  v0.7.39 changed only the standalone npm wrapper and crates.io packaging, so
  it brings no crate source change here. Standalone synced back the generic
  fixes this copy carried first (uinput release safety, portal and KDE paste
  cancellation, the wtype `PATH` check, per-query focus timeouts, the niri
  output layout), and the copy now takes standalone's versions of them. What
  changes here: focus verification runs one more query after the 1 s
  transition allowance, each query bounded at 5 s, so queries that keep
  reporting another window fail after about 1 s instead of 11 s. Portal
  pointer input on niri reads niri's output layout through the niri backend,
  which also finds the IPC socket when the `niri` binary is missing. A failed
  uinput move before a scroll drops the device, as a failed click or drag
  already did. `doctor` hides `wtype` under `*_FORCE_XDOTOOL_KEYBOARD=1` only
  when xdotool and `DISPLAY` are available, since keyboard input uses wtype
  otherwise. A wtype that cannot start is detected by its errno instead of its
  error text. A portal backend that turns out unavailable between the
  preference check and the call no longer fails with its own message: the
  call takes the next route, which for pointer input on Wayland is the
  coordinate-input refusal. An untargeted scroll whose portal cannot start
  falls back to ydotool unless `*_FORCE_PORTAL_POINTER=1` is set, and a portal
  start failure in `press_key` or `type_text` reports standalone's message,
  without focused-element feedback.
- Synchronize the embedded Computer Use backend to standalone v0.7.38. On
  Sway the i3 backend scales window bounds from layout coordinates to capture
  pixels when every active output has the same scale, with edges rounded
  outward, and leaves them out with mixed scales or unreadable outputs;
  before, a window crop or window-relative click on a scaled output hit the
  wrong region. Disabled and non-desktop outputs no longer make the Sway
  output layout unreadable. The backend runs `swaymsg` when `i3-msg` is
  missing and takes the first of `I3SOCK` and `SWAYSOCK` that names a socket
  file, then the newest i3 socket, then the newest `sway-ipc.*.sock`, so Sway
  works without the i3 package. A failed `swaymsg` command reports the error
  it printed on stdout.
- Synchronize the embedded Computer Use backend to standalone v0.7.37. The
  i3 backend also serves Sway: it lists and focuses native Wayland windows
  (focus by `con_id`) with pids from the tree, and focuses X11 windows by
  their decimal id, which Sway requires. A native Wayland window's
  `window_id` is 2^32 plus its Sway container id, so it never collides with
  an X11 id. A window counts as hidden only while it sits in the scratchpad,
  so a shown Sway scratchpad window can be cropped and a hidden i3 one is
  marked hidden. An element action with an exact window target is refused
  when the cached tree was narrowed to one window but recorded none, or
  recorded one another window backend listed. The lockfile moves off the
  yanked async-executor 1.14.0. The screenshot
  backend pin `CODEX_COMPUTER_USE_SCREENSHOT_BACKEND` also reads the
  standalone `COMPUTER_USE_LINUX_SCREENSHOT_BACKEND`, and the indicator's
  agent name override also reads `CODEX_COMPUTER_USE_AGENT_NAME`, like every
  other embedded setting.
- Synchronize the embedded Computer Use backend to standalone v0.7.36. List
  and focus windows through `zwlr_foreign_toplevel_manager_v1` on wlroots
  compositors without a dedicated backend, and send `press_key` chords
  through `wtype` where no RemoteDesktop portal exists. Hyprland background
  input releases a key left down by a failed batch and refuses modifier-only
  chords. Same-pid windows and post-action trees close gaps in the element
  ownership check, and an unraised window crop of an unfocused target is
  refused. A compositor title that decorates the frame name (a Chromium
  profile suffix) narrows the tree to that frame. When the window listing is
  unavailable, `perform_action` and `set_value` with a window target and a
  `pid` check ownership by the pid instead of refusing.
  `CODEX_COMPUTER_USE_FORCE_PORTAL_KEYBOARD` keeps working for the new chord
  route, and Hyprland background mode also reads
  `CODEX_COMPUTER_USE_HYPRLAND_BACKGROUND`.
- Synchronize the embedded Computer Use backend to standalone v0.7.35.
  Accessibility trees use the compact node encoding by default, with
  `verbose: true` for the full encoding. `get_app_state` takes
  `interactive_only: true` and scopes the tree to the targeted window, and
  the element action tools take the same app target `click` takes. v0.7.35
  adds the capture-order refusal and Hyprland background mode below, plus the
  EIS restore-grant and pixelflux fixes under Fixed.
- Synchronize the embedded Computer Use backend to standalone v0.7.33. Drive
  Selkies desktops through the pixelflux computer-use API, use the portal's
  negotiated EIS pointer regions on GNOME, and bound wlroots output
  discovery.
- Refuse an unfocused targeted `get_app_state` screenshot before capturing
  anything, instead of grabbing the desktop and raising a portal prompt only
  to discard the image.
- Hyprland background mode: with `CODEX_COMPUTER_USE_HYPRLAND_BACKGROUND=1`
  (standalone alias `COMPUTER_USE_LINUX_HYPRLAND_BACKGROUND=1`),
  targeted keyboard input goes through `send_key_state` on the control
  socket without focusing the window, and unfocused targets are captured
  with `grim -T`, including windows on hidden workspaces. Keys never appear
  in process arguments, the indicator shows the input (masked unless the
  field is confirmed non-secret), and delivery errors say how many presses
  were confirmed so the caller sends only the remainder.
- Synchronize the embedded Computer Use backend to standalone v0.7.32. Add
  Selkies labwc window listing and activation, fix Konsole terminal paste and
  KWin logical output geometry, and repair GNOME capture acknowledgement.
  Native X11 pointer input now requires `xdotool`: clicks, scrolls and drags
  use XTEST on the selected display and fail without a system-wide fallback
  when `xdotool` is missing. Pace drag motion, preserve portal drags across
  monitor gaps, and attempt button release after press or motion failures.
- Synchronize the embedded Computer Use backend to standalone v0.7.31. Use
  per-monitor COSMIC portal coordinates and wait for EIS input readiness.
  Preserve and verify the target's focus across portal consent, read COSMIC
  window and output geometry, and avoid opening the GNOME overview when
  checking existing app focus.
- Synchronize the embedded Computer Use backend to standalone v0.7.30. Wake
  command readers when subprocesses finish instead of polling every 10 ms.
- Synchronize the embedded Computer Use backend to standalone v0.7.29. Cache
  desktop diagnostics for repeated `get_app_state` calls while rechecking
  accessibility each time. Refresh diagnostics for verbose requests,
  observation failures, failed actions and setup changes.
- Synchronize the embedded Computer Use backend to standalone v0.7.28. Report
  failed window lookup or activation as backend `unavailable` instead of
  incorrectly identifying GNOME Shell Introspect.
- Synchronize the embedded Computer Use backend to standalone v0.7.27. Bound
  large accessibility-tree tool results to 32,000 bytes, spill the complete
  compacted tree to a private file, and add `get_tree_page` for hosts that
  cannot read spill files. Preserve element indices across pages.
- Synchronize the embedded Computer Use backend to standalone v0.7.26. Find
  focused Chromium contenteditable editors, return partial trees when
  snapshots reach their deadline, and allow `max_nodes` up to 10000.
- Synchronize the embedded Computer Use backend to standalone v0.7.25. Accept
  explicit AT-SPI logical pointer coordinates through verified KWin geometry,
  reject ambiguous same-process window ownership, and capture through an
  already-running desktop portal without requiring a D-Bus activation file.

- Synchronize the embedded Computer Use backend to standalone v0.7.24. Carry scoped semantic recovery, exact Unicode editable-text verification, Qt native actions, KWin fractional-scale and dialog targeting, and X11 dispatch monitoring. Preserve Codex identities, Chrome integration, avatar feedback and cancellation guards.

- Synchronize the embedded Computer Use backend from v0.4.9 to standalone
  v0.7.6 as `0.7.6-linux-alpha1`. Carry the accessibility setup/guard, native
  AT-SPI actions, X11 geometry and screenshots, bounded KWin transactions,
  safe typing/cancellation, optional completion cue and portal persistence
  changes. Portal keyboard chords resolve modifiers and named keys through
  the live keymap on GNOME; letters/digits stay physical and KDE retains its
  keycode path. Preserve Codex DBus, Chrome, identity and operation guards.

- The launcher sends at most one anonymous `/app-launch` count per UTC day to
  the public GoatCounter dashboard so maintainers can gauge whether the
  distribution is useful. The background request uses one fixed,
  non-identifying User-Agent and contains no application, account, machine,
  version, architecture, language, screen, or referrer data;
  `CODEX_LINUX_DISABLE_USAGE_REPORTING=1` disables it.
- A disabled-by-default `deferred-update-build` Linux feature adds a **Build
  updates automatically** setting. Turning it off keeps notification and DMG
  verification active while deferring local package builds until an explicit
  **Check for updates**.
- The embedded Computer Use backend is synchronized to standalone v0.4.9 as
  `0.4.9-linux-alpha1`, including generic X11/EWMH window control, deep GTK4
  accessibility traversal, bounded queue and child-read work, X11 `xdotool`
  keyboard, text, and coordinate-click input, KDE portal scroll polarity, and
  portal key chords, with generic X11 registered last.
- A shared upstream DMG acceptance profile now produces the same structured
  decision for local installs, updater rebuilds, and scheduled CI. Scheduled
  rejections create one fingerprinted drift issue and supersede issues for
  older DMGs. Acceptance evaluates only the user's enabled Linux features and
  preserves the working app if any enabled feature drifts.
- Nix module configurations can select the opt-in `mcp-helper-reaper`
  feature. Its Rust helper is supplied by a reproducible Nix derivation and is
  not added to the default package closure.
- An opt-in `global-dictation` Linux feature enables the desktop app's global
  hold and toggle dictation shortcuts on X11 and Wayland. X11 uses Electron
  registration with a bounded modifier release watcher, while Wayland uses the
  XDG GlobalShortcuts and RemoteDesktop portals for press, release, and paste
  handling without direct input-device access or elevated permissions.

### Fixed

- The v0.7.52 sync lets GNOME `type_text` insert through AT-SPI
  EditableText when one keyboard layout group cannot type a character, such
  as Latin text with `us` and `il` groups. The text goes into the focused
  editable field of the verified, active target window, and the call reports
  success only when the field reads it back. The portal route, password
  fields, and text with a newline, tab or other control character keep the
  refusal.
- The v0.7.52 sync makes `get_app_state` report text selections. The AT-SPI
  proxy called `GetNselections`, which toolkits do not implement; it now calls
  `GetNSelections`.
- The v0.7.51 sync moves `rustix` from 1.1.4 to 1.1.6, which fixes
  RUSTSEC-2026-0486.
- The v0.7.51 sync makes a pid target read every AT-SPI root its process
  owns. A Qt Quick app can register an empty GTK root next to its populated
  Qt root, and `get_app_state(pid=...)` used to read only the first. A pid
  that owns no root returns an empty scoped tree with a note, not the whole
  desktop.
- The `include_tree` observation of `perform_action` and `set_value` reads
  the acted-on element's app, not the focused app.
- A window whose pid owns no AT-SPI root, such as a Flatpak app behind
  `xdg-dbus-proxy`, gets its tree by the window title. The title is used only
  for a window the compositor lists, and element calls check each node's
  owner.
- Synchronize the embedded Computer Use backend to standalone v0.7.49: its
  `rmcp` goes from 3.5.1 to 3.9.0, which clears RUSTSEC-2026-0457, -0461 and
  -0462 for the backend. Tool output schemas now list nullable fields as
  required, as `rmcp` 3.9.0 generates them. The backend already sent those
  fields as `null`, so results are unchanged. The `rmcp` 1.5.0 that Read Aloud
  and Record & Replay use is not part of this sync and is still in the range
  of RUSTSEC-2026-0462; like the backend they build the stdio transport only,
  not the HTTP client transports the advisory is about.
- A successful pixelflux click, scroll or drag in a Selkies container
  notifies the Codex avatar cursor, as the other pointer routes do. These
  routes had skipped it since the pixelflux backend arrived.
- A successful uinput scroll notifies the Codex avatar cursor, as every other
  pointer route already did.
- AppShots focuses windows from the i3 backend the way the backend does: by
  the decimal X11 id, or by `con_id` for a native Wayland window on Sway,
  through `i3-msg`, or `swaymsg` when i3 is not installed, on the same IPC
  socket. It sent a hex id, which Sway rejects, and always ran `i3-msg`. It
  skips the X11 window capture for windows without an X11 id. On Sway it picks
  a target from Xwayland stacking only when no native Wayland window is open
  besides ChatGPT, and otherwise offers none instead of guessing.
- The Chrome extension host retries an app-server start that fails with
  "Text file busy" (ETXTBSY), as the main backend already does for its
  helpers. exec fails that way while a thread that forked during the write
  still holds the executable open, which made Chrome host tests flaky.
- Keep the remote desktop restore grant when EIS setup fails after Start on a
  non-GNOME session such as COSMIC, so persistence does not drop the grant
  and prompt for consent again. The GNOME EIS fallback path already retained
  it.
- Connect the pixelflux client to the configured loopback host instead of
  always dialing 127.0.0.1, so `[::1]:PORT` reaches an IPv6-only server. Read
  screenshot dimensions from the PNG header instead of fully decoding the
  image, cap the typing request timeout at two minutes, and refuse text past
  the timeout budget before anything is sent instead of timing out mid-typing.

### Changed

- Restored and adapted the required Quit-confirmation focus patch because the
  current signed Linux package still opens its synchronous confirmation without
  a parent window. The patch discovers the handler through its unique semantic
  contract, uses a visible parent with reentrancy protection, and fails closed
  when that contract drifts.
- Remote mobile control now relies on the current upstream account-enrollment
  compatibility and Connections tab resolver instead of patching duplicate
  Linux-specific fallbacks into those paths.
- Remote notification hydration, replay, completed-item recovery, and remote
  terminal-status recovery are no longer part of the default Linux patch set and
  remain owned by the disabled-by-default `remote-mobile-control` feature.
- The `remote-mobile-control` feature no longer duplicates the generic Linux
  `remote_control` config preservation patch already owned by the core patch
  set.

### Fixed

- The launcher tests no longer send real counts to the production usage
  counter. The usage-reporting tests removed their test folder while the
  launcher's background reporter still ran. The reporter then recreated up
  to two `codex-launcher-test-*/state` folders in `TMPDIR`, found the test's
  fake curl gone, and ran the curl on PATH, about two real counts per run.
  The tests now wait for the reporter before cleanup, and kill the
  launcher's process group if it is still running after 10 seconds.
- The AppShots bare modifier monitor and the global dictation release watcher
  no longer leave an empty `.tmpXXXXXX` directory in `TMPDIR` where `stdbuf`
  is uutils coreutils. That `stdbuf` makes a temporary directory and then
  execs `xinput`, so nothing removed it (uutils/coreutils#13939): one per
  AppShots monitor start, and one per keyboard per global dictation hold.
  Each monitor now gives `stdbuf` a directory of its own and removes it when it
  exits, also on SIGHUP, SIGINT and SIGTERM. GNU `stdbuf` writes nothing there.
- The Node tests leave nothing in `TMPDIR`, also when a test fails. Socket
  fixtures move to `XDG_RUNTIME_DIR` when a socket path would not fit under
  `TMPDIR`, so the suite passes with a long `TMPDIR` too; without
  `XDG_RUNTIME_DIR` they fail with the limit and the path.
  `scripts/ci/run-node-checks.sh all` syntax-checks every tracked `.js` file,
  then runs every `*.test.js` and `test.js` with a fresh `TMPDIR` and fails,
  naming the entries, when a run leaves any. CI's Node step runs it, so CI
  runs exactly the files the guard checks; `scripts/ci-local.sh` still runs
  its own list. The GNOME dictation and package permission tests keep their
  scratch under `TMPDIR` too, and the shared app-server tests bind their
  sockets inside the `try` that removes them. The host-service tests wait for
  their detached bridge to exit and kill it if it still runs after 3 s. The
  Dock icon lock test's holder keeps the lock only while the test holds its
  stdin open. The runner does not pass `--test-force-exit`. That flag can drop
  finished tests from the report and still exit 0 (nodejs/node#64833). With
  it, 8 of 11 local runs on Node 24 and 26 reported up to 47 fewer tests than
  ran. A file that a leaked handle holds open fails the run with status 124
  when the runner's 300 s `timeout` watchdog ends it. CI requires `timeout`; a
  local run without it has no limit.
- The AppShots bare modifier monitor waits for `xinput --version` before it
  starts its XInput 2 stream, and reports `permission-denied` when the X
  server cannot be reached or has no XInput 2. Before, it judged the stream
  by whether it still ran 0.1 s after the start, so under load a failing
  `xinput` could print `ready` and then stop. SIGTERM or the app's exit
  still ends the monitor and the check while it waits. A stream that exits
  before the monitor reads its coprocess also gives `permission-denied`;
  before, the monitor stopped with an unbound-variable error and no output.
- The global dictation release watcher stops each helper subshell, signals
  its children, then ends the subshell with SIGKILL. A child that a subshell
  forked between `pkill -P` and its own end, such as the watchdog's `sleep`,
  no longer outlives the watcher. A second SIGINT, SIGTERM or SIGHUP during
  cleanup no longer cuts it short, which left the helpers running.
- The embedded Computer Use crate's
  `editable_text_normalization_mismatch_is_not_verified` test accepts
  `ReadbackTimedOut` as well as `MismatchAfterDeadline`, like the two other
  mismatch tests (agent-sh/computer-use-linux#431). Its last poll can start
  just before the one-second deadline and still be reading when it passes.
  Both outcomes leave the write unverified, and neither allows a replay.
- Desktop entries no longer offer a "New Window" action. It relied on the
  retired multi-instance launcher (`--new-instance`, `CODEX_MULTI_LAUNCH`),
  which the official app ignores, so it did nothing while the app was running
  (#1655). Use the app's own New Window command instead.
- The app no longer stops at launch with "Organization settings could not be
  loaded" on upstream 26.1021+. The remote-mobile-control patch added
  `--remote-control` (or the `proxy` subcommand) to every app-server launch,
  including the one-shot `--print-startup-config` check, which app-server
  0.164 rejects. Startup checks now run without those arguments; the
  long-running Desktop app-server still owns Remote Control.
- The updater no longer leaks a ~2 GB `workspaces/<version>` directory per
  release under `~/.cache/codex-update-manager`. Cache cleanup only pruned
  superseded upstream `.deb` files, so every rebuilt candidate's extracted app
  and package stayed on disk indefinitely (one long-running install reached
  34 workspaces / 59 GB). Cleanup now also removes workspaces that no persisted
  path still references, keeping the active build, the rebuilt package, the
  rollback package, and any in-flight install transaction, and it never follows
  a symlinked workspace root.
- The documented `UPSTREAM_DEB=/path/to/chatgpt_<version>_<arch>.deb make build-app`
  invocation (also `make rebuild`, `rebuild-install`, `inspect-upstream`, and
  `rebuild-next`) no longer fails with "Only one upstream .deb path may be
  provided". The Makefile forwards `UPSTREAM_DEB` to `install.sh` both through
  the recipe environment and as the positional argument, and duplicate-input
  detection treated that single documented input as two conflicting paths. A
  positional argument is now rejected only when it differs from the
  environment-provided path.
- The NixOS module publishes the package's workspace runtime libraries through
  `programs.nix-ld.libraries` when `programs.nix-ld` is enabled. Codex sources
  a login-shell snapshot before every sandboxed command, and on such systems
  that snapshot restores the host `NIX_LD_LIBRARY_PATH` over the value set by
  the packaged Bubblewrap adapter, so the adapter's libraries never reached the
  primary runtime's headless LibreOffice. The package exposes the list as
  `passthru.workspaceRuntimeLibraries`; the module test and the NixOS VM test
  cover the nix-ld path.
- The Nix workspace runtime now lets the primary runtime's bundled headless
  LibreOffice start on NixOS. Document conversions previously failed with
  `liblcms2.so.2: cannot open shared object file` and, once that library was
  present, `libcurl.so.4: version CURL_OPENSSL_4 not found`, because the
  sandbox library path carried only the GnuTLS-compat curl needed by the
  bundled Git. The path now includes `freetype` and `lcms2` and places the
  stock curl ahead of the GnuTLS-compat build, so `libcurl.so.4` resolves with
  OpenSSL symbol versions while `libcurl-gnutls.so.4` still reaches Git. The
  `nix-runtime` checks and the VM smoke test run a document-runtime probe that
  links all three libraries.
- Default builds now repair the renderer module cycle in signed stable Linux
  `26.908.31748` that can leave the main window empty with
  `Initial route prefetch failed: n is not a function`. The required core
  patch is acceptance-gated and must be retired when upstream removes the
  cycle.
- Wayland sessions again start the app on a native Wayland surface. The
  launcher appends `--ozone-platform=wayland` when `WAYLAND_DISPLAY` names a
  live compositor socket, the session is not X11, and no command-line argument,
  flag file, feature argument, or launcher hook already selects a backend.
  ChromeOS Crostini, GNOME Wayland with several monitors, and WSLg keep the X11
  default, and `CODEX_OZONE_PLATFORM=x11|wayland` pins a backend ahead of the
  detection; the Nix wrapper sets `x11` so `NIXOS_OZONE_WL` remains its opt-in.
  The runtime otherwise defaults to X11, so compositors that do not scale
  XWayland clients drew the window at 1x on a HiDPI output.
- Lifecycle hooks now use exported application paths without interpreting
  desktop arguments or deep-link URIs as launcher context. After-exit hooks
  receive the Electron status and cannot replace it when cleanup fails; the
  MCP and Node REPL reapers now run on normal and deep-link launches.
- The opt-in `frameless-titlebar` feature again hides official Linux overlay
  buttons. It retargets the current `titleBarOverlay` window options, zoom
  update, and theme-sync contracts, remaps Linux webview chrome to `native`,
  and rejects mixed, duplicate, or drifted official-package surfaces
  byte-identically. Retired DMG inset and user-agent layout-gate rewrites are
  omitted because official Linux already uses a 0px inset for both layouts.
- The opt-in Dock icon tweak is restored for the signed official Linux package,
  using its ChatGPT icon and desktop metadata while preserving ChatGPT
  Community window, tray, and managed launcher synchronization.
- Native remote-mobile builds now route side-by-side `--new-instance` launches
  through the normal single-instance handoff, preventing competing Desktop
  Remote Control owners. Nix module sessions instead proxy every Desktop
  app-server RPC to the single declarative systemd owner, so enablement,
  pairing, and status calls reach the process listening on the Unix control
  socket without restricting non-owner Desktop instances.
- Deferred upstream DMGs are revalidated before a build. A newer candidate
  supersedes the pending download, and a deleted cached DMG is redownloaded in
  the same explicit check. Fresh app-launch checks preserve the stable deferred
  candidate without an upstream DMG request; stale checks use HEAD and reuse a valid
  unchanged cached DMG, while offline checks leave it pending. The optional
  state marker retains the existing `update_detected` status so updater 0.10.x
  can read the state and resume its previous automatic-build behavior. State
  written by prerelease builds using `update_available` is migrated back to
  `update_detected` on read.
- Computer Use diagnostics now distinguish pointer-only direct uinput and
  RemoteDesktop support from keyboard-ready input. Portal capabilities require
  the methods and device/source types used by the runtime, plus the hidden
  cursor mode on ScreenCast v2 and newer, so incomplete portal implementations
  no longer produce a false-ready result without rejecting compatible v1 portals.
- Native X11 coordinate clicks now use one supervised xdotool XTEST command,
  fall back to ydotool only when xdotool cannot launch, and preserve nested X11
  session identity instead of importing a host Wayland display.
- Wrapper update checks no longer offer rebuilds when every change since the
  installed commit is limited to repository documentation or metadata.
- The updater feature picker now changes only the enabled feature list, preserving
  nested feature settings and other local configuration keys across rebuilds.
- The opt-in directory-only working-tree watcher now uses Watchbound for
  bounded recursive Linux watch coverage while retaining its existing Git-ignore,
  logical-path, root-recovery, and focus-recovery policies.
- The opt-in Dock icon tweak now targets the current upstream main-process
  bundle, restoring Linux window, tray, and desktop icon synchronization.
- The opt-in shallow repository watcher now patches both current app bundles
  and routes the Linux Parcel working-tree path through the same shallow host,
  restoring bounded watches on the latest upstream DMG.
- The opt-in directory-only working-tree watcher now routes the current Linux
  Parcel working-tree path through its existing bounded directory watcher,
  restoring the feature on the latest upstream DMG, with byte-verified rollback
  for its paired bundle writes.
- Computer Use now supports Plasma 5 and 6 KWin scripting, validates every
  ydotool 1.0.3+ command shape it emits, and rejects semantically incompatible
  CLIs even when a daemon socket exists. Hyprland dispatch validation handles
  exit-zero errors, modifier chords use the v0.4.3 delay, and an xdotool command
  that starts but fails is never replayed through ydotool.
- Open Target Discovery now resolves the selected Linux editor or terminal
  through the current private open-target command path. Command-path drift is
  reported before the feature changes the main bundle, so enabled-feature
  acceptance cannot mistake a partially patched bundle for success.
- Repeated current-DMG patch passes now keep composed native and frameless
  titlebars, external-open handling, Record & Replay, and Browser Use runtime
  resolution byte-identical. Complete markers no longer depend on
  function-local minified aliases, while partial markers remain fail-soft and
  leave drifted assets untouched.
- Remote mobile control now patches the current 26.721 dual-gate enablement
  bridge instead of reporting it as already applied. Startup auto-connects the
  environment owned by this Desktop without overwriting saved choices for
  other enrolled hosts.
- Updater-managed npm Codex CLI installs now serialize across daemon, launcher,
  and status processes. If npm reports the exact stale Arborist retirement
  directory failure, automatic paths preserve the working CLI and direct the
  user to read-only diagnostics. The explicit `repair-cli` command revalidates
  the condition under the shared lock, records crash-durable quarantines, and
  retries npm once per explicit invocation without discarding failed recovery
  state or concurrent updater state. A parent-independent bounded supervisor
  retains the lock while mutating npm children run without inheriting it,
  terminates their complete process group, and releases the lock only after
  cleanup if the updater parent or supervisor exits abruptly or the npm leader
  leaves a background descendant.
  Late routine CLI checks revalidate both the repair journal and their original
  CLI state before persisting a result. Missing-CLI preflight also re-resolves a
  CLI installed while it waited for the lock before consulting npm.
- Concurrent updater entrypoints now serialize state reloads and cache cleanup
  before persisting startup state. A second process can no longer prune an
  active rebuild workspace, while forced checks wait for startup maintenance
  instead of returning without checking upstream, and manual ready-package
  installs cannot race daemon reconciliation into launching the same install
  twice.
- Updater rebuild workspaces now retain the Git identity of the wrapper source
  after `.git` is stripped, so installed build metadata and packaged
  update-builder metadata report the wrapper commit instead of `unknown`.
- V2 pets now look toward the live pointer position after successful Linux
  Computer Use click, scroll, and drag actions, then return to their normal
  animation. The bridge is isolated per app instance and fails softly when its
  private runtime socket is unavailable.
- The updater daemon now detects that a package upgrade replaced its binary
  on disk and exits with a nonzero status so systemd's `Restart=on-failure`
  relaunches it on the new binary. Previously a running daemon survived every
  upgrade and kept staging rebuild workspaces with outdated logic, failing
  each periodic update until the next reboot.
- Launcher startup no longer requires Python's pidfd wrappers for normal
  launcher lock acquire and release. Pidfd remains reserved for the
  identity-verified stale Electron termination path.
- Approval notifications now preserve the upstream Approve, Approve for
  session, and Decline actions on Linux. A small freedesktop notification
  bridge forwards the action and close signals that Electron's Linux
  notification backend does not expose, with the existing View-only Electron
  notification retained as a fail-soft fallback.
- The opt-in `frameless-titlebar` feature now removes Electron-drawn window
  controls from Quick Chat as well as the primary window, keeping compositor-
  managed decoration behavior consistent across both window types.
- Remote mobile cold starts now select one runtime owner deterministically.
  Explicit systemd user-service configuration takes precedence over the
  Desktop app-server and standalone fallback, while a versioned Desktop marker
  prevents stale or forged marker content from suppressing the fallback.
- Remote mobile device keys now use a bounded, versioned file store with
  serialized read-modify-write updates and crash-durable atomic replacement.
  Unsafe paths, file types, ownership, permissions, malformed records, and
  oversized stores fail closed instead of being followed or silently erased.
- Remote mobile control now patches the current upstream webview chunks for
  feature sync, settings visibility, host enablement, and active conversation
  status. Revoking the final controller now also clears the current mobile setup
  state. The enablement bridge accepts the current bundle ordering where its log
  marker is declared after the request handler.
- Automated user-local updates no longer inherit or set developer overrides
  that could replace a running Electron app or bypass DMG acceptance. Manual
  and timer rebuilds now fail safely at promotion, transactional installs retain
  only the immediately previous app backup, and drift issue automation mutates
  only issues carrying its valid fingerprint marker.
- The Add Project folder picker is no longer parented to the Codex window on
  Linux X11. This avoids a GNOME Shell modal input grab that could lock desktop
  input and flood system logs, while preserving parented dialogs on Wayland,
  macOS, and Windows.
- Completed thread resume and turn submission once again use the upstream
  conversation ownership lifecycle. Removing the Linux-only ownership reset
  and submit-time reclaim avoids false ownership after failed turn starts and
  races between windows.
- Updater DMG downloads now publish crash-durable, content-addressed files only
  after a complete streamed download. Concurrent daemon and wrapper rebuilds
  cannot truncate or replace each other's input, and DMG hashing stays bounded
  in memory in both the updater and acceptance engine. A shared cache lease
  now bounds retained downloads to the state-referenced DMG and safely removes
  old hashes and temporary files abandoned by interrupted downloads.
- Linux settings search no longer shows unavailable macOS Dock icon controls or
  Suggested prompts results that do not render in the generated Linux settings
  page.
- Read Aloud no longer crashes the generated Linux desktop settings page after
  its shared controls moved from React hooks to class components. The feature's
  enabled state, voice setup actions, and speech pace now use the same
  class-based global-state bridge as the rest of that page.
- Cold launches no longer stall for a full second between acquiring the
  launcher lock and spawning Electron. The CLI version log line reads the
  probe result through command substitution, and the probe's watchdog
  subshell inherited that pipe: its `sleep 1` child survived the watchdog
  kill and held the pipe open until the sleep expired, so even a CLI that
  answers `--version` in ~50 ms blocked the launch path for ~1 s. The
  watchdog now runs detached from the caller's stdout/stderr, cutting that
- ASAR repacking no longer drops unpack rules for official packages that mark
  whole directories as unpacked. The build invoked asar through
  `npx --yes @electron/asar`, and npx re-parses its arguments through a shell
  on POSIX; that shell expanded the `{*.node,*.so,*.dylib}` unpack glob and
  multi-directory `--unpack-dir "{a,b}"` patterns into separate words, so asar
  silently honored only the first alternative. The signed stable package
  `26.924.22138` marks `node-hid/hidapi`, `node-hid/node_modules`,
  `better-sqlite3/lib`, `node-pty/build`, and other directories as unpacked,
  so repacking it failed the fail-closed layout verification and the candidate
  was never promoted. The asar CLI is now resolved once and invoked directly,
  which keeps glob arguments intact; the repacked archive preserves the
  official pack/unpack layout and the `.unpacked` payload byte-for-byte.

### Changed

- Local app generation is transactional: `install.sh` builds and validates a
  sibling candidate before replacing `codex-app`, keeps the working app on
  rejected or inconclusive candidates, and uses atomic directory exchange plus
  a recovery journal so interruption cannot remove the canonical app path.
- Cold starts overlap the webview server boot with the rest of launcher
  startup and run the five bundled plugin cache syncs concurrently. The
  launcher now spawns the Python webview server, does CLI lookup and cache
  syncs while it boots, and only then waits for readiness and verifies the
  origin — still strictly before Electron launches. The shared bundled
  marketplace metadata is staged exactly once before the concurrent syncs
  instead of being rewritten inside each sync. Measured on a warm-cache cold
  start, the sync block drops from ~285 ms to ~110 ms and the webview wait
  from ~150 ms to ~35 ms, putting Electron spawn ~330 ms earlier.
- The launcher now passes `--disable-dev-shm-usage` to Electron only when
  `/dev/shm` is missing, not writable, or smaller than 1 GiB (the container
  case the flag exists for). On regular desktops Chromium's renderer/GPU
  shared-memory buffers stay in RAM-backed `/dev/shm` instead of disk-backed
  temp storage, which improves rendering performance. Override with
  `CODEX_ELECTRON_DISABLE_DEV_SHM_USAGE=auto|0|1`.
- The launcher now adds `--force-renderer-accessibility` only when an
  assistive technology is detected (Orca or brltty running, the GNOME
  screen-reader setting, the AT-SPI accessibility state that
  `codex-computer-use-linux setup` enables — `org.a11y.Status IsEnabled` or
  `toolkit-accessibility` — or the `GNOME_ACCESSIBILITY` /
  `QT_LINUX_ACCESSIBILITY_ALWAYS_ON` / `ACCESSIBILITY_ENABLED` env markers).
  Keeping the Chromium accessibility engine on in every renderer measurably
  slows the webview UI, and the WSLg and wayland-gpu profiles already
  skipped it for that reason. Session-bus probes are watchdog-capped at
  0.5 s so a broken bus cannot delay launch.
  `CODEX_FORCE_RENDERER_ACCESSIBILITY=1|0` still overrides the detection in
  both directions.
- Refactored ASAR patching internals so `scripts/patch-linux-window-ui.js` is a
  CLI-only entrypoint and patch descriptors/implementations live under
  `scripts/patches/`.

### Removed

- Removed legacy external Linux feature patch contracts:
  `entrypoints.patches`, `entrypoints.mainBundlePatch`, `.patches`/`.default`
  descriptor exports, the unsuffixed `extracted-app` phase, and
  `patch-linux-window-ui.js` module exports.

## [0.8.4] - 2026-06-20

### Added

- The `make setup-native` Linux feature picker can now present a GUI checklist
  (zenity or kdialog) instead of the terminal-only numbered prompt, pre-checked
  with the currently-enabled features. It falls back to the terminal picker when
  no dialog tool or display is available (headless/SSH/CI) or when
  `CODEX_BOOTSTRAP_NO_GUI=1` is set. The existing Python discovery/validation/
  write path is reused unchanged.
- An "Install updates when you close Codex" toggle in the Keybinds settings page
  (new "Updates" section). When on (the default, matching prior behavior), a
  ready update waits for Codex to close and then installs; when off, updates
  wait until you explicitly click Update. The toggle persists to
  `~/.config/<appId>/settings.json` as `codex-linux-auto-update-on-exit`, and
  `codex-update-manager` rereads it during reconciliation as an overlay over
  `config.toml` so the in-app preference wins without restarting the service.
- `codex-update-manager` can now track newer *wrapper* releases (this repo's own
  Linux features and fixes) in addition to the upstream Codex DMG. Opt in with
  `enable_wrapper_updates = true` in `config.toml`; a new `check-wrapper`
  subcommand and the `status --json` output report the detected wrapper commit
  and a changelog of what changed. Detection is git-based, requires the remote
  candidate to descend from the installed checkout, clears stale candidates
  when no update is currently valid, uses timeout-bound non-interactive git
  commands, prefers curated `CHANGELOG.md` sections newer than the installed
  version, and falls back to git commit subjects. Packaged frozen bundles
  without a git checkout degrade gracefully (no wrapper tracking; updates arrive
  via a normal package upgrade).
- The opt-in `codex-wrapper-updater` update action can ask which optional Linux
  features to enable before rebuilding. The picker reads the recorded candidate
  wrapper source, preserves unknown/private feature ids from the existing
  config, saves selections to `~/.config/<appId>/linux-features.json`, and
  skips without blocking the update when there is no display, no dialog tool, a
  dialog launch failure, or a cancellation.
- The opt-in `codex-wrapper-updater` toolbar now shows the installed short
  wrapper commit as a SHA chip when build metadata is available, and shows a
  disabled "dev mode" action when the installed commit is ahead of the tracked
  remote.
- Launcher rendering mode `CODEX_LINUX_RENDERING_MODE=wayland-gpu`, which
  forces native Wayland with GPU compositing enabled and skips forced renderer
  accessibility by default for Wayland desktops where XWayland or software
  rendering is unstable.
- New opt-in Linux feature `read-aloud-mcp` that stages a standalone Rust Read
  Aloud MCP plugin with `doctor`, `read_aloud`, and `stop` tools. The MCP server
  reuses the Kokoro runner/model configuration from the Read Aloud UI feature
  and stays out of the default install unless enabled in
  `linux-features/features.json`. When bundled, the feature patches Codex's
  bundled plugin registry so the app keeps `read-aloud` installed, and the
  launcher syncs the plugin cache so new Codex windows expose the MCP tools
  through the same auto-install path as Computer Use.
- The Home Manager and NixOS modules gained a
  `programs.codexDesktopLinux.cliPackage` option that wraps the installed Codex
  Desktop launcher (and its `.desktop` entry) so it always starts with
  `CODEX_CLI_PATH` pointing at the chosen CLI. Because the path is baked into the
  launcher instead of exported as a session variable, Codex Desktop reliably
  finds the Codex CLI regardless of how it is launched (graphical autostart,
  application launcher, terminal, or warm-start handoff), even when the Nix
  profile is not on the graphical session `PATH`, and the change takes effect on
  the next app launch with no re-login. When unset it falls back to
  `remoteControl.package` if the remote-control service is enabled. This avoids
  the `Unable to locate the Codex CLI binary. Set CODEX_CLI_PATH ...` startup
  failure.

### Fixed

- `codex-update-manager` no longer depends on the `fs4` crate for updater check
  serialization. The updater now uses `std::fs::File::try_lock`, preserves the
  existing non-blocking `check.lock` behavior when another check is active, and
  adds regression coverage for `WouldBlock` lock contention semantics.
- The avatar overlay is focusable on Linux so inline pet reply inputs can accept
  keyboard input after being clicked, while still staying above the main Codex
  window as an overlay.
- Plugin marketplace browsing now preserves upstream's `remote_plugin`
  feature sync on Linux, so current app servers can load the remote OpenAI
  curated catalog instead of falling back to only locally installed plugins.
- The opt-in `remote-mobile-control` cold-start hook no longer removes
  `~/.local/bin/codex` when the launcher is actively using that symlink as
  `CODEX_CLI_PATH`.
- The in-app updater no longer quits into a broken `pkexec` install path when a
  minimal window-manager session has no graphical polkit authentication agent;
  it keeps the rebuilt package ready and reports a terminal `sudo
  /usr/bin/codex-update-manager ... --path ...` command instead.
- The opt-in Linux AppShots bare-modifier shortcuts now require left and right
  modifier keycodes, preventing a fast double-tap on one physical Alt or Shift
  key from opening AppShots.
- The wrapper updater no longer offers a "downgrade as update" when the
  installed build is ahead of the tracked remote. Detection records dev mode
  when the candidate does not descend from the installed commit, clears stale
  wrapper candidates when detection is not valid, and the apply path refuses to
  run while dev mode is recorded.
- Nix builds now rewrite crates.io API crate download URLs to the static
  crates.io CDN path, avoiding PR-only CI failures from crates.io API 403s
  while preserving the same lockfile checksums.
- Bundled Browser plugin staging now preserves local `file://` target support
  advertised by the Browser plugin while keeping remote file hosts and `data:`
  URLs blocked by the URL policy.
- `codex-update-manager` now prunes unreferenced updater workspaces under `~/.cache/codex-update-manager/workspaces`, removing heavy build artifacts (`builder/`, `codex-app/`, `dist/`) while preserving lightweight diagnostics such as `logs/` and rebuild reports.
- The Chrome native-messaging host now evicts stale browser clients when a newer Codex browser client connects, preventing old Node REPL sessions from repeatedly reattaching CDP and driving extension service-worker CPU.
- The bundled Chrome plugin is now auto-installed during app startup, matching Browser Use, so the plugin page no longer falls back to an install button after restart when the Linux native host is already staged.
- Nix builds, installer apps, and dev shells now use modern `7zz`, and the installer dependency check accepts `7zz` without requiring a separate legacy `7z` binary.
- Codex Desktop no longer removes user-enabled `remote_control = true` from the local Linux config before starting the app server.
- Linux webview bundles no longer ask current Codex CLI app servers to enable unsupported feature flags, avoiding connector authentication sync errors.
- Native Linux launches now keep GPU compositing enabled by default, avoiding sustained Electron GPU-process CPU usage on some X11/NVIDIA desktops. Users who still need the old flicker workaround can opt in with `CODEX_ELECTRON_DISABLE_GPU_COMPOSITING=1`.
- Linux Keybinds settings now show current upstream shortcut defaults for Quick Chat, alternate New Chat, search, terminal, browser, and thread actions, and no longer lists non-dispatchable runtime rows.

## [0.8.0] - 2026-05-16

### Added

- New opt-in Linux feature `remote-control-ui` that patches upstream webview bundles to expose the `remote_control` / Codex mobile UI surfaces on Linux without faking backend state, MFA, or connected-client data.
- `linux-features` can now contribute opt-in `webview-asset` patch descriptors in addition to main-bundle patches, so feature-scoped Linux UI experiments can hook hashed webview assets without being promoted into the core patch registry.

## [0.7.1] - 2026-05-06

### Fixed

- Local auto-update rebuilds and package builds now find the Rust toolchain reliably when `cargo` is installed via `rustup` under `~/.cargo/bin`, even if the `codex-update-manager` user service or packaging scripts inherit a reduced `PATH`.

### Added

- Regression coverage for the build-environment fix: updater path construction now has a unit test for `~/.cargo/bin`, and packaging helpers resolve `cargo` through the same fallback path used by Linux Computer Use staging.

## [0.7.0] - 2026-05-04

### Added

- Linux Computer Use plugin now exposes accessibility actions and editable-value setting via a new `perform_action` MCP tool. `element_index` selections resolve back to cached AT-SPI object references so actions and value writes target the same node as a click.
- UI-driven Linux app update flow: when an update is rebuilt and ready, the in-app updater control can request install. The app exits, the user service installs the package, and the launcher relaunches `/usr/bin/codex-desktop` after the update lands. Backed by a new `codex-update-manager install-ready` subcommand and a `scripts/rebuild-candidate.sh` helper packaged into the update-builder bundle.
- NixOS launcher exposes Electron GL/EGL libraries and primary-runtime native libraries via `LD_LIBRARY_PATH`, so the bundled Python/Node payloads (Pillow, NumPy, sharp, canvas) load on stock NixOS.
- The installer now bundles a managed Linux Node.js 22.22 runtime into `codex-app/resources/node-runtime`; packaged launches and local auto-update rebuilds use it before any system, nvm, asdf, or manually installed Node.js.

### Changed

- `get_app_state(window_id=...)` and `get_app_state(pid=...)` prefer exact PID/window-root matching when resolving the AT-SPI tree.
- `click(element_index=...)` falls back to the primary AT-SPI action when the element exposes no usable bounds.
- `app.asar` repack is now reproducible: file ordering is sorted and `node-pty/build/Makefile` (which embeds absolute build paths) is removed before packing.
- Native packages no longer hard-depend on distro `nodejs`/`npm`; the bundled managed Node.js runtime covers Codex CLI install/update flows, Browser Use, and updater rebuilds. This lets users with `nvm`, asdf, Volta, or nodejs.org tarball installs install the native package cleanly. Fixes #104.

### Fixed

- AT-SPI sentinel bounds no longer trigger bogus portal clicks on hidden or off-screen nodes.
- Linux quit now bypasses the close-to-tray gate so the app actually exits instead of getting trapped in the tray.
- Keybinds settings index patch tolerates upstream minified variable-name drift; the route map is detected via a `(0,X.lazy)` lookahead instead of hard-coded `c_e` / `Xge` / `Zge` names.
- NixOS-installed `start.sh` shebang is patched to a nix-store `bash` so the launcher actually runs on systems without `/bin/bash`.
- Native packages now always stage `scripts/lib/node-runtime.sh` into `/opt/codex-desktop/update-builder`, so local auto-update rebuilds can source the managed Node runtime helper instead of failing before package generation.

## [0.6.2] - 2026-05-01

### Changed

- Missing Codex CLI recovery is now exposed as an explicit `cli_status: NotInstalled` state in updater status output and persisted state, instead of overloading `Unknown`.
- Automatic installation of a missing Codex CLI is now documented and enforced as launcher-scoped behavior; the daemon and `codex-update-manager status` only report and notify when the dependency is missing.
- The Computer Use in-app UI surface is now opt-in. The MCP backend still registers by default; the UI controls are enabled when the user sets `CODEX_LINUX_ENABLE_COMPUTER_USE_UI=1` at build time, or persists `"codex-linux-computer-use-ui-enabled": true` in `~/.config/codex-desktop/settings.json` (also honoured by the `codex-update-manager` user service across rebuilds). Existing users who relied on the UI being on by default need to set one of these once.

### Added

- New `isComputerUseUiEnabled()` helper in `scripts/patch-linux-window-ui.js` that reads both the env var and the persisted settings flag.
- Smoke test `test_linux_computer_use_ui_opt_in_smoke` covering all three branches (default off, env-var on, settings-flag on).

### Fixed

- Launcher error messages now distinguish between a CLI that is missing versus an automatic installation attempt that failed, clarifying the supported recovery path.
- Missing-CLI desktop notifications now key off the explicit `NotInstalled` state instead of inferring absence from cleared fields.

## [0.6.1] - 2026-04-30

### Added

- New GitHub Actions workflow `upstream-build-app.yml` that builds `make build-app` against the real upstream `Codex.dmg`, caches the DMG between runs when upstream metadata is unchanged, and records the tested DMG URL, `Last-Modified`, `ETag`, `Content-Length`, `SHA-256`, size, and test timestamp in the job summary plus an uploaded JSON artifact.

### Changed

- Script smoke tests now assert that the upstream-DMG CI workflow continues to track DMG provenance and cache behavior, reducing the chance that future CI edits silently drop reproducibility metadata for upstream build validation.

## [0.6.0] - 2026-04-30

### Added

- Packaged GUI launches can now prompt to install a missing Codex CLI through `codex-update-manager`, preferring `kdialog` on KDE/Plasma, then `zenity`, and finally an actionable desktop notification when no dialog helper is available.
- `scripts/install-deps.sh` now installs one desktop-appropriate GUI dialog helper so first-run CLI installation works cleanly outside a terminal.
- GitHub Actions CI now runs Rust checks, script smoke tests, and real Debian, RPM, and pacman package build validations with job summaries.

### Changed

- `make build-app` now defers to `install.sh` when no `DMG=...` override is provided, so fresh checkouts can reuse or download `Codex.dmg` through the installer's normal flow instead of failing on a missing local cache path.
- Electron runtime downloads are now cached under `~/.cache/codex-desktop/electron` and resume interrupted transfers, reducing repeated `make build-app` rebuild time.
- Launcher CLI preflight now uses cached local CLI state on the fast path, leaving heavier `codex --version` and registry refresh work to the updater when the cache is stale or invalid.

### Fixed

- `make build-app` now rebuilds `better-sqlite3` with an Electron 41-compatible release when the upstream DMG bundles an older native module source.
- `codex-update-manager` now refreshes CLI status when the daemon starts and shows a desktop notification if the Codex CLI is missing, so package installs do not rely on the user manually checking updater state to understand why Codex Desktop cannot launch cleanly.
- When the Codex CLI is missing, terminal launches still prompt before installation and GUI launches now have a matching fallback path instead of failing with only a passive notification.


## [0.5.0] - 2026-04-30

### Added

- Linux Computer Use plugin and native Rust MCP backend `codex-computer-use-linux`. Provides AT-SPI accessibility-tree access, screenshot capture through GNOME Shell or XDG Desktop Portal, and `ydotool` input synthesis. Plugin is gated by OpenAI's per-account Statsig rollout (`computerUse` feature flag) — installing the package does not by itself make Computer Use appear in the Codex UI.
- Linux keybinds settings page injected into the Codex webview, with persistent toggles for the compact prompt window, system tray, and warm-start handoff.
- Warm-start handoff: launching the app while another instance is already running now sends the launch action over a Unix-domain socket (`launch-action.sock`) and exits, instead of starting a fresh Electron. New launcher CLI flags `--new-chat`, `--quick-chat`, `--prompt-chat`, `--hotkey-window` route through that path.
- Linux system tray with platform-gated guard, single-instance lock, and second-instance window focus through Electron's `requestSingleInstanceLock` / `second-instance` event.
- Polkit policy `com.github.ilysenko.codex-desktop-linux.update.policy` so privileged updater installs use the desktop authentication agent (`pkexec --disable-internal-agent`) instead of falling back to a textual prompt.
- openSUSE / zypper support across `scripts/install-deps.sh`, the `make install` target, and the updater's RPM install path.
- Browser Use bundled plugin resources are now installed alongside the Linux app, with launcher-side environment hydration for `CODEX_ELECTRON_RESOURCES_PATH`, `CODEX_BROWSER_USE_NODE_PATH`, and `CODEX_NODE_REPL_PATH`.
- Apt Node bootstrap: `install-deps.sh` prefers a compatible distro `nodejs`/`npm` candidate and otherwise installs Node.js 22 from NodeSource. CI matrix validates the bootstrap on Ubuntu 22.04, Ubuntu 24.04, and Debian 12.
- Electron version is now auto-detected from upstream DMG metadata (`Electron Framework.framework/Versions/A/Resources/Info.plist` then `app.asar` `package.json`); the pinned `41.3.0` remains as the fallback when detection fails.
- `codex-update-manager check-now --if-stale` subcommand and a launch-time best-effort check that skips when the last successful upstream check is still fresh.
- New updater subcommand `prompt-install-cli` plus persisted-state field `cli_last_verified_at` to support GUI-launched CLI install prompts and a cached-status fast path.

### Changed

- ASAR patcher refactored into independent fail-soft patch functions with regex-driven needles instead of hard-coded minified variable names. Added Node test suite (`scripts/patch-linux-window-ui.test.js`).
- DEB / RPM / pacman packages now declare `nodejs (>= 20)` and pull in `polkit` (or `policykit-1` on older Debian/Ubuntu) plus `pkexec`, so the privileged install flow works out of the box on every supported distro.
- Wayland sessions with `DISPLAY` available now default to `--ozone-platform=x11` for Electron popup positioning compatibility; pure Wayland sessions keep `--ozone-platform-hint=auto`.
- RPM `%preun` only stops and disables the user updater service on package erase (`$1 -eq 0`), not on upgrade. Prevents the long-standing footgun where every upgrade left the updater service stopped until the next user login.
- RPM staging now uses the shared `stage_common_package_files` / `stage_update_builder_bundle` helpers, fixing missing `.codex-linux/codex-packaged-runtime.sh` and an incomplete `update-builder/` payload in shipped RPMs.
- Updater check serialization moved to a kernel-backed file lock (`flock(2)` via the `fs4` crate). A non-graceful exit no longer leaves a stale sentinel file that silences future upstream checks.
- Webview server is now adopted and reused across launches instead of `pkill`-and-restart, and explicitly binds to `127.0.0.1` only.

### Fixed

- Failed `pkexec` authentication (exit code `126` or `127`) now keeps the candidate `ReadyToInstall` for retry on the next app exit, instead of marking the candidate permanently `Failed` and surfacing repeat prompts every reconcile cycle.
- RPM installs now reject non-newer package versions, matching the existing DEB and pacman downgrade guards.
- Linux browser annotation screenshots now use the stored anchor geometry and render only the selected marker, fixing misaligned and over-cluttered annotation captures.
- The Linux settings persistence patch now warns and skips instead of throwing when its needle is missing on a fresh upstream bundle, so the install pipeline no longer aborts on a bundle-shape change.
- DEB packages now alternate-depend on `pkexec | policykit-1` and `polkitd | policykit-1`, so installs succeed on Ubuntu 22.04 and Mint 21.x where the polkit binaries still ship inside `policykit-1`.

## [0.4.2] - 2026-04-23

### Changed

- `make build-app` now defers to `install.sh` when no `DMG=...` override is provided, so fresh checkouts can reuse or download `Codex.dmg` through the installer's normal flow instead of failing on a missing local cache path.
- Launcher CLI preflight now uses `install.sh` to decide when missing-CLI installation is allowed, instead of always enabling the updater's auto-install path up front.

### Fixed

- `codex-update-manager` now refreshes CLI status when the daemon starts and shows a desktop notification if the Codex CLI is missing, so package installs do not rely on the user manually checking updater state to understand why Codex Desktop cannot launch cleanly.
- When the Codex CLI is missing and the launcher starts from an interactive terminal, it now prompts before attempting installation instead of requiring the missing-CLI install behavior to be forced implicitly.

## [0.4.1] - 2026-04-19

### Added

- Debian `postinst` maintainer script for `codex-update-manager` so package installs and upgrades can reload user managers and bring the updater service back online.

### Changed

- Native package install and upgrade flows now make a best-effort attempt to start or re-enable `codex-update-manager.service` for active user sessions across Debian, RPM, and pacman packaging paths.
- `codex-update-manager status` now refreshes cached CLI status before printing and surfaces the current CLI error message in plain-text output.
- Native package maintainer hooks now share a single `codex-update-manager-user-service.sh` helper for `systemd --user` reload, start, enable, stop, and disable behavior across Debian, RPM, and pacman packaging paths.
- Packaging hook scripts now use explicit `shellcheck source=...` directives when sourcing the installed user-service helper so static linting can resolve the shared helper path cleanly.

### Fixed

- Restored the final success notification after automatic installs by replaying the `Installed` notification when the updater recovers from an interrupted `Installing` state or daemon restart.
- Deduplicated `Installed` notifications so successful recovery does not spam repeated desktop toasts.
- Hardened Codex CLI version-check caching and error handling so stale cached data does not mask a changed local CLI version or a failed version read.
- `PersistedState::save` now replaces `state.json` atomically with a temporary file and rename, so ad-hoc `codex-update-manager status` refreshes cannot leave partially written updater state behind during concurrent access.

## [0.4.0] - 2026-04-13

### Added

- Automatic Codex CLI installation during launcher preflight when the CLI is missing, exposed through the updater `cli-preflight --allow-install-missing` flow.
- Linux `Open in File Manager` integration in the patched app bundle.
- Launcher-side webview origin validation before Electron starts, with clearer diagnostics when port `5175` serves the wrong content or exits early.
- Expanded smoke coverage for Linux launcher generation and UI patching behavior.

### Changed

- Linux ASAR patching now also adjusts shell behavior, window icon handling, and default opaque window settings on Linux when the user has not explicitly chosen a translucent sidebar preference yet.
- Desktop notifications now resolve icons from packaged, system, and repository locations and send them as file URIs for better desktop-environment compatibility.
- `scripts/install-deps.sh` now owns the `7zz` bootstrap flow, probes pinned upstream tarballs newest-first with `HEAD` checks, and installs to `~/.local/bin` by default unless `SEVENZIP_SYSTEM_INSTALL=1`.
- Updated bundled dependencies and metadata: Electron `40.8.5`, `tokio` `1.51.1`, `windows-sys` `0.61.2`, and `codex-update-manager` `0.4.0`.

### Fixed

- Avoid Linux startup failures caused by stale minified symbol assumptions in the window icon patch (`t.join is not a function`).
- Make updater SHA-256 formatting deterministic so downloaded DMGs produce stable candidate versions and comparisons.
- Prevent `bootstrap_7zz` from warning on unsupported architectures when a working `7zz` or a new enough system `7z` is already available.
- Keep the Linux file manager patch fail-soft when upstream minified bundles drift while still validating that the expected Linux hooks were actually applied.

## [0.3.2] - 2026-04-07

### Fixed

- Fix transparent background flickering on Linux when moving the window or hovering over the sidebar. The upstream Electron app sets `backgroundColor: '#00000000'` (fully transparent) for non-Windows platforms, relying on macOS vibrancy. Linux has no compositor equivalent, causing the desktop to bleed through. The main bundle is now patched to use opaque theme-aware colors (`#000000` dark / `#f9f9f9` light) on Linux.
- Replace transparent startup background in `index.html` with `#1e1e1e` to prevent flash of transparency during app load.

## [0.3.1] - 2026-04-07

### Added

- CLI preflight: before Electron launches, the updater verifies the installed Codex CLI and updates it if a newer npm version is available. Uses a 1-hour cooldown for registry checks and falls back to `npm install -g --prefix ~/.local` if global install fails. Warns instead of blocking app launch on failure.
- Interrupted install recovery: if updater state is left in `Installing` after a crash or restart, the daemon now recovers automatically instead of getting stuck.
- Notification icon resolution chain: bundled, system, repo, then fallback name.
- Makefile targets: `run-app`, `service-enable`, `service-status`.

### Fixed

- `npm install -g` now falls back to `--prefix ~/.local` when global install requires root.

## [0.2.1] - 2026-04-02

### Added

- Native Arch Linux (pacman) package support for updater and install flow.
- Updater builder bundle fix for Arch rebuilds.
- User-local desktop integration (desktop entry, icon, systemd service for non-root installs).

### Fixed

- GPU compositing flickering: added `--disable-gpu-compositing` Electron flag.
- Recoverable 7z warnings handled; added `--fresh` / `--reuse-dmg` flags to installer.
- Graceful patching in `patch-linux-window-ui.js` (warn + skip instead of throw).

## [0.2.0] - 2026-03-27

### Added

- Fedora/RPM packaging support and update manager RPM integration.
- `scripts/install-deps.sh` for automated dependency installation.
- Shared native builders and hardened launcher startup.
- Packaged runtime helper (`codex-packaged-runtime.sh`).
- Failed privileged install no longer auto-retries every reconcile cycle.

### Fixed

- Privilege escalation uses installed binary for self-update.
- Pending install recovery from failed state.
- NVM toolchain preferred for service rebuilds.

## [0.1.0] - 2026-03-20

### Added

- Initial release: automated macOS DMG to Linux Electron app conversion.
- Debian (`.deb`) packaging.
- `codex-update-manager` daemon with systemd user service.
- Upstream DMG detection, local rebuild, and pending install flow.
- Nix flake for NixOS support.
- Wayland and X11 support with GPU error workarounds.
