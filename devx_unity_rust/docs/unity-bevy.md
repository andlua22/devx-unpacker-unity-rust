# Unity 2021.3 to Bevy 0.20.1

Run the commands below from the repository root. The [importer regression script](../../scripts/test-unity-importer.sh) uses original fixtures. It runs without Unity, a window, or the local game asset library.

## Run the regression suite

```bash
scripts/test-unity-importer.sh --online    # populate an empty Cargo cache
scripts/test-unity-importer.sh --offline   # default for subsequent runs
scripts/test-unity-importer.sh --offline --render   # also capture native Bevy UI
```

Each run prints a fresh directory under `devx_unity_rust/target/importer-regression/run-*`. In the examples below, set `RUN` to that directory. The script first runs the capture wrapper's shell tests using a fake editor. It checks formatting of the shared crates and exporter regressions, runs workspace Clippy and the runtime's `presentation` feature with warnings denied, and executes the workspace tests. It uses the compiled CLI to audit a fresh export. It also checks the game binary and compiles the generated showcase's test targets using the game lockfile as the initial dependency selection.

The default run exercises native Bevy UI layout, binding, cleanup and keyboard input. With `--render` the script also opens the freshly exported Canvas from a stripped binary fixture. It draws to a Bevy image, captures each resolution, compares all four RGBA channels and tests pointer input inside and outside the button. This needs a render adapter. Software Vulkan works on headless Linux. To select an installed driver explicitly, set `WGPU_BACKEND=vulkan` and `VK_DRIVER_FILES` to its ICD JSON path. The local check used `/usr/lib/electron/vk_swiftshader_icd.json`. CI installs Mesa Vulkan drivers.

| Output under `$RUN` | What to inspect |
| --- | --- |
| `reference-actual/` | Bevy traces, RGBA geometry masks and per-sample `.diff.json` reports. Mismatches retain the expected file and highlight changed pixels in pink in `changes-*.png`. |
| `rendered/` | With `--render`, the three offscreen Bevy captures and independent difference reports. A pixel mismatch retains all three frames. |
| `showcase-regression/assets/` | Manifest, exported Canvas, legacy panel and export-time `validation.json` |
| `reports/` | Reference provenance, SHA-256 checksums, Rust version, tolerances, CLI validation, component coverage, comparison with the export-time report and `native-ui.log` with the selected render adapter |

The [GitHub Actions workflow](../../.github/workflows/unity-importer.yml) runs `--online --render` on pushes and pull requests that touch either Rust project, the test or capture script, or the workflow itself. It also supports manual dispatch. It requests the traces, masks, rendered frames and reports as artifacts for 14 days, including on failure. It uses Rust 1.99.1 on Linux. The full game tests need local assets and UDP loopback access and can be run separately.

```bash
(cd bevy_zero_game && cargo test --locked --offline -j 1 --bin bevy_zero_game -- --test-threads=1)
```

## What the comparisons establish

The [reference files](../fixtures/reference/) include five JSON traces and three geometry masks captured with Unity 2021.3.23f1, revision `213b516bf396`, on December 24, 2026. The [Unity project sources](../fixtures/unity/) generate the Lifecycle, Motion, World, Environment and Canvas scenes in a temporary project. [Capture provenance](../fixtures/reference/provenance.json) records the input and output SHA-256 checksums and the comparison results.

On December 16, the captured references passed all nine runtime tests and all four native UI tests using the existing compiled binaries. The offscreen test used SwiftShader Vulkan and the Canvas exported from the binary importer fixture. All RGBA pixels matched at the three resolutions. The original authored expectations also matched within the existing tolerances. Their largest numerical difference was `0.0000019073486328125` in terrain height, below the `0.0001` trace tolerance. Physics measurements differed by less than `0.0000001`. The reviewed Unity measurements now serve as the default expectations.

