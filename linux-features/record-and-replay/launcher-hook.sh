#!/usr/bin/env bash
set -Eeuo pipefail

# The MCP server can run in a sandbox that cannot write $XDG_RUNTIME_DIR.
# Give each launch a private directory for status and default session data.
# If that fails, keep the backend defaults instead of blocking app startup.
if [ -z "${CODEX_RECORD_REPLAY_STATUS_PATH:-}" ]; then
    if runtime_dir="$(mktemp -d /tmp/codex-record-replay-XXXXXXXX)"; then
        printf 'env CODEX_RECORD_REPLAY_STATUS_PATH=%s/status.json\n' "$runtime_dir"
    fi
fi
