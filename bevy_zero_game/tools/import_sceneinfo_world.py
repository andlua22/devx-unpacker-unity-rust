#!/usr/bin/env python3
"""1-to-1 SceneInfo World Prefab & Monument Placement Compiler for Bevy Zero.

Keeps `<repo>/test/` strictly read-only:
1. Extracts `sceneprefab/*.ab`, `scenetexture/*.ab`, `partinfo_mesh/*.ab`, and `partinfo_material/*.ab`
   from `test/lite4.0.apk` + `test/cdn-2026-12-25/lite/sceneprefab/*.ab` into a temporary workspace and exports all unique
   3D world prefabs referenced across Maps 1, 3, 5, and 6 into `assets/world_prefabs/<stem>.glb`.
2. Post-processes every exported GLB:
   - Deduplicates multi-root scenes so only the Prefab root node remains.
   - Strips secondary LODs, `_col`/`_collider` proxy hulls, and `glow`/`effects` placeholders.
   - Preserves `MASK` alpha cutouts (`tree_*`, `plant_*`, `zhalan` fences), enforces `BLEND` on glass,
     and strips packed `*_me`/`*_m`/`*_ba` masks bound as `emissiveTexture`.
   - Clears any leftover root `translation`, `rotation`, and `scale` so Unity's `SceneObject.AddToScene`
     `(Pos, Angles, Scale)` applies 1-to-1 without double-transforming.
   - Computes exact local mesh AABB `[min_x, min_y, min_z, max_x, max_y, max_z]` for physics & tiering.
3. Compiles all official `sceneinfo/*.oc` chunk placement tables across:
   - Map 1 (`文明大陆`, `scenecell.json` — 241 mainland chunks, excluding isolated `Z-01`)
   - Map 5 (`曙光群岛`, `scenecell_map5.json` — 400 archipelago chunks)
   - Map 3 (`行动基地`, `scenecell_jidi.json` — 64 stronghold chunks)
   - Map 6 (`个人岛屿`, `Z-01.oc` — Personal Island `yingdi_island` camp, tents, dock, reefs & palms)
   into compact binary tables `assets/sceneinfo/map{1,3,5,6}_objects.bin` (`BZSO` v1 format).
"""
from __future__ import annotations

import concurrent.futures
import glob
import json
import math
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CLI = ROOT / "devx_unity_rust/target/release/devx_cli"
APK_PATH = ROOT / "test/lite4.0.apk"
TEST_SCENEPREFAB_DIR = ROOT / "test/cdn-2026-12-25/lite/sceneprefab"
TEST_SCENEINFO_DIR = ROOT / "test/cdn-2026-12-25/lite/sceneinfo"
SCRATCH_SCENEINFO_DIR = Path(
    "/home/andlua/.gemini/antigravity-cli/brain/ba86d988-e389-4470-a435-ed9d7cc39892/scratch/cdn_sceneinfo/sceneinfo"
)

ASSETS_DIR = ROOT / "bevy_zero_game/assets"
WORLD_PREFABS_DIR = ASSETS_DIR / "world_prefabs"
SCENEINFO_OUT_DIR = ASSETS_DIR / "sceneinfo"
PREFAB_META_CACHE = SCENEINFO_OUT_DIR / "prefab_bounds.json"

MAGIC = b"BZSO"
FORMAT_VERSION = 1

GLASS_TOKENS = ("boli", "glass", "chuang")
FOLIAGE_OR_CUTOUT_TOKENS = (
    "tree",
    "plant",
    "yezi",
    "leaf",
    "leaves",
    "zhalan",
    "tiesiwang",
    "rail",
    "fence",
    "wang",
    "grass",
    "teng",
)
CONTAINER_BLACKLIST = {"lod", "effects", "ef", "ef (1)"}

# Skip sub-meter ground bush clutter (`plant_guanmu_*`, `plant_shuicao_*` — 110k tiny 2-quad shrubs)
# while keeping 100% of buildings, monuments, roads, bridges, props, boulders, reefs, cacti, and trees!
SKIP_PREFAB_PREFIXES = ("plant_guanmu_", "plant_shuicao_")

# Closest fallback aliases for the 3 component_* stems stored under `partinfo_mesh` / `project_*`.
PREFAB_ALIASES = {
    "component_huojia_01": "project_huojia_01",
    "component_lajitong_01": "project_lajitong_01",
    "component_anxiaomiaoshoubancheng_01": "project_tiehuojia_01",
}

# Streaming tiers:
#   0 = Landmark / Monument Shell / Large Building / Bridge / Runway / Pier (stream <= 750m)
#   1 = Medium Building / Road / Industrial Prop / Vehicle Wreck / Rock / Cliff (stream <= 380m)
#   2 = Biome Tree / Cactus (stream <= 260m)
#   3 = Interior Furniture (`wujian`) & Small Detail Prop (stream <= 95m)
FLAG_SOLID_WALL = 1 << 0
FLAG_WALKABLE_DECK = 1 << 1

