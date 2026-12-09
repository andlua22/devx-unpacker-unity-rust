#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
BIN="$REPO_ROOT/devx_unity_rust/target/release/devx-app"

REBUILD=0
PASS_ARGS=()
for arg in "$@"; do
    if [[ "$arg" == "--rebuild" ]]; then
        REBUILD=1
    else
        PASS_ARGS+=("$arg")
    fi
done

if [[ ! -x "$BIN" || "$REBUILD" -eq 1 ]]; then
    cargo build --manifest-path "$REPO_ROOT/devx_unity_rust/Cargo.toml" --release --offline --bin devx-app
fi

cd "$REPO_ROOT"
exec "$BIN" "${PASS_ARGS[@]}"
