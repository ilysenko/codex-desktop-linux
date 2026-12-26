# Skydive's development flake: the shell to build and test the helper in,
# and the desktop tests (tests/README.md). The package itself ships from
# the repository's flake; both build it with nix/package.nix.
#
#   nix develop ./skydive-linux
#   nix build ./skydive-linux#checks.x86_64-linux.sway -L
#   nix run ./skydive-linux#desktop-test        # in your own session
{
  inputs = {
    # The repository's flake.lock pins the same rust-overlay; nixpkgs is
    # pinned here for the dev shell and the VM tests.
    nixpkgs.url = "github:NixOS/nixpkgs/0e38b80e89954d74990f056730ca713b6d95cdd6";
    # GPUI tracks the latest stable Rust, ahead of nixpkgs.
    rust-overlay = {
      url = "github:oxalica/rust-overlay/4740c1e9f7ac4f135d7944780e1e891f5605a9cd";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # niri from main for its VM: SHM screencasts (niri-wm/niri#1791) came
    # after the 26.04 release. Built as nixpkgs builds niri.
    niri = {
      url = "github:niri-wm/niri/87b894424e1e190517690de099542679a0eddb97";
      flake = false;
    };
  };

  outputs = { nixpkgs, rust-overlay, niri, ... }:
    let
      lib = nixpkgs.lib;
      forEach = systems: f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      rust = pkgs: (rust-overlay.lib.mkRustBin { } pkgs).stable."1.100.0";
      # The helper with skydive-desktop-test.
      tools = pkgs: import ./nix/package.nix {
        inherit pkgs;
        desktopTest = true;
        buildRustPackage = (pkgs.makeRustPlatform {
          cargo = (rust pkgs).minimal;
          rustc = (rust pkgs).minimal;
        }).buildRustPackage;
      };
      # The window the test aims at (tests/probe.py).
      probe = pkgs: pkgs.writeShellScriptBin "skydive-desktop-test-probe" ''
        export GI_TYPELIB_PATH=${lib.makeSearchPath "lib/girepository-1.0"
          [ pkgs.gtk4 pkgs.pango.out pkgs.gdk-pixbuf pkgs.graphene pkgs.harfbuzz pkgs.glib.out pkgs.gobject-introspection ]}
        exec ${pkgs.python3.withPackages (p: [ p.pygobject3 ])}/bin/python3 ${./tests/probe.py} "$@"
      '';
    in
    {
      # The VMs need KVM; x86_64 only, as the repository's NixOS test.
      checks = forEach [ "x86_64-linux" ] (pkgs: import ./tests/vm.nix {
        inherit pkgs;
        tools = tools pkgs;
        probe = probe pkgs;
        niri = pkgs.niri.overrideAttrs (old: {
          # main says the last release's version, which nixpkgs checks.
          src = niri;
          cargoDeps = pkgs.rustPlatform.fetchCargoVendor {
            src = niri;
            hash = "sha256-al1roOd4uqpldF7vlPK9BO2KUZ7xvMpq1VMsr88cM0k=";
          };
        });
      });

      # The same test in the session you are in: answer the share dialog,
      # and move the mouse when it says WAIT hand.
      apps = forEach [ "x86_64-linux" "aarch64-linux" ] (pkgs: {
        desktop-test = {
          type = "app";
          program = lib.getExe (pkgs.writeShellApplication {
            name = "skydive-desktop-test-here";
            text = ''
              log=$(mktemp)
              trap 'kill "$probe" 2>/dev/null; rm -f "$log"' EXIT
              ${lib.getExe (probe pkgs)} >"$log" &
              probe=$!
              ${tools pkgs}/bin/skydive-desktop-test work "$log"
              ${tools pkgs}/bin/skydive-desktop-test hand "$log"
            '';
          });
        };
      });

      devShells = forEach [ "x86_64-linux" "aarch64-linux" ] (pkgs:
        let helper = tools pkgs; in {
          default = pkgs.mkShell {
            inputsFrom = [ helper ];
            packages = [
              ((rust pkgs).default.override { extensions = [ "rust-src" "clippy" "rustfmt" ]; })
            ];
            LD_LIBRARY_PATH = lib.makeLibraryPath [
              pkgs.wayland pkgs.libxkbcommon pkgs.libxcb pkgs.vulkan-loader pkgs.fontconfig pkgs.freetype
            ];
          };
        });
    };
}