DECK_KEYWORDS = (
    "matou",
    "paodao",
    "dimian",
    "qiao",
    "pingtai",
    "antai",
    "louti",
    "xiepo",
    "taijie",
    "diji",
    "banfang",
    "jizhuangxiang",
    "container",
    "huochexiang",
    "tingjiping",
)

NON_SOLID_KEYWORDS = (
    "tree_",
    "plant_",
    "grass_",
    "dibiaoxian",
    "lajitong",
    "lajidui",
    "jiushengquan",
    "ludeng",
    "luodideng",
    "deng_",
    "xinxiping",
    "yindaopai",
    "lupai",
    "biaozhipai",
    "guanggaopai",
    "qizi",
    "zhangpeng_biao",
    "chuanglian",
    "boli",
    "tiesiwang",
)


def mat_mul(a: list[list[float]], b: list[list[float]]) -> list[list[float]]:
    return [[sum(a[i][k] * b[k][j] for k in range(4)) for j in range(4)] for i in range(4)]


def trs_matrix(t: list[float], r: list[float], s: list[float]) -> list[list[float]]:
    x, y, z, w = r
    xx, yy, zz = x * x, y * y, z * z
    xy, xz, yz = x * y, x * z, y * z
    wx, wy, wz = w * x, w * y, w * z
    return [
        [(1 - 2 * (yy + zz)) * s[0], (2 * (xy - wz)) * s[1], (2 * (xz + wy)) * s[2], t[0]],
        [(2 * (xy + wz)) * s[0], (1 - 2 * (xx + zz)) * s[1], (2 * (yz - wx)) * s[2], t[1]],
        [(2 * (xz - wy)) * s[0], (2 * (yz + wx)) * s[1], (1 - 2 * (xx + yy)) * s[2], t[2]],
        [0.0, 0.0, 0.0, 1.0],
    ]


def xform_pt(m: list[list[float]], v: tuple[float, float, float]) -> tuple[float, float, float]:
    return (
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2] + m[0][3],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2] + m[1][3],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2] + m[2][3],
    )


def unity_euler_to_bevy_quat(ax_deg: float, ay_deg: float, az_deg: float) -> tuple[float, float, float, float]:
    """Converts Unity LH `Transform.eulerAngles` (intrinsic Z-X-Y -> extrinsic Y*X*Z) to Bevy RH Quat."""
    rx = math.radians(ax_deg) * 0.5
    ry = math.radians(ay_deg) * 0.5
    rz = math.radians(az_deg) * 0.5
    cx, sx = math.cos(rx), math.sin(rx)
    cy, sy = math.cos(ry), math.sin(ry)
    cz, sz = math.cos(rz), math.sin(rz)
    # q_lh = q_y * q_x * q_z
    qx1 = cy * sx
    qy1 = sy * cx
    qz1 = -sy * sx
    qw1 = cy * cx
    qx = qx1 * cz + qy1 * sz
    qy = -qx1 * sz + qy1 * cz
    qz = qw1 * sz + qz1 * cz
    qw = qw1 * cz - qz1 * sz
    # Mirror X (LH -> RH): (qx, -qy, -qz, qw)
    n = math.sqrt(qx * qx + qy * qy + qz * qz + qw * qw)
    if n < 1e-8:
        return (0.0, 0.0, 0.0, 1.0)
    return (qx / n, -qy / n, -qz / n, qw / n)


def quat_rotate_vec3(q: tuple[float, float, float, float], v: tuple[float, float, float]) -> tuple[float, float, float]:
    x, y, z, w = q
    vx, vy, vz = v
    tx = 2.0 * (y * vz - z * vy)
    ty = 2.0 * (z * vx - x * vz)
    tz = 2.0 * (x * vy - y * vx)
    return (
        vx + w * tx + (y * tz - z * ty),
        vy + w * ty + (z * tx - x * tz),
        vz + w * tz + (x * ty - y * tx),
    )


def build_oc_lookup() -> dict[str, Path]:
    oc_map: dict[str, Path] = {}
    for d in (SCRATCH_SCENEINFO_DIR, TEST_SCENEINFO_DIR):
        if not d.is_dir():
            continue
        for p in sorted(d.glob("*.oc")):
            stem = p.stem.lower()
            if stem not in oc_map:
                oc_map[stem] = p
    return oc_map


