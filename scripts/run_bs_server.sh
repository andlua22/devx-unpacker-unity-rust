#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
BIN="$REPO_ROOT/bevy_zero_game/target/release/bevy_zero_game"

if [[ ! -x "$BIN" ]]; then
    cargo build --manifest-path "$REPO_ROOT/bevy_zero_game/Cargo.toml" --release --offline
fi

BS_ADDR="${BS_ADDR:-0.0.0.0:7777}"
BS_MODE="${BS_MODE:-1}"
echo "[BS] Starting headless BattleServer on $BS_ADDR (mode=$BS_MODE)"
cd "$REPO_ROOT/bevy_zero_game"
exec "$BIN" --run-bs "$BS_ADDR" --mode "$BS_MODE" "$@"
