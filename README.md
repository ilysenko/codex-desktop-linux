<h1 align="center">ChatGPT Community for Linux</h1>

<p align="center">
  <a href="https://github.com/ilysenko/codex-desktop-linux/actions/workflows/ci.yml"><img src="https://github.com/ilysenko/codex-desktop-linux/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/ilysenko/codex-desktop-linux/actions/workflows/upstream-build-app.yml"><img src="https://github.com/ilysenko/codex-desktop-linux/actions/workflows/upstream-build-app.yml/badge.svg" alt="Official Linux package build"></a>
  <a href="https://discord.gg/skCB3DXqgw"><img src="https://img.shields.io/badge/Discord-Join%20the%20community-5865F2?logo=discord&logoColor=white" alt="Join the Discord community"></a>
</p>

<p align="center">
  English | <a href="README.zh-CN.md">简体中文</a> | <a href="README.fa.md">فارسی</a>
</p>

`codex-desktop` is an unofficial, community-maintained distribution of
OpenAI's official Linux ChatGPT desktop application. It verifies and
repackages the signed upstream Linux payload, adds disabled-by-default Linux
features, and produces deb, RPM, pacman, AppImage, and Nix outputs.

The custom application appears in desktop menus as **ChatGPT Community** and
uses an icon marked with a blue `C`. Its package and command are
`codex-desktop`, and its installation root is `/opt/codex-desktop`, so it is
easy to distinguish from OpenAI's separate **ChatGPT** package.

OpenAI's signed Linux `.deb` is the only upstream source. The official
Electron runtime, native modules, bundled `codex` and `rg`, code-mode host,
plugins, libraries, locales, and Owl metadata are reused directly. A clean
build applies only required compatibility patches to `resources/app.asar` and
preserves the official ELF runtime and bundled tools byte-for-byte. Optional
Linux features remain disabled unless explicitly selected.

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#uninstall">Uninstall</a> ·
  <a href="#feature-matrix">Features</a> ·
  <a href="#updates">Updates</a> ·
  <a href="#build-package-and-run">Build</a> ·
  <a href="#troubleshooting">Troubleshooting</a> ·
  <a href="#project-documentation">Docs</a> ·
  <a href="https://discord.gg/skCB3DXqgw">Discord</a>
</p>

Before contributing, read [CONTRIBUTING.md](CONTRIBUTING.md). Maintainers and
coding agents should also read [AGENTS.md](AGENTS.md).

## Install

Clone the repository before building a native package or AppImage:

```bash
git clone https://github.com/ilysenko/codex-desktop-linux.git
cd codex-desktop-linux
```

| Platform | Recommended command | Result |
|---|---|---|
| Debian, Ubuntu, Pop!_OS, Mint, Elementary | `make bootstrap-native` | Builds and installs a `.deb` |
| Raspberry Pi 5, 64-bit OS | `make bootstrap-native` | Builds the official `arm64` payload; see [Pi notes](docs/raspberry-pi-5.md) |
| Fedora | `make bootstrap-native` | Builds and installs an RPM |
| openSUSE | `make bootstrap-native` | Builds and installs an RPM |
| Arch, Manjaro, EndeavourOS | `make bootstrap-native` | Builds and installs a pacman package |
| Gentoo | `make bootstrap-native` | Builds a local ebuild and installs through Portage; audited features only, no updater |
| NixOS or another Nix system | `nix run github:ilysenko/codex-desktop-linux` | Builds and runs the flake output; see [Nix](docs/nix.md) |
| Atomic desktops or another distribution | `make build-app && make appimage` | Produces a local AppImage without the native updater |