def parse_oc_file(path: Path, *, has_stealth_list: bool = True) -> list[tuple[str, str, tuple[float, float, float], tuple[float, float, float], tuple[float, float, float]]]:
    """Parses a binary `gs.battle.scmsg.SceneInfo` `.oc` chunk into `(role, prefab_stem, pos_lh, scale_lh, angles_lh)`."""
    d = path.read_bytes()
    if len(d) < 20:
        return []
    o = 1

    def i32() -> int:
        nonlocal o
        v = struct.unpack_from("<i", d, o)[0]
        o += 4
        return v

    def s() -> str:
        nonlocal o
        n = i32()
        v = d[o : o + n].decode("utf-8", "replace")
        o += n
        return v

    prefabs = [s().strip().lower() for _ in range(i32())]
    items: list[
        tuple[str, str, tuple[float, float, float], tuple[float, float, float], tuple[float, float, float]]
    ] = []

    cell_cnt = i32()
    for _ in range(cell_cnt):
        o += 8  # terrainX, terrainY
        cp = [s().strip().lower() for _ in range(i32())]
        g_cnt = i32()
        o += g_cnt * 40  # skip grassList

        t_cnt = i32()
        for _ in range(t_cnt):
            pos = struct.unpack_from("<3f", d, o)
            scl = struct.unpack_from("<3f", d, o + 12)
            ang = struct.unpack_from("<3f", d, o + 24)
            pidx = struct.unpack_from("<h", d, o + 36)[0]
            o += 43
            if 0 <= pidx < len(cp):
                nm = cp[pidx]
                if nm and not nm.startswith(SKIP_PREFAB_PREFIXES):
                    # Match Unity TreeObject.CopyByInstance: trees keep upright X=0, Z=0
                    items.append(("tree", nm, pos, scl, (0.0, ang[1], 0.0)))

        if has_stealth_list:
            sg_cnt = i32()
            o += sg_cnt * 42

        th_cnt = i32()
        for _ in range(th_cnt):
            pos = struct.unpack_from("<3f", d, o)
            scl = struct.unpack_from("<3f", d, o + 12)
            ang = struct.unpack_from("<3f", d, o + 24)
            pidx = struct.unpack_from("<h", d, o + 36)[0]
            o += 38
            if 0 <= pidx < len(cp):
                nm = cp[pidx]
                if nm and not nm.startswith(SKIP_PREFAB_PREFIXES):
                    items.append(("thing", nm, pos, scl, ang))

    big_cnt = i32()
    for _ in range(big_cnt):
        pos = struct.unpack_from("<3f", d, o)
        scl = struct.unpack_from("<3f", d, o + 12)
        ang = struct.unpack_from("<3f", d, o + 24)
        pidx = struct.unpack_from("<h", d, o + 36)[0]
        o += 38
        if 0 <= pidx < len(prefabs):
            nm = prefabs[pidx]
            if nm and not nm.startswith(SKIP_PREFAB_PREFIXES):
                items.append(("big", nm, pos, scl, ang))

    occ_cnt = i32()
    for _ in range(occ_cnt):
        o += 60  # OcclusionGroup header
        for role in ("waike", "kuangjia", "wujian"):
            icnt = i32()
            for _ in range(icnt):
                pos = struct.unpack_from("<3f", d, o)
                scl = struct.unpack_from("<3f", d, o + 12)
                ang = struct.unpack_from("<3f", d, o + 24)
                pidx = struct.unpack_from("<h", d, o + 36)[0]
                o += 38 + 1 + 16 + 4
                uv_cnt = i32()
                o += uv_cnt * 2
                if 0 <= pidx < len(prefabs):
                    nm = prefabs[pidx]
                    if nm and not nm.startswith(SKIP_PREFAB_PREFIXES):
                        items.append((role, nm, pos, scl, ang))

    if o != len(d):
        raise RuntimeError(f"SceneInfo byte mismatch in {path}: offset {o} != {len(d)}")
    return items


def collect_map_chunks() -> dict[int, list[str]]:
    def chunks_from_scenecell(filename: str, exclude: set[str] | None = None) -> list[str]:
        excl = exclude or set()
        data = json.loads((ASSETS_DIR / "config" / filename).read_text())
        return sorted(
            {
                s.strip().lower()
                for c in data.get("cells", [])
                for s in c.get("smallSceneList", [])
                if s.strip().lower() not in excl
            }
        )

    return {
        # Map 1 excludes Z-01 because Z-01 is the isolated Personal Island scene at (3383, 1013)!
        1: chunks_from_scenecell("scenecell.json", exclude={"z-01"}),
        5: chunks_from_scenecell("scenecell_map5.json"),
        3: chunks_from_scenecell("scenecell_jidi.json", exclude={"e-7_01"}),
        6: ["z-01"],
    }


def is_proxy_or_vfx_mesh_node(name: str, ancestors: list[str], sibling_meshes: set[str]) -> bool:
    low = name.lower().strip()
    if any(a.lower().strip() in CONTAINER_BLACKLIST for a in ancestors):
        return True
    if low.endswith(("_lod", "_lod1", "_lod2", "_texiao", "_col", "_collider")):
        return True
    if low.endswith("_low"):
        base = low[:-4]
        if base in sibling_meshes or any(a.lower().strip() == "lod" for a in ancestors):
            return True
    if "glow" in low or low == "shansuo":
        return True
    return False