| Area | Current evidence | Remaining limits |
| --- | --- | --- |
| Serialization and hierarchy | Synthetic stripped 2021.3.23f1 SerializedFiles exercise the VFS, hierarchy discovery, inactive objects, signed IDs, unsupported component bytes, Canvas export and repeated manifest merges. A binary lifecycle fixture goes through export and the Bevy asset loader. | Coverage depends on the selected files and decoded type information. Unreadable components produce diagnostics. |
| Lifecycle | `lifecycle.json` checks the order of Awake, enable, Start, Update, LateUpdate, parent toggles, disable and destruction. Other tests exercise scaled and unscaled waits, events, instance isolation and queued loads. | Custom script behavior still needs Rust implementations. |
| Transform and animation | `motion.json` checks the child's world position and activity, three quarter-second pose samples, event time, transition duration and threshold. [Runtime tests](../crates/devx-unity-runtime/tests/animation.rs) also exercise layer mixing, shared triggers, repeated events, crossfades and turning root motion in both directions. | The editor probe samples clip curves and reads authored transition and event metadata. `playback.json` records root position, rotation and events through one crossfade in play mode. Unity keeps root motion at full speed during that fade. Layer mixing still needs its own playback trace. |
| uGUI | A centered 480 × 120 logical button at 1280 × 720, 1920 × 1080 and 2560 × 1440. [Native UI tests](../crates/devx-unity-runtime/tests/native_ui.rs) cover resizing, artwork, clipping, input and offscreen RGBA output. | The expected images are geometry masks for a white rectangle. The editor also generates masks from geometry. Font rasterization, textured panels and final Unity compositing require other references. |
| Physics | [Tests](../crates/devx-unity-runtime/tests/physics.rs) cover rotated box queries, contact normals, fast motion, penetration recovery, sliding, slopes, ceilings, platform edges and scaled parents. | The controller stays upright. Geometry is limited to boxes, and nonuniform scales that introduce shear are approximated. Step offsets, dynamic rigid bodies and general mesh collisions remain outside these checks. |
| Environment and effects | `environment.json` compares ramp height, surface properties, light settings, LOD thresholds, audio properties and particle counts. Additional runtime tests exercise LOD selection, audio gain, particle bursts and values over a particle's lifetime. | The optional presentation plugin compiles in the game. Visual and acoustic fidelity need further measurements. |
| Navigation and scenes | [Route tests](../crates/devx-unity-runtime/tests/navigation.rs) cover a gap, height changes, disconnected floors, parent transforms and invalid replacements. Streaming tests cover queued loads and additive scenes. | Routes require supplied indexed triangles. Baking, decoding Unity's opaque navigation data, agent clearance and dynamic avoidance remain unsupported. |

The [binary importer tests](../crates/devx-exporter/src/runtime_scene/tests.rs), [runtime tests](../crates/devx-unity-runtime/tests/reference.rs), [schema tests](../crates/devx-unity-schema/tests/interchange.rs) and [CLI tests](../crates/devx-exporter/tests/reports.rs) show the inputs and assertions.

## Capture an independent reference

Use a licensed editor matching [ProjectVersion.txt](../fixtures/unity/ProjectSettings/ProjectVersion.txt), currently 2021.3.23f1. Set `UNITY_EDITOR` to its executable. The capture script uses Bash, `timeout` and `realpath`. Run the two operations together so a failed capture stops the comparison.

```bash
capture=$(mktemp -d)
scripts/capture-unity-reference.sh "$UNITY_EDITOR" "$capture" &&
  DEVX_REFERENCE_DIR="$capture" scripts/test-unity-importer.sh --offline --render
```

[DevXReference.cs](../fixtures/unity/Assets/Editor/DevXReference.cs) creates the scenes and records the editor version, motion data and masks. [Probe.cs](../fixtures/unity/Assets/Probe.cs) collects callbacks in play mode. [WorldReference.cs](../fixtures/unity/Assets/Editor/WorldReference.cs) tests a rotated box, disables it and repeats the raycast. It builds a temporary Unity NavMesh from three connected tiles and an isolated fourth tile. The `world.json` comparison checks distance, normal, sphere overlaps, the disabled collider and route outcomes. Unity and Bevy use different triangulations, so the route checks measure reachability and the detour around the gap. Individual corner coordinates can differ.

