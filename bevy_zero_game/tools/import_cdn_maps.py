#!/usr/bin/env python3
"""Extract original map artwork, lobby banners and grounded landmark prefabs with DevX."""
import json
import shutil
import struct
import subprocess
import tempfile
import zipfile
from pathlib import Path
from import_map_art import import_map_art

ROOT = Path(__file__).resolve().parents[2]
CLI = ROOT / "devx_unity_rust/target/release/devx_cli"
APK_PATH = ROOT / "test/lite4.0.apk"
SCENEPREFAB_DIR = ROOT / "test/cdn-2026-12-25/lite/sceneprefab"
ASSETS_DIR = ROOT / "bevy_zero_game/assets"
UI_DST = ASSETS_DIR / "ui"
MODELS_DST = ASSETS_DIR / "models"

LANDMARK_STEMS = [
    "building_airport_zhijitai_01",
    "building_gangkouqujianzhu_001",
    "building_ximatou",
    "building_hedianzhanqujianzhu_001",
    "building_huagongchangnew_01",
    "building_huagongchangqujianzhu_002",
    "building_huojianqujianzhu_003",
    "building_xinfangkongdongjudian_01",
    "building_dalianyouji_01",
    "building_yuanyouqujianzhu_001",
    "building_yuanyouqujianzhu_002",
    "building_yuanyouqujianzhu_004",
    "building_jiangdongdaqiao",
    "project_feiji_03",
    "project_motor_01",
]

APK_TEXTURE_EXTRACTS = [
    (
        "assets/texture/warchoiceconfirmpanel_3.ab",
        "WarChoiceConfirmPanel_3.png",
        "WarChoiceConfirmPanel_map5.png",
    ),
    ("assets/texture/com_jidi_01.ab", "com_jidi_01.png", "WarChoiceConfirmPanel_jidi.png"),
]

GLASS_TOKENS = ("boli", "glass", "chuang")
CONTAINER_BLACKLIST = {"lod", "effects", "ef", "ef (1)"}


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


def extract_apk_textures() -> None:
    if not APK_PATH.is_file():
        print(f"WARN: missing {APK_PATH}, skipping APK texture unpack")
        return
    UI_DST.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(APK_PATH, "r") as apk, tempfile.TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        for apk_entry, unpacked_name, dst_name in APK_TEXTURE_EXTRACTS:
            ab_file = tmp_dir / Path(apk_entry).name
            ab_file.write_bytes(apk.read(apk_entry))
            out_dir = tmp_dir / f"out_{ab_file.stem}"
            subprocess.run(
                [str(CLI), "unpack", str(ab_file), str(out_dir), "--class", "Texture2D", "--tex", "png"],
                check=True,
                stdout=subprocess.DEVNULL,
            )
            tex_dir = out_dir / "Texture2D"
            matches = list(tex_dir.glob(unpacked_name))
            if not matches:
                matches = [p for p in tex_dir.glob("*.png") if p.name.lower() == unpacked_name.lower()]
            if not matches:
                raise RuntimeError(f"Expected {unpacked_name} in {tex_dir}, found {list(tex_dir.glob('*.png'))}")
            dst_path = UI_DST / dst_name
            shutil.copy2(matches[0], dst_path)
            print(f"Extracted {apk_entry} -> ui/{dst_name} ({dst_path.stat().st_size // 1024} KB)")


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