def postprocess_prefab_glb(path: Path, stem: str) -> list[float] | None:
    """Cleans up a prefab GLB, strips root TRS, enables doubleSided onmeshes/foliage, and returns local AABB."""
    raw = path.read_bytes()
    if len(raw) < 28:
        return None
    json_len, _ = struct.unpack("<II", raw[12:20])
    doc = json.loads(raw[20 : 20 + json_len])
    rest = raw[20 + json_len :]
    bin_data = rest[8:]

    nodes = doc.get("nodes", [])
    if not nodes or not doc.get("meshes"):
        return None

    # 1. Deduplicate multi-root scenes (keep richest Prefab hierarchy root) AND clear root TRS!
    for scene in doc.get("scenes", []):
        roots = scene.get("nodes", [])
        if not roots:
            continue
        if len(roots) > 1:
            def count_desc(idx: int) -> int:
                return 1 + sum(count_desc(c) for c in nodes[idx].get("children", []))

            best_root = max(roots, key=count_desc)
            scene["nodes"] = [best_root]
            roots = [best_root]
        for r in roots:
            nodes[r].pop("translation", None)
            nodes[r].pop("rotation", None)
            nodes[r].pop("scale", None)

    # 2. Strip proxy collider/LOD/glow helper meshes
    def walk_strip(idx: int, ancestors: list[str], sibling_meshes: set[str]) -> None:
        node = nodes[idx]
        nm = node.get("name") or ""
        if "mesh" in node and is_proxy_or_vfx_mesh_node(nm, ancestors, sibling_meshes):
            node.pop("mesh", None)
            node.pop("skin", None)
        children = node.get("children", [])
        child_meshes = {(nodes[c].get("name") or "").lower().strip() for c in children if "mesh" in nodes[c]}
        for c in children:
            walk_strip(c, ancestors + [nm], child_meshes)

    roots = doc.get("scenes", [{}])[0].get("nodes", [])
    for r in roots:
        walk_strip(r, [], set())

    # 3. Clean PBR materials (preserve MASK cutouts on trees/fences, fix emissive mask textures, doubleSided)
    images = doc.get("images", [])
    textures = doc.get("textures", [])
    stem_low = stem.lower()
    is_foliage_prefab = stem_low.startswith(("tree_", "plant_", "green"))

    for mat in doc.get("materials", []):
        if mat.get("extras", {}).get("devx_surface_shader"):
            continue
        mname = (mat.get("name") or "").lower()
        is_glass = any(t in mname for t in GLASS_TOKENS) and not is_foliage_prefab
        is_cutout = is_foliage_prefab or any(t in mname for t in FOLIAGE_OR_CUTOUT_TOKENS)

        et = mat.get("emissiveTexture")
        if et is not None:
            tex_idx = et.get("index")
            img_name = ""
            if isinstance(tex_idx, int) and 0 <= tex_idx < len(textures):
                src_idx = textures[tex_idx].get("source")
                if isinstance(src_idx, int) and 0 <= src_idx < len(images):
                    img_name = (images[src_idx].get("name") or "").lower()
            if img_name.endswith(("_me", "_m", "_ba")) or is_foliage_prefab:
                mat.pop("emissiveTexture", None)
                mat["emissiveFactor"] = [0.0, 0.0, 0.0]

        alpha_mode = mat.get("alphaMode", "OPAQUE")
        if is_glass:
            mat["alphaMode"] = "BLEND"
            mat.pop("alphaCutoff", None)
            mat["doubleSided"] = True
        elif alpha_mode == "MASK":
            # Keep crisp alpha cutout and enable doubleSided so tree canopies & chain-link fences render from both sides!
            mat["doubleSided"] = True
            cutoff = float(mat.get("alphaCutoff", 0.5))
            mat["alphaCutoff"] = max(0.15, min(0.55, cutoff))
        elif alpha_mode == "BLEND":
            if is_cutout:
                mat["alphaMode"] = "MASK"
                mat["alphaCutoff"] = 0.38
                mat["doubleSided"] = True
            else:
                mat["alphaMode"] = "OPAQUE"
                mat.pop("alphaCutoff", None)

        # Also enable doubleSided on pipes/modular trims that may be mirrored with negative scale in .oc
        if "guandao" in stem_low or is_foliage_prefab:
            mat["doubleSided"] = True

    # 4. Measure local AABB with stripped root TRS
    accs = doc.get("accessors", [])
    bvs = doc.get("bufferViews", [])

    def get_pos_minmax(idx: int) -> list[tuple[float, float, float]]:
        a = accs[idx]
        if "min" in a and "max" in a and len(a["min"]) == 3 and len(a["max"]) == 3:
            mn, mx = a["min"], a["max"]
            return [
                (mn[0], mn[1], mn[2]),
                (mn[0], mn[1], mx[2]),
                (mn[0], mx[1], mn[2]),
                (mn[0], mx[1], mx[2]),
                (mx[0], mn[1], mn[2]),
                (mx[0], mn[1], mx[2]),
                (mx[0], mx[1], mn[2]),
                (mx[0], mx[1], mx[2]),
            ]
        bv = bvs[a["bufferView"]]
        off = bv.get("byteOffset", 0) + a.get("byteOffset", 0)
        st = bv.get("byteStride") or 12
        return [struct.unpack_from("<fff", bin_data, off + i * st) for i in range(a["count"])]

    min_x = min_y = min_z = 1e9
    max_x = max_y = max_z = -1e9
    has_verts = False

    def walk_bounds(idx: int, pm: list[list[float]]) -> None:
        nonlocal min_x, min_y, min_z, max_x, max_y, max_z, has_verts
        node = nodes[idx]
        m = mat_mul(
            pm,
            trs_matrix(
                node.get("translation", [0.0, 0.0, 0.0]),
                node.get("rotation", [0.0, 0.0, 0.0, 1.0]),
                node.get("scale", [1.0, 1.0, 1.0]),
            ),
        )
        if "mesh" in node:
            for prim in doc["meshes"][node["mesh"]].get("primitives", []):
                p_idx = prim.get("attributes", {}).get("POSITION")
                if p_idx is not None:
                    for v in get_pos_minmax(p_idx):
                        wx, wy, wz = xform_pt(m, v)
                        has_verts = True
                        if wx < min_x:
                            min_x = wx
                        if wy < min_y:
                            min_y = wy
                        if wz < min_z:
                            min_z = wz
                        if wx > max_x:
                            max_x = wx
                        if wy > max_y:
                            max_y = wy
                        if wz > max_z:
                            max_z = wz
        for c in node.get("children", []):
            walk_bounds(c, m)

    ident = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
    for r in roots:
        walk_bounds(r, ident)

    if not has_verts:
        return None

    body = json.dumps(doc, separators=(",", ":")).encode()
    body += b" " * (-len(body) % 4)
    total = 12 + 8 + len(body) + len(rest)
    path.write_bytes(
        raw[:8]
        + struct.pack("<I", total)
        + struct.pack("<II", len(body), 0x4E4F534A)
        + body
        + rest
    )
    return [
        round(min_x, 4),
        round(min_y, 4),
        round(min_z, 4),
        round(max_x, 4),
        round(max_y, 4),
        round(max_z, 4),
    ]


