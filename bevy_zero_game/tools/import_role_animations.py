"""Export all male & female Bip001 character animations from lite4.0.apk into models/role_animations.glb."""
from pathlib import Path
import subprocess

GAME = Path(__file__).resolve().parents[1]
ROOT = GAME.parent
CLI = ROOT / "devx_unity_rust/target/release/devx_cli"
APK = ROOT / "test/lite4.0.apk"
OUT_GLB = GAME / "assets/models/role_animations.glb"


def main() -> None:
    OUT_GLB.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        [
            str(CLI),
            "export-glb",
            str(APK),
            str(OUT_GLB),
            "--bundle-filter",
            "assets/role/man_clothes_chushijuese_01.ab",
            "--anim-bundle",
            "assets/role/animationbundle.ab|assets/role/role.ab|assets/anim/",
            "--skeleton-only",
            "--root-name",
            "RoleAnimRoot",
            "--zero-root",
        ],
        check=True,
    )


if __name__ == "__main__":
    main()
