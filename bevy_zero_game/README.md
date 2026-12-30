# bevy_zero_game (Pure Bevy 0.20.1 Rebuild — Phase 6)

Clean-room Pure-Bevy (`0.20.1` + Rust `std`) rebuild of `lite4.0.apk` (`Unity 2021.3.23f1c1`),
combining extracted Unity assets (`glTF`/`.glb`, WAV audio, retained uGUI `.json` panels & sprites,
decoded `.oc` configuration tables) with an authoritative 100-player `std::net` UDP + 2D spatial
`InterestGrid` replication core. Strictly zero third-party gameplay, UI widget, or netcode crates.

## Boot Flow & Phase 6 1:1 Retained uGUI (`AppState`)
- `Boot -> PreloadConfigs -> LauncherSplash` — Retains extracted `LoadingPanel.json` via
  [`BoundUiPanel`](file:///home/andlua/Project/DevX/bevy_zero_game/src/ui/panel_loader.rs)
  (`m_bg`, `m_Animation`, `m_loding_slider -> Fill Area -> Fill`, `txt_version`, `txt_loding_name`,
  `txt_loding_name1`); streams 40k+ localization rows, 16k+ `cfg.ItemCfg.json` entries, and
  Phase 1–5 configs on Bevy `IoTaskPool` (`resolve_assets_root()` works from any CWD).
- `LoginLobby` — Retains APK `LoginPanel.json` (`Last Island of Survival` overseas logo, cleanly
  laid-out right utility `VerticalLayoutGroup`, live server selector strip, agreement checkbox
  `ckb_read` + checkmark `com_set_duihao`, `btn_start`), interactive native `UiTextInput` callsign
  field (`ui/widgets.rs`), scrollable `LoginServerPanel.json` server picker (`serverList.xml` +
  `Localhost 100P UDP Host`), and `LanguagePanel.json` modal (`uk-UA`, `en-US`, 11 languages).
- `MainLobby` — Retains `MainPanel.json`, `EstablishPanel.json`, `BagAndBuildPanel.json`, and
  `SettingPanel.json` atop the 3D turntable hero & outpost showcase stage (`lobby.rs`,
  `ui/main_lobby.rs`, `bgm_loading.wav`):
  - **Main Lobby (`MainPanel`)**: Live currency & avatar header (`RoleMgr` Gold/Diamond/Coupons),
    daily supply claim, `MainBgCfg` theme switcher, bottom dock, and right-drag 3D orbit.
  - **Character (`EstablishPanel`)**: Dedicated off-screen 3D studio `RenderTarget::Image` camera
    (`LobbyHeroPortraitRt`) piped directly into `m_hero_tex` (`RawImage`), live `UiTextInput`
    nickname input, gender toggles, `EstablishRole` presets, 6-part modular outfit/head/hair swaps,
    and `SkinColorCfg` swatches.
  - **Armory & Bag (`BagAndBuildPanel`)**: Scrollable (`UiScrollArea`) firearm & melee catalog joined
    with `cfg.GunCfg.json` + `cfg.CloseWeaponCfg.json` + `cfg.ItemCfg.json` and mounted live to
    `Bip001 R Hand`.
  - **Settings (`SettingPanel`, `SettingMgr`, Input Remapping & A11y)**: Continuous `UiSlider`
    bars for Music & SFX volume, `UiToggle` High-Contrast HUD & Control Hints switches, FPS/Quality
    tiers, language switcher, primary/alternate key and mouse chords, and atomic JSON save. The battle HUD gear or Escape opens the same panel. Sensitivity/ADS and graphics changes apply in play; closing returns to the match. The desktop port does not implement every Unity control (e.g. mobile gyro or voice chat).
- `LoadingScene -> InGame` — `BattleLoadingPanel.json` transition deploying into the streamed
  Phase 3–5 island arena (`ingame.rs`, `world_physics.rs`, `survival.rs`, `ui/ingame_hud.rs`):
  - **Terrain Streaming & Pure-Bevy Collider**: Streams `a-55..d-02` island terrain chunks and bakes
    GLB triangle soup (`37,184` triangles) into an 8m spatial [`TerrainColliderGrid`] shared identically
    by client raycasts, `--headless-server`, and 100-player UDP physics (`WASD`, `Shift` sprint, `Space`
    jump, right-drag orbit camera clamped above ground).
  - **World objects**: prefab bounds only select candidates. Shared, lazily indexed GLB faces determine wall contacts, reachable floors and ray hits, preserving doors and space under decks on both client and server.
  - **Atmosphere**: a Bevy 0.20.1 port of Nilbong's `bevy_atmos` time, sky/cloud and weather modules drives the arena camera, lighting, fog and ocean. The BS clock follows `DayNightSystem`: 07:00 at tick zero, 24 game seconds per real second, night at 21:00–05:00, with daylight transitions at 05/07/19/21. Rain fronts are a deterministic game policy, not recovered Unity weather. Headless servers do not initialize rendering.
  - **Combat, Gathering & Hotbar**: the starting revolver (`1`), iron hammer (`2`), and
    knife (`3`) are owned items. Number keys select owned quickbar slots, not the catalog. The selected item's native icon, preset and `Bip001 R Hand` model stay together; empty slots have no weapon. Middle mouse toggles an installed optic. The native 4×/8× stadia and VSS use distinct, correctly anchored sprites. Shooting/melee works against remote players/bots,
    Phase 4 monsters/Port Boss, trees, ore boulders, and supply crates with tracer beams, multi-particle
    mesh bursts, and weapon/material-matched spatial WAV SFX + ambient `bgm_wenmingchongqi.wav`.
  - **Water, swimming & empty hands**: the ocean and raised native water meshes use `bevy_atmos::water::WaterMaterial`: world-space wave normals, sky reflections, sun glint and rain rings. Sea-level duplicates are hidden; player depth and boat buoyancy still use the map's physical surface. `Space` rises and `C` dives. Swimming holsters ordinary equipment without changing the selected slot. Harpoon `53903` uses bolts `53904`; if the original model is unavailable it has a flat preview made from its own inventory icon, not another rifle. Unarmed melee uses server-side reach, obstruction and cooldown checks. A nearby aimed resource displays its name and remaining HP.
  - **Grid/Socket Building, Auto-Turrets & Upgrades**: `Q` toggles building; number keys select native piece categories. Snapped
    `diji_lv1` (`48m` ray reach + horizon fallback), `qiangbi_lv1`, `tianhuaban_lv1`, `menkuang_lv1`,
    `danshanmen_lv1`, `dijitaijie_lv1`, `gongzuotai_lv1`, and automated `jiqiangpaotai_10001` Turret
    pieces replicated via MTU-bounded (`<1100B`) `WorldOp` / `WorldStateSync` UDP packets with tier
    upgrades (`Lv.1..Lv.4`) and hinged `[E]` door toggle.
  - **AI Enemies, Port War-Mech Boss & Field Loot (`TurretMgr` / `BattleDropMgr`)**: Replicated zombies
    (`monster_xlt_01`), brutes (`boss_gangkoushouling_01_b`), and Port Boss (`boss_gangkoushouling_01` w/
    baked glTF clips) patrolling/aggroing players and targeted automatically by placed turrets; kills &
    airdrops spawn floating crates/drop bags (`wupin_madai_low`, `normalbox`, `seniorbox`) lootable via `[F]`.
  - **Electricity, Generators & Tesla Turrets (`ElectricityMgr` / `[G]` / `[T]`)**: `[G]` cycles
    Fuel Generator (`fadianji`) & Battery Pillar (`xudianchizhu_01`); `[T]` cycles Auto Turret &
    Tesla Turret (`diancipao_01`). Active generators (`sheshi_fadianji_yxz.wav`) fuel local 28m
    grids (`base_power_pct`), empower Tesla arcs (`sheshi_diancipaota_yxz.wav`), and refuel/toggle via `[F]` or crafting.
  - **Ground & Air Vehicles (`[F]` Board)**: Ground vehicles steer through tire contact, coast off ledges,
    and carry their velocity over ramps. Cars need to roll to turn; tanks can pivot on the spot.
    Sharp high-speed corners can roll a jeep; wheels cannot propel an overturned chassis. Boats bank and recover to the local waterline, and helicopters bank in flight and settle on landing. The chase camera follows after a short free-look delay.
    Leaving an airborne vehicle preserves the player's height and momentum. `Shift` boosts;
    Up/Down control helicopter altitude. Tank/helicopter cannons, rockets and MGs use the native
    `cfg.TankCfg`/`cfg.VehicleWeaponCfg`/`cfg.GunCfg`/`cfg.ThrowCfg` rows (damage, cooldown, range),
    spawn tracers from the real `Dummy003` cannon tip / `muzzle`/`muzzle (1)` MG / `gun`/`missile*`
    nodes, and articulate both yaw and pitch (`*_paotai` and `shangxiazhuandong` on every tank skin).
    The boss tank (`boss_pao1` cannon + `boss_pao3`/`boss_pao2` MG pivots), boss helicopter
    (airframe `DoRotate` pitch) and Port War-Mech use the same catalog plus `cfg.PortBossMonsterCfg`
    HP/range/gun rows and native `Rocket`/`Muzzle`/`fire`/`fire1` muzzle markers.
    Local UDP protocol v7 replicates the held item, survival supplies and vehicle motion:
    run the same version of the client and dedicated server.
  - **Persistent Base Saves & Accessible BattlePanel HUD (`[F5]`)**: Atomic `BaseSaveData` snapshots
    (`~/.local/share/bevy_zero_game/bases/<server>/<account hash>.json`), APK `1BattlePanel_*` framing, a player-centered crop of the original map texture,
    weapon/tool slot icons, `Tab` bag, backquote crafting, `8` quick medicine, and a 100-player stress-bot
    toggle, and high-contrast A11y HUD styling. Match supplies live in `BagMgr`; only native depot goods, GS offers and lobby cosmetics enter `StoreMgr`.
- `DevSandbox` (`F12`) — Asset Explorer (`F1` Scene Explorer, `F2` Battle Stage, `F3` Model &
  Anim Studio, `F4` UI Panels viewer).

## Original Map Art

The HUD and tactical map use the same unmodified DevX PNG. `BattleMinimap.InitExBuildingImg` and `BattleMapPanel.onShow` both call `MultiTextureTool.SetMultiTexture` with `MapCfg.smallMapPID`. `MapCfg.texture` is a lobby banner, not map art. The 260-unit radar viewport shows part of the 2048-unit `m_lefttop` at 2× scale. The native map span from `LargeSceneManager.BattleBegin` is `max(mapSize, length)`, centered at `length / 2 - offset` in Unity coordinates.

| Playable world | Native PID / Texture2D | Mounted edition and landmarks |
| --- | --- | --- |
| 1 — Mainland | 836 / `map_map1` | Lite: 42 labels and 38 sprites |
| 2 — Land of Dawn | 837 / `map_map2new` | Full Android: 30 labels and 10 static sprite placements; native span 7200, not Lite's 8000 |
| 3 — Action Base | 290 / `Map_map_jd_yw` | Lite: English labels already on the PNG |
| 4 — Firepower Showdown | 357 / `Map_map_hldj_zw` | Full Android: Chinese labels already on the PNG |
| 5 — Dawn Archipelago | 839 / `map_map5` | Lite: 49 labels and 35 sprites |
| 6 — Beginner Island | No verified texture for the mounted scene | Native ID 6 is the tutorial (PID 602), not a binding for this island |

All five textures are 2048 × 2048. Where labels are separate, `BattleMapPanel._ShowMapIcons` uses `cfg.MapIconCfg` (`type=2`: text; `type=1`: a named sprite from `icon/mapmarks.ab`). Positions are relative to the center of an 8640-unit canvas, with positive Y up. Both views use the active language's position and the native zoom ranges. Radar landmarks scroll with the player and remain registered to the cropped image at the shoreline. Pins and player arrows are separate from these static landmarks. Dawn's 30 original names resolve against the live Lite `cfg.MultiLanguageCfg.oc`; the publisher supplies English text for these locations in its Ukrainian slot. Baked labels are never drawn twice.

From the repository root run `python3 bevy_zero_game/tools/import_map_art.py --download` with the release DevX CLI, `test/lite4.0.apk`, and the exported Lite configs installed. It uses `devx_cli download-cdn` and `devx_cli unpack` to archive Lite `3.18.0.104` and full Android `3.33.0.26` under `test/cdn-2026-12-25/map_art/`. Omit `--download` to reinstall offline. `--cdn-dir DIR` can supply missing bundles from a local distribution with `FileList.txt`. Edition hashes pin the map bindings, configs and sprite atlases; when a required source is missing or mismatched the installer stops rather than substituting another image.

`test/cdn-2026-12-25/map_art/index.json` lists the original 25 map PNGs and 103 sprite PNGs by edition, container path, source bundle and SHA-256. The older annotated mainland (`lite/png/Texture2D/Map_map.png`) and old Dawn (`full/png/Texture2D/Map_map2.png`) are available there for reference, not universal map backgrounds. The mounted Dawn PNG is `full/png/assets/ui/texture/haiwai/map/map_map2new.png`; Firepower is `full/png/Texture2D/Map_map_hldj_zw.png`. `bevy_zero_game/assets/ui/maps/sources.json` records which originals are used in-game. No map is drawn from terrain or recolored.

### 3D Terrain (Independent of Minimap Art)

Land of Dawn uses the 196 original `scene/i-*.ab` chunks; Firepower Showdown uses the 36 original `scene/m-*.ab` chunks. Each Unity mesh retains its own UVs, control mask and tiled terrain layers. The render and collision systems use the same GLBs. The scene-cell index comes from the same full Android distribution as the meshes: the Lite version assigns different chunk names to many Land of Dawn cells.

From the repository root, run `python3 bevy_zero_game/tools/import_native_map_terrain.py /tmp/devx-ground --download` with a built DevX release CLI. It calls `devx_cli download-cdn` against the publisher's full Android CDN (`SC_Android_cpp`, revision `3.33.0.26`), verifies the pinned bundle set, then calls `devx_cli export-bevy`. Omit `--download` to rebuild from a local DevX cache. The SceneInfo placement importer does not generate, recolor or overwrite terrain. The objects of Land of Dawn (map 2) come from the chunk tables of the same CDN, because the Lite CDN lists only tables of an older map: `python3 -B bevy_zero_game/tools/import_dawn_world.py /tmp/devx-dawn --download`.

The terrain material reads each chunk's RGBA layer weights as linear data, with the original glTF sampler on each axis. For example, Dawn `i-081` and Firepower `m-016` use mirrored repeat for UVs in `[-1,0] × [1,2]`; clamping those UVs spreads a single corner of the mask across the ground. Mainland `a-23` actually requests clamp, while `d-03` requests repeat. An external mask gets its own labeled image so loading the PNG first as sRGB cannot change the weights. The tile colors remain separate textures.

To inspect the **live 3D surface** from above, build the release binary and run this from the repository root (requires a graphics session and the installed game assets):

```bash
for id in 1 2 3 4 5 6; do
  BEVY_SMOKE_MAP_ID="$id" BEVY_SMOKE_TERRAIN_OVERVIEW=1 \
    ./bevy_zero_game/target/release/bevy_zero_game --no-audio \
    --capture-smoke "test/terrain_overview/after/map-$id" || break
done
```

`terrain-overview.png` frames the loaded world bounds; `terrain-spawn.png` covers up to 240 m around spawn. The probe waits for the terrain materials to be prepared on the GPU, their visible meshes to have the correct material bindings, and the pipeline queue to drain. Neither image is used by the game as an asset.

## Run & Verify
```bash
# Client (Graphical, works from workspace root or crate dir)
cargo run --manifest-path bevy_zero_game/Cargo.toml --release

# Headless Visual Smoke Capture (Splash, Login, MainLobby, InGame)
cargo run --manifest-path bevy_zero_game/Cargo.toml -- --capture-smoke /tmp/smoke_shots

# Focused GPU capture: exact map, complete on-foot rig, surface idle and moving swim stroke
BEVY_SMOKE_MAP_ID=6 BEVY_SMOKE_WATER_ONLY=1 cargo run --release --manifest-path bevy_zero_game/Cargo.toml -- --no-audio --capture-smoke /tmp/island-water

# Dedicated Headless 100-Player Server (MinimalPlugins + 30Hz FixedUpdate)
cargo run --manifest-path bevy_zero_game/Cargo.toml --release -- --headless-server 0.0.0.0:9211

# Clippy & Tests
cargo clippy --manifest-path bevy_zero_game/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path bevy_zero_game/Cargo.toml
```
