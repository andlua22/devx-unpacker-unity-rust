#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
scratch=$(mktemp -d "${TMPDIR:-/tmp}/devx-capture-test.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
test_root="$scratch/source project"
fixture="$test_root/devx_unity_rust/fixtures/unity"
reference="$test_root/devx_unity_rust/fixtures/reference"
mkdir -p "$test_root/scripts" "$fixture/Assets/Editor" "$fixture/Packages" "$fixture/ProjectSettings" "$reference"
cp "$root/scripts/capture-unity-reference.sh" "$test_root/scripts/"
cp "$root/devx_unity_rust/fixtures/unity/Assets/Probe.cs" "$fixture/Assets/"
cp "$root/devx_unity_rust/fixtures/unity/Assets/PlaybackProbe.cs" "$fixture/Assets/"
cp "$root/devx_unity_rust/fixtures/unity/Assets/Editor/"*.cs "$fixture/Assets/Editor/"
cp "$root/devx_unity_rust/fixtures/unity/Packages/manifest.json" "$fixture/Packages/"
cp "$root/devx_unity_rust/fixtures/unity/ProjectSettings/ProjectVersion.txt" "$fixture/ProjectSettings/"
(cd "$fixture" && printf '%s\n' Assets/*.cs Assets/Editor/*.cs Packages/manifest.json ProjectSettings/ProjectVersion.txt | sort) > "$scratch/inputs"
generated=(Library/sentinel Temp/sentinel Logs/sentinel UserSettings/sentinel Assets/Probe.cs.meta Assets/Editor.meta Packages/packages-lock.json ProjectSettings/EditorSettings.asset)
for file in "${generated[@]}"; do
    mkdir -p "$(dirname "$fixture/$file")"
    printf 'generated source sentinel\n' > "$fixture/$file"
done
printf 'reference sentinel\n' > "$reference/sentinel"
find "$fixture" "$reference" -type f -exec sha256sum {} + | sort > "$scratch/source-before.sha256"
export DEVX_TEST_FIXTURE="$fixture" DEVX_TEST_STATE="$scratch"
fake_editor="$scratch/fake editor"
cat > "$fake_editor" <<'EDITOR'
#!/usr/bin/env bash
set -euo pipefail
project=
method=
log=
while (( $# )); do
    case "$1" in
        -batchmode|-nographics) shift ;;
        -projectPath) project=$2; shift 2 ;;
        -executeMethod) method=$2; shift 2 ;;
        -logFile) log=$2; shift 2 ;;
        *) echo "Unexpected editor argument $1" >&2; exit 70 ;;
    esac
done
[[ "$method" == DevXReference.Capture && -d "$DEVX_CAPTURE_DIR" ]]
find "$project" -type f -printf '%P\n' | sort > "$DEVX_TEST_STATE/actual-inputs"
cmp "$DEVX_TEST_STATE/inputs" "$DEVX_TEST_STATE/actual-inputs"
while IFS= read -r file; do
    cmp "$DEVX_TEST_FIXTURE/$file" "$project/$file"
done < "$DEVX_TEST_STATE/inputs"
printf '%s\n' "$project" > "$DEVX_TEST_STATE/last-project"
printf 'called\n' >> "$DEVX_TEST_STATE/editor-calls"
printf 'fake editor log\n' > "$log"
if [[ "$DEVX_TEST_MODE" == empty ]]; then exit 0; fi
for file in editor.txt lifecycle.json motion.json playback.json world.json environment.json canvas-1280.png canvas-1920.png canvas-2560.png; do
    if [[ "$DEVX_TEST_MODE" == missing && "$file" == environment.json ]]; then continue; fi
    printf 'fake capture for %s\n' "$file" > "$DEVX_CAPTURE_DIR/$file"
done
EDITOR
chmod +x "$fake_editor"
capture="$test_root/scripts/capture-unity-reference.sh"
files=(editor.txt lifecycle.json motion.json playback.json world.json environment.json canvas-1280.png canvas-1920.png canvas-2560.png)
fail() { echo "FAIL $*" >&2; exit 1; }
capture_with() { DEVX_TEST_MODE="$1" bash "$capture" "$fake_editor" "$2"; }
expect_failure() {
    local expected_status=$1 actual_status
    shift
    if "$@"; then fail 'Capture unexpectedly succeeded'; else actual_status=$?; fi
    [[ "$actual_status" -eq "$expected_status" ]] || fail "Expected exit $expected_status, received $actual_status"
}
check_cleanup() {
    [[ ! -e "$(cat "$scratch/last-project")" ]] || fail 'Temporary project survived capture exit'
}

capture_with complete "$scratch/complete" > "$scratch/complete.log" 2>&1
for file in "${files[@]}"; do
    cmp <(printf 'fake capture for %s\n' "$file") "$scratch/complete/$file"
done
check_cleanup

expect_failure 1 capture_with empty "$scratch/empty" > "$scratch/empty.log" 2>&1
grep -Fq 'Unity did not produce editor.txt.' "$scratch/empty.log"
for file in "${files[@]}"; do
    [[ ! -e "$scratch/empty/$file" ]] || fail "Empty capture published $file"
done
check_cleanup

mkdir "$scratch/stale"
for file in "${files[@]}"; do
    printf 'stale capture for %s\n' "$file" > "$scratch/stale/$file"
done
expect_failure 1 capture_with missing "$scratch/stale" > "$scratch/missing.log" 2>&1
grep -Fq 'Unity did not produce environment.json.' "$scratch/missing.log"
for file in "${files[@]}"; do
    cmp <(printf 'stale capture for %s\n' "$file") "$scratch/stale/$file"
done
check_cleanup

cp "$scratch/editor-calls" "$scratch/calls-before"
expect_failure 2 capture_with complete "$reference" > "$scratch/refusal.log" 2>&1
grep -Fq 'Choose a separate directory' "$scratch/refusal.log"
ln -s "$reference" "$scratch/reference-link"
expect_failure 2 capture_with complete "$scratch/reference-link" > "$scratch/link-refusal.log" 2>&1
grep -Fq 'Choose a separate directory' "$scratch/link-refusal.log"
cmp "$scratch/calls-before" "$scratch/editor-calls"
find "$fixture" "$reference" -type f -exec sha256sum {} + | sort > "$scratch/source-after.sha256"
cmp "$scratch/source-before.sha256" "$scratch/source-after.sha256"
echo 'Unity capture shell tests passed (5 scenarios).'
