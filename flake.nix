{
  description = "codex-desktop built from OpenAI's official Linux package";

  nixConfig = {
    extra-substituters = [ "https://codex-desktop-linux.cachix.org" ];
    extra-trusted-public-keys = [
      "codex-desktop-linux.cachix.org-1:nX/xy6AdK9hQE24A8ALGjkCKj2ObFmcnemiL5Cid4nk="
    ];
  };

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    # Only the Skydive helper uses it: GPUI needs a newer Rust than nixpkgs
    # has. skydive-linux/flake.nix pins the same revision.
    rust-overlay = {
      url = "github:oxalica/rust-overlay/4740c1e9f7ac4f135d7944780e1e891f5605a9cd";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, flake-utils, rust-overlay }:
    flake-utils.lib.eachSystem [ "x86_64-linux" "aarch64-linux" ] (system:
      let
        pkgs = import nixpkgs {
          inherit system;
          config.allowUnfree = true;
        };
        lib = pkgs.lib;
        nixLinuxFeatures = import ./nix/linux-features.nix { inherit lib; };
        upstreamPins = builtins.fromJSON (builtins.readFile ./nix/upstream-linux-packages.json);
        codexVersion = upstreamPins.version;
        officialPackage = {
          x86_64-linux = {
            architecture = "amd64";
            url = "https://persistent.oaistatic.com/codex-app-prod/linux/deb/${upstreamPins.amd64.repositoryPath}";
            hash = upstreamPins.amd64.sri;
          };
          aarch64-linux = {
            architecture = "arm64";
            url = "https://persistent.oaistatic.com/codex-app-prod/linux/deb/${upstreamPins.arm64.repositoryPath}";
            hash = upstreamPins.arm64.sri;
          };
        }.${system};
        officialRuntimePaths = {
          x86_64-linux = {
            sky = "resources/cua_node/lib/node_modules/@oai/sky/bin/linux/sky_linux_x64";
            extensionHost = "resources/plugins/openai-bundled/plugins/chrome/extension-host/linux/x64/extension-host";
          };
          aarch64-linux = {
            sky = "resources/cua_node/lib/node_modules/@oai/sky/bin/linux/sky_linux_arm64";
            extensionHost = "resources/plugins/openai-bundled/plugins/chrome/extension-host/linux/arm64/extension-host";
          };
        }.${system};
        upstreamDeb = pkgs.fetchurl {
          inherit (officialPackage) url hash;
          name = "chatgpt_${codexVersion}_${officialPackage.architecture}.deb";
        };
        flakeSourceCommit = self.rev or (self.dirtyRev or "");
        flakeSourceRemote = "https://github.com/ilysenko/codex-desktop-linux.git";
        flakeSourceDateEpoch = toString (self.lastModified or 1);
        sourceRoot = lib.cleanSourceWith {
          src = ./.;
          filter = path: type:
            lib.cleanSourceFilter path type
            && (let
              value = toString path;
              name = baseNameOf value;
            in
              !(lib.elem name [ ".codex" "target" ])
              && builtins.match "^codex-app($|[-.].*)" name == null
              && builtins.match "^dist($|[-.].*)" name == null
              && !(lib.hasInfix "/.git/" value)
              && !(lib.hasSuffix "/linux-features/features.json" value)
              && !(lib.hasInfix "/linux-features/local/" value)
              && !(lib.hasInfix "/codex-app.backup-" value)
              && !(lib.hasInfix "/.codex-app.candidate-" value)
              && !(lib.hasInfix "/.codex-app.nix-candidate-" value));
        };
        runtimeLibraries = with pkgs; [
          alsa-lib atk at-spi2-atk at-spi2-core cairo cups dbus expat
          gdk-pixbuf glib graphite2 gtk3 libdrm libgbm libglvnd libnotify libusb1
          libpulseaudio libxkbcommon mesa nspr nss openssl pango pipewire systemd
          stdenv.cc.cc.lib
          tpm2-tss wayland xz zstd libX11 libXcomposite libXcursor libXdamage libXext
          libXfixes libXi libXrandr libXScrnSaver libXtst libxcb libxcrypt-legacy zlib
        ];
        runtimeLibraryPath = lib.concatStringsSep ":" [
          "${pkgs.addDriverRunpath.driverLink}/lib"
          (lib.makeLibraryPath runtimeLibraries)
        ];
        curlWithGnuTlsCompat = (pkgs.curl.override {
          gnutlsSupport = true;
          http3Support = false;
          opensslSupport = false;
        }).overrideAttrs (previousAttrs: {
          postPatch = (previousAttrs.postPatch or "") + ''
            substituteInPlace lib/libcurl.vers.in \
              --replace-fail \
                'CURL_@CURL_LIBCURL_VERSIONED_SYMBOLS_PREFIX@@CURL_LIBCURL_VERSIONED_SYMBOLS_SONAME@' \
                'CURL_GNUTLS_3'
          '';
        });
        # The primary runtime's headless LibreOffice links libcurl.so.4 with
        # CURL_OPENSSL_4 symbol versions, while its Git links
        # libcurl-gnutls.so.4. The stock curl must precede the GnuTLS-compat
        # build so libcurl.so.4 resolves to OpenSSL versions and only the
        # distinct libcurl-gnutls.so.4 name reaches the compat build.
        workspaceRuntimeLibraries = runtimeLibraries ++ [
          pkgs.fontconfig
          pkgs.freetype
          pkgs.lcms2.out
          pkgs.curl.out
          curlWithGnuTlsCompat.out
        ];
        workspaceRuntimeLibraryPath = lib.concatStringsSep ":" [
          "${pkgs.addDriverRunpath.driverLink}/lib"
          (lib.makeLibraryPath workspaceRuntimeLibraries)
        ];
        baseRuntimePackages = with pkgs; [
          bash coreutils curl findutils gawk gnugrep gnused libnotify nodejs procps
          python3 systemd util-linux xdg-utils
        ];
        featureRuntimePackages = featureIds:
          lib.optionals (lib.elem "appshots" featureIds) [ pkgs.xinput pkgs.xmodmap ]
          ++ lib.optionals (lib.elem "global-dictation" featureIds) [
            pkgs.xdotool pkgs.xinput pkgs.xmodmap
          ]
          ++ lib.optionals (
            lib.elem "read-aloud" featureIds || lib.elem "read-aloud-mcp" featureIds
          ) [ pkgs.alsa-utils ]
          ++ lib.optionals (lib.elem "computer-use-linux" featureIds) [ pkgs.glib pkgs.fontconfig ]
          ++ lib.optionals (lib.elem "account-switcher" featureIds) [ pkgs.libsecret ];
        runtimePathFor = featureIds:
          lib.makeBinPath (lib.unique (
            baseRuntimePackages ++ featureRuntimePackages featureIds
          ));
        genericRuntimeInterpreter = {
          x86_64-linux = "/lib64/ld-linux-x86-64.so.2";
          aarch64-linux = "/lib/ld-linux-aarch64.so.1";
        }.${system};
        dynamicLinker = pkgs.stdenv.cc.bintools.dynamicLinker;
        mkNixosBwrap = { realBwrap, runtimeInterpreter ? genericRuntimeInterpreter }:
          let
            source = pkgs.writeText "codex-desktop-nixos-bwrap.c" ''
              #define _XOPEN_SOURCE 700
              #include <errno.h>
              #include <stdio.h>
              #include <stdlib.h>
              #include <string.h>
              #include <unistd.h>

              static const char *real_bwrap = "${realBwrap}";
              static const char *generic_interpreter = "${runtimeInterpreter}";
              static const char *nix_ld = "${pkgs.nix-ld}/libexec/nix-ld";
              static const char *dynamic_linker = "${dynamicLinker}";
              static const char *runtime_library_path = "${workspaceRuntimeLibraryPath}";

              int main(int argc, char **argv) {
                int separator = -1;
                for (int index = 1; index < argc; index++) {
                  if (strcmp(argv[index], "--") == 0) {
                    separator = index;
                    break;
                  }
                }
                if (separator < 0) {
                  execv(real_bwrap, argv);
                  perror("execv real bubblewrap");
                  return 127;
                }

                char *mount_destination = realpath(generic_interpreter, NULL);
                if (mount_destination == NULL) {
                  if (errno == ENOENT) {
                    fprintf(stderr,
                            "codex-desktop: generic interpreter %s is unavailable; "
                            "cached generic runtimes remain disabled\n",
                            generic_interpreter);
                    execv(real_bwrap, argv);
                    perror("execv real bubblewrap");
                    return 127;
                  }
                  perror("resolve generic interpreter");
                  return 127;
                }

                const int extra_count = 9;
                char **rewritten = calloc((size_t)argc + (size_t)extra_count + 1,
                                          sizeof(*rewritten));
                if (rewritten == NULL) {
                  perror("allocate bubblewrap arguments");
                  return 127;
                }

                int output = 0;
                for (int index = 0; index < separator; index++) {
                  rewritten[output++] = argv[index];
                }
                rewritten[output++] = "--ro-bind";
                rewritten[output++] = (char *)nix_ld;
                rewritten[output++] = mount_destination;
                rewritten[output++] = "--setenv";
                rewritten[output++] = "NIX_LD";
                rewritten[output++] = (char *)dynamic_linker;
                rewritten[output++] = "--setenv";
                rewritten[output++] = "NIX_LD_LIBRARY_PATH";
                rewritten[output++] = (char *)runtime_library_path;
                for (int index = separator; index < argc; index++) {
                  rewritten[output++] = argv[index];
                }
                rewritten[output] = NULL;
                execv(real_bwrap, rewritten);
                perror("execv real bubblewrap");
                return 127;
              }
            '';
          in pkgs.runCommandCC "codex-desktop-nixos-bwrap" { } ''
            mkdir -p "$out/bin"
            "$CC" -std=c11 -O2 -Wall -Wextra -Werror \
              -o "$out/bin/bwrap" ${source}
          '';
        nixosBwrap = mkNixosBwrap {
          realBwrap = "${pkgs.bubblewrap}/bin/bwrap";
        };
        nixRuntimeLauncher = pkgs.writeShellScript "codex-desktop-nix-runtime-launcher" ''
          set -euo pipefail
          [ "$#" -gt 0 ]
          if [[ -e /etc/NIXOS ]]; then
            export PATH="${nixosBwrap}/bin:''${PATH-}"
          fi
          exec "$@"
        '';
        genericRuntimeProbe = pkgs.runCommandCC "codex-generic-runtime-probe" {
          nativeBuildInputs = [ pkgs.binutils pkgs.gnugrep pkgs.patchelf pkgs.pkg-config ];
          buildInputs = [ curlWithGnuTlsCompat ];
        } ''
          mkdir -p "$out/bin"
          printf '%s\n' \
            '#include <stdio.h>' \
            '#include <curl/curl.h>' \
            'int main(void) {' \
            '  if (curl_version() == NULL) return 1;' \
            '  puts("workspace-runtime-ok");' \
            '  return 0;' \
            '}' \
            > probe.c
          "$CC" -o "$out/bin/generic-runtime-probe" probe.c \
            $(pkg-config --cflags --libs libcurl)
          patchelf --remove-rpath "$out/bin/generic-runtime-probe"
          test -e ${curlWithGnuTlsCompat.out}/lib/libcurl-gnutls.so.4
          patchelf --replace-needed libcurl.so.4 libcurl-gnutls.so.4 \
            "$out/bin/generic-runtime-probe"
          patchelf --set-interpreter "${genericRuntimeInterpreter}" \
            "$out/bin/generic-runtime-probe"
          patchelf --print-needed "$out/bin/generic-runtime-probe" \
            | grep -Fx libcurl-gnutls.so.4
          readelf --version-info "$out/bin/generic-runtime-probe" \
            | grep -F CURL_GNUTLS_3
          readelf --version-info ${curlWithGnuTlsCompat.out}/lib/libcurl.so.4 \
            | grep -F 'Name: CURL_GNUTLS_3'
        '';
        documentRuntimeProbe = pkgs.runCommandCC "codex-document-runtime-probe" {
          nativeBuildInputs = [ pkgs.binutils pkgs.gnugrep pkgs.patchelf pkgs.pkg-config ];
          buildInputs = [ pkgs.curl pkgs.freetype pkgs.lcms2 ];
        } ''
          mkdir -p "$out/bin"
          printf '%s\n' \
            '#include <stdio.h>' \
            '#include <curl/curl.h>' \
            '#include <ft2build.h>' \
            '#include FT_FREETYPE_H' \
            '#include <lcms2.h>' \
            'int main(void) {' \
            '  FT_Library library;' \
            '  if (curl_version() == NULL) return 1;' \
            '  if (FT_Init_FreeType(&library) != 0) return 2;' \
            '  FT_Done_FreeType(library);' \
            '  if (cmsGetEncodedCMMversion() == 0) return 3;' \
            '  puts("document-runtime-ok");' \
            '  return 0;' \
            '}' \
            > probe.c
          "$CC" -o "$out/bin/document-runtime-probe" probe.c \
            $(pkg-config --cflags --libs libcurl freetype2 lcms2)
          patchelf --remove-rpath "$out/bin/document-runtime-probe"
          patchelf --set-interpreter "${genericRuntimeInterpreter}" \
            "$out/bin/document-runtime-probe"
          patchelf --print-needed "$out/bin/document-runtime-probe" \
            | grep -Fx libcurl.so.4
          patchelf --print-needed "$out/bin/document-runtime-probe" \
            | grep -Fx libfreetype.so.6
          patchelf --print-needed "$out/bin/document-runtime-probe" \
            | grep -Fx liblcms2.so.2
          readelf --version-info "$out/bin/document-runtime-probe" \
            | grep -F CURL_OPENSSL_4
        '';
        gsettingsSchemaPackages = with pkgs; [ gsettings-desktop-schemas gtk3 ];
        gsettingsSchemaRoot = package:
          lib.removeSuffix "/glib-2.0/schemas" (pkgs.glib.getSchemaPath package);
        gsettingsSchemaDataDirs =
          lib.concatMapStringsSep ":" gsettingsSchemaRoot gsettingsSchemaPackages;
        xdgDefaultDataDirs = "/usr/local/share:/usr/share";
        emptyFeaturesConfig = pkgs.writeText "empty-features.json" ''{"enabled":[]}'';
        helperWorkspaceSource = lib.cleanSourceWith {
          src = sourceRoot;
          filter = path: type:
            let
              # Relative to ./. and not sourceRoot: cleanSourceWith composes
              # filters onto the original source root, so this filter is called
              # with paths under ./., never under sourceRoot's own store path.
              relative = lib.removePrefix "${toString ./.}/" (toString path);
              workspacePaths = [
                "computer-use-linux"
                "read-aloud-linux"
                "record-replay-linux"
                "updater"
              ];
            in
            relative == "Cargo.toml"
            || relative == "Cargo.lock"
            || lib.any (workspace: relative == workspace || lib.hasPrefix "${workspace}/" relative) workspacePaths;
        };
        staticCratesFetchurl = args: pkgs.fetchurl (args // {
          # The pinned nixpkgs importCargoLock fetcher still uses the crates.io
          # API endpoint, which rejects its fetches with HTTP 403. Rewrite only
          # that fetcher's URLs to the equivalent immutable CDN endpoint; the
          # fixed-output derivation still verifies every Cargo.lock checksum.
          url = lib.replaceStrings
            [ "https://crates.io/api/v1/crates" ]
            [ "https://static.crates.io/crates" ]
            args.url;
        });
        staticCratesImportCargoLock = pkgs.rustPlatform.importCargoLock.override {
          fetchurl = staticCratesFetchurl;
        };
        staticCratesBuildRustPackage = pkgs.rustPlatform.buildRustPackage.override {
          importCargoLock = staticCratesImportCargoLock;
        };

        mkWorkspaceHelpers = featureIds:
          let
            computerUseEnabled = lib.elem "computer-use-linux" featureIds;
            readAloudEnabled = lib.elem "read-aloud-mcp" featureIds;
            recordReplayBackendEnabled =
              lib.elem "chronicle-skysight" featureIds || lib.elem "record-and-replay" featureIds;
            cargoPackages =
              lib.optionals computerUseEnabled [ "codex-computer-use-linux" ]
              ++ lib.optionals readAloudEnabled [ "codex-read-aloud-linux" ]
              ++ lib.optionals recordReplayBackendEnabled [ "codex-record-replay-linux" ];
            expectedBinaries =
              lib.optionals computerUseEnabled [ "codex-computer-use-linux" "codex-computer-use-cosmic" "codex-computer-use-indicator" ]
              ++ lib.optionals readAloudEnabled [ "codex-read-aloud-linux" ]
              ++ lib.optionals recordReplayBackendEnabled [ "codex-record-replay-linux" ];
          in
          if cargoPackages == [ ] then null else staticCratesBuildRustPackage {
            pname = "codex-desktop-feature-helpers";
            version = "0.1.0";
            src = helperWorkspaceSource;
            cargoLock.lockFile = ./Cargo.lock;
            cargoBuildFlags = lib.concatMap (package: [ "-p" package ]) cargoPackages;
            doCheck = false;
            installPhase = ''
              runHook preInstall
              mkdir -p "$out/bin"
              release="target/''${CARGO_BUILD_TARGET:-${pkgs.stdenv.hostPlatform.rust.rustcTarget}}/release"
              test -d "$release" || release=target/release
              ${lib.concatMapStringsSep "\n" (binary: ''
                test -x "$release/${binary}"
                install -m0755 "$release/${binary}" "$out/bin/${binary}"
              '') expectedBinaries}
              runHook postInstall
            '';
          };
        globalDictationHelper = staticCratesBuildRustPackage {
          pname = "codex-global-dictation-linux";
          version = "0.1.0";
          src = ./global-dictation-linux;
          cargoLock.lockFile = ./global-dictation-linux/Cargo.lock;
          doCheck = false;
        };
        # Skydive's helper (skydive-linux/nix/package.nix). GPUI needs a
        # newer Rust than nixpkgs has.
        skydiveRustToolchain = (rust-overlay.lib.mkRustBin { } pkgs).stable."1.100.0".minimal;
        skydiveHelper = import ./skydive-linux/nix/package.nix {
          inherit pkgs;
          buildRustPackage = (pkgs.makeRustPlatform {
            cargo = skydiveRustToolchain;
            rustc = skydiveRustToolchain;
          }).buildRustPackage.override {
            importCargoLock = staticCratesImportCargoLock;
          };
        };
        petKwinHelper = staticCratesBuildRustPackage {
          pname = "codex-pet-kwin";
          version = "0.1.0";
          src = ./linux-features/pet-overlay/kwin-helper;
          cargoLock.lockFile = ./linux-features/pet-overlay/kwin-helper/Cargo.lock;
          doCheck = false;
        };
        mcpReaperHelper = staticCratesBuildRustPackage {
          pname = "codex-mcp-helper-reaper";
          version = "0.1.0";
          src = ./linux-features/mcp-helper-reaper/reaper;
          cargoLock.lockFile = ./linux-features/mcp-helper-reaper/reaper/Cargo.lock;
          doCheck = false;
        };
        watchboundArtifacts = builtins.fromJSON (
          builtins.readFile ./linux-features/directory-only-working-tree-watch/watchbound-artifacts.json
        );
        watchboundVersion = watchboundArtifacts.version;
        watchboundSourceArchive = pkgs.fetchurl {
          name = "watchbound-${watchboundArtifacts.source.revision}.tar.gz";
          inherit (watchboundArtifacts.source) url sha256;
        };
        watchboundWrapperArchive = pkgs.fetchurl {
          name = "watchbound-${watchboundVersion}.tgz";
          inherit (watchboundArtifacts.packages.wrapper) url sha256;
        };
        watchboundLoaderArchive = pkgs.fetchurl {
          name = "watchbound-node-${watchboundVersion}.tgz";
          inherit (watchboundArtifacts.packages.loader) url sha256;
        };
        watchboundSource = pkgs.runCommandLocal "watchbound-${watchboundVersion}-source" {
          nativeBuildInputs = [ pkgs.gnutar pkgs.gzip ];
        } ''
          mkdir -p "$out"
          tar -xzf ${watchboundSourceArchive} -C "$out" --strip-components=1
          chmod -R u+w "$out"
          for manifest in "$out/package.json" "$out/js/package.json" "$out/node/package.json"; do
            substituteInPlace "$manifest" \
              --replace-fail '"version": "0.0.0-development"' '"version": "${watchboundVersion}"'
          done
          substituteInPlace "$out/js/package.json" \
            --replace-fail '"@gadicc/watchbound-node": "workspace:0.0.0-development"' \
              '"@gadicc/watchbound-node": "workspace:${watchboundVersion}"'
          substituteInPlace "$out/Cargo.toml" \
            --replace-fail 'version = "0.0.0-development"' 'version = "${watchboundVersion}"'
          substituteInPlace "$out/Cargo.lock" \
            --replace-fail 'version = "0.0.0-development"' 'version = "${watchboundVersion}"'
          substituteInPlace "$out/pnpm-lock.yaml" \
            --replace-fail 'specifier: workspace:0.0.0-development' \
              'specifier: workspace:${watchboundVersion}'
        '';
        watchboundTarget = {
          x86_64-linux = {
            id = "linux-x64-gnu";
            rustTarget = "x86_64-unknown-linux-gnu";
            binary = "watchbound.linux-x64-gnu.node";
            electronArch = "x64";
          };
          aarch64-linux = {
            id = "linux-arm64-gnu";
            rustTarget = "aarch64-unknown-linux-gnu";
            binary = "watchbound.linux-arm64-gnu.node";
            electronArch = "arm64";
          };
        }.${system};
        watchboundNative = staticCratesBuildRustPackage {
          pname = "watchbound-native-${watchboundTarget.id}";
          version = watchboundVersion;
          src = watchboundSource;
          cargoLock.lockFile = ./nix/watchbound-Cargo.lock;
          cargoBuildFlags = [ "-p" "watchbound-node" ];
          doCheck = false;
          installPhase = ''
            runHook preInstall
            release="target/''${CARGO_BUILD_TARGET:-${watchboundTarget.rustTarget}}/release"
            test -f "$release/libwatchbound_node.so" || release=target/release
            test -f "$release/libwatchbound_node.so"
            install -Dm0555 "$release/libwatchbound_node.so" \
              "$out/lib/${watchboundTarget.binary}"
            runHook postInstall
          '';
        };
        watchboundPackage = pkgs.stdenv.mkDerivation {
          pname = "watchbound-node-package-${watchboundTarget.id}";
          version = watchboundVersion;
          src = watchboundSource;
          nativeBuildInputs = [ pkgs.gnutar pkgs.gzip pkgs.nodejs_24 ];
          dontConfigure = true;
          dontBuild = true;
          installPhase = ''
            runHook preInstall
            node scripts/generate-nix-package.mjs \
              --target ${watchboundTarget.id} \
              --artifact ${watchboundNative}/lib/${watchboundTarget.binary} \
              --output "$out"
            rm -rf \
              "$out/lib/node_modules/watchbound" \
              "$out/lib/node_modules/@gadicc/watchbound-node"
            mkdir -p \
              "$out/lib/node_modules/watchbound" \
              "$out/lib/node_modules/@gadicc/watchbound-node"
            tar -xzf ${watchboundWrapperArchive} \
              -C "$out/lib/node_modules/watchbound" --strip-components=1
            tar -xzf ${watchboundLoaderArchive} \
              -C "$out/lib/node_modules/@gadicc/watchbound-node" --strip-components=1
            node ${sourceRoot}/linux-features/directory-only-working-tree-watch/watchbound-package.js \
              --verify-controlled-package-root "$out/lib/node_modules" ${watchboundTarget.electronArch}
            runHook postInstall
          '';
        };
        mkCodexDesktop = {
          linuxFeatureIds ? [ ],
          enableComputerUseUi ? false,
        }:
          let
            userFeatureIds = nixLinuxFeatures.normalize (
              linuxFeatureIds ++ lib.optional enableComputerUseUi "computer-use-linux"
            );
            internalNixFeatureIds = [ "nix-store-bundled-marketplace-permissions" ];
            effectiveFeatureIds = nixLinuxFeatures.normalizeAll (
              userFeatureIds ++ internalNixFeatureIds
            );
            recordReplayBackendEnabled =
              lib.elem "chronicle-skysight" effectiveFeatureIds
              || lib.elem "record-and-replay" effectiveFeatureIds;
            workspaceHelpers = mkWorkspaceHelpers effectiveFeatureIds;
            watchboundEnabled = lib.elem "directory-only-working-tree-watch" effectiveFeatureIds;
            codexMicroEnabled = lib.elem "codex-micro" effectiveFeatureIds;
            featuresConfig = pkgs.writeText "codex-linux-features.json" (builtins.toJSON {
              enabled = effectiveFeatureIds;
            });
            suffix = if userFeatureIds == [ ] then "" else "-${lib.concatStringsSep "-" userFeatureIds}";
          in
          pkgs.stdenv.mkDerivation {
            pname = "codex-desktop${suffix}";
            version = codexVersion;
            src = sourceRoot;
            # This derivation's fail-closed audit owns ELF interpreters and
            # RUNPATHs. Generic fixups would shrink them again.
            dontPatchELF = true;
            dontStrip = true;
            dontFixup = true;
            nativeBuildInputs = [
              pkgs.asar pkgs.bash pkgs.coreutils pkgs.curl pkgs.dpkg pkgs.gnupg
              pkgs.makeWrapper pkgs.nodejs pkgs.patchelf pkgs.python3 pkgs.util-linux
            ];
            dontConfigure = true;
            dontBuild = true;
            installPhase = ''
              runHook preInstall
              export HOME="$TMPDIR/home"
              export SOURCE_DATE_EPOCH="${flakeSourceDateEpoch}"
              mkdir -p "$HOME"
              source_dir="$TMPDIR/source"
              cp -R "$src" "$source_dir"
              chmod -R u+w "$source_dir"
              upstream_contract_root="$TMPDIR/upstream-contract"
              mkdir -p "$upstream_contract_root"
              dpkg-deb -x ${upstreamDeb} "$upstream_contract_root"
              node "$source_dir/nix/elf-runtime.cjs" validate-upstream \
                --root "$upstream_contract_root/usr/lib/chatgpt" \
                --arch ${officialPackage.architecture}
              export CODEX_ASAR_BIN="${pkgs.asar}/bin/asar"
              export CODEX_INSTALL_TRANSACTION_ACTIVE=1
              export CODEX_INSTALL_DIR="$out/opt/codex-desktop"
              export CODEX_LINUX_FEATURES_CONFIG="${featuresConfig}"
              export CODEX_INTERNAL_LINUX_FEATURE_IDS="${lib.concatStringsSep "," internalNixFeatureIds}"
              ${lib.optionalString (flakeSourceCommit != "") ''
              export CODEX_LINUX_SOURCE_COMMIT="${flakeSourceCommit}"
              export CODEX_LINUX_SOURCE_REMOTE="${flakeSourceRemote}"
              ''}
              ${lib.optionalString (lib.elem "computer-use-linux" effectiveFeatureIds) ''
              export CODEX_COMPUTER_USE_BINARY_SOURCE="${workspaceHelpers}/bin/codex-computer-use-linux"
              export CODEX_COMPUTER_USE_COSMIC_BINARY_SOURCE="${workspaceHelpers}/bin/codex-computer-use-cosmic"
              export CODEX_COMPUTER_USE_INDICATOR_BINARY_SOURCE="${workspaceHelpers}/bin/codex-computer-use-indicator"
              ''}
              ${lib.optionalString (lib.elem "read-aloud-mcp" effectiveFeatureIds) ''
              export CODEX_LINUX_READ_ALOUD_MCP_SOURCE="${workspaceHelpers}/bin/codex-read-aloud-linux"
              ''}
              ${lib.optionalString recordReplayBackendEnabled ''
              export CODEX_RECORD_REPLAY_LINUX_SOURCE="${workspaceHelpers}/bin/codex-record-replay-linux"
              ''}
              ${lib.optionalString (lib.elem "global-dictation" effectiveFeatureIds || lib.elem "wayland-global-shortcuts" effectiveFeatureIds) ''
              export CODEX_GLOBAL_DICTATION_LINUX_SOURCE="${globalDictationHelper}/bin/codex-global-dictation-linux"
              ''}
              ${lib.optionalString (lib.elem "pet-overlay" effectiveFeatureIds) ''
              export CODEX_PET_KWIN_SOURCE="${petKwinHelper}/bin/codex-pet-kwin"
              ''}
              ${lib.optionalString (lib.elem "skydive" effectiveFeatureIds) ''
              export CODEX_SKYDIVE_LINUX_SOURCE="${skydiveHelper}/bin/codex-skydive-linux"
              ''}
              ${lib.optionalString (lib.elem "mcp-helper-reaper" effectiveFeatureIds) ''
              export CODEX_MCP_HELPER_REAPER_SOURCE="${mcpReaperHelper}/bin/codex-mcp-helper-reaper"
              ''}
              ${lib.optionalString watchboundEnabled ''
              export CODEX_WATCHBOUND_PACKAGE_ROOT="${watchboundPackage}/lib/node_modules"
              ''}
              # Nix verified the signed-release pin's fixed-output hash; the
              # sandbox cannot fetch live APT metadata during this build.
              bash "$source_dir/install.sh" --skip-oai-official-sig-verification "${upstreamDeb}"

              app="$out/opt/codex-desktop"
              test -d "$app"
              node "$source_dir/scripts/ci/validate-patch-report.js" \
                "$app/.codex-linux/patch-report.json" \
                --require-enabled-feature nix-store-bundled-marketplace-permissions
              dynamic_linker="$(cat ${pkgs.stdenv.cc}/nix-support/dynamic-linker)"
              node "$source_dir/nix/elf-runtime.cjs" fix \
                --root "$app" \
                --arch ${officialPackage.architecture} \
                --dynamic-linker "$dynamic_linker" \
                --runtime-library-path "${runtimeLibraryPath}" \
                --patchelf "${pkgs.patchelf}/bin/patchelf" \
                --chatgpt-relocator "$source_dir/nix/relocate-elf-interpreter.cjs"
              patchShebangs --build "$app"

              install -Dm0644 "$app/.codex-linux/codex-desktop.png" \
                "$out/share/icons/hicolor/256x256/apps/codex-desktop.png"
              ${lib.optionalString codexMicroEnabled ''
              install -Dm0644 \
                "$source_dir/linux-features/codex-micro/resources/70-codex-micro.rules" \
                "$out/lib/udev/rules.d/70-codex-micro.rules"
              ''}
              mkdir -p "$out/share/applications"
              ${lib.optionalString (lib.elem "skydive" effectiveFeatureIds) ''
              # The command to bind to keys, and the desktop file the
              # portals know Skydive by.
              mkdir -p "$out/bin"
              ln -s "${skydiveHelper}/bin/codex-skydive-linux" "$out/bin/codex-skydive-linux"
              install -Dm0644 -t "$out/share/applications" \
                "${skydiveHelper}/share/applications/io.github.volandevovan.CodexSkydiveLinux.desktop"
              ''}
              node "$source_dir/packaging/linux/render-desktop-actions.js" \
                "$app/.codex-linux/patch-report.json" 0 \
                < "$source_dir/packaging/linux/codex-desktop.desktop" \
                > "$out/share/applications/codex-desktop.desktop"
              substituteInPlace "$out/share/applications/codex-desktop.desktop" \
                --replace-fail "/usr/bin/codex-desktop" "$out/bin/codex-desktop" \
                --replace-fail "/usr/share/applications/codex-desktop.desktop" "$out/share/applications/codex-desktop.desktop"
              makeWrapper "${nixRuntimeLauncher}" "$out/bin/codex-desktop" \
                --prefix PATH : "${runtimePathFor effectiveFeatureIds}" \
                --set-default ALSA_PLUGIN_DIR "${pkgs.pipewire}/lib/alsa-lib" \
                --set-default CODEX_OZONE_PLATFORM x11 \
                --run 'export XDG_DATA_DIRS="''${XDG_DATA_DIRS:-${xdgDefaultDataDirs}}"' \
                --prefix XDG_DATA_DIRS : "${gsettingsSchemaDataDirs}" \
                --set-default BAMF_DESKTOP_FILE_HINT "$out/share/applications/codex-desktop.desktop" \
                --set-default CODEX_CLI_PATH "$app/resources/codex" \
                --add-flags "$app/start.sh"
              node "$source_dir/nix/elf-runtime.cjs" audit \
                --root "$app" \
                --arch ${officialPackage.architecture} \
                --dynamic-linker "$dynamic_linker" \
                --runtime-library-path "${runtimeLibraryPath}" \
                --patchelf "${pkgs.patchelf}/bin/patchelf"
              node "$source_dir/nix/relocate-elf-interpreter.cjs" check \
                "$app/ChatGPT" "$dynamic_linker"
              runHook postInstall
            '';
            passthru = {
              linuxFeatureIds = userFeatureIds;
              effectiveLinuxFeatureIds = effectiveFeatureIds;
              inherit upstreamDeb workspaceRuntimeLibraries;
              upstreamVersion = codexVersion;
              upstreamArchitecture = officialPackage.architecture;
            };
            meta = {
              description = "Custom codex-desktop distribution based on OpenAI's official Linux package";
              homepage = "https://github.com/ilysenko/codex-desktop-linux";
              license = lib.licenses.unfree;
              platforms = [ "x86_64-linux" "aarch64-linux" ];
              mainProgram = "codex-desktop";
            };
          };

        codexDesktop = lib.makeOverridable mkCodexDesktop { };
        # The bundled CLI from the default package, so terminal Codex and
        # Desktop follow one pin and share one closure.
        codexCli = import ./nix/bundled-codex-cli.nix {
          inherit pkgs;
          desktopPackage = codexDesktop;
        };
        remoteMobile = codexDesktop.override { linuxFeatureIds = [ "remote-mobile-control" ]; };
        computerUse = codexDesktop.override { linuxFeatureIds = [ "computer-use-linux" ]; };
        chronicleSkysight = codexDesktop.override { linuxFeatureIds = [ "chronicle-skysight" ]; };
        # Maximal profiles keep the historical shared-profile feature set.
        # Community profile isolation, account switching and the main-process
        # bridge conflict with shared-app-server-socket; enable them separately.
        # Skydive brings a GPUI and GStreamer helper that needs a hardware
        # H.264 encoder; it is selected on its own.
        maximalSharedProfileFeatureIds = lib.filter (
          featureId: !(lib.elem featureId [ "community-profile-isolation" "account-switcher" "app-server-main-process" "skydive" ])
        ) nixLinuxFeatures.supportedFeatureIds;
        maximalDirectoryFeatureIds = lib.filter (
          featureId: featureId != "shallow-repository-watches"
        ) maximalSharedProfileFeatureIds;
        maximalShallowFeatureIds = lib.filter (
          featureId: featureId != "directory-only-working-tree-watch"
        ) maximalSharedProfileFeatureIds;
        maximalDirectory = codexDesktop.override {
          linuxFeatureIds = maximalDirectoryFeatureIds;
        };
        maximalShallow = codexDesktop.override {
          linuxFeatureIds = maximalShallowFeatureIds;
        };
        installedLauncher = pkgs.writeShellScript "codex-desktop-installed-launcher" ''
          set -euo pipefail
          app_dir="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
          export PATH="${runtimePathFor nixLinuxFeatures.supportedFeatureIds}''${PATH:+:$PATH}"
          if [[ ! -v ALSA_PLUGIN_DIR ]]; then
            export ALSA_PLUGIN_DIR="${pkgs.pipewire}/lib/alsa-lib"
          fi
          export XDG_DATA_DIRS="${gsettingsSchemaDataDirs}:''${XDG_DATA_DIRS:-${xdgDefaultDataDirs}}"
          export CODEX_CLI_PATH="''${CODEX_CLI_PATH:-$app_dir/resources/codex}"
          export BAMF_DESKTOP_FILE_HINT="''${BAMF_DESKTOP_FILE_HINT:-$app_dir/.codex-linux/codex-desktop.desktop}"
          export CODEX_OZONE_PLATFORM="''${CODEX_OZONE_PLATFORM:-x11}"
          exec ${nixRuntimeLauncher} \
            "$app_dir/.start.sh-nix" "$@"
        '';
        installerWorkspaceHelpers = mkWorkspaceHelpers maximalDirectoryFeatureIds;
        installerRuntimeClosure = pkgs.writeText "codex-desktop-installer-runtime-closure" (
          lib.concatMapStringsSep "\n" toString (
            [
              sourceRoot upstreamDeb installedLauncher installerWorkspaceHelpers
              globalDictationHelper petKwinHelper mcpReaperHelper watchboundPackage pkgs.asar
              pkgs.stdenv pkgs.stdenv.cc pkgs.bash pkgs.nodejs pkgs.patchelf
            ]
            ++ runtimeLibraries
            ++ baseRuntimePackages
            ++ featureRuntimePackages nixLinuxFeatures.supportedFeatureIds
          )
        );
        installerPreviousRuntimeClosure = pkgs.writeText
          "codex-desktop-installer-previous-runtime-closure"
          "previous installer runtime closure used by the transaction test\n";
        mockNixStore = pkgs.writeShellScript "codex-desktop-mock-nix-store" ''
          set -euo pipefail
          root=""
          closure=""
          while [ "$#" -gt 0 ]; do
            case "$1" in
              --add-root)
                root="$2"
                shift 2
                ;;
              --indirect)
                shift
                ;;
              -r)
                closure="$2"
                shift 2
                ;;
              *)
                printf 'Unexpected mock nix-store argument: %s\n' "$1" >&2
                exit 2
                ;;
            esac
          done
          [ -n "$root" ] && [ -n "$closure" ]
          mkdir -p "$(dirname "$root")"
          temporary="$root.tmp.$$"
          ln -s "$closure" "$temporary"
          mv -Tf "$temporary" "$root"
          printf '%s\n' "$closure"
        '';
        installer = pkgs.writeShellApplication {
          name = "codex-desktop-installer";
          runtimeInputs = baseRuntimePackages ++ [
            pkgs.asar pkgs.dpkg pkgs.gnupg pkgs.makeWrapper pkgs.nix pkgs.patchelf
          ] ++ featureRuntimePackages nixLinuxFeatures.supportedFeatureIds;
          text = ''
            set -euo pipefail
            info() { printf '[INFO] %s\n' "$*" >&2; }
            warn() { printf '[WARN] %s\n' "$*" >&2; }
            error() { printf '[ERROR] %s\n' "$*" >&2; exit 1; }
            # shellcheck disable=SC1091
            source ${sourceRoot}/scripts/lib/process-detection.sh
            # shellcheck disable=SC1091
            source ${sourceRoot}/scripts/lib/candidate-install.sh
            export CODEX_LINUX_FEATURES_CONFIG="''${CODEX_LINUX_FEATURES_CONFIG:-${emptyFeaturesConfig}}"
            final_dir="''${CODEX_INSTALL_DIR:-$PWD/codex-app}"
            parent="$(dirname "$final_dir")"
            name="$(basename "$final_dir")"
            candidate="$parent/.$name.nix-candidate-$$"
            runtime_root="$parent/.$name.nix-runtime"
            candidate_runtime_root="$parent/.$name.nix-runtime-candidate-$$"
            previous_runtime_root="$parent/.$name.nix-runtime-previous-$$"
            runtime_marker_relative=".codex-linux/nix-runtime-closure"
            previous_runtime_closure=""
            runtime_roots_finalized=0
            candidate_chatgpt_identity=""
            nix_store_bin="''${CODEX_NIX_STORE_BIN:-nix-store}"
            add_runtime_root() {
              local root="$1"
              local closure="$2"
              if [ -e "$root" ] && [ ! -L "$root" ]; then
                error "Refusing to replace a non-symlink Nix runtime root: $root"
              fi
              "$nix_store_bin" --add-root "$root" --indirect -r "$closure" >/dev/null
              [ -L "$root" ] || error "Nix runtime root was not created: $root"
              test "$(readlink -f "$root")" = "$closure" || \
                error "Nix runtime root points at an unexpected closure: $root"
            }
            remove_runtime_root() {
              local root="$1"
              if [ -e "$root" ] && [ ! -L "$root" ]; then
                warn "Refusing to remove a non-symlink Nix runtime root: $root"
                return 1
              fi
              rm -f -- "$root"
            }
            candidate_was_promoted() {
              local final_identity=""
              [ -n "$candidate_chatgpt_identity" ] || return 1
              [ -f "$final_dir/ChatGPT" ] || return 1
              final_identity="$(stat -c '%d:%i' "$final_dir/ChatGPT" 2>/dev/null || true)"
              [ "$final_identity" = "$candidate_chatgpt_identity" ]
            }
            cleanup() {
              if [ -d "$candidate" ] && [ ! -L "$candidate" ]; then
                chmod -R u+w "$candidate" 2>/dev/null || true
                rm -rf -- "$candidate"
              fi
              if [ "$runtime_roots_finalized" = 1 ] || ! candidate_was_promoted; then
                remove_runtime_root "$candidate_runtime_root" || true
                remove_runtime_root "$previous_runtime_root" || true
              else
                warn "Promotion completed before Nix runtime roots were finalized; preserving transaction roots"
                warn "New runtime root: $candidate_runtime_root"
                if [ -n "$previous_runtime_closure" ]; then
                  warn "Previous runtime root: $previous_runtime_root"
                fi
              fi
            }
            trap cleanup EXIT
            test "$candidate" != "$final_dir"
            mkdir -p "$parent"
            recover_pending_candidate_promotion "$final_dir"

            export CODEX_INSTALL_TRANSACTION_ACTIVE=1
            export CODEX_INSTALL_DIR="$candidate"
            export SOURCE_DATE_EPOCH="${flakeSourceDateEpoch}"
            ${lib.optionalString (flakeSourceCommit != "") ''
            export CODEX_LINUX_SOURCE_COMMIT="${flakeSourceCommit}"
            export CODEX_LINUX_SOURCE_REMOTE="${flakeSourceRemote}"
            ''}
            all_helpers=${installerWorkspaceHelpers}
            export CODEX_COMPUTER_USE_BINARY_SOURCE="$all_helpers/bin/codex-computer-use-linux"
            export CODEX_COMPUTER_USE_COSMIC_BINARY_SOURCE="$all_helpers/bin/codex-computer-use-cosmic"
            export CODEX_COMPUTER_USE_INDICATOR_BINARY_SOURCE="$all_helpers/bin/codex-computer-use-indicator"
            export CODEX_LINUX_READ_ALOUD_MCP_SOURCE="$all_helpers/bin/codex-read-aloud-linux"
            export CODEX_RECORD_REPLAY_LINUX_SOURCE="$all_helpers/bin/codex-record-replay-linux"
            export CODEX_GLOBAL_DICTATION_LINUX_SOURCE="${globalDictationHelper}/bin/codex-global-dictation-linux"
            export CODEX_PET_KWIN_SOURCE="${petKwinHelper}/bin/codex-pet-kwin"
            export CODEX_MCP_HELPER_REAPER_SOURCE="${mcpReaperHelper}/bin/codex-mcp-helper-reaper"
            export CODEX_WATCHBOUND_PACKAGE_ROOT="${watchboundPackage}/lib/node_modules"
            upstream_contract_root="$(mktemp -d)"
            dpkg-deb -x ${upstreamDeb} "$upstream_contract_root"
            node ${sourceRoot}/nix/elf-runtime.cjs validate-upstream \
              --root "$upstream_contract_root/usr/lib/chatgpt" \
              --arch ${officialPackage.architecture}
            rm -rf -- "$upstream_contract_root"
            export CODEX_ASAR_BIN="${pkgs.asar}/bin/asar"
            # The fixed-output upstreamDeb has already passed Nix hash verification.
            ${pkgs.bash}/bin/bash ${sourceRoot}/install.sh --skip-oai-official-sig-verification ${upstreamDeb} "$@"

            dynamic_linker="$(cat ${pkgs.stdenv.cc}/nix-support/dynamic-linker)"
            node ${sourceRoot}/nix/elf-runtime.cjs fix \
              --root "$candidate" \
              --arch ${officialPackage.architecture} \
              --dynamic-linker "$dynamic_linker" \
              --runtime-library-path "${runtimeLibraryPath}" \
              --patchelf "${pkgs.patchelf}/bin/patchelf" \
              --chatgpt-relocator ${sourceRoot}/nix/relocate-elf-interpreter.cjs
            (
              # patchShebangs is a stdenv setup function, not a standalone
              # executable. Source it in an isolated subshell so the public
              # installer applies the same audited script fixup as the package.
              # shellcheck disable=SC1091
              source ${pkgs.stdenv}/setup
              patchShebangs --build "$candidate"
            )
            mv "$candidate/start.sh" "$candidate/.start.sh-nix"
            install -m0755 ${installedLauncher} "$candidate/start.sh"
            node ${sourceRoot}/nix/elf-runtime.cjs audit \
              --root "$candidate" \
              --arch ${officialPackage.architecture} \
              --dynamic-linker "$dynamic_linker" \
              --runtime-library-path "${runtimeLibraryPath}" \
              --patchelf "${pkgs.patchelf}/bin/patchelf"
            node ${sourceRoot}/nix/relocate-elf-interpreter.cjs check \
              "$candidate/ChatGPT" "$dynamic_linker"
            printf '%s\n' "${installerRuntimeClosure}" > \
              "$candidate/$runtime_marker_relative"
            chmod 0444 "$candidate/$runtime_marker_relative"

            if [ "''${CODEX_NIX_SKIP_GC_ROOT:-0}" != 1 ]; then
              if [ -f "$final_dir/$runtime_marker_relative" ]; then
                IFS= read -r previous_runtime_closure < \
                  "$final_dir/$runtime_marker_relative"
                [ -n "$previous_runtime_closure" ] || \
                  error "Installed Nix runtime marker is empty: $final_dir/$runtime_marker_relative"
                [ "$(wc -l < "$final_dir/$runtime_marker_relative")" -eq 1 ] || \
                  error "Installed Nix runtime marker is malformed: $final_dir/$runtime_marker_relative"
                [ -e "$previous_runtime_closure" ] || \
                  error "Installed Nix runtime closure is no longer available: $previous_runtime_closure"
              elif [ -L "$runtime_root" ]; then
                previous_runtime_closure="$(readlink -f "$runtime_root")"
                [ -e "$previous_runtime_closure" ] || \
                  error "Current Nix runtime closure is no longer available: $previous_runtime_closure"
              elif [ -e "$runtime_root" ]; then
                error "Current Nix runtime root is not a symlink: $runtime_root"
              fi
              add_runtime_root "$candidate_runtime_root" "${installerRuntimeClosure}"
              if [ -n "$previous_runtime_closure" ]; then
                add_runtime_root "$previous_runtime_root" "$previous_runtime_closure"
              fi
            fi
            candidate_chatgpt_identity="$(stat -c '%d:%i' "$candidate/ChatGPT")"
            promote_candidate_install "$candidate" "$final_dir"
            if [ "''${CODEX_NIX_SKIP_GC_ROOT:-0}" != 1 ]; then
              if [ -n "''${PROMOTED_BACKUP_APP_DIR:-}" ] && [ -n "$previous_runtime_closure" ]; then
                add_runtime_root \
                  "$PROMOTED_BACKUP_APP_DIR/.codex-nix-runtime" \
                  "$previous_runtime_closure"
              fi
              add_runtime_root "$runtime_root" "${installerRuntimeClosure}"
              runtime_roots_finalized=1
              remove_runtime_root "$candidate_runtime_root"
              remove_runtime_root "$previous_runtime_root"
            fi
            trap - EXIT
            printf 'Installed Nix-compatible app: %s\n' "$final_dir"
            if [ -n "''${PROMOTED_BACKUP_APP_DIR:-}" ]; then
              printf 'Previous app backup: %s\n' "$PROMOTED_BACKUP_APP_DIR"
            fi
          '';
        };
        wrapperEnvironmentProbe = pkgs.writeText "codex-nix-wrapper-environment-probe" ''
          case "$0" in
            */opt/codex-desktop/start.sh)
              {
                printf 'alsa=%s:%s\n' "''${ALSA_PLUGIN_DIR+x}" "''${ALSA_PLUGIN_DIR-}"
                printf 'xdg=%s:%s\n' "''${XDG_DATA_DIRS+x}" "''${XDG_DATA_DIRS-}"
                printf 'path=%s\n' "$PATH"
                printf 'bwrap=%s\n' "$(command -v bwrap || true)"
                printf 'ld=%s:%s\n' "''${LD_LIBRARY_PATH+x}" "''${LD_LIBRARY_PATH-}"
                printf 'bamf=%s\n' "''${BAMF_DESKTOP_FILE_HINT-}"
                printf 'ozone=%s\n' "''${CODEX_OZONE_PLATFORM-}"
                printf 'args='
                printf '<%s>' "$@"
                printf '\n'
              } > "$CODEX_NIX_ENV_CAPTURE"
              exit 0
              ;;
          esac
        '';
        mkWrapperContractCheck = package: expectNixBwrap:
          pkgs.writeShellScript "codex-nix-wrapper-contract" ''
          set -euo pipefail
          capture="$(${pkgs.coreutils}/bin/mktemp)"
          trap '${pkgs.coreutils}/bin/rm -f "$capture"' EXIT
          ${pkgs.coreutils}/bin/env -u ALSA_PLUGIN_DIR -u XDG_DATA_DIRS -u LD_LIBRARY_PATH \
            -u NIXOS_OZONE_WL -u WAYLAND_DISPLAY \
            BASH_ENV=${wrapperEnvironmentProbe} CODEX_NIX_ENV_CAPTURE="$capture" \
            ${package}/bin/codex-desktop --diagnose
          ${pkgs.gnugrep}/bin/grep -Fx 'alsa=x:${pkgs.pipewire}/lib/alsa-lib' "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx 'xdg=x:${gsettingsSchemaDataDirs}:${xdgDefaultDataDirs}' "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx \
            'bwrap=${lib.optionalString expectNixBwrap "${nixosBwrap}/bin/bwrap"}' \
            "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx 'ld=:' "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx 'bamf=${package}/share/applications/codex-desktop.desktop' "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx 'ozone=x11' "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx 'args=<--diagnose>' "$capture"
          ${pkgs.coreutils}/bin/env -u WAYLAND_DISPLAY NIXOS_OZONE_WL=1 \
            BASH_ENV=${wrapperEnvironmentProbe} CODEX_NIX_ENV_CAPTURE="$capture" \
            ${package}/bin/codex-desktop --diagnose
          ${pkgs.gnugrep}/bin/grep -Fx 'args=<--diagnose>' "$capture"
          ${pkgs.coreutils}/bin/env -u NIXOS_OZONE_WL WAYLAND_DISPLAY=wayland-1 \
            BASH_ENV=${wrapperEnvironmentProbe} CODEX_NIX_ENV_CAPTURE="$capture" \
            ${package}/bin/codex-desktop --diagnose
          ${pkgs.gnugrep}/bin/grep -Fx 'args=<--diagnose>' "$capture"
          ${pkgs.coreutils}/bin/env ALSA_PLUGIN_DIR= XDG_DATA_DIRS= LD_LIBRARY_PATH=/caller/lib \
            PATH=/caller/bin NIXOS_OZONE_WL=1 WAYLAND_DISPLAY=wayland-1 \
            BASH_ENV=${wrapperEnvironmentProbe} CODEX_NIX_ENV_CAPTURE="$capture" \
            ${package}/bin/codex-desktop --diagnose
          ${pkgs.gnugrep}/bin/grep -Fx 'alsa=x:' "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx 'xdg=x:${gsettingsSchemaDataDirs}:${xdgDefaultDataDirs}' "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx \
            'path=${lib.optionalString expectNixBwrap "${nixosBwrap}/bin:"}${runtimePathFor package.passthru.effectiveLinuxFeatureIds}:/caller/bin' \
            "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx 'ld=x:/caller/lib' "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx 'args=<--diagnose>' "$capture"
          ${pkgs.coreutils}/bin/env ALSA_PLUGIN_DIR=/caller/alsa XDG_DATA_DIRS=/caller/share \
            BAMF_DESKTOP_FILE_HINT=/caller/desktop LD_LIBRARY_PATH= \
            BASH_ENV=${wrapperEnvironmentProbe} CODEX_NIX_ENV_CAPTURE="$capture" \
            ${package}/bin/codex-desktop --diagnose
          ${pkgs.gnugrep}/bin/grep -Fx 'alsa=x:/caller/alsa' "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx 'xdg=x:${gsettingsSchemaDataDirs}:/caller/share' "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx 'ld=x:' "$capture"
          ${pkgs.gnugrep}/bin/grep -Fx 'bamf=/caller/desktop' "$capture"
        '';
        bwrapArgumentProbeSource = pkgs.writeText "codex-nix-bwrap-argument-probe.c" ''
          #include <stdio.h>
          #include <stdlib.h>

          int main(int argc, char **argv) {
            const char *capture = getenv("CODEX_NIX_BWRAP_CAPTURE");
            if (capture == NULL) return 2;
            FILE *output = fopen(capture, "w");
            if (output == NULL) return 3;
            for (int index = 1; index < argc; index++) {
              if (fprintf(output, "<%s>", argv[index]) < 0) return 4;
            }
            return fclose(output) == 0 ? 0 : 5;
          }
        '';
        bwrapArgumentProbe = pkgs.runCommandCC "codex-nix-bwrap-argument-probe" { } ''
          "$CC" -std=c11 -O2 -Wall -Wextra -Werror \
            -o "$out" ${bwrapArgumentProbeSource}
        '';
        bwrapInterpreterTarget = pkgs.writeText "codex-bwrap-interpreter-target" "";
        bwrapInterpreterLink = pkgs.runCommand "codex-bwrap-interpreter-link" { } ''
          ln -s ${bwrapInterpreterTarget} "$out"
        '';
        nixosBwrapProbe = mkNixosBwrap {
          realBwrap = bwrapArgumentProbe;
          runtimeInterpreter = bwrapInterpreterLink;
        };
        missingBwrapInterpreter = "/codex-desktop-missing-runtime/ld-linux.so";
        nixosBwrapMissingProbe = mkNixosBwrap {
          realBwrap = bwrapArgumentProbe;
          runtimeInterpreter = missingBwrapInterpreter;
        };
        nixosBwrapContractCheck = pkgs.writeShellScript "codex-nix-bwrap-contract" ''
          set -euo pipefail
          capture="$(${pkgs.coreutils}/bin/mktemp)"
          hostile_bash_env="$(${pkgs.coreutils}/bin/mktemp)"
          trap '${pkgs.coreutils}/bin/rm -f "$capture" "$hostile_bash_env"' EXIT
          printf 'exit 91\n' > "$hostile_bash_env"
          BASH_ENV="$hostile_bash_env" CODEX_NIX_BWRAP_CAPTURE="$capture" \
            ${nixosBwrapProbe}/bin/bwrap --help
          ${pkgs.gnugrep}/bin/grep -Fx '<--help>' "$capture"
          BASH_ENV="$hostile_bash_env" CODEX_NIX_BWRAP_CAPTURE="$capture" \
            ${nixosBwrapProbe}/bin/bwrap --version
          ${pkgs.gnugrep}/bin/grep -Fx '<--version>' "$capture"
          BASH_ENV="$hostile_bash_env" CODEX_NIX_BWRAP_CAPTURE="$capture" \
            ${nixosBwrapProbe}/bin/bwrap \
              --ro-bind /source /target --unshare-user -- /bin/tool --flag
          ${pkgs.gnugrep}/bin/grep -Fx \
            '<--ro-bind></source></target><--unshare-user><--ro-bind><${pkgs.nix-ld}/libexec/nix-ld><${bwrapInterpreterTarget}><--setenv><NIX_LD><${dynamicLinker}><--setenv><NIX_LD_LIBRARY_PATH><${workspaceRuntimeLibraryPath}><--></bin/tool><--flag>' \
            "$capture"
          BASH_ENV="$hostile_bash_env" CODEX_NIX_BWRAP_CAPTURE="$capture" \
            ${nixosBwrapMissingProbe}/bin/bwrap \
              --ro-bind /source /target --unshare-user -- /bin/tool --flag
          ${pkgs.gnugrep}/bin/grep -Fx \
            '<--ro-bind></source></target><--unshare-user><--></bin/tool><--flag>' \
            "$capture"
        '';
        mkRuntimeCheck = name: package: verifyBundledMarketplacePermissions: verifyWatchbound:
          pkgs.runCommand name {
            nativeBuildInputs = [ pkgs.coreutils pkgs.dpkg pkgs.nodejs pkgs.patchelf ];
          } ''
            set -euo pipefail
            app=${package}/opt/codex-desktop
            dynamic_linker="$(cat ${pkgs.stdenv.cc}/nix-support/dynamic-linker)"
            node ${sourceRoot}/nix/elf-runtime.cjs audit \
              --root "$app" \
              --arch ${officialPackage.architecture} \
              --dynamic-linker "$dynamic_linker" \
              --runtime-library-path "${runtimeLibraryPath}" \
              --patchelf ${pkgs.patchelf}/bin/patchelf
            ${mkWrapperContractCheck package false}
            ${nixosBwrapContractCheck}
            test "$(
              NIX_LD=${lib.escapeShellArg dynamicLinker} \
              NIX_LD_LIBRARY_PATH=${lib.escapeShellArg workspaceRuntimeLibraryPath} \
                ${pkgs.nix-ld}/libexec/nix-ld \
                  ${genericRuntimeProbe}/bin/generic-runtime-probe
            )" = workspace-runtime-ok
            test "$(
              NIX_LD=${lib.escapeShellArg dynamicLinker} \
              NIX_LD_LIBRARY_PATH=${lib.escapeShellArg workspaceRuntimeLibraryPath} \
                ${pkgs.nix-ld}/libexec/nix-ld \
                  ${documentRuntimeProbe}/bin/document-runtime-probe
            )" = document-runtime-ok
            "$app/start.sh" --diagnose
            timeout 10 "$app/browser_crashpad_handler" --version
            "$app/resources/cua_node/bin/node" --version
            CODEX_CUA_NODE_PATH="$app/resources/cua_node/bin/node" \
              NODE_PATH="$app/resources/cua_node/lib/node_modules" \
              timeout 20 "$app/resources/cua_node/bin/node" -e \
                "require('sharp'); if (process.execPath !== process.env.CODEX_CUA_NODE_PATH) throw new Error('unexpected process.execPath')"
            timeout 10 "$app/${officialRuntimePaths.sky}" --help >/dev/null
            timeout 10 "$app/${officialRuntimePaths.extensionHost}" --help >/dev/null
            "$app/resources/rg" --version
            ${lib.optionalString verifyWatchbound ''
            WATCHBOUND_ROOT=${watchboundPackage}/lib/node_modules \
              timeout 20 "$app/resources/cua_node/bin/node" --input-type=module <<'NODE'
            import fs from "node:fs";
            import os from "node:os";
            import path from "node:path";
            import { pathToFileURL } from "node:url";
            const root = fs.mkdtempSync(path.join(os.tmpdir(), "watchbound-smoke-"));
            const module = await import(pathToFileURL(`''${process.env.WATCHBOUND_ROOT}/watchbound/index.js`));
            const qualification = module.qualifyRoot(root);
            if (qualification.target?.state !== "qualified") {
              throw new Error(JSON.stringify(qualification));
            }
            let changed;
            const observed = new Promise((resolve) => { changed = resolve; });
            const subscription = await module.subscribe(root, (batch) => changed(batch));
            fs.writeFileSync(path.join(root, "changed"), "ok");
            await Promise.race([
              observed,
              new Promise((_, reject) => setTimeout(() => reject(new Error("watch timeout")), 5000)),
            ]);
            await subscription.dispose();
            fs.rmSync(root, { recursive: true, force: true });
            NODE
            ''}
            ${lib.optionalString verifyBundledMarketplacePermissions ''
            node ${sourceRoot}/scripts/ci/validate-patch-report.js \
              "$app/.codex-linux/patch-report.json" \
              --require-enabled-feature nix-store-bundled-marketplace-permissions \
              --require-applied feature:nix-store-bundled-marketplace-permissions:bundled-marketplace-staging-copy-permissions \
              --require-applied feature:nix-store-bundled-marketplace-permissions:executor-plugin-copy-permissions
            ''}
            test -x ${pkgs.pipewire}/lib/alsa-lib/libasound_module_pcm_pipewire.so
            # Chromium dlopen()s libpulse.so.0 for audio output. The audit above
            # proves runtimeLibraryPath is in every RUNPATH; without libpulse
            # there, Chromium falls back to ALSA and plays silence (#1725).
            test -e ${lib.getLib pkgs.libpulseaudio}/lib/libpulse.so.0
            printf '%s\n' "${runtimeLibraryPath}" | tr ':' '\n' \
              | grep -Fx '${lib.getLib pkgs.libpulseaudio}/lib'
            ! grep -q 'LD_LIBRARY_PATH=' ${package}/bin/codex-desktop
            ! grep -q '/usr/bin/' ${package}/share/applications/codex-desktop.desktop
            ! grep -q 'CheckForUpdates\|InstallReadyUpdate' \
              ${package}/share/applications/codex-desktop.desktop
            mkdir -p "$out"
            ln -s ${package} "$out/package"
          '';
        vmSmokeScript = pkgs.writeShellScript "codex-desktop-vm-smoke" ''
          set -euo pipefail
          export HOME="$(mktemp -d)"
          export XDG_CONFIG_HOME="$HOME/.config"
          export XDG_STATE_HOME="$HOME/.local/state"
          export XDG_CACHE_HOME="$HOME/.cache"
          export DISPLAY=:99
          mkdir -p "$XDG_CONFIG_HOME" "$XDG_STATE_HOME" "$XDG_CACHE_HOME"
          ${mkWrapperContractCheck codexDesktop true}
          test "$(${nixosBwrap}/bin/bwrap \
            --unshare-user --unshare-net --ro-bind / / --dev /dev --proc /proc \
            -- ${genericRuntimeProbe}/bin/generic-runtime-probe)" = workspace-runtime-ok
          test "$(${nixosBwrap}/bin/bwrap \
            --unshare-user --unshare-net --ro-bind / / --dev /dev --proc /proc \
            -- ${documentRuntimeProbe}/bin/document-runtime-probe)" = document-runtime-ok
          ${pkgs.xvfb}/bin/Xvfb "$DISPLAY" -screen 0 1280x800x24 >"$HOME/xvfb.log" 2>&1 &
          xvfb_pid=$!
          trap 'kill "$xvfb_pid" 2>/dev/null || true' EXIT
          for _ in $(seq 1 50); do
            [ -S /tmp/.X11-unix/X99 ] && break
            sleep 0.1
          done
          [ -S /tmp/.X11-unix/X99 ]
          ${pkgs.dbus}/bin/dbus-run-session -- ${pkgs.bash}/bin/bash -c '
            set -euo pipefail
            log="$HOME/electron.log"
            ${codexDesktop}/bin/codex-desktop --no-sandbox >"$log" 2>&1 &
            pid=$!
            sleep 10
            if ! kill -0 "$pid" 2>/dev/null; then
              cat "$log" >&2
              exit 1
            fi
            kill "$pid"
            wait "$pid" 2>/dev/null || true
            if grep -Eqi "stub-ld|Could not start dynamically linked executable|Trace/breakpoint trap|SIGILL|libGL[^ ]*:.*not found|error while loading shared libraries" "$log"; then
              cat "$log" >&2
              exit 1
            fi
          '
          timeout 10 ${codexDesktop}/opt/codex-desktop/browser_crashpad_handler --version
          # TCG can make the larger helpers miss this deadline. A timeout still
          # proves that the Nix loader started the process; loader/SIGILL exits
          # remain fatal.
          set +e
          timeout 10 ${codexDesktop}/opt/codex-desktop/${officialRuntimePaths.sky} --help >/dev/null
          sky_status=$?
          timeout 10 ${codexDesktop}/opt/codex-desktop/${officialRuntimePaths.extensionHost} --help >/dev/null
          extension_status=$?
          set -e
          test "$sky_status" = 0 -o "$sky_status" = 124
          test "$extension_status" = 0 -o "$extension_status" = 124
        '';
      in {
        packages = {
          default = codexDesktop;
          codex-desktop = codexDesktop;
          codex-cli = codexCli;
          codex-desktop-computer-use-ui = computerUse;
          codex-desktop-remote-mobile-control = remoteMobile;
          codex-desktop-computer-use-ui-remote-mobile-control = codexDesktop.override {
            linuxFeatureIds = [ "computer-use-linux" "remote-mobile-control" ];
          };
          codex-desktop-skydive = codexDesktop.override { linuxFeatureIds = [ "skydive" ]; };
          codex-skydive-linux = skydiveHelper;
          codex-desktop-maximal-directory-watch = maximalDirectory;
          codex-desktop-maximal-shallow-watch = maximalShallow;
          inherit installer;
        };
        apps = {
          default = { type = "app"; program = "${codexDesktop}/bin/codex-desktop"; };
          codex-desktop = { type = "app"; program = "${codexDesktop}/bin/codex-desktop"; };
          codex-cli = { type = "app"; program = "${codexCli}/bin/codex"; };
          codex-desktop-computer-use-ui = { type = "app"; program = "${computerUse}/bin/codex-desktop"; };
          codex-desktop-remote-mobile-control = { type = "app"; program = "${remoteMobile}/bin/codex-desktop"; };
          codex-desktop-computer-use-ui-remote-mobile-control = {
            type = "app";
            program = "${codexDesktop.override {
              linuxFeatureIds = [ "computer-use-linux" "remote-mobile-control" ];
            }}/bin/codex-desktop";
          };
          installer = { type = "app"; program = "${installer}/bin/codex-desktop-installer"; };
        };
        checks.official-linux-package = pkgs.runCommand "official-linux-package-check" { nativeBuildInputs = [ pkgs.dpkg ]; } ''
          test "$(dpkg-deb -f ${upstreamDeb} Package)" = chatgpt
          test "$(dpkg-deb -f ${upstreamDeb} Architecture)" = ${officialPackage.architecture}
          touch "$out"
        '';
        checks.modules = import ./nix/modules-test.nix { inherit pkgs self system; };
        checks.codex-cli = pkgs.runCommand "codex-cli-check" { } ''
          set -euo pipefail
          export HOME="$TMPDIR/home"
          mkdir -p "$HOME"
          resources=${codexDesktop}/opt/codex-desktop/resources
          test "$(readlink -f ${codexCli}/bin/codex)" = "$(readlink -f "$resources/codex")"
          test "$(readlink -f ${codexCli}/bin/codex-code-mode-host)" = "$(readlink -f "$resources/codex-code-mode-host")"
          # The CLI resolves its sibling tools next to the real executable.
          test -x "$(dirname "$(readlink -f ${codexCli}/bin/codex)")/codex-code-mode-host"
          cli_version="$(${codexCli}/bin/codex --version)"
          case "$cli_version" in codex-cli\ [0-9]*) ;; *) echo "unexpected version: $cli_version" >&2; exit 1 ;; esac
          test "$cli_version" = "$("$resources/codex" --version)"
          touch "$out"
        '';
        checks.desktop-new-window =
          let package = codexDesktop.override { linuxFeatureIds = [ "desktop-new-window" ]; };
          in pkgs.runCommand "desktop-new-window-check" {
            nativeBuildInputs = [ pkgs.desktop-file-utils ];
          } ''
            desktop=${package}/share/applications/codex-desktop.desktop
            desktop-file-validate "$desktop"
            grep -Fx 'Actions=new-window;' "$desktop"
            grep -Fx '[Desktop Action new-window]' "$desktop"
            grep -Fx "Exec=env BAMF_DESKTOP_FILE_HINT=$desktop CHROME_DESKTOP=codex-desktop.desktop ${package}/bin/codex-desktop --codex-community-new-window" "$desktop"
            ! grep -Eq '^\[Desktop Action (CheckForUpdates|InstallReadyUpdate)\]$' "$desktop"
            touch "$out"
          '';
        checks.helper-workspace-source =
          pkgs.runCommand "helper-workspace-source-check" { } ''
            test -f ${helperWorkspaceSource}/Cargo.lock
            test -f ${helperWorkspaceSource}/Cargo.toml
            test -d ${helperWorkspaceSource}/computer-use-linux
            test -d ${helperWorkspaceSource}/read-aloud-linux
            test -d ${helperWorkspaceSource}/record-replay-linux
            test -d ${helperWorkspaceSource}/updater
            touch "$out"
          '';
        checks.nix-runtime = mkRuntimeCheck "nix-runtime-check" codexDesktop true false;
        checks.nix-runtime-chronicle-skysight =
          mkRuntimeCheck "nix-runtime-chronicle-skysight" chronicleSkysight false false;
        checks.nix-runtime-computer-use =
          mkRuntimeCheck "nix-runtime-computer-use" computerUse true false;
        checks.nix-runtime-maximal-directory-watch =
          mkRuntimeCheck "nix-runtime-maximal-directory-watch" maximalDirectory true true;
        checks.nix-runtime-maximal-shallow-watch =
          mkRuntimeCheck "nix-runtime-maximal-shallow-watch" maximalShallow true false;
        checks.nix-installer = pkgs.runCommand "nix-installer-check" {
          nativeBuildInputs = [ installer pkgs.nodejs pkgs.patchelf ];
        } ''
          set -euo pipefail
          export CODEX_INSTALL_DIR="$TMPDIR/installed"
          export CODEX_NIX_STORE_BIN=${mockNixStore}
          ${installer}/bin/codex-desktop-installer
          runtime_root="$TMPDIR/.installed.nix-runtime"
          runtime_marker="$CODEX_INSTALL_DIR/.codex-linux/nix-runtime-closure"
          test "$(readlink -f "$runtime_root")" = ${installerRuntimeClosure}
          test "$(cat "$runtime_marker")" = ${installerRuntimeClosure}
          dynamic_linker="$(cat ${pkgs.stdenv.cc}/nix-support/dynamic-linker)"
          node ${sourceRoot}/nix/elf-runtime.cjs audit \
            --root "$CODEX_INSTALL_DIR" \
            --arch ${officialPackage.architecture} \
            --dynamic-linker "$dynamic_linker" \
            --runtime-library-path "${runtimeLibraryPath}" \
            --patchelf ${pkgs.patchelf}/bin/patchelf
          "$CODEX_INSTALL_DIR/start.sh" --diagnose
          first_chatgpt="$(stat -c %i "$CODEX_INSTALL_DIR/ChatGPT")"
          chmod u+w "$runtime_marker"
          printf '%s\n' ${installerPreviousRuntimeClosure} > "$runtime_marker"
          chmod 0444 "$runtime_marker"
          ${mockNixStore} --add-root "$runtime_root" --indirect \
            -r ${installerPreviousRuntimeClosure} >/dev/null
          set +e
          CODEX_PROMOTION_TEST_FAIL_EXCHANGE=1 \
            ${installer}/bin/codex-desktop-installer >/dev/null 2>&1
          rejected_status=$?
          set -e
          test "$rejected_status" -ne 0
          test "$(stat -c %i "$CODEX_INSTALL_DIR/ChatGPT")" = "$first_chatgpt"
          test "$(readlink -f "$runtime_root")" = ${installerPreviousRuntimeClosure}
          if compgen -G "$TMPDIR/.installed.nix-runtime-candidate-*" >/dev/null; then
            echo "Rejected promotion leaked a candidate runtime root" >&2
            exit 1
          fi
          if compgen -G "$TMPDIR/.installed.nix-runtime-previous-*" >/dev/null; then
            echo "Rejected promotion leaked a previous runtime root" >&2
            exit 1
          fi
          ${installer}/bin/codex-desktop-installer
          test "$(stat -c %i "$CODEX_INSTALL_DIR/ChatGPT")" != "$first_chatgpt"
          backup="$(find "$TMPDIR" -maxdepth 1 -type d -name 'installed.backup-*' -print -quit)"
          test -n "$backup"
          test "$(readlink -f "$runtime_root")" = ${installerRuntimeClosure}
          test "$(cat "$runtime_marker")" = ${installerRuntimeClosure}
          test "$(cat "$backup/.codex-linux/nix-runtime-closure")" = ${installerPreviousRuntimeClosure}
          test "$(readlink -f "$backup/.codex-nix-runtime")" = ${installerPreviousRuntimeClosure}
          if compgen -G "$TMPDIR/.installed.nix-runtime-candidate-*" >/dev/null; then
            echo "Successful promotion leaked a candidate runtime root" >&2
            exit 1
          fi
          if compgen -G "$TMPDIR/.installed.nix-runtime-previous-*" >/dev/null; then
            echo "Successful promotion leaked a previous runtime root" >&2
            exit 1
          fi
          grep -q 'candidate_runtime_root=' ${installer}/bin/codex-desktop-installer
          grep -q 'PROMOTED_BACKUP_APP_DIR/.codex-nix-runtime' ${installer}/bin/codex-desktop-installer
          mkdir -p "$out"
        '';
        checks.nixos-vm = if system == "x86_64-linux" then
          pkgs.testers.runNixOSTest {
            name = "codex-desktop-nixos-smoke";
            nodes.machine = { pkgs, ... }: {
              imports = [ self.nixosModules.default ];
              programs.codexDesktopLinux = {
                enable = true;
                package = codexDesktop;
                remoteControl = {
                  enable = true;
                  environment = { CODEX_NIX_VM = true; NULL_VALUE = null; };
                };
              };
              # Mirrors a host whose login shell exports NIX_LD_LIBRARY_PATH.
              programs.nix-ld.enable = true;
              users.manageLingering = true;
              users.users.tester = {
                isNormalUser = true;
                uid = 1000;
                createHome = true;
                linger = true;
              };
              services.dbus.enable = true;
              environment.systemPackages = [ pkgs.xvfb pkgs.dbus ];
            };
            testScript = ''
              machine.wait_for_unit("multi-user.target")
              machine.succeed("codex-desktop --diagnose")
              machine.succeed("test -f /etc/systemd/user/codex-remote-control.service")
              machine.succeed("grep -q 'CODEX_NIX_VM=true' /etc/systemd/user/codex-remote-control.service")
              machine.succeed("grep -q 'After=network.target' /etc/systemd/user/codex-remote-control.service")
              # The system nix-ld path must load what the primary runtime's
              # LibreOffice needs, because Codex's shell snapshot restores the
              # host NIX_LD_LIBRARY_PATH inside the sandbox.
              machine.succeed(
                  "test \"$(NIX_LD_LIBRARY_PATH=/run/current-system/sw/share/nix-ld/lib"
                  " NIX_LD=/run/current-system/sw/share/nix-ld/lib/ld.so"
                  " ${pkgs.nix-ld}/libexec/nix-ld ${documentRuntimeProbe}/bin/document-runtime-probe)\""
                  " = document-runtime-ok"
              )
              machine.succeed("grep -q 'CODEX_REMOTE_CONTROL_DAEMON_AUTOSTART_DISABLED' /etc/set-environment")
              machine.succeed("grep -Fq 'CODEX_REMOTE_CONTROL_APP_SERVER_PROXY_SOCKET=\"$HOME/.codex/app-server-control/app-server-control.sock\"' /etc/set-environment")
              machine.wait_for_unit("user@1000.service")
              machine.wait_until_succeeds(
                "su - tester -c 'XDG_RUNTIME_DIR=/run/user/1000 systemctl --user is-active codex-remote-control.service'",
                timeout=60,
              )
              machine.wait_until_succeeds(
                "test -S /home/tester/.codex/app-server-control/app-server-control.sock",
                timeout=60,
              )
              machine.succeed("su - tester -c ${lib.escapeShellArg (toString vmSmokeScript)}")
              machine.succeed("! grep -R 'Could not start dynamically linked executable' /var/log")
            '';
          }
        else pkgs.runCommand "codex-desktop-nixos-smoke-not-supported" { } ''
          touch "$out"
        '';
        devShells.default = pkgs.mkShell { packages = [ pkgs.nodejs pkgs.python3 pkgs.dpkg pkgs.gnupg ]; };
      }
    ) // {
      homeManagerModules = rec {
        default = import ./nix/home-manager-module.nix { inherit self; };
        codex-desktop-linux = default;
      };
      nixosModules = rec {
        default = import ./nix/nixos-module.nix { inherit self; };
        codex-desktop-linux = default;
      };
    };
}