[EnvironmentReference.cs](../fixtures/unity/Assets/Editor/EnvironmentReference.cs) samples a linear terrain ramp and reads material, light, sound and LOD properties. It measures the lifetime of two particles at zero, 0.125 and 0.375 seconds. Bevy stops emission after its first two particles and uses the same elapsed times from that point.

The script copies the C# sources, package manifest and editor version into a clean project and only publishes a complete capture. Generated Library, Temp and user settings from an editor opened on the source fixture are excluded. Inspect `editor.log` and `editor.txt` for diagnostics and provenance. The override selects `lifecycle.json`, `motion.json`, `playback.json`, `world.json`, `environment.json` and the three PNGs. Input scenes, panel data and script IR stay fixed. Review discrepancies and record the editor version before changing any reference expectations.

On Linux, the Unity 2021.3 compiler may require OpenSSL 1.1 from an installed Unity sysroot cache. The script exposes only its SSL and crypto libraries to the capture process. It also probes Bee with an empty build and an open stdin pipe. If the native process hangs on exit and a cached sysroot loader passes the same probe, a temporary editor copy runs Bee through that loader. The installed editor and system libraries remain untouched. A capture needs a running licensing client that the editor can reach. On glibc 2.41 or later the 2021.3 client cannot load its `libbindings.so`, which asks for an executable stack, and the capture ends with `IPC channel to LicensingClient doesn't exist`. Set `GLIBC_TUNABLES=glibc.rtld.execstack=2` for the capture command only.

Run `bash scripts/test-capture-unity-reference.sh` to check the wrapper without Unity. Five scenarios cover complete output, clean inputs, missing output, stale destination files and protected reference paths. These checks also run at the start of the importer regression suite.

## Inspect an export

```bash
cargo build --manifest-path devx_unity_rust/Cargo.toml --locked --bin devx_cli
cli=devx_unity_rust/target/debug/devx_cli
assets="$RUN/showcase-regression/assets"
"$cli" validate "$assets" --strict
"$cli" coverage "$assets"
"$cli" diff devx_unity_rust/fixtures/reference/motion.json "$RUN/reference-actual/motion.json" --tolerance 0.0001
"$cli" diff devx_unity_rust/fixtures/reference/canvas-1920.png "$RUN/reference-actual/canvas-1920.png"
```

- `validate` reads the manifest, scene files, listed panels and additional JSON files in `ui_panels/`. Missing files and validation errors fail the command. `--strict` also fails on warnings and unlisted panels. The exporter writes its own diagnostics to `assets/validation.json` under `export_warnings`. A later disk audit cannot reconstruct failures that occurred before files were written.
- `coverage` reports file, object, binding and component counts. Its subsystem totals measure recognized component kinds. Use `validate` to enforce data integrity.
- `diff` exits with status 1 on differences above the absolute tolerance. It prints the changed count, up to 32 JSON paths or pixel coordinates, and the largest recorded numerical error. Arrays preserve order. Integer pairs and identity fields compare exactly. Other numbers use the specified tolerance. For images, dimensions must match and the largest RGBA channel delta per pixel is compared on a 0–255 scale. Runtime comparisons use 0.0001 for traces and zero for masks.

### Local game panel audit

The [December 15, 2026 audit](panel-audit-2026-12-15.json) lists the 25 files outside the manifest. All 61 listed panels were present. All 86 files parsed, with 19,327 nodes and 10,297 of 10,297 bindings resolved. The version 1 manifest had no runtime hierarchies to count. This is a snapshot of the local dataset. Validation leaves files and registration unchanged. Strict mode flags the unlisted panels.

