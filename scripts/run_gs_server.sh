#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
BIN="$REPO_ROOT/bevy_zero_game/target/release/bevy_zero_game"

if [[ ! -x "$BIN" ]]; then
    cargo build --manifest-path "$REPO_ROOT/bevy_zero_game/Cargo.toml" --release --offline
fi

GS_ADDR="${GS_ADDR:-0.0.0.0:9211}"
echo "[GS] Starting headless GlobalServer on $GS_ADDR"
cd "$REPO_ROOT/bevy_zero_game"
exec "$BIN" --run-gs "$GS_ADDR" "$@"
