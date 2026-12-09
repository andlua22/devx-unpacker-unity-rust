#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
BIN="$REPO_ROOT/bevy_zero_game/target/release/bevy_zero_game"

if [[ ! -x "$BIN" ]]; then
    cargo build --manifest-path "$REPO_ROOT/bevy_zero_game/Cargo.toml" --release --offline
fi

GS_ADDR="${GS_ADDR:-0.0.0.0:9211}"
BS_ADDR="${BS_ADDR:-0.0.0.0:7777}"
BS_MODE="${BS_MODE:-1}"

GS_PID=""
BS_PID=""
cleanup() {
    echo ""
    echo "[servers] Shutting down GS/BS..."
    if [[ -n "$BS_PID" ]] && kill -0 "$BS_PID" 2>/dev/null; then
        kill "$BS_PID" 2>/dev/null || true
        wait "$BS_PID" 2>/dev/null || true
    fi
    if [[ -n "$GS_PID" ]] && kill -0 "$GS_PID" 2>/dev/null; then
        kill "$GS_PID" 2>/dev/null || true
        wait "$GS_PID" 2>/dev/null || true
    fi
}
trap cleanup INT TERM EXIT

cd "$REPO_ROOT/bevy_zero_game"
"$BIN" --run-gs "$GS_ADDR" &
GS_PID=$!
"$BIN" --run-bs "$BS_ADDR" --mode "$BS_MODE" &
BS_PID=$!

echo "[servers] GlobalServer PID=$GS_PID ($GS_ADDR)"
echo "[servers] BattleServer PID=$BS_PID ($BS_ADDR, mode=$BS_MODE)"
echo "[servers] Press Ctrl+C to stop both servers."
wait -n "$GS_PID" "$BS_PID"