```bash
"$cli" validate bevy_zero_game/assets > "$RUN/reports/local-panels.json"
"$cli" diff devx_unity_rust/docs/panel-audit-2026-12-15.json "$RUN/reports/local-panels.json"
```

## Texture tiling and offset

A glTF export writes the `m_Scale` and `m_Offset` of a material in two places.

- Every texture of the material that has them gets `KHR_texture_transform` with the values of the slot that it came from. V is flipped on export, so `scale` is `m_Scale` and `offset` is `[m_Offset.x, 1 - m_Scale.y - m_Offset.y]`. The extension is listed in `extensionsUsed`, not in `extensionsRequired`.
- The material extra `devx_texture_st` keeps the Unity values of every slot that has them, including slots that are not exported, such as `_Mask` or `_PannerTex`: `{"_MainTex": {"scale": [2, 3], "offset": [0.25, 0.5]}}`. A slot that is not listed has a scale of 1 and no offset.

Bevy 0.20.1 has one `StandardMaterial::uv_transform` for all textures of a material. `bevy_gltf` takes it from the base colour texture and ignores the others:

- Without a transform on the base colour, every texture is sampled without one, including a normal or emissive map that has its own.
- With one, every texture follows the base colour, including a map whose own slot is not tiled.
- `bevy_gltf` warns when a metallic-roughness or emissive texture has a different transform. It does not warn for normal and occlusion textures, or for a texture without a transform.

A viewer that supports the extension on every texture applies each slot's own values, so it can differ from Bevy for such a material. A renderer that needs per-slot values in Bevy has to read the extension or `devx_texture_st` itself. Code that assigns `uv_transform`, such as a scrolling tank track, has to compose with the value that is already there.

## Material extras and shader names

Every glTF material made from a Unity `Material` has `extras.devx_material`, with what the glTF material cannot hold:

| Member | Content |
| --- | --- |
| `source_file`, `path_id` | The `ObjectId` of the material. |
| `shader` | `name`, `source_file`, `path_id` and the `queue` tag, or `null` without a shader. `name` is `null` when the shader's file is not loaded. |
| `keywords`, `invalid_keywords`, `tags`, `disabled_passes` | As the material stores them. |
| `render_queue` | The material's own queue; `-1` takes the shader's. |
| `floats`, `ints`, `colors` | Every saved property under Unity's name. Colours are not clamped. A value that is not finite is `null` and in `losses.json`. |
| `textures` | By property: Unity's `scale` and `offset`, the `ObjectId` of the `texture` or `null`, and `index` when this file has a glTF texture with the image unchanged. Images of other properties are not written. |
| `render_state` | `blend` (`src`, `dst`, `src_alpha`, `dst_alpha`, `op`, `op_alpha`), `cull`, `zwrite`, `ztest` and `color_mask` as Unity's enum numbers, of the first pass that draws the surface: a normal pass (not a `UsePass` or `GrabPass`) that is not for shadows, depth or `meta` and does not have a constant `ColorMask 0`. A pass with a constant `Cull Front` counts only when every such pass has one. |

`render_state.source` is `shader` when the pass of the loaded shader gave the values. It is `material` when the shader was not loaded and the values are the material's own `_SrcBlend`, `_DstBlend`, `_Cull`, `_ZWrite` and so on, which the shader may not use.

A bundle refers to its shaders without carrying them. To name them, give the exporter the files too: for this game `assets/shader/shaders.ab` and `assets/bin/Data/Resources/unity_builtin_extra` of the APK. Shaders of `unity_builtin_extra` are named by path id without the file.

The exporter has no shader names of its own. A game profile lists them under `shaders`, as [the pipeline profile of bevy_zero_game](../../bevy_zero_game/tools/pipeline.yaml) does, and `export-bevy`, `export-glb`, `export-gltf`, `export-hierarchy` and `pipeline run` read it with `--profile`. Without it there is no `devx_surface_shader`, no `devx_terrain` and no shader-specific glTF conversion. The GUI exports without a profile.

