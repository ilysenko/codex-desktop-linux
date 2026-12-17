#!/usr/bin/env bash
# The desktop file is how the portals know Skydive by its application ID.
# GLib accepts one only if its Exec program exists, so it names the helper
# where this package installs it.
set -Eeuo pipefail

desktop_file="${PACKAGE_ROOT:?}/usr/share/applications/io.github.volandevovan.CodexSkydiveLinux.desktop"
helper="/opt/${PACKAGE_NAME:?}/resources/native/codex-skydive-linux"

[ -f "$desktop_file" ] || {
    echo "Skydive desktop file was not staged: $desktop_file" >&2
    exit 1
}
sed -i "s|@HELPER@|$helper|" "$desktop_file"
