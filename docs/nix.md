# Nix

The flake downloads the official architecture-specific Linux package pinned in
`nix/upstream-linux-packages.json`, verifies its hash through Nix, extracts the
ELF payload, and wraps it with the required Nix libraries.

The derivation and directory installer pass
`--skip-oai-official-sig-verification` to the shared installer for that fixed
input. Nix has already checked its pinned hash; sandboxed builds do not fetch
live APT metadata to repeat signature verification. Build provenance records
`signatureVerification: "skipped"` for this step. Pins are refreshed through
signed metadata as described below. Ordinary local `.deb` builds outside these
Nix entrypoints verify by default without prompting; only the explicit flag
selects an unverified local build.

These inputs are official Linux `.deb` files. Nix wraps the official runtime
directly instead of replacing Electron or rebuilding upstream native modules.
The derivation audits every ELF in that payload. Target-architecture glibc
executables and native modules receive the Nix dynamic linker and runtime
RUNPATH; foreign, musl, Android, and static payloads are classified and left
alone. Electron needs one additional fix: `patchelf` normally moves its
interpreter metadata beyond the first 2 KiB, where the bundled libc detector
can no longer see it. The derivation relocates that metadata into verified
`patchelf` padding so the detector selects glibc without using Electron's
unsafe report fallback. These checks run against both official architectures.
The shared installer preserves `resources/app.asar` byte-for-byte when no ASAR
descriptor changes the bundle. Nix store packages enable the internal
[`nix-store-bundled-marketplace-permissions`](../linux-features/nix-store-bundled-marketplace-permissions/README.md)
feature to make bundled-plugin copies writable outside the store. Optional ASAR
features remain disabled unless explicitly selected. The ELF and native modules
come from upstream, with the Nix runtime adjustments described above.

```bash
nix run github:ilysenko/codex-desktop-linux
nix build .#codex-desktop
```

Supported systems are `x86_64-linux` and `aarch64-linux`. The flake maps these
to upstream `amd64` and `arm64` packages. It does not replace Electron or build
upstream native modules.

## Local checkout inputs

In a Git checkout, standard commands such as `nix build .#codex-desktop`
automatically use a Git input. This excludes `.git/` and untracked files,
including ignored build output. Tracked files use their current working-tree
contents; run `git add` for new source files before testing them.

Avoid explicit `path:.` or `path:/absolute/path/to/codex-desktop-linux` inputs:
they copy the whole directory into the Nix store before `flake.nix` can filter
derivation sources. When another flake consumes a local checkout, use
`git+file:///absolute/path/to/codex-desktop-linux` for its input URL.

## Flake outputs

The main package outputs are:

```text
codex-desktop
codex-desktop-computer-use-ui
codex-desktop-remote-mobile-control
codex-desktop-computer-use-ui-remote-mobile-control
```

The default app runs `codex-desktop`. Normal users should prefer the immutable
package output. `.#installer` is an audited source-staging tool for development
and packaging workflows; it is not a mutable updater for a Nix store package.

```bash
nix run github:ilysenko/codex-desktop-linux#codex-desktop
nix build .#codex-desktop-computer-use-ui
```

### Bundled Codex CLI

`codex-cli` exposes the Codex CLI shipped inside the default `codex-desktop`
package as `bin/codex`, together with `bin/codex-code-mode-host`. Both are
links into the Desktop payload, so the terminal CLI and Desktop follow one
flake pin, and installing both adds nothing to the closure. Used alone, it
still pulls the full Desktop closure.

```bash
nix run github:ilysenko/codex-desktop-linux#codex-cli -- --version
```

With Home Manager's own Codex module:

```nix
programs.codex.package = inputs.codex-desktop-linux.packages.${pkgs.stdenv.hostPlatform.system}.codex-cli;
```

The flake output links into the default Desktop build. If the NixOS or Home
Manager module selects another build (`linuxFeatures`, `computerUseUi`,
`remoteMobileControl` or `package`), use the module's read-only
`bundledCliPackage` instead, which links into that build and so adds no second
Desktop derivation:

```nix
programs.codex.package = config.programs.codexDesktopLinux.bundledCliPackage;
```

It is set whether or not the remote-control service is enabled, and it ignores
`cliPackage` and `remoteControl.package`. When the NixOS module selects Desktop
and Home Manager runs as a NixOS module, read it from
`osConfig.programs.codexDesktopLinux.bundledCliPackage`.

Differences from the standalone CLI distribution:

- The version is the one bundled with the pinned official Linux package, not
  the latest npm or GitHub release; update the flake input to move it.
- The CLI's own self-update does not apply to a Nix store path.
- The official Desktop payload does not include a bundled `bwrap` helper, so
  sandboxing behaves as it does when Desktop launches the same CLI.
- The Desktop's bundled `rg` stays next to the CLI for its own use and is not
  added to `bin/`, so it never shadows a user-installed ripgrep.

## Features

Use the NixOS or Home Manager module and pass explicit feature IDs. Defaults are
empty. Feature resources and required retained helper crates are staged by the
Nix derivation; helpers are release-built as Nix inputs, not during an update.

```nix
programs.codexDesktopLinux = {
  enable = true;
  linuxFeatures = [ "read-aloud" ];
};
```

Feature IDs are validated against `nix/linux-features.nix`. The two convenience
booleans remain available for existing configurations:

```nix
programs.codexDesktopLinux = {
  enable = true;
  computerUseUi.enable = true;
  remoteMobileControl.enable = false;
};
```

## Home Manager

Add the flake input and import its module:

