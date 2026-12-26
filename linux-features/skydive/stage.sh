#!/usr/bin/env bash
set -Eeuo pipefail

source_binary="${CODEX_SKYDIVE_LINUX_SOURCE:-$SCRIPT_DIR/skydive-linux/target/release/codex-skydive-linux}"

[ -x "$source_binary" ] || {
    echo "Skydive requires a prebuilt release helper: $source_binary" >&2
    echo "Build native feature helpers once before packaging, or set CODEX_SKYDIVE_LINUX_SOURCE." >&2
    exit 1
}

target_dir="$INSTALL_DIR/resources/native"
mkdir -p "$target_dir"
install -m 0755 "$source_binary" "$target_dir/codex-skydive-linux"
echo "Skydive helper staged" >&2