Gentoo's application merge ignores `EMERGE_DEFAULT_OPTS` to install through the
generated ebuild rather than reuse a binary package. Global Portage settings are unchanged.
Gentoo has a phase-aware dependency and package-resource framework for audited
features. `ui-tweaks`, `remote-mobile-control` and
`community-features-in-gui-settings` are supported and remain
disabled by default; other repository features require their own support
declarations. Remote mobile control uses the existing Desktop-owned app-server;
the ebuild does not install or enable a remote-control service. The read-only
community catalog is embedded in ASAR and needs no extra Gentoo dependency or
updater snapshot; see its [Gentoo scope](linux-features/community-features-in-gui-settings/README.md#gentoo)
and the [Gentoo feature contract](docs/linux-features-architecture.md#gentoo-feature-contract).
Gentoo's local ebuild path has been tested on OpenRC; a Gentoo systemd
environment has not been tested. See [Gentoo validation scope](docs/native-setup.md#gentoo-local-ebuild).

The recommended native installation is:

```bash
make bootstrap-native
```

This installs build dependencies, resolves the current package through
OpenAI's signed stable APT metadata, builds `codex-app/`, creates the native
package for the detected distribution, and installs the newest artifact from
`dist/`.

If the dependencies are already installed, use:

```bash
make install-native
```

Repeated builds reuse verified package bodies in
`${XDG_CACHE_HOME:-$HOME/.cache}/codex-desktop/upstream-packages/`.
Every build still downloads and verifies the current signed stable metadata and
checks the cached package against it; a new release downloads a new package.
Downloads show progress, speed, and cache hits on stderr. Interactive terminals
refresh one line; redirected logs get a progress line every ten seconds, plus
start and finish messages. Downloads fail after five minutes of socket
inactivity. Only fully downloaded, verified packages enter the cache.
After a successful cache write, older cached packages are removed. If the cache
cannot be updated, the installer continues with the verified package. Set
`CODEX_UPSTREAM_CACHE_DIR` to use a different dedicated cache directory.

For the graphical guided installer, run the standalone repository entrypoint:

```bash
./install-community
```

(`make guided-install` invokes the same entrypoint.) The installer is part of
the repository setup experience, not an optional Linux feature. On desktops
with GTK4/PyGObject it walks through feature selection, installation options,
review, and build/install progress with a live log. Required features are
selected automatically; conflicting choices are disabled with the reason kept
visible.

The graphical installer does not modify feature implementations or feature
settings. It updates only the enabled-feature list and its own installer
preferences in the gitignored `linux-features/features.json`; any existing
feature settings are preserved unchanged. Native output always keeps the
repository identity `codex-desktop` under `/opt/codex-desktop`, whether or not
the automatic updater is included.

To configure features without installing yet, keep using:

```bash
make setup-native
make install-native
```

`make setup-native` only writes the local feature selection. It does not build
or install the application. See [Native setup](docs/native-setup.md) for the
guided flow, non-interactive settings, updater selection, and cleanup.

### Use an already downloaded official package

Normally the build resolves `amd64` or `arm64` from the signed stable index.
You can reuse an already-downloaded package body:

```bash
UPSTREAM_DEB=/path/to/chatgpt_<version>_<arch>.deb make build-app
```

The local package is verified against the signed stable metadata by default,
including its version, architecture, size, and SHA-256, without downloading its
body again. All builds verify without prompting or reading user input,
including interactive local builds. To choose the local exception explicitly:

```bash
./install.sh --skip-oai-official-sig-verification /path/to/chatgpt_<version>_<arch>.deb
```

The exception applies only to this invocation and still checks package name,
version format, architecture, and payload completeness. Build metadata records
`signatureVerification: "skipped"`; the caller is responsible for provenance.
Verification errors never silently enable the exception. See
[Build and packaging](docs/build-and-packaging.md#build-the-application-tree).
Old `.dmg`, `DMG=`, and `CODEX_DMG_*` inputs are intentionally unsupported.

### Before you install

- Only the latest signed stable OpenAI Linux package is supported, on `amd64`
  and `arm64`.
- Build tools require Node.js 20 or newer, npm, Python 3, curl, `gpgv`,
  `dpkg-deb`, tar, make, and a C/C++ toolchain. Rust is used for the updater and
  enabled native feature helpers. `make bootstrap-native` installs or guides
  you through these requirements.
- The official `chatgpt` and custom `codex-desktop` packages may coexist. By
  default they intentionally share the upstream `Codex` user profile and should
  not run at the same time. The optional `community-profile-isolation` feature
  gives Community separate Codex and Electron state and pins its bundled CLI so
  users who need isolated runtimes can avoid that shared-profile boundary.
- AppImage never adds `--no-sandbox` automatically. If your distribution
  disables unprivileged user namespaces, use the native package or follow the
  sandbox guidance in [Troubleshooting](docs/troubleshooting.md).

### Anonymous daily usage count

To help the community decide whether maintaining this distribution is useful,
the launcher sends at most one anonymous usage event per UTC day to the
[public GoatCounter dashboard](https://gary.goatcounter.com/). The event
contains only the fixed path `/app-launch`. GoatCounter derives an aggregate
country from the network request; no application activity, account or machine
identifier, version, architecture, package format, language, screen size, or
referrer is sent. Every installation sends the same fixed, non-identifying
User-Agent so GoatCounter does not discard the request as a bot.

The request runs silently in the background. A missing `curl`, a blocked
request, or any other error never delays the application and produces no
output. Disable the usage count with the single environment variable:

```bash
CODEX_LINUX_DISABLE_USAGE_REPORTING=1 codex-desktop
```

## Uninstall

First close both **ChatGPT Community** and the official **ChatGPT** application.
Then remove the native package with the package manager that installed it:

```bash
# Debian / Ubuntu
sudo apt remove codex-desktop

# Fedora
sudo dnf remove codex-desktop

# openSUSE
sudo zypper remove codex-desktop

# Arch / Manjaro
sudo pacman -R codex-desktop

# Gentoo
sudo emerge --deselect app-misc/codex-desktop
sudo emerge --unmerge app-misc/codex-desktop
```

Native package removal disables the user update service. If a service from an
older or manual installation remains, remove it explicitly:

```bash
systemctl --user disable --now codex-update-manager.service
systemctl --user daemon-reload
```

For AppImage, delete the AppImage file you built. For a repository-only app,
delete only the generated tree inside the checkout:

```bash
rm -rf -- ./codex-app
```

For Nix, remove the package from your profile, Home Manager configuration, or
NixOS module and rebuild that profile or system.

Package removal preserves user data. To remove only Community wrapper and
updater state, inspect and then delete the following directories:

```text
~/.config/codex-desktop
~/.local/state/codex-desktop
~/.cache/codex-desktop
~/.config/codex-update-manager
~/.local/state/codex-update-manager
~/.cache/codex-update-manager
```

If `community-profile-isolation` was enabled, its Community-owned state is
`~/.codex-community` and its Electron profile is `~/.config/Codex-Community`.
Remove those paths only when you intentionally want to delete that isolated
Community data.

If `remote-mobile-control` was enabled, revoke paired devices before removing
its private device keys. Do not remove `~/.codex` unless you intentionally want
to delete the default shared Codex profile, configuration, plugins, and project
state.

## Feature matrix

### Core distribution

| Capability | Default | How it is provided |
|---|---|---|
| Official ChatGPT Linux runtime | Always | Copied from the verified official `.deb` data payload |
| Signed source verification | Enabled | Pinned repository key → `InRelease` → `Packages` SHA-256 → package SHA-256; explicit local exceptions are recorded |
| Native deb, RPM, and pacman packages | Manual build | `make deb`, `make rpm`, or `make pacman` |
| AppImage | Manual build | `make appimage`; no automatic sandbox bypass or bundled updater |
| Nix flake | Manual build | `nix run github:ilysenko/codex-desktop-linux` |
| Transactional update manager | Native packages | Included unless built with `PACKAGE_WITH_UPDATER=0` |
| Official Browser and Chrome integrations | Upstream | Reused from the official Linux package; no legacy port layer |
| Reliable shell environment startup | Always | Owned by the verified upstream runtime; no core shell-startup patch is applied |
| Reliable approved quit completion | Upstream | The verified runtime consumes quit approval in its unique `before-quit` owner so teardown reaches `will-quit` |
| Optional Linux feature framework | Disabled | Configure with `make setup-native` |
| Distinct desktop identity | Always | **ChatGPT Community**, blue `C` icon, `codex-desktop` package identity |

### Optional Linux features

Every feature below is disabled by default. Its adjacent README describes
requirements, known limitations, configuration, and tests.

| Feature ID | Purpose | Documentation |
|---|---|---|
| `account-switcher` | Experimental encrypted ChatGPT login switching from the profile menu; requires Secret Service and `secret-tool`; shares local chats and settings | [Docs](linux-features/account-switcher/README.md) |
| `agent-workspace` | Agent-workspace settings and bridge for hidden desktop environments | [Docs](linux-features/agent-workspace/README.md) |
| `api-key-model-visibility` | Show models reported by API-key authenticated compatible providers | [Docs](linux-features/api-key-model-visibility/README.md) |
| `api-key-service-tier` | Fast/service-tier UI for API-key authenticated compatible providers | [Docs](linux-features/api-key-service-tier/README.md) |
| `app-server-main-process` | Allow authorized sudo in Full access by launching the local app-server from the main process | [Docs](linux-features/app-server-main-process/README.md) |
| `appshots` | Capture and crop the focused Linux window from the composer | [Docs](linux-features/appshots/README.md) |
| `authored-message-visibility` | Keep assistant and user messages visible after tool activity collapses | [Docs](linux-features/authored-message-visibility/README.md) |
| `authenticated-proxy` | Username/password support for HTTP proxies | [Docs](linux-features/authenticated-proxy/README.md) |
| `automation-extensions` | Multi-time schedules and eager `automation_update` exposure | [Docs](linux-features/automation-extensions/README.md) |
| `browser-proxy` | Pass explicit proxy settings to Browser Use network helpers | [Docs](linux-features/browser-proxy/README.md) |
| `chatgpt-dil-markdown-fallback` | Show saved Markdown when an interactive ChatGPT reply cannot render | [Docs](linux-features/chatgpt-dil-markdown-fallback/README.md) |
| `chatgpt-dots-any-country` | Keep ChatGPT Dots entry points visible when the account response is country-gated | [Docs](linux-features/chatgpt-dots-any-country/README.md) |
| `chatgpt-sidebar-separate-history` | Default the ChatGPT history filter to Chat and remember Chat / Work / All selections | [Docs](linux-features/chatgpt-sidebar-separate-history/README.md) |
| `chronicle-skysight` | Opt-in Linux desktop activity memory and restricted Skysight MCP tools | [Docs](linux-features/chronicle-skysight/README.md) |
| `codex-micro` | Work Louder Codex Micro hotplug and hidraw policy using upstream `node-hid` | [Docs](linux-features/codex-micro/README.md) |
| `community-features-in-gui-settings` | Browse public features, declared subfeatures and enabled local features atop General settings; build-selection counts and statuses, English and Simplified Chinese UI | [Docs](linux-features/community-features-in-gui-settings/README.md) |
| `community-profile-isolation` | Isolate Community Codex/Electron state and child CLI resolution from official ChatGPT | [Docs](linux-features/community-profile-isolation/README.md) |
| `computer-use-linux` | Linux desktop-control UI and native MCP backend | [Docs](linux-features/computer-use-linux/README.md) |
| `copilot-reasoning-effort` | Persistent reasoning-effort defaults for Copilot-auth sessions | [Docs](linux-features/copilot-reasoning-effort/README.md) |
| `desktop-identity` | Use the Community desktop entry for notification and child-process desktop identity | [Docs](linux-features/desktop-identity/README.md) |
| `desktop-new-window` | Add a New Window action to the ChatGPT Community desktop launcher | [Docs](linux-features/desktop-new-window/README.md) |
| `directory-only-working-tree-watch` | Bounded Watchbound working-tree watching | [Docs](linux-features/directory-only-working-tree-watch/README.md) |
| `filesystem-root-follow-ups` | Allow follow-ups in existing local tasks rooted at `/` | [Docs](linux-features/filesystem-root-follow-ups/README.md) |
| `flatpak-chrome-native-messaging` | Bridge the official Chrome extension into Flatpak Google Chrome | [Docs](linux-features/flatpak-chrome-native-messaging/README.md) |
| `fork-sidebar-fallback` | Allow chat forks without a ready optional sidebar rollout client | [Docs](linux-features/fork-sidebar-fallback/README.md) |
| `frameless-titlebar` | Hide official Linux overlay buttons for compositor-managed decorations | [Docs](linux-features/frameless-titlebar/README.md) |
| `global-dictation` | X11 and XDG portal global dictation hotkeys | [Docs](linux-features/global-dictation/README.md) |
| `wayland-global-shortcuts` | Native Wayland support for the app's Popout, Mini/Pet and other global shortcuts; independent of dictation | [Docs](linux-features/wayland-global-shortcuts/README.md) |
| `global-dictation-gnome` | Optional GNOME Shell paste companion without RemoteDesktop sessions; requires `global-dictation` and explicit extension activation | [Docs](linux-features/global-dictation-gnome/README.md) |
| `linux-performance-workarounds` | Measured renderer workarounds for affected systems | [Docs](linux-features/linux-performance-workarounds/README.md) |
| `mcp-helper-reaper` | Reap orphaned MCP helpers without touching live sessions | [Docs](linux-features/mcp-helper-reaper/README.md) |
| `model-picker-default-presets` | Configure ordered model/effort pairs behind ChatGPT Default | [Docs](linux-features/model-picker-default-presets/README.md) |
| `node-repl-reaper` | Reap Browser Use `node_repl` helpers leaked after owner exit | [Docs](linux-features/node-repl-reaper/README.md) |
| `omarchy-theme` | Load CSS generated from the current Omarchy theme | [Docs](linux-features/omarchy-theme/README.md) |
| `persistent-status-panel` | Keep the `/status` panel across thread switches and restarts | [Docs](linux-features/persistent-status-panel/README.md) |
| `pet-overlay` | Linux avatar-overlay placement and compositor hints | [Docs](linux-features/pet-overlay/README.md) |
| `preferred-editor-file-links` | Open source links in the selected editor with a plain click | [Docs](linux-features/preferred-editor-file-links/README.md) |
| `project-group-last-updated-sort` | Apply Last updated ordering to project groups and tasks | [Docs](linux-features/project-group-last-updated-sort/README.md) |
| `project-task-sort` | Restore Created ordering for alternate Projects tasks | [Docs](linux-features/project-task-sort/README.md) |
| `read-aloud` | Add Linux read-aloud controls to assistant responses | [Docs](linux-features/read-aloud/README.md) |
| `read-aloud-mcp` | Let the agent speak through the Linux Read Aloud backend | [Docs](linux-features/read-aloud-mcp/README.md) |
| `reasoning-visibility` | Add a translated, default-off General setting to show reasoning summaries; changes apply after restart | [Docs](linux-features/reasoning-visibility/README.md) |
| `record-and-replay` | Record a Linux demonstration and turn it into a reusable skill | [Docs](linux-features/record-and-replay/README.md) |
| `remote-control-ui` | Expose experimental remote-control settings on Linux | [Docs](linux-features/remote-control-ui/README.md) |
| `remote-mobile-control` | Experimental Linux remote-host and outbound-control flows | [Docs](linux-features/remote-mobile-control/README.md) |
| `shallow-repository-watches` | Avoid recursive main-thread walks for transient repository previews | [Docs](linux-features/shallow-repository-watches/README.md) |
| `shared-app-server-socket` | Share one protocol-transparent Unix app-server socket | [Docs](linux-features/shared-app-server-socket/README.md) |
| `start-minimized-to-tray` | Add opt-in General settings to start hidden in the tray, either on every launch or only at login autostart | [Docs](linux-features/start-minimized-to-tray/README.md) |
| `thorium-chrome-plugin` | Add Thorium to the official bundled Chrome integration | [Docs](linux-features/thorium-chrome-plugin/README.md) |
| `tray-usage` | Show usage remaining in the Linux system-tray menu | [Docs](linux-features/tray-usage/README.md) |
| `usage-limit-send-attempt` | Keep Send available in local Codex threads when the signed-in account reports exhausted usage | [Docs](linux-features/usage-limit-send-attempt/README.md) |
| `ui-tweaks` | Optional visual and interaction customizations | [Docs](linux-features/ui-tweaks/README.md) |

For GNOME Wayland dictation without RemoteDesktop permission prompts, select
both `global-dictation` and `global-dictation-gnome` with `make setup-native`,
then rebuild/install. The first app launch installs the companion for the current
user; log out/in and explicitly enable it with
`gnome-extensions enable global-dictation-gnome@chatgpt-community.local`.
Restart the app/helper after enabling the extension. The helper automatically
checks the companion's version at startup: a compatible enabled extension selects
GNOME; otherwise it selects RemoteDesktop. This choice stays fixed until restart.
Once GNOME is selected, paste errors never fall back to RemoteDesktop or retry.
The build feature only ships/installs the companion; a manually installed compatible
extension is also detected. Shortcut approval still uses GlobalShortcuts.
Disabling the build feature does not uninstall the user extension; see its
[activation and removal instructions](linux-features/global-dictation-gnome/README.md).

The optional Computer Use backend provides `guard-accessibility` for an
explicit foreground GNOME accessibility hold-open. It never starts
automatically; see [Linux Computer Use](docs/linux-computer-use.md).

With `shared-app-server-socket` enabled and Desktop running, use
`codex-desktop --cli` to attach Codex CLI to Desktop's app-server. See
[Attached CLI](linux-features/shared-app-server-socket/README.md#attached-cli).

Account rollouts and server-side ChatGPT features remain controlled by OpenAI.
Rebuilding this project does not unlock an account rollout.

For CSS font fallback lists, the optional
[`ui-tweaks` custom font input](linux-features/ui-tweaks/README.md#appearancecustomfontinput)
adds a switch between installed-font lists and manual font-stack entry in
Appearance. This nested tweak is disabled by default and must be enabled in
local feature settings before rebuilding.

The optional `ui-tweaks` sub-option `tweaks.selection.moreDetails.enabled`
restores **More details** in the Codex reply selection menu, asking ChatGPT
Quick Chat to explain the selected text with its source context. It is disabled
by default; see the [UI Tweaks configuration](linux-features/ui-tweaks/README.md#selectionmoredetails).

When testing a local build, launch `codex-app/start.sh` with the same Electron
flags as your normal desktop entry, including any required `--proxy-server=...`
argument. Quick Chat becomes available after ChatGPT account initialization.

The optional `ui-tweaks` sub-option `tweaks.selection.annotationSubmit.enabled`
makes Ctrl+Enter send the active selected-text annotation editor's text without
being intercepted by the regular composer; it is disabled by default.
See the [annotation submit configuration](linux-features/ui-tweaks/README.md#selectionannotationsubmit).

## Configure optional features

The recommended editor is the setup wizard:

```bash
make setup-native
```

For manual configuration, copy the example to the gitignored local file:

```bash
cp linux-features/features.example.json linux-features/features.json
```

```json
{
  "enabled": [
    "read-aloud",
    "ui-tweaks"
  ]
}
```

Then rebuild and install:

```bash
make install-native
```

Private features may live under the gitignored
`linux-features/local/<feature-id>/` tree and use the same manifest contract.
Known retired IDs are ignored to migrate old local configs; arbitrary unknown
IDs and misspellings remain errors. See [the feature framework README](linux-features/README.md)
and [feature architecture](docs/linux-features-architecture.md).

## Updates

deb, RPM, and pacman packages include `codex-update-manager` by default. Its user service
polls the same signed APT metadata, caches official packages by
version/architecture/SHA-256, reconstructs the selected native package with the
currently enabled features in a separate workspace, and waits for the managed
application to exit before an authorized package-manager install. A durable
transaction supports recovery from interrupted or partially applied installs;
this does not use the manual generated-tree directory exchange. The immediately
previous managed package remains available for rollback.

```bash
codex-update-manager status
codex-update-manager status --json
codex-update-manager check-now
codex-update-manager diagnose
codex-update-manager install-ready
codex-update-manager rollback
```

```bash
systemctl --user enable --now codex-update-manager.service
systemctl --user status codex-update-manager.service
journalctl --user -u codex-update-manager.service
```

Build a manual-update package without the service:

```bash
PACKAGE_WITH_UPDATER=0 make package
make install
```

AppImage, repository-only generated apps, Nix, and manual-update Gentoo outputs
do not use the native package updater. Full behavior and recovery steps are documented in
[Updater](docs/updater.md).

## Build, package, and run

```bash
# Build the local application tree and run it without installing a package
make build-app
make run-app

# Build and install the package format detected for this distribution
make package
make install

# Build a specific output
make deb
make rpm
make pacman
make appimage
```

Builds are transactional: a candidate is verified before it replaces the
working tree. Enabled ASAR-feature drift rejects a candidate; disabled features
are not probed. Package scripts consume the generated `codex-app/` tree. See
[Build and packaging](docs/build-and-packaging.md) for prerequisites, variables,
output layout, parallelism, and payload inspection.

## Troubleshooting

| Problem | First check |
|---|---|
| Official and Community launches interfere | Fully exit every `ChatGPT` process; both apps share the upstream profile |
| AppImage opens from Flatpak Chrome, but the extension says `Native transport disconnected` | Enable `flatpak-chrome-native-messaging`; see [Flatpak Chrome setup](docs/troubleshooting.md#appimage-opens-from-flatpak-chrome-but-the-extension-cannot-connect) |
| Browser/Chrome extension cannot connect after migration | Exit ChatGPT and Chrome completely, then follow the narrow cache repair in [Troubleshooting](docs/troubleshooting.md#browser-or-chrome-plugin-is-visible-but-cannot-connect) |
| Signature or package verification fails | Check time, network, `gpgv`, architecture, and disk space; intentional unverified local builds require the documented explicit flag |
| App does not launch | Run `/opt/codex-desktop/start.sh --diagnose` |
| App uses XWayland or needs persistent Electron flags | A confirmed Wayland session selects the native backend automatically; pin one with `CODEX_OZONE_PLATFORM=x11\|wayland`, or put one flag per line in `~/.config/codex-desktop/electron-flags.conf`, for example `--ozone-platform=x11` |
| AppImage reports a sandbox error | Enable user namespaces or install a native package; `--no-sandbox` is not added automatically |
| Enabled feature drifts after an upstream release | Disable that feature to confirm the clean baseline and attach its patch report to an issue |
| Updater waits for application exit | Close the managed app (default `/opt/codex-desktop/ChatGPT`); inspect `appExecutable` and `appRunning` with `codex-update-manager diagnose --json` |
| Old `codex-app.backup-*` reports permission errors | Inspect the exact path and follow the root-owned backup procedure; never delete a wildcard blindly |

Full guide: [Troubleshooting](docs/troubleshooting.md).

## Project documentation

- Getting started: [Native setup](docs/native-setup.md), [Build and packaging](docs/build-and-packaging.md), [Nix](docs/nix.md), [Raspberry Pi 5](docs/raspberry-pi-5.md)
- Runtime and maintenance: [Architecture](docs/architecture.md), [Updater](docs/updater.md), [Troubleshooting](docs/troubleshooting.md)
- Extensions: [Feature framework](linux-features/README.md), [Feature architecture](docs/linux-features-architecture.md), [Linux Computer Use](docs/linux-computer-use.md), [Record and Replay](docs/record-and-replay-linux.md), [Chronicle / Skysight](docs/linux-chronicle-skysight.md)
- Contributors: [Contributing](CONTRIBUTING.md), [Agent instructions](AGENTS.md), [Repository map](docs/agents/repository-map.md), [Validation playbook](docs/agents/validation-playbook.md), [Generated/runtime notes](docs/agents/generated-and-runtime-notes.md)
- Project operations: [GitHub CLI auth](docs/github-cli-auth.md), [Label governance](docs/label-governance.md)

Historical macOS DMG conversion, downloaded Electron replacement, native-module
rebuild, local webview server, and custom warm-start documents are intentionally
not active documentation: the official Linux package now owns those runtime
responsibilities.

## Disclaimer

This is an unofficial community project and is not affiliated with OpenAI.
ChatGPT, OpenAI services, trademarks, upstream application code, binaries, and
assets remain the property of OpenAI or their respective owners.

The repository downloads and repackages the official Linux payload locally; it
does not grant rights to OpenAI software or services. Use of ChatGPT remains
subject to OpenAI's applicable terms and server-side feature availability.

The MIT license applies only to this repository's wrapper source, packaging,
documentation, and community-owned extensions.

## License

[MIT](LICENSE)