## Use the interchange and runtime APIs

[devx-unity-schema](../crates/devx-unity-schema/src/lib.rs) defines the engine-independent manifest, UI documents, controller graphs and scene data. New documents use schema version 2. Documents without a version load as version 1. Unsupported versions fail on read. `ObjectId` combines the normalized source path and signed 64-bit PathID. Resolve local `AssetRef` values through the panel's `source_files` mapping. Local transforms stay in Unity coordinates on disk. The shared `coordinates` module reflects X and converts quaternions at the Bevy or glTF boundary.

`export-bevy` writes a manifest and optional `hierarchy` files beside GLBs. Standalone hierarchies without a GLB use `runtime_scenes[].asset_path` under `runtime/`. They use the remaining `--max-scenes` budget after rendered scenes and respect `--scene` filters. Use `--assets-only` to merge entries by asset path while retaining the existing application source. Use a separate output directory for a new showcase.

These hierarchy files hold the colliders of a scene, in Unity coordinates. Each object has its `layer`. Shape, centre, size, radius and trigger flag are in the serialized `fields` of the component. A collider with a physic material has it in `physic_material` (`id` and `fields`). A `MeshCollider` has `collision_mesh` (`mesh`, an `ObjectId`, and `convex`), and the file lists each such mesh once under `collision_meshes` with `positions` and triangle `indices` in the local space of the mesh. A mesh or material that cannot be written is in `losses.json`. That includes Unity's built-in meshes when the input does not hold `unity default resources`. The runtime does not simulate `MeshCollider`, `SphereCollider`, `CapsuleCollider` or `WheelCollider`.

A `ParticleSystem` component has, beside its serialized `fields`, a typed `particle_system`: whole curves and gradients, bursts, shape, velocity, size, colour, rotation, noise, texture sheet, trails, sub-emitters and custom data. A `ParticleSystemRenderer` has `particle_renderer`: render mode, materials, meshes, sorting and sizes. Both are [the schema types](../crates/devx-unity-schema/src/particle.rs); a disabled module is absent, and the enabled ones without a typed form are named in `untyped_modules`. They name materials, textures and meshes by `ObjectId`, and the file lists each once under `particle_assets`. A material there is the `devx_material` object of a glTF material, a texture or sprite is a PNG below `assets/particles/`, and a mesh has its vertex attributes in Unity's left-handed space with V = 0 at the bottom; `normals` is empty when the mesh stores none. A UI panel document has the same, with `particle_assets` at its top level, and a UI prefab that draws with particle systems alone is written as a panel too. Under `--max-ui-panels` such panels come after those with graphics or buttons. What cannot be resolved or read is in `losses.json` with stage `particle`. Unity's built-in particle meshes need `unity default resources` in the input. The runtime simulates the part of this that [its particle module](../crates/devx-unity-runtime/src/particles.rs) lists; it does not draw materials, meshes, trails or texture sheets.

[UnityRuntimePlugin](../crates/devx-unity-runtime/src/lib.rs) installs lifecycle and simulation systems. Register Bevy's `AssetPlugin` first for file loading. The game adds `presentation::PresentationPlugin` with the `presentation` feature for native output. A minimal startup system can stream an exported scene.

```rust
use bevy::prelude::*;
use devx_unity_runtime::scenes::{LoadMode, SceneManager};

fn load_scene(assets: Res<AssetServer>, mut scenes: ResMut<SceneManager>) {
    scenes.stream(assets.load("runtime/Lifecycle.unity.json"), LoadMode::Single);
}
```

