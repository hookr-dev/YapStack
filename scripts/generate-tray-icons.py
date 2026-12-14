#!/usr/bin/env python3
"""Generate the four presence tray icons from the app mark.

Shape carries the state, so a monochrome macOS template still reads:
idle = mark only, rewind-on = hollow dot, capture = solid dot,
needs-you = exclamation. Windows gets the coloured app icon with the same
badges: capture amber, needs-you red, rewind-on (Ready) a green ring with a
light edge.

Requires Pillow (`pip install pillow`). Run from the repo root:
    python3 scripts/generate-tray-icons.py
"""

from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ICONS = Path("apps/desktop/src-tauri/icons")
OUT = ICONS / "tray"
SS = 8  # supersampling factor for anti-aliased badges

# sRGB of the light-theme tokens in apps/desktop/src/index.css.
CAPTURE = (201, 117, 0, 255)  # --capture
DESTRUCTIVE = (231, 0, 11, 255)  # --destructive
READY = (49, 122, 69, 255)  # --ready
EDGE = (255, 255, 255, 255)


def badge_mask(size, kind, grow=0.0):
    """Alpha mask of the badge on a `size` canvas whose unit is 1/44 of it."""
    u = size / 44
    mask = Image.new("L", (size, size), 0)
    d = ImageDraw.Draw(mask)
    cx, cy, r = 36.5 * u, 35.5 * u, 6.5 * u
    g = grow * u
    if kind in ("rewind-on", "capture"):
        d.ellipse((cx - r - g, cy - r - g, cx + r + g, cy + r + g), fill=255)
        if kind == "rewind-on" and grow == 0:
            hole = r - 2.6 * u
            d.ellipse((cx - hole, cy - hole, cx + hole, cy + hole), fill=0)
    elif kind == "needs-you":
        w = 2.8 * u
        d.rounded_rectangle(
            (cx - w - g, 25 * u - g, cx + w + g, 36.5 * u + g), radius=w + g, fill=255
        )
        dot = 2.9 * u + g
        d.ellipse((cx - dot, 41 * u - dot, cx + dot, 41 * u + dot), fill=255)
    return mask


def ring_edge_mask(size):
    """A 1px (at output scale) edge around both sides of the rewind-on ring."""
    u = size / 44
    return badge_mask(size, "rewind-on").filter(ImageFilter.MaxFilter(int(2 * u) * 2 + 1))


def compose(base, kind, colour, out_px, light_edge=False):
    size = base.width
    if kind != "idle":
        knock = badge_mask(size, kind, grow=2.2)
        alpha = base.getchannel("A")
        alpha = Image.composite(Image.new("L", (size, size), 0), alpha, knock)
        base.putalpha(alpha)
        if light_edge:
            edge = ring_edge_mask(size)
            base.paste(Image.new("RGBA", (size, size), EDGE), (0, 0), edge)
        base.paste(Image.new("RGBA", (size, size), colour), (0, 0), badge_mask(size, kind))
    return base.resize((out_px, out_px), Image.LANCZOS)


def main():
    OUT.mkdir(exist_ok=True)
    mark = Image.open(OUT / "mark.png").convert("RGBA")
    app = Image.open(ICONS / "64x64.png").convert("RGBA")
    for kind in ("idle", "rewind-on", "capture", "needs-you"):
        # macOS template: black + alpha, shown at 18pt, so 36px is exact @2x.
        mac = mark.resize((44 * SS, 44 * SS), Image.LANCZOS)
        compose(mac, kind, (0, 0, 0, 255), 36).save(OUT / f"macos-{kind}.png", optimize=True)

        colour = {"rewind-on": READY, "capture": CAPTURE, "needs-you": DESTRUCTIVE}.get(kind)
        win = app.resize((32 * SS, 32 * SS), Image.LANCZOS)
        icon = compose(win, kind, colour, 32, light_edge=kind == "rewind-on")
        icon.save(OUT / f"windows-{kind}.png", optimize=True)


if __name__ == "__main__":
    main()
