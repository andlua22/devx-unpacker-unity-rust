#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

OFFLINE_FLAG="--offline"
EXTRA_ARGS=()
for arg in "$@"; do
    if [[ "$arg" == "--online" ]]; then
        OFFLINE_FLAG=""
    else
        EXTRA_ARGS+=("$arg")
    fi
done

echo "[build_all_release] Building DevX GUI & CLI (devx-app, devx_cli)..."
cargo build --manifest-path "$REPO_ROOT/devx_unity_rust/Cargo.toml" --release ${OFFLINE_FLAG:+$OFFLINE_FLAG} --bin devx-app --bin devx_cli "${EXTRA_ARGS[@]}"

echo "[build_all_release] Building bevy_zero_game..."
cargo build --manifest-path "$REPO_ROOT/bevy_zero_game/Cargo.toml" --release ${OFFLINE_FLAG:+$OFFLINE_FLAG} "${EXTRA_ARGS[@]}"

echo "[build_all_release] Done:"
echo "  - $REPO_ROOT/bevy_zero_game/target/release/bevy_zero_game"
echo "  - $REPO_ROOT/devx_unity_rust/target/release/devx-app"
echo "  - $REPO_ROOT/devx_unity_rust/target/release/devx_cli"
