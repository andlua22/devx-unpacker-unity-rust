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
fixture="$root/devx_unity_rust/fixtures/unity"
mkdir -p "$DEVX_CAPTURE_DIR" "$scratch/project/Assets/Editor" "$scratch/project/Packages" "$scratch/project/ProjectSettings"
# An editor opened on the source fixture may have left absolute paths, a lock or
# compiled assemblies. Start with just the inputs used by the reference scenes.
cp "$fixture/Assets/Probe.cs" "$scratch/project/Assets/"
cp "$fixture/Assets/PlaybackProbe.cs" "$scratch/project/Assets/"
cp "$fixture/Assets/Editor/"*.cs "$scratch/project/Assets/Editor/"
cp "$fixture/Packages/manifest.json" "$scratch/project/Packages/"
cp "$fixture/ProjectSettings/ProjectVersion.txt" "$scratch/project/ProjectSettings/"

# On some Linux hosts Bee finishes compilation but hangs on exit while Unity
# holds its stdin open. Reproduce this with an empty build in the scratch dir.
bee_exits() (
    cd "$scratch/bee-test"
    timeout -k 1 2 "$@" --stdin-canary --dagfile=probe.dag --dagfilejson=probe.json \
        0<>stdin >probe.log 2>&1
)

install_root=$(dirname "$(realpath "$editor")")
bee="$install_root/Data/bee_backend"
if [[ $OSTYPE == linux* && -d "$install_root/Data/NetCoreRuntime/shared/Microsoft.NETCore.App/5.0.3" ]]; then
    sysroots=("${XDG_DATA_HOME:-$HOME/.local/share}/unity3d/cache/sysroots/linux-x86_64/"*/x86_64-unity-linux-gnu/sysroot)
    for sysroot in "${sysroots[@]}"; do
        [[ -d "$sysroot" ]] || continue
        for library_directory in "$sysroot/usr/lib64" "$sysroot/usr/lib"; do
            if [[ ! -e /usr/lib/libssl.so.1.1 && -f "$library_directory/libssl.so.1.1" && -f "$library_directory/libcrypto.so.1.1" ]]; then
                mkdir "$scratch/openssl"
                ln -s "$library_directory/libssl.so.1.1" "$library_directory/libcrypto.so.1.1" "$scratch/openssl/"
                export LD_LIBRARY_PATH="$scratch/openssl${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
                break 2
            fi
        done
    done
    if [[ -x "$bee" ]]; then
        mkdir "$scratch/bee-test"
        mkfifo "$scratch/bee-test/stdin"
        echo '{"Nodes":[{"Annotation":"probe","Action":""}],"DefaultNodes":[0]}' > "$scratch/bee-test/probe.json"
        if ! bee_exits "$bee" 2>/dev/null; then
            for sysroot in "${sysroots[@]}"; do
                for library_directory in "$sysroot/lib64" "$sysroot/lib"; do
                    loader="$library_directory/ld-linux-x86-64.so.2"
                    [[ -x "$loader" ]] || continue
                    if bee_exits "$loader" --library-path "$library_directory" "$bee" 2>/dev/null; then
                        echo 'Using the Unity sysroot for bee_backend.'
                        mkdir -p "$scratch/Editor/Data"
                        cp "$editor" "$scratch/Editor/Unity"
                        for library in "$install_root/"*.so*; do
                            [[ ! -e "$library" ]] || ln -s "$library" "$scratch/Editor/"
                        done
                        for entry in "$install_root/Data/"*; do
                            [[ "$entry" == "$bee" ]] || ln -s "$entry" "$scratch/Editor/Data/"
                        done
                        printf '#!/usr/bin/env bash\nexec %q --library-path %q %q "$@"\n' \
                            "$loader" "$library_directory" "$bee" > "$scratch/Editor/Data/bee_backend"
                        chmod +x "$scratch/Editor/Data/bee_backend"
                        editor="$scratch/Editor/Unity"
                        break 2
                    fi
                done
            done
        fi
    fi
fi
timeout -k 10 180 "$editor" -batchmode -nographics -projectPath "$scratch/project" \
    -executeMethod DevXReference.Capture -logFile "$output/editor.log"

# An editor returning zero without running Capture must never reuse an earlier trace.
files=(editor.txt lifecycle.json motion.json playback.json world.json environment.json canvas-1280.png canvas-1920.png canvas-2560.png)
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