def patch_and_ground_landmark_glb(path: Path) -> tuple[int, int, int, tuple[float, float, float]]:
    raw = path.read_bytes()
    json_len, _ = struct.unpack("<II", raw[12:20])
    doc = json.loads(raw[20 : 20 + json_len])
    rest = raw[20 + json_len :]
    bin_data = rest[8:]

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

    stripped = 0

    def walk_strip(idx: int, ancestors: list[str], sibling_meshes: set[str]) -> None:
        nonlocal stripped
        node = nodes[idx]
        nm = node.get("name") or ""
        if "mesh" in node and is_proxy_or_vfx_mesh_node(nm, ancestors, sibling_meshes):
            node.pop("mesh", None)
            node.pop("skin", None)
            stripped += 1
        children = node.get("children", [])
        child_meshes = {
            (nodes[c].get("name") or "").lower().strip() for c in children if "mesh" in nodes[c]
        }
        for c in children:
            walk_strip(c, ancestors + [nm], child_meshes)

    for scene in doc.get("scenes", []):
        for r in scene.get("nodes", []):
            walk_strip(r, [], set())

    images = doc.get("images", [])
    textures = doc.get("textures", [])
    patched_mats = 0
    for mat in doc.get("materials", []):
        name = (mat.get("name") or "").lower()
        is_glass = any(t in name for t in GLASS_TOKENS)
        changed = False

        et = mat.get("emissiveTexture")
        if et is not None:
            tex_idx = et.get("index")
            img_name = ""
            if isinstance(tex_idx, int) and 0 <= tex_idx < len(textures):
                src_idx = textures[tex_idx].get("source")
                if isinstance(src_idx, int) and 0 <= src_idx < len(images):
                    img_name = (images[src_idx].get("name") or "").lower()
            if img_name.endswith(("_me", "_m", "_ba")):
                mat.pop("emissiveTexture", None)
                mat["emissiveFactor"] = [0.0, 0.0, 0.0]
                changed = True

        if is_glass:
            if mat.get("alphaMode") != "BLEND":
                mat["alphaMode"] = "BLEND"
                mat.pop("alphaCutoff", None)
                changed = True
        elif mat.get("alphaMode") == "BLEND":
            mat["alphaMode"] = "OPAQUE"
            changed = True

        if changed:
            patched_mats += 1

    # Measure full TRS world bounds and shift root translation Y so min_y == 0.0
    accs = doc.get("accessors", [])
    bvs = doc.get("bufferViews", [])

    def get_pos(idx: int) -> list[tuple[float, float, float]]:
        a = accs[idx]
        bv = bvs[a["bufferView"]]
        off = bv.get("byteOffset", 0) + a.get("byteOffset", 0)
        st = bv.get("byteStride") or 12
        return [struct.unpack_from("<fff", bin_data, off + i * st) for i in range(a["count"])]

    xs: list[float] = []
    ys: list[float] = []
    zs: list[float] = []

    def walk_bounds(idx: int, pm: list[list[float]]) -> None:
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
                    for v in get_pos(p_idx):
                        wx, wy, wz = xform_pt(m, v)
                        xs.append(wx)
                        ys.append(wy)
                        zs.append(wz)
        for c in node.get("children", []):
            walk_bounds(c, m)

    ident = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
    roots = doc.get("scenes", [{}])[0].get("nodes", [])
    for r in roots:
        walk_bounds(r, ident)

    dims = (0.0, 0.0, 0.0)
    if xs and ys and zs:
        min_x, max_x = min(xs), max(xs)
        min_y, max_y = min(ys), max(ys)
        min_z, max_z = min(zs), max(zs)
        cx = 0.5 * (min_x + max_x)
        cz = 0.5 * (min_z + max_z)
        dims = (round(max_x - min_x, 2), round(max_y - min_y, 2), round(max_z - min_z, 2))
        for r in roots:
            t = list(nodes[r].get("translation", [0.0, 0.0, 0.0]))
            t[0] -= cx
            t[1] -= min_y
            t[2] -= cz
            nodes[r]["translation"] = t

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
    return dropped_roots, stripped, patched_mats, dims


def export_landmarks() -> None:
    MODELS_DST.mkdir(parents=True, exist_ok=True)
    for stem in LANDMARK_STEMS:
        ab_path = SCENEPREFAB_DIR / f"{stem}.ab"
        if not ab_path.is_file():
            print(f"WARN: missing {ab_path}, skipping")
            continue
        out = MODELS_DST / f"{stem}.glb"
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
            stdout=subprocess.DEVNULL,
        )
        roots, stripped, mats, dims = patch_and_ground_landmark_glb(out)
        print(
            f"Landmark {stem}.glb: dims={dims[0]}x{dims[1]}x{dims[2]}m, "
            f"dropped_roots={roots}, stripped={stripped}, mats={mats}"
        )


def main() -> None:
    import_map_art(APK_PATH, ASSETS_DIR, CLI)
    extract_apk_textures()
    export_landmarks()


if __name__ == "__main__":
    main()
