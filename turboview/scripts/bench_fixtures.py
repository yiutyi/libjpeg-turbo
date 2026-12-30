#!/usr/bin/env python3
"""Generate deterministic fixtures for TurboView's built-in `--bench` mode.

Usage: python turboview/scripts/bench_fixtures.py <output_dir>

Layout written under <output_dir>:
  nav/nav_01.jpg .. nav_08.jpg   small JPEGs (<1 MB, no preview-stage decodes)
  decode/photo_4800x3200.{jpg,png,webp,tiff,bmp}   large decode samples
  scan/                          400 empty .jpg files + 20 subdirectories
  archive/bench.zip              300-entry JPEG archive

Requires Pillow (pip install pillow). Requires ~110 MB free disk space.
"""

from __future__ import annotations

import shutil
import sys
import zipfile
from pathlib import Path

from PIL import Image, ImageDraw


def gradient_rgb(width: int, height: int, phase: int) -> Image.Image:
    # Build from tiny 256x256 gradients, then resize: fast even for 15 MP images.
    red = Image.linear_gradient("L")
    green = Image.linear_gradient("L").rotate(90)
    blue = Image.radial_gradient("L")
    if phase % 2:
        red = red.transpose(Image.Transpose.FLIP_LEFT_RIGHT)
    if phase % 3 == 0:
        blue = blue.transpose(Image.Transpose.FLIP_TOP_BOTTOM)
    return Image.merge(
        "RGB",
        (
            red.resize((width, height), Image.Resampling.BICUBIC),
            green.resize((width, height), Image.Resampling.BICUBIC),
            blue.resize((width, height), Image.Resampling.BICUBIC),
        ),
    )


def make_nav(out_dir: Path) -> bytes:
    nav_dir = out_dir / "nav"
    nav_dir.mkdir(parents=True, exist_ok=True)
    first_bytes = b""
    for index in range(8):
        width, height = 1600, 1000
        image = gradient_rgb(width, height, index)
        draw = ImageDraw.Draw(image)
        draw.rectangle(
            [80 + index * 120, 120, 560 + index * 120, 520],
            outline=(255, 255, 255),
            width=12,
        )
        draw.text((100, 80), f"TurboView bench nav {index + 1}", fill=(255, 255, 255))
        path = nav_dir / f"nav_{index + 1:02d}.jpg"
        image.save(path, "JPEG", quality=80, optimize=True)
        if index == 0:
            first_bytes = path.read_bytes()
    return first_bytes


def make_decode(out_dir: Path) -> None:
    decode_dir = out_dir / "decode"
    decode_dir.mkdir(parents=True, exist_ok=True)
    width, height = 4800, 3200
    image = gradient_rgb(width, height, 1)
    draw = ImageDraw.Draw(image)
    for i in range(12):
        draw.ellipse(
            [200 + i * 320, 200 + (i % 4) * 420, 760 + i * 320, 760 + (i % 4) * 420],
            outline=(255, 255, 255),
            width=18,
        )
    image.save(decode_dir / "photo_4800x3200.jpg", "JPEG", quality=86, optimize=True)
    image.save(decode_dir / "photo_4800x3200.png", "PNG", compress_level=3)
    image.save(decode_dir / "photo_4800x3200.webp", "WEBP", quality=82, method=3)
    image.save(decode_dir / "photo_4800x3200.tiff", "TIFF", compression="raw")
    image.save(decode_dir / "photo_4800x3200.bmp", "BMP")


def make_scan(out_dir: Path) -> None:
    scan_dir = out_dir / "scan"
    scan_dir.mkdir(parents=True, exist_ok=True)
    for i in range(400):
        (scan_dir / f"item_{i:04d}.jpg").touch()
    for i in range(20):
        (scan_dir / f"dir_{i:02d}").mkdir(exist_ok=True)


def make_archive(out_dir: Path, sample_jpeg: bytes) -> None:
    archive_dir = out_dir / "archive"
    archive_dir.mkdir(parents=True, exist_ok=True)
    zip_path = archive_dir / "bench.zip"
    with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for i in range(300):
            zf.writestr(f"images/img_{i:04d}.jpg", sample_jpeg)


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: bench_fixtures.py <output_dir>", file=sys.stderr)
        return 2
    out_dir = Path(sys.argv[1]).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    for sub in ("nav", "decode", "scan", "archive"):
        target = out_dir / sub
        if target.exists():
            shutil.rmtree(target)

    sample_jpeg = make_nav(out_dir)
    make_decode(out_dir)
    make_scan(out_dir)
    make_archive(out_dir, sample_jpeg)

    total = sum(p.stat().st_size for p in out_dir.rglob("*") if p.is_file())
    print(f"fixtures ready at {out_dir} ({total / (1024 * 1024):.1f} MiB)")
    for sub in ("nav", "decode", "scan", "archive"):
        count = sum(1 for p in (out_dir / sub).rglob("*") if p.is_file())
        size = sum(p.stat().st_size for p in (out_dir / sub).rglob("*") if p.is_file())
        print(f"  {sub}: {count} files, {size / (1024 * 1024):.1f} MiB")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())