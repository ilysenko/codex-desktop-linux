# The Skydive helper's build: the repository's flake ships it in
# codex-desktop-skydive, and skydive-linux/flake.nix builds it with
# `desktopTest` for the desktop tests.
#
# GPUI (Vulkan) and GStreamer find their libraries and plugins at run time,
# so every binary is wrapped. NVENC comes from the host's driver directory.
#
# desktopTest = true: `--features desktop-test`, with skydive-desktop-test,
# x264 for an encoder (the test VMs have no hardware one) and an H.264
# decoder for the test's end of the call. Never shipped.
{ pkgs, buildRustPackage, desktopTest ? false }:
let
  lib = pkgs.lib;
  gstPlugins = [
    pkgs.gst_all_1.gstreamer
    pkgs.gst_all_1.gst-plugins-base
    pkgs.gst_all_1.gst-plugins-good
    pkgs.gst_all_1.gst-plugins-bad
    pkgs.libnice
    pkgs.pipewire
  ] ++ lib.optionals desktopTest [ pkgs.gst_all_1.gst-plugins-ugly pkgs.gst_all_1.gst-libav ];
  runtimeLibraries = [
    pkgs.wayland
    pkgs.libxkbcommon
    pkgs.libxcb
    pkgs.vulkan-loader
    pkgs.fontconfig
    pkgs.freetype
  ];
  binaries = [ "codex-skydive-linux" ]
    ++ lib.optional desktopTest "skydive-desktop-test";
  desktopFile = "io.github.volandevovan.CodexSkydiveLinux.desktop";
in
buildRustPackage {
  pname = if desktopTest then "skydive-desktop-test" else "codex-skydive-linux";
  version = "0.1.0";
  # Only what cargo reads: editing the tests or the docs rebuilds nothing.
  src = lib.fileset.toSource {
    root = ./..;
    fileset = lib.fileset.unions [ ../Cargo.toml ../Cargo.lock ../src ];
  };
  cargoLock.lockFile = ../Cargo.lock;
  cargoLock.outputHashes = {
    "calloop-0.14.3" = "sha256-5lWGGm6Wehf3RNFnhll0hMlUCXeVFHeoyHN4pbMS9zQ=";
    "khronos-egl-6.0.0" = "sha256-VeDtEMFI7C9b5INaIIVI3AO9akPxXiE11TiM3Gw/knU=";
  };
  buildFeatures = lib.optional desktopTest "desktop-test";
  nativeBuildInputs = [ pkgs.pkg-config pkgs.makeWrapper ];
  buildInputs = gstPlugins ++ runtimeLibraries ++ [ pkgs.glib ];
  doCheck = false;
  # The desktop file is how the portals know the helper by its application
  # ID; GLib accepts one only if its Exec program exists.
  postInstall = ''
    install -Dm644 ${../../linux-features/skydive/resources + "/${desktopFile}"} \
      "$out/share/applications/${desktopFile}"
    substituteInPlace "$out/share/applications/${desktopFile}" \
      --replace-fail "@HELPER@" "$out/bin/codex-skydive-linux"
  '';
  postFixup = ''
    for binary in ${lib.escapeShellArgs binaries}; do
      wrapProgram "$out/bin/$binary" \
        --prefix GST_PLUGIN_SYSTEM_PATH_1_0 : "${lib.makeSearchPathOutput "lib" "lib/gstreamer-1.0" gstPlugins}" \
        --prefix LD_LIBRARY_PATH : "${pkgs.addDriverRunpath.driverLink}/lib:${lib.makeLibraryPath runtimeLibraries}"
    done
  '';
}