```nix
{
  inputs.codex-desktop-linux.url =
    "github:ilysenko/codex-desktop-linux";

  outputs = { self, nixpkgs, home-manager, codex-desktop-linux, ... }: {
    homeConfigurations.igor = home-manager.lib.homeManagerConfiguration {
      pkgs = nixpkgs.legacyPackages.x86_64-linux;
      modules = [
        codex-desktop-linux.homeManagerModules.default
        {
          programs.codexDesktopLinux = {
            enable = true;
            linuxFeatures = [ "read-aloud" "ui-tweaks" ];
          };
        }
      ];
    };
  };
}
```

## NixOS module

The NixOS module uses the same option namespace:

```nix
{
  imports = [ inputs.codex-desktop-linux.nixosModules.default ];

  programs.codexDesktopLinux = {
    enable = true;
    linuxFeatures = [ "codex-micro" ];
  };
}
```

The Nix package follows the standard `NIXOS_OZONE_WL` convention. When both
`NIXOS_OZONE_WL` and `WAYLAND_DISPLAY` are set, its wrapper starts Electron with
native Wayland rendering and text-input-v3 IME support. Otherwise the wrapper
sets `CODEX_OZONE_PLATFORM=x11` so the generic launcher's Wayland-session
detection does not select the backend behind that opt-in.

On NixOS the launcher includes a package-local Bubblewrap adapter on `PATH` for
the Codex Linux command sandbox. The adapter preserves the sandbox policy and
adds the packaged `nix-ld` interpreter and runtime libraries inside that mount
namespace. Generic Linux Git, Node.js, Python, and pnpm runtimes downloaded into
the user cache, and the primary runtime's bundled headless LibreOffice, therefore
work in sandboxed workspace commands without enabling the system-wide
`programs.nix-ld` module. Other Nix systems keep the normal
launcher path and use their system Bubblewrap integration.

The adapter uses the generic loader symlink that NixOS provides through
`environment.stub-ld` by default. A system that explicitly disables both that
stub and `programs.nix-ld` keeps the packaged Bubblewrap integration, but its
generic cached runtimes remain unavailable.

With `programs.nix-ld` enabled, the login shell exports `NIX_LD` and
`NIX_LD_LIBRARY_PATH`. Codex snapshots that shell and sources the snapshot
before every sandboxed command, which restores the host values over the ones
the adapter set. Cached generic runtimes then resolve libraries through the
system nix-ld path. The NixOS module therefore adds the package's workspace
runtime libraries to `programs.nix-ld.libraries` whenever nix-ld is enabled.
Home Manager cannot set that system option; add
`programs.codexDesktopLinux`'s package `passthru.workspaceRuntimeLibraries`
to `programs.nix-ld.libraries` in the NixOS configuration instead.

The wrapper uses the NixOS OpenGL driver path when it is present and retains
Mesa as a fallback. Proprietary drivers on non-NixOS distributions may still
need that distribution's usual Nix/OpenGL integration; the flake deliberately
does not add a separate `nixGL` input or replace the host driver with Mesa.

When `codex-micro` is selected, the module also exposes its packaged udev
rules. Optional declarative remote-control service options live under
`programs.codexDesktopLinux.remoteControl` and are independent of the desktop
feature flag.

The official package's bundled `resources/codex` CLI is used by default. Set
`programs.codexDesktopLinux.cliPackage` only to select a different Nix CLI;
the module wraps both the command and desktop entry with a default
`CODEX_CLI_PATH`, while preserving an explicit value from the launch
environment.

When `remoteControl.enable` is set, both modules install a user service and
route Desktop requests to its Unix socket. The service gets a normal user or
system profile `PATH`; `remoteControl.environment` accepts strings, integers,
booleans, and null values (null entries are omitted). Secrets belong in
`remoteControl.environmentFile`, which must be an absolute canonical runtime
path outside `/nix/store` and may start with `-` for systemd's optional-file
semantics. The launcher daemon is suppressed by default to avoid creating a
second owner; set `remoteControl.disableLauncherAutostart = false` only when
that behavior is intentional.

## Development shell

Enter the flake development environment with:

```bash
nix develop
```

It provides the baseline source-verification tools. Rust helper development
still uses the repository Cargo workspaces. Before sending a Nix change, test
evaluation and the audited host-architecture runtime:

```bash
nix flake check
nix build .#checks.$(nix eval --impure --raw --expr builtins.currentSystem).nix-runtime
```

## Updating pins

Pins are updated from signed OpenAI APT metadata:

```bash
scripts/ci/update-nix-hashes.sh
```

The automation checks both architectures. Do not hand-invent or bypass hashes.
The production pin workflow is dispatched by the standalone signed-package
watchdog only after the matching source revision has passed acceptance and any
required source repair has merged. It is not an independent timer: the
workflow binds its checkout, both package records, branch, pull request, and
explicit exact-head CI runs to one release campaign. The watchdog reviews and
merges that pull request only after the repository's required checks pass.

Validate changes with:

```bash
nix flake check
nix build .#checks.$(nix eval --impure --raw --expr builtins.currentSystem).nix-runtime
```

Nix outputs keep the **ChatGPT Community** desktop identity and shared upstream
`Codex` user profile. Do not run the Nix and official applications
concurrently.

Nix store packages do not use the mutable native-package updater. Update the
flake input or lock file and rebuild through your normal Nix/Home Manager/NixOS
workflow, for example:

```bash
nix flake update codex-desktop-linux
sudo nixos-rebuild switch --flake .#your-host
# or: home-manager switch --flake .#your-user
```

An unlocked `nix run github:ilysenko/codex-desktop-linux` follows the current
repository revision. A configuration with a lock file continues to use its
pinned revision until that input is updated.