def _export_one_worker(args: tuple[str, str, str, str]) -> tuple[str, list[float] | None, str]:
    cli_str, ws_str, out_str, stem = args
    out_path = Path(out_str)
    staged = out_path.with_suffix(".pending.glb")
    max_tex = "512" if stem.startswith(("building", "buliding", "buding", "buiding", "yingdi", "jichang")) else "256"
    res = subprocess.run(
        [
            cli_str,
            "export-glb",
            ws_str,
            str(staged),
            "--profile",
            str(Path(__file__).with_name("pipeline.yaml")),
            "--bundle-filter",
            f"sceneprefab/{stem}.ab",
            "--with-deps",
            "--skip-secondary-lods",
            "--max-tex",
            max_tex,
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
    )
    if res.returncode != 0 or not staged.is_file():
        return (stem, None, res.stderr.strip()[-180:])
    bounds = postprocess_prefab_glb(staged, stem)
    if bounds is None:
        staged.unlink(missing_ok=True)
        return (stem, None, "empty mesh after postprocess")
    staged.replace(out_path)
    return (stem, bounds, "")


def export_all_needed_prefabs(needed_stems: set[str], *, refresh: bool = False) -> dict[str, list[float]]:
    WORLD_PREFABS_DIR.mkdir(parents=True, exist_ok=True)
    SCENEINFO_OUT_DIR.mkdir(parents=True, exist_ok=True)

    bounds_map: dict[str, list[float]] = {}
    if PREFAB_META_CACHE.is_file():
        try:
            cached = json.loads(PREFAB_META_CACHE.read_text())
            for k, v in cached.items():
                if (WORLD_PREFABS_DIR / f"{k}.glb").is_file() and isinstance(v, list) and len(v) == 6:
                    bounds_map[k] = [float(x) for x in v]
        except Exception:
            bounds_map = {}

    # Recover any already-exported GLBs on disk without re-running `devx_cli`!
    recovered = 0
    for stem in sorted(needed_stems):
        if stem in bounds_map:
            continue
        existing_glb = WORLD_PREFABS_DIR / f"{stem}.glb"
        if existing_glb.is_file():
            try:
                b = postprocess_prefab_glb(existing_glb, stem)
            except Exception:
                b = None
            if b is not None:
                bounds_map[stem] = b
                recovered += 1
            else:
                existing_glb.unlink(missing_ok=True)
    if recovered:
        print(f"Recovered {recovered} already-exported world_prefabs/*.glb from disk ({len(bounds_map)} ready).")
        PREFAB_META_CACHE.write_text(json.dumps(bounds_map, indent=2, sort_keys=True))

    to_export = sorted(s for s in needed_stems if refresh or s not in bounds_map)
    if not to_export:
        print(f"All {len(bounds_map)} world_prefabs/*.glb already exported and cached.")
        return bounds_map

    print(f"Extracting temporary AssetBundle workspace for {len(to_export)} prefabs...")
    t0 = time.time()
    # Extract to disk (Artifact scratch dir) rather than `/tmp` tmpfs so 0 MB of RAM is consumed!
    disk_tmp_parent = SCENEINFO_OUT_DIR / ".tmp_ws"
    disk_tmp_parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="ws_", dir=str(disk_tmp_parent)) as ws_tmp:
        ws_dir = Path(ws_tmp)
        avail_stems: set[str] = set()
        with zipfile.ZipFile(APK_PATH, "r") as zf:
            for entry in zf.namelist():
                if not entry.endswith(".ab"):
                    continue
                if entry.startswith(
                    (
                        "assets/sceneprefab/",
                        "assets/scenetexture/",
                        "assets/partinfo_mesh/",
                        "assets/partinfo_material/",
                        "assets/shader/",
                    )
                ):
                    rel = entry[len("assets/") :]
                    rel_low = os.path.join(os.path.dirname(rel), os.path.basename(rel).lower())
                    dst = ws_dir / rel_low
                    dst.parent.mkdir(parents=True, exist_ok=True)
                    dst.write_bytes(zf.read(entry))
                    if rel_low.startswith("sceneprefab/"):
                        avail_stems.add(Path(rel_low).stem)

        if TEST_SCENEPREFAB_DIR.is_dir():
            sp_dst = ws_dir / "sceneprefab"
            sp_dst.mkdir(parents=True, exist_ok=True)
            for ab in TEST_SCENEPREFAB_DIR.glob("*.ab"):
                dst = sp_dst / ab.name.lower()
                shutil.copy2(ab, dst)
                avail_stems.add(dst.stem)

        tasks = []
        skipped_missing = []
        for stem in to_export:
            if stem not in avail_stems:
                skipped_missing.append(stem)
                continue
            out_file = WORLD_PREFABS_DIR / f"{stem}.glb"
            tasks.append((str(CLI), str(ws_dir), str(out_file), stem))

        print(
            f"Workspace ready in {time.time() - t0:.1f}s ({len(tasks)} prefabs queued, "
            f"{len(skipped_missing)} unavailable: {skipped_missing[:8]})"
        )

        # Cap workers at 4 so peak RSS stays < 1.5 GB (protecting 16 GB host RAM!)
        workers = 4
        done = 0
        failed = []
        t1 = time.time()
        with concurrent.futures.ProcessPoolExecutor(max_workers=workers) as pool:
            for stem, bounds, err in pool.map(_export_one_worker, tasks, chunksize=2):
                done += 1
                if bounds is not None:
                    bounds_map[stem] = bounds
                else:
                    failed.append((stem, err))
                if done % 25 == 0 or done == len(tasks):
                    PREFAB_META_CACHE.write_text(json.dumps(bounds_map, indent=2, sort_keys=True))
                    print(
                        f"  exported {done}/{len(tasks)} prefabs ({len(bounds_map)} ok, "
                        f"{len(failed)} empty/skipped, {time.time() - t1:.1f}s)",
                        flush=True,
                    )

        if failed:
            print(f"Note: {len(failed)} prefabs had no renderable mesh (e.g. VFX/collider-only): {[f[0] for f in failed[:12]]}")
        if refresh and (failed or skipped_missing):
            raise RuntimeError(f"Prefab refresh incomplete: {failed}, missing: {skipped_missing}")

    shutil.rmtree(disk_tmp_parent, ignore_errors=True)
    PREFAB_META_CACHE.write_text(json.dumps(bounds_map, indent=2, sort_keys=True))
    return bounds_map


