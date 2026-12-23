#!/usr/bin/env python3
"""Render the app's icon set from its two SVGs.

    assets/icons/app/refryt.svg         the logo, for 48 px and up
    assets/icons/app/refryt-small.svg   the same logo with less in it, for 32 px and under

Writes, all in assets/icons/app:

    refryt-master.png                   1024 px, for the plain .icns the macOS build falls back to
    refryt-{16..512}.png                the hicolor set every Linux package installs
    refryt.ico                          the multi-size icon the Windows build embeds
    Refryt.icon/Assets/refryt.png       the layer Icon Composer puts on its own background

Run after changing either SVG:  python3 scripts/make-icons.py

Needs `rsvg-convert` (librsvg) and Pillow. The results are committed, so no build needs either.
"""

import io
import os
import subprocess

from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "assets/icons/app")
SIZES = (16, 32, 48, 64, 128, 256, 512)
ICO_SIZES = (16, 24, 32, 48, 64, 128, 256)
SMALL_UP_TO = 32
MASTER = 1024
# How much of the macOS tile the logo's canvas covers. The system draws the tile round it.
MACOS_CANVAS = 726


def render(size: int) -> Image.Image:
    """The logo drawn at `size`, from the vector rather than shrunk from a larger picture."""
    name = "refryt-small.svg" if size <= SMALL_UP_TO else "refryt.svg"
    png = subprocess.run(
        ["rsvg-convert", "-w", str(size), "-h", str(size), os.path.join(OUT, name)],
        check=True,
        stdout=subprocess.PIPE,
    ).stdout
    return Image.open(io.BytesIO(png)).convert("RGBA")


def main() -> None:
    def save(image: Image.Image, name: str) -> None:
        image.save(os.path.join(OUT, name), optimize=True)

    save(render(MASTER), "refryt-master.png")
    for s in SIZES:
        save(render(s), f"refryt-{s}.png")

    # Each size is its own drawing: Pillow only shrinks the largest for sizes it isn't given.
    icons = [render(s) for s in sorted(ICO_SIZES, reverse=True)]
    icons[0].save(
        os.path.join(OUT, "refryt.ico"),
        format="ICO",
        sizes=[i.size for i in icons],
        append_images=icons[1:],
    )

    tile = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
    inset = (1024 - MACOS_CANVAS) // 2
    tile.paste(render(MACOS_CANVAS), (inset, inset))
    save(tile, "Refryt.icon/Assets/refryt.png")

    print(f"wrote the icon set to {os.path.relpath(OUT, ROOT)}")


if __name__ == "__main__":
    main()
