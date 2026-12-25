#!/usr/bin/env python3
"""Imports official CDN vehicle bundles (downloaded into `<repo>/test/cdn-2026-12-25/lite/model`) as game GLBs.

Runs `devx_cli export-glb` (`--skip-secondary-lods --zero-root --max-tex 1024`), then cleans up
Unity AssetBundle artifacts in the GLB JSON:
1. Deduplicates multi-root scenes when an `.ab` packs both the Prefab hierarchy and the raw FBX
   asset side by side (keeping the richest Prefab root).
2. Strips overlapping `_lod` / `_low` proxy meshes and un-animated additive VFX helper meshes
   (`effects`, `EF`, `*_glow*`, `*_texiao`) without altering node indices (preserving skin joints).
3. Cleans up Unity custom mobile shader materials:
   - Removes packed `*_me` / `*_m` (Metallic/Smoothness) maps mistakenly bound as RGB
     `emissiveTexture` (preventing neon red/green tinting on glass, tires, and armor).
   - Sets `boli` / `glass` windshield materials to translucent `BLEND`.
   - Patches non-glass `BLEND` paint materials to `OPAQUE` to prevent inside-out depth sorting.

Usage: tools/import_cdn_vehicles.py [stem ...]
"""
import json
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CLI = ROOT / "devx_unity_rust/target/release/devx_cli"
SRC = ROOT / "test/cdn-2026-12-25/lite/model"
DST = ROOT / "bevy_zero_game/assets/models"

DEFAULT_STEMS = [
    # Cars, SUVs & 6x6 Rocket Truck
    "hanma",
    "car_jiaoche_1",
    "car_lianfahuojianche_01",
    "car_huracanpaoche_01_haiwai",
    "car_huracanpaoche_02",
    "car_huracanpaoche_03_haiwai",
    "car_xingkongpaoche_1",
    "car_dianjingkuanghuansuv_01",
    # Player Tanks (distinct from world boss `npc_boss_1`)
    "car_kuanglongtk_01",
    "car_legaotk_01",
    "car_baihutank_01",
    "car_jixieguofengtk",
    "car_jixiegongditanke_01",
    "car_longaojiuzhoutanke_01",
    "car_shuangshengsonggetanke_01",
    # Player Helicopters & Motorcycles (distinct from world boss `npc_wuzhuangzhishengji_1`)
    "plane_wuzhuangzsj_01",
    "plane_xiaoniaozsj_01",
    "moto_saiche",
]

GLASS_TOKENS = ("boli", "glass")
CONTAINER_BLACKLIST = {"lod", "effects", "ef", "ef (1)"}


def is_proxy_or_vfx_mesh_node(
    name: str, ancestor_names: list[str], sibling_mesh_names: set[str]
) -> bool:
    low = name.lower().strip()
    if any(a.lower().strip() in CONTAINER_BLACKLIST for a in ancestor_names):
        return True
    if low.endswith(("_lod", "_lod1", "_lod2", "_texiao")):
        return True
    if low.endswith("_low"):
        base = low[:-4]
        if base in sibling_mesh_names or any(a.lower().strip() == "lod" for a in ancestor_names):
            return True
    if "glow" in low or low == "shansuo" or low.endswith(("_mesh01", "_mesh02", "_mesh03")):
        return True
    return False


def patch_glb(path: Path) -> tuple[int, int, int]:
    raw = path.read_bytes()
    json_len, _ = struct.unpack("<II", raw[12:20])
    doc = json.loads(raw[20 : 20 + json_len])
    rest = raw[20 + json_len :]

    nodes = doc.get("nodes", [])
    dropped_roots = 0
    for scene in doc.get("scenes", []):
        roots = scene.get("nodes", [])
        if len(roots) > 1:
            def count_desc(idx: int) -> int:
                return 1 + sum(count_desc(c) for c in nodes[idx].get("children", []))

            best_root = max(roots, key=count_desc)
            dropped_roots += len(roots) - 1
            scene["nodes"] = [best_root]

    stripped_meshes = 0

    def walk(idx: int, ancestors: list[str], sibling_meshes: set[str]) -> None:
        nonlocal stripped_meshes
        node = nodes[idx]
        nm = node.get("name") or ""
        if "mesh" in node and is_proxy_or_vfx_mesh_node(nm, ancestors, sibling_meshes):
            node.pop("mesh", None)
            node.pop("skin", None)
            stripped_meshes += 1
        children = node.get("children", [])
        child_meshes = {
            (nodes[c].get("name") or "").lower().strip() for c in children if "mesh" in nodes[c]
        }
        for c in children:
            walk(c, ancestors + [nm], child_meshes)

    for scene in doc.get("scenes", []):
        for r in scene.get("nodes", []):
            walk(r, [], set())

    images = doc.get("images", [])
    textures = doc.get("textures", [])
    patched_mats = 0
    for mat in doc.get("materials", []):
        name = (mat.get("name") or "").lower()
        is_glass = any(t in name for t in GLASS_TOKENS)
        changed = False

        # Remove Unity packed `*_me` / `*_m` metallic-smoothness masks mistakenly bound as emissive RGB
        et = mat.get("emissiveTexture")
        if et is not None:
            tex_idx = et.get("index")
            img_name = ""
            if isinstance(tex_idx, int) and 0 <= tex_idx < len(textures):
                src_idx = textures[tex_idx].get("source")
                if isinstance(src_idx, int) and 0 <= src_idx < len(images):
                    img_name = (images[src_idx].get("name") or "").lower()
            if img_name.endswith(("_me", "_m")):
                mat.pop("emissiveTexture", None)
                mat["emissiveFactor"] = [0.0, 0.0, 0.0]
                pbr = mat.setdefault("pbrMetallicRoughness", {})
                if "metallicRoughnessTexture" not in pbr:
                    pbr["metallicFactor"] = 0.15 if is_glass else 0.32
                    pbr["roughnessFactor"] = 0.14 if is_glass else 0.38
                changed = True

        if is_glass:
            if mat.get("alphaMode") != "BLEND":
                mat["alphaMode"] = "BLEND"
                mat.pop("alphaCutoff", None)
                changed = True
            pbr = mat.setdefault("pbrMetallicRoughness", {})
            pbr["metallicFactor"] = min(float(pbr.get("metallicFactor", 0.15)), 0.25)
            pbr["roughnessFactor"] = min(float(pbr.get("roughnessFactor", 0.14)), 0.22)
        elif mat.get("alphaMode") == "BLEND":
            mat["alphaMode"] = "OPAQUE"
            changed = True

        if changed:
            patched_mats += 1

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
    return dropped_roots, stripped_meshes, patched_mats


def main() -> None:
    stems = sys.argv[1:] or DEFAULT_STEMS
    DST.mkdir(parents=True, exist_ok=True)
    for stem in stems:
        ab_path = SRC / f"{stem}.ab"
        if not ab_path.is_file():
            print(f"skip missing {ab_path}", file=sys.stderr)
            continue
        out = DST / f"{stem}.glb"
        subprocess.run(
            [
                str(CLI),
                "export-glb",
                str(ab_path),
                str(out),
                "--profile",
                str(Path(__file__).with_name("pipeline.yaml")),
                "--skip-secondary-lods",
                "--zero-root",
                "--max-tex",
                "1024",
            ],
            check=True,
        )
        roots, stripped, mats = patch_glb(out)
        print(
            f"{stem}: dropped_roots={roots}, stripped_proxies={stripped}, patched_mats={mats} -> {out.name}"
        )


if __name__ == "__main__":
    main()