def classify_instance(
    role: str,
    stem: str,
    world_size: tuple[float, float, float],
) -> tuple[int, int]:
    """Returns `(tier, flags)` for an instance given its `.oc` role, stem, and world AABB dimensions."""
    sx, sy, sz = world_size
    horiz = max(sx, sz)
    max_dim = max(sx, sy, sz)

    is_tree = role == "tree" or stem.startswith(("tree_", "plant_xianrenzhang_"))
    is_building = stem.startswith(("building", "buliding", "buding", "buiding", "yingdi", "jichang", "rongdong"))
    is_rock = stem.startswith(("rock_", "stone_", "sg_", "green rock"))

    if is_tree:
        tier = 2
    elif role in ("big", "waike", "kuangjia"):
        tier = 0 if max_dim >= 4.0 or is_building else 1
    elif role == "wujian":
        tier = 1 if max_dim >= 4.5 else 3
    else:
        # role == "thing"
        if (is_building and max_dim >= 5.5) or max_dim >= 14.0:
            tier = 0
        elif max_dim >= 1.75 or is_building or is_rock:
            tier = 1
        else:
            tier = 3

    flags = 0
    if not is_tree and not any(tok in stem for tok in NON_SOLID_KEYWORDS):
        is_deck_name = any(tok in stem for tok in DECK_KEYWORDS)
        if is_deck_name and horiz >= 2.2:
            flags |= FLAG_WALKABLE_DECK
            if sy >= 1.1:
                flags |= FLAG_SOLID_WALL
        elif is_building and horiz >= 2.2 and sy >= 1.2:
            flags |= FLAG_SOLID_WALL
            # Flat roofs, platforms, and concrete bases up to 18m high can also be stood upon
            if sy <= 8.5 or horiz >= 6.0:
                flags |= FLAG_WALKABLE_DECK
        elif is_rock and horiz >= 2.0 and sy >= 1.1:
            flags |= FLAG_SOLID_WALL
            if sy <= 6.0 and horiz >= 2.8:
                flags |= FLAG_WALKABLE_DECK
        elif stem.startswith(("project_", "poject_", "gaosuluzhang")) and horiz >= 1.8 and sy >= 1.0:
            flags |= FLAG_SOLID_WALL
            if sy <= 4.2 and min(sx, sz) >= 1.4:
                flags |= FLAG_WALKABLE_DECK

    return tier, flags


