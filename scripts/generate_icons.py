#!/usr/bin/env python3
"""Regenera assets/icon-512.png y assets/millm-browser.ico desde MiLLM-browser.icono.png."""

from pathlib import Path
from PIL import Image


def main() -> None:
    root = Path(__file__).resolve().parent.parent
    src = root / "MiLLM-browser.icono.png"
    out_dir = root / "assets"
    out_dir.mkdir(parents=True, exist_ok=True)

    im = Image.open(src).convert("RGBA")
    w, h = im.size
    side = min(w, h)
    left = (w - side) // 2
    top = (h - side) // 2
    square = im.crop((left, top, left + side, top + side))

    png512 = square.resize((512, 512), Image.Resampling.LANCZOS)
    png_path = out_dir / "icon-512.png"
    png512.save(png_path, format="PNG", optimize=True)

    ico_path = out_dir / "millm-browser.ico"
    png512.save(
        ico_path,
        format="ICO",
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    print(f"OK: {png_path} ({png_path.stat().st_size} B), {ico_path} ({ico_path.stat().st_size} B)")


if __name__ == "__main__":
    main()
