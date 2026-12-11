#!/usr/bin/env python3
"""Generates Phoenix Live app icons from a minimal pixel-art phoenix emblem:
  - resources/AppIcon.ico  (Windows executable & taskbar icon, multi-size)
  - resources/AppIcon.icns (macOS app bundle icon, pure-Python ICNS builder)
  - resources/AppIcon.png  (embedded UI icon, 512x512)
  - docs/icon.png          (README icon, 512x512)
  - web/img/icon.png       (website header icon, 256x256)
  - web/img/favicon.png    (website favicon, 64x64)

Requires Pillow. Usage: python scripts/make-icon.py [preview.png]
"""
import io
import struct
import sys
from pathlib import Path

from PIL import Image, ImageDraw

SIZE = 1024
SS = 4  # supersampling for smooth rounded corners

INKS = {
    "Y": (255, 236, 153, 255),  # radiant gold-white core
    "G": (255, 196, 61, 255),   # golden amber crest
    "O": (255, 102, 26, 255),   # phoenix orange wings
    "R": (230, 46, 45, 255),    # crimson ember wingtips & tail
}

# 17x13 symmetrical rising phoenix in crisp geometric pixel-art.
ART = [
    ".R.....G.G.....R.",
    "RO......G......OR",
    "ROO....GGG....OOR",
    "ROOO...OYO...OOOR",
    ".ROOO.OGYGO.OOOR.",
    "..ROOOOGYGOOOOR..",
    "...ROOOYYYOOOR...",
    "....RO.GYG.OR....",
    ".....R.OGO.R.....",
    "......O.G.O......",
    ".....R..O..R.....",
    "......R.O.R......",
    "........R........",
]


def draw(full_bleed: bool = False) -> Image.Image:
    s = SIZE * SS
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)

    if full_bleed:
        # Windows / favicon framing: fills the canvas crisply at 16-256px.
        margin = 24
        radius = 210
        pitch = 46
        cell = 40
    else:
        # macOS HIG icon grid: 824x824 squircle inside 1024x1024.
        margin = 100
        radius = 185
        pitch = 38
        cell = 33

    d.rounded_rectangle(
        (margin * SS, margin * SS, (SIZE - margin) * SS - 1, (SIZE - margin) * SS - 1),
        radius=radius * SS,
        fill=(11, 11, 13, 255),
        outline=(54, 38, 32, 255),
        width=6 * SS,
    )

    width = pitch * (len(ART[0]) - 1) + cell
    height = pitch * (len(ART) - 1) + cell
    ox = (SIZE - width) // 2
    oy = (SIZE - height) // 2

    for r, row in enumerate(ART):
        for c, ch in enumerate(row):
            if ch in INKS:
                x = (ox + c * pitch) * SS
                y = (oy + r * pitch) * SS
                d.rectangle(
                    (x, y, x + cell * SS - 1, y + cell * SS - 1),
                    fill=INKS[ch],
                )

    return img.resize((SIZE, SIZE), Image.LANCZOS)


def write_icns(master: Image.Image, out_path: Path) -> None:
    """Write a valid macOS .icns file with PNG chunks (works on any OS)."""
    chunks = []
    # Standard PNG-encoded ICNS icon types (supported since macOS 10.7+).
    entries = [
        (b"icp4", 16),
        (b"icp5", 32),
        (b"icp6", 64),
        (b"ic07", 128),
        (b"ic08", 256),
        (b"ic09", 512),
        (b"ic10", 1024),
    ]
    for code, px in entries:
        buf = io.BytesIO()
        resized = master if px == SIZE else master.resize((px, px), Image.LANCZOS)
        resized.save(buf, format="PNG", optimize=True)
        data = buf.getvalue()
        chunks.append(code + struct.pack(">I", 8 + len(data)) + data)

    body = b"".join(chunks)
    header = b"icns" + struct.pack(">I", 8 + len(body))
    out_path.write_bytes(header + body)


def write_ico(master: Image.Image, out_path: Path) -> None:
    """Write a multi-resolution Windows .ico file (16..256px)."""
    sizes = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]
    master.save(out_path, format="ICO", sizes=sizes)


def main() -> None:
    root = Path(__file__).resolve().parent.parent
    mac_master = draw(full_bleed=False)
    win_master = draw(full_bleed=True)

    if len(sys.argv) > 1:
        mac_master.save(sys.argv[1])
        return

    resources = root / "resources"
    docs = root / "docs"
    web_img = root / "web" / "img"

    write_icns(mac_master, resources / "AppIcon.icns")
    write_ico(win_master, resources / "AppIcon.ico")
    mac_master.resize((512, 512), Image.LANCZOS).save(resources / "AppIcon.png", optimize=True)
    mac_master.resize((512, 512), Image.LANCZOS).save(docs / "icon.png", optimize=True)
    win_master.resize((256, 256), Image.LANCZOS).save(web_img / "icon.png", optimize=True)
    win_master.resize((64, 64), Image.LANCZOS).save(web_img / "favicon.png", optimize=True)

    print("Generated Phoenix Live icons:")
    for p in [
        resources / "AppIcon.ico",
        resources / "AppIcon.icns",
        resources / "AppIcon.png",
        docs / "icon.png",
        web_img / "icon.png",
        web_img / "favicon.png",
    ]:
        print(f"  {p} ({p.stat().st_size:,} bytes)")


if __name__ == "__main__":
    main()