def world_aabb_of_local_bounds(
    local_bounds: list[float],
    pos_rh: tuple[float, float, float],
    quat_rh: tuple[float, float, float, float],
    scale_rh: tuple[float, float, float],
) -> tuple[float, float, float, float, float, float]:
    lx0, ly0, lz0, lx1, ly1, lz1 = local_bounds
    sx, sy, sz = scale_rh
    px, py, pz = pos_rh
    wx_min = wy_min = wz_min = 1e9
    wx_max = wy_max = wz_max = -1e9
    for cx in (lx0 * sx, lx1 * sx):
        for cy in (ly0 * sy, ly1 * sy):
            for cz in (lz0 * sz, lz1 * sz):
                rx, ry, rz = quat_rotate_vec3(quat_rh, (cx, cy, cz))
                wx, wy, wz = px + rx, py + ry, pz + rz
                if wx < wx_min:
                    wx_min = wx
                if wy < wy_min:
                    wy_min = wy
                if wz < wz_min:
                    wz_min = wz
                if wx > wx_max:
                    wx_max = wx
                if wy > wy_max:
                    wy_max = wy
                if wz > wz_max:
                    wz_max = wz
    return (wx_min, wy_min, wz_min, wx_max, wy_max, wz_max)


def write_map_binary(
    map_id: int,
    raw_items: list[tuple[str, str, tuple[float, float, float], tuple[float, float, float], tuple[float, float, float]]],
    bounds_map: dict[str, list[float]],
) -> None:
    """Writes `assets/sceneinfo/map{map_id}_objects.bin` (`BZSO` v1):

    Header (20 bytes):
      magic: [u8; 4] = b"BZSO"
      version: u32 = 1
      map_id: i32
      prefab_count: u32
      instance_count: u32

    Prefab Table (`prefab_count` entries):
      stem_len: u16
      stem_utf8: [u8; stem_len]
      local_aabb: [f32; 6] (min_x, min_y, min_z, max_x, max_y, max_z)

    Instance Table (`instance_count` entries, 44 bytes each, little-endian):
      pos_rh: [f32; 3]      (12B)
      quat_rh: [f32; 4]     (16B)
      scale_rh: [f32; 3]    (12B)
      prefab_idx: u16       (2B)
      tier: u8              (1B)
      flags: u8             (1B)
    """
    dedup_seen: set[tuple[str, int, int, int]] = set()
    used_prefabs: dict[str, int] = {}
    prefab_list: list[str] = []
    packed_instances: list[bytes] = []

    # Per-100m cell tree counter so ultra-dense backwoods cells (>64 trees/ha) cap gracefully
    tree_cell_counts: dict[tuple[int, int], int] = {}
    tier_counts = [0, 0, 0, 0]
    solid_count = 0
    deck_count = 0

    for role, orig_stem, pos_lh, scl_lh, ang_lh in raw_items:
        stem = PREFAB_ALIASES.get(orig_stem, orig_stem)
        local_bounds = bounds_map.get(stem)
        if local_bounds is None:
            continue

        pos_rh = (-pos_lh[0], pos_lh[1], pos_lh[2])
        # Deduplicate exact overlapping exports across neighboring chunk .oc files (within 5cm)
        dkey = (stem, int(round(pos_rh[0] * 20.0)), int(round(pos_rh[1] * 20.0)), int(round(pos_rh[2] * 20.0)))
        if dkey in dedup_seen:
            continue
        dedup_seen.add(dkey)

        if role == "tree" or stem.startswith("tree_"):
            cell_key = (int(math.floor(pos_rh[0] / 100.0)), int(math.floor(pos_rh[2] / 100.0)))
            c = tree_cell_counts.get(cell_key, 0)
            if c >= 64:
                continue
            tree_cell_counts[cell_key] = c + 1

        quat_rh = unity_euler_to_bevy_quat(ang_lh[0], ang_lh[1], ang_lh[2])
        scale_rh = (scl_lh[0], scl_lh[1], scl_lh[2])
        if min(abs(scale_rh[0]), abs(scale_rh[1]), abs(scale_rh[2])) < 1e-3:
            continue

        wx0, wy0, wz0, wx1, wy1, wz1 = world_aabb_of_local_bounds(local_bounds, pos_rh, quat_rh, scale_rh)
        world_size = (wx1 - wx0, wy1 - wy0, wz1 - wz0)
        tier, flags = classify_instance(role, stem, world_size)

        pidx = used_prefabs.get(stem)
        if pidx is None:
            pidx = len(prefab_list)
            used_prefabs[stem] = pidx
            prefab_list.append(stem)

        tier_counts[tier] += 1
        if flags & FLAG_SOLID_WALL:
            solid_count += 1
        if flags & FLAG_WALKABLE_DECK:
            deck_count += 1

        packed_instances.append(
            struct.pack(
                "<3f4f3fHBB",
                pos_rh[0],
                pos_rh[1],
                pos_rh[2],
                quat_rh[0],
                quat_rh[1],
                quat_rh[2],
                quat_rh[3],
                scale_rh[0],
                scale_rh[1],
                scale_rh[2],
                pidx,
                tier,
                flags,
            )
        )

    out_path = SCENEINFO_OUT_DIR / f"map{map_id}_objects.bin"
    buf = bytearray()
    buf.extend(struct.pack("<4sIiII", MAGIC, FORMAT_VERSION, map_id, len(prefab_list), len(packed_instances)))
    for stem in prefab_list:
        sb = stem.encode("utf-8")
        lb = bounds_map[stem]
        buf.extend(struct.pack("<H", len(sb)))
        buf.extend(sb)
        buf.extend(struct.pack("<6f", lb[0], lb[1], lb[2], lb[3], lb[4], lb[5]))
    for inst in packed_instances:
        buf.extend(inst)

    out_path.write_bytes(buf)
    print(
        f"Compiled map{map_id}_objects.bin ({len(buf) / 1024:.1f} KB): "
        f"{len(packed_instances)} instances across {len(prefab_list)} unique prefabs | "
        f"T0(landmarks)={tier_counts[0]}, T1(props/rocks)={tier_counts[1]}, "
        f"T2(trees)={tier_counts[2]}, T3(interiors)={tier_counts[3]} | "
        f"solid_walls={solid_count}, walkable_decks={deck_count}"
    )