- Load `*.unity.json` as `scenes::Prefab` and `*.scriptable.json` as `ScriptableObject`. For in-memory data use `scenes::instantiate`. Resolve each instance's `ObjectId` values via `SceneManager.loaded` and inspect `SceneManager.errors` for stream failures. `LoadMode::Additive` retains current scenes. `scenes::unload` releases an instance.
- Each `UnityComponent` has its own entity and points to its owning `GameObject`. Observe `Lifecycle`, `Invocation` and `animation::AnimationEvent` from Rust. Use `set_active` for hierarchy changes and `start_coroutine` with `Yield` for waits. `UnityTime.manual_delta` allows repeatable stepping.
- Spawn `ui::Canvas(doc)` to build `RectTransform` nodes and `UiBindings`. Binding first uses a supplied target identity, then a supplied path, then a legacy name when neither is available. The game shares `compute_panel_canvas_metrics` and `reflow_panel_doc` and retains its own renderer.

### Native panels and simulation

Enable `ui-presentation` for Bevy UI and add `ui::CanvasPresentationPlugin` after `UnityRuntimePlugin` in an app with Bevy UI and input enabled. The full `presentation` feature includes it through `presentation::PresentationPlugin`. Attach `UiTargetCamera` to the Canvas entity to select a camera or `ui::CanvasViewport(Vec2)` to override its logical size. Resize preserves the bound entities and edited text. Observe `bevy::ui_widgets::Activate` on interactive buttons. Replacing the Canvas rebuilds its imported nodes.

During `UnitySet::Simulate` the runtime evaluates animation, navigation, collisions and effects in that order. The base `animation::Animator::state` owns shared parameters. Each entry in `additional_layers` has its own state and weight. Override layers mix with the underlying pose. Additive layers use each clip's first sample as the reference because the interchange carries no separate reference clip. Root motion composes translation and rotation across loop boundaries.

Write a world-space movement request to `physics::CharacterController::displacement` before simulation. The system consumes it once, updates `grounded` and converts the resolved motion back to local coordinates. Disabled controllers discard requests. `physics::PhysicsWorld` exposes `raycast` and `overlap_sphere` in Bevy world coordinates. Triggers participate in queries and allow movement through them.

### Route search

The optional `nav_mesh` field on a [scene document](../fixtures/reference/navigation.unity.json) contains world-space Unity `vertices` and zero-based `triangles`. Adjacent triangles share an indexed edge. The validator checks indices, degenerate faces and invalid shared edges before scene replacement. Each loaded instance owns its mesh. The runtime reflects X once when building it.

Read `SceneManager.loaded[&id].nav_mesh.as_ref()` for the agent's scene. Use `navigation::NavMesh::calculate_path(start, goal)` to inspect a route or `navigation::NavMeshAgent::set_destination(mesh, start, goal)` to assign it. Both endpoints use Bevy world coordinates on the surface, with a vertical tolerance of 0.001. A* uses distances between triangle centers. The route crosses shared edges in order and retains changes in slope. It can include intermediate points at bends. Failed requests distinguish `StartOffMesh`, `DestinationOffMesh` and `Unreachable` and keep the previous route. The `environment::NavMeshAgent` re-export and manual `waypoints` queue remain available. Speed is in world units per scaled second.

## Inspect supplied scripts

```bash
probe=devx_unity_rust/fixtures/reference/probe.ir.json
canvas=devx_unity_rust/fixtures/reference/canvas.json
"$cli" script-ir --api
"$cli" script-ir "$probe" --panel "$canvas" --view ir
"$cli" script-ir "$probe" --view pseudo-c
"$cli" script-ir "$probe" --view csharp
"$cli" script-ir "$probe" --view rust > "$RUN/Probe.rs"
```

[devx-script-ir](../crates/devx-script-ir/src/lib.rs) links fields, methods, component owners, target objects and API mappings. `Script::neighbors` exposes links with their evidence. The report distinguishes metadata from inferred identifier matches and lists missing bodies. For an authorized workspace, use `--type` and optionally `--asm` to select a recovered type. Generated Rust is marked `UNVERIFIED`. Review placeholder types and implement method bodies before calling them.
