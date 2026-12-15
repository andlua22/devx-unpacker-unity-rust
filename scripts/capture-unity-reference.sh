#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
editor=${1:?Pass the Unity editor executable}
mkdir -p "${2:?Pass a capture directory}"
output=$(realpath "$2")
if [[ "$output" == "$(realpath "$root/devx_unity_rust/fixtures/reference")" ]]; then
    echo 'Choose a separate directory to compare the capture before replacing any expectations.' >&2
    exit 2
fi

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export DEVX_CAPTURE_DIR="$scratch/captures"
mkdir "$DEVX_CAPTURE_DIR"
cp -R "$root/devx_unity_rust/fixtures/unity" "$scratch/project"
timeout 180 "$editor" -batchmode -nographics -projectPath "$scratch/project" \
    -executeMethod DevXReference.Capture -logFile "$output/editor.log"

# An editor returning zero without running Capture must never reuse an earlier trace.
files=(editor.txt lifecycle.json motion.json world.json environment.json canvas-1280.png canvas-1920.png canvas-2560.png)
for file in "${files[@]}"; do
    if [[ ! -s "$DEVX_CAPTURE_DIR/$file" ]]; then
        echo "Unity did not produce $file. See $output/editor.log" >&2
        exit 1
    fi
done
for file in "${files[@]}"; do
    cp "$DEVX_CAPTURE_DIR/$file" "$output/$file"
done
echo "Captured Unity $(cat "$output/editor.txt") reference files in $output"