def main() -> None:
    if not CLI.is_file():
        print(f"ERROR: missing {CLI}", file=sys.stderr)
        sys.exit(1)
    if not APK_PATH.is_file():
        print(f"ERROR: missing {APK_PATH}", file=sys.stderr)
        sys.exit(1)

    if sys.argv[1:] == ["--refresh-materials"]:
        export_all_needed_prefabs({path.stem for path in WORLD_PREFABS_DIR.glob("*.glb") if not path.name.endswith(".pending.glb")}, refresh=True)
        return

    oc_lookup = build_oc_lookup()
    map_chunks = collect_map_chunks()

    per_map_items: dict[int, list] = {}
    needed_stems: set[str] = set()

    for map_id, chunks in map_chunks.items():
        items = []
        found_oc = 0
        for ch in chunks:
            p = oc_lookup.get(ch)
            if p is None:
                continue
            found_oc += 1
            ch_items = parse_oc_file(p)
            for _, orig_stem, _, _, _ in ch_items:
                needed_stems.add(PREFAB_ALIASES.get(orig_stem, orig_stem))
            items.extend(ch_items)
        per_map_items[map_id] = items
        print(f"Map {map_id}: parsed {found_oc}/{len(chunks)} .oc chunks -> {len(items)} raw placements")

    print(f"Total unique world prefabs required across all 4 maps: {len(needed_stems)}")
    bounds_map = export_all_needed_prefabs(needed_stems)

    for map_id in (1, 5, 3, 6):
        write_map_binary(map_id, per_map_items[map_id], bounds_map)


if __name__ == "__main__":
    main()
