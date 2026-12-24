#!/usr/bin/env bash
# Run from any directory. No Unity installation or local game assets are required.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
workspace="$root/devx_unity_rust"
game="$root/bevy_zero_game"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export CARGO_NET_OFFLINE=true
render=false
for argument in "$@"; do
    case "$argument" in
        --online) export CARGO_NET_OFFLINE=false ;;
        --offline) export CARGO_NET_OFFLINE=true ;;
        --render) render=true ;;
        *) echo "Usage: $0 [--online|--offline] [--render]" >&2; exit 2 ;;
    esac
done

bash "$root/scripts/test-capture-unity-reference.sh"

if [[ -n "${DEVX_REFERENCE_DIR:-}" ]]; then
    DEVX_REFERENCE_DIR=$(cd "$DEVX_REFERENCE_DIR" && pwd)
    export DEVX_REFERENCE_DIR
else
    export DEVX_REFERENCE_DIR="$workspace/fixtures/reference"
fi
mkdir -p "$workspace/target/importer-regression"
DEVX_REGRESSION_DIR=$(mktemp -d "$workspace/target/importer-regression/run-XXXXXXXX")
export DEVX_REGRESSION_DIR
echo "Comparing against $DEVX_REFERENCE_DIR"
echo "Regression output in $DEVX_REGRESSION_DIR"
cd "$workspace"
showcase="$DEVX_REGRESSION_DIR/showcase-regression"
actual="$DEVX_REGRESSION_DIR/reference-actual"
reports="$DEVX_REGRESSION_DIR/reports"
mkdir "$reports"
samples=(lifecycle.json motion.json playback.json world.json environment.json canvas-1280.png canvas-1920.png canvas-2560.png)
{
    if [[ -s "$DEVX_REFERENCE_DIR/editor.txt" ]]; then
        printf 'Reference editor %s\n' "$(cat "$DEVX_REFERENCE_DIR/editor.txt")"
    elif [[ "$DEVX_REFERENCE_DIR" -ef "$workspace/fixtures/reference" ]]; then
        echo 'Authored traces and UI geometry masks'
    else
        echo 'External expectations without editor metadata'
    fi
    rustc --version
    echo 'Absolute tolerances are 0.0001 for traces and 0 for RGBA pixels'
    echo "Offscreen rendering requested $render"
} > "$reports/reference.txt"
(cd "$DEVX_REFERENCE_DIR" && sha256sum "${samples[@]}") > "$reports/reference.sha256"

cargo fmt --check -p devx-unity-schema -p devx-script-ir -p devx-validation -p devx-unity-runtime
rustfmt --edition 2024 --check crates/devx-exporter/src/runtime_scene.rs crates/devx-exporter/tests/reports.rs
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo clippy --locked -p devx-unity-runtime --all-targets --features presentation -- -D warnings
failed=0
cargo test --locked --workspace --no-fail-fast --target-dir "$workspace/target" || failed=1

# Use the fresh binary export as input, independently of the authored layout test.
native_args=()
if $render; then
    native_args+=(--include-ignored)
    export DEVX_EXPORTED_CANVAS="$showcase/assets/ui_panels/Canvas.json"
fi
CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 cargo test --locked -p devx-unity-runtime \
    --features ui-presentation --test native_ui -- --nocapture "${native_args[@]}" \
    2>&1 | tee "$reports/native-ui.log" || failed=1

# A skipped reference test or a missing export must fail even if Cargo returned success.
check_sample() {
    for file in "$1" "$1.diff.json"; do
        if [[ ! -s "$file" ]]; then
            echo "Missing regression output $file" >&2
            failed=1
        fi
    done
}
for sample in "${samples[@]}"; do
    check_sample "$actual/$sample"
    if $render && [[ "$sample" == *.png ]]; then
        check_sample "$DEVX_REGRESSION_DIR/rendered/$sample"
    fi
done
(cd "$DEVX_REFERENCE_DIR" && sha256sum --check "$reports/reference.sha256")
if (( failed )); then exit 1; fi
# Cargo builds the real CLI for the exporter integration tests.
cli="$workspace/target/debug/devx_cli"
"$cli" validate "$showcase/assets" --strict > "$reports/validation.json"
"$cli" coverage "$showcase/assets" > "$reports/coverage.json"
"$cli" diff "$showcase/assets/validation.json" "$reports/validation.json" > "$reports/export.diff.json"

# Compile the presentation plugin in the actual game. Full game tests use private local assets.
cargo check --manifest-path "$game/Cargo.toml" --bin bevy_zero_game --locked
# Seed the fresh standalone project with the game's locked Bevy dependency versions.
cp "$game/Cargo.lock" "$showcase/Cargo.lock"
cargo check --offline --manifest-path "$showcase/Cargo.toml" --tests --target-dir "$game/target"
echo "Importer regression checks passed. Results in $DEVX_REGRESSION_DIR"
