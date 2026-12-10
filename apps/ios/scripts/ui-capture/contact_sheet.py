#!/usr/bin/env python3
"""Tile UI capture shots into labelled contact sheets.

    python3 scripts/ui-capture/contact_sheet.py <shots-dir> <sheets-dir>

Shots are named <group>__<state>__<host>__<device>__<appearance>__<orientation>.png. Sheets:
- keyboard-states-<host>-<device>-<orientation>-<n>.png: a grid of states, light and dark side by side,
  each cropped to the keyboard's part of the screen, with Apple's keyboard in the same host first.
- keyboard-hosts-<device>-<appearance>.png: one row per state, one column per host.
- app-<device>.png: every app screen, light over dark.
Needs Pillow.
"""
import sys
from collections import defaultdict
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

LABEL_H = 34
GAP = 12
BG = (32, 32, 36)
FG = (235, 235, 240)


def font(size):
    for path in ("/System/Library/Fonts/SFNS.ttf", "/System/Library/Fonts/Helvetica.ttc"):
        try:
            return ImageFont.truetype(path, size)
        except OSError:
            pass
    return ImageFont.load_default()


def parse(path):
    parts = path.stem.split("__")
    if len(parts) != 6:
        return None
    keys = ("group", "state", "host", "device", "appearance", "orientation")
    return dict(zip(keys, parts), path=path)


def load(shot, crop_keyboard, width):
    image = Image.open(shot["path"]).convert("RGB")
    if shot["orientation"] == "landscape" and image.height > image.width:
        # XCUIScreen shoots in the portrait frame; turn it so the landscape UI reads upright.
        image = image.rotate(90, expand=True)
    if crop_keyboard:
        # The keyboard and the field above it sit in the lower part of the screen.
        keep = 0.62 if shot["orientation"] == "portrait" else 0.88
        image = image.crop((0, int(image.height * (1 - keep)), image.width, image.height))
    scale = width / image.width
    return image.resize((width, int(image.height * scale)), Image.LANCZOS)


def sheet(rows, title, out, width, crop_keyboard, row_label_w=220):
    """rows: [(row label, [(cell label, shot or None)])]"""
    cells = [[(label, load(shot, crop_keyboard, width) if shot else None) for label, shot in row] for _, row in rows]
    heights = [max((img.height for _, img in row if img), default=40) for row in cells]
    columns = max(len(row) for row in cells)
    total_w = row_label_w + columns * (width + GAP) + GAP
    total_h = 60 + sum(h + LABEL_H + GAP for h in heights)
    canvas = Image.new("RGB", (total_w, total_h), BG)
    draw = ImageDraw.Draw(canvas)
    draw.text((GAP, 16), title, fill=FG, font=font(26))
    y = 60
    for (row_label, _), row, h in zip(rows, cells, heights):
        draw.text((GAP, y + LABEL_H), row_label, fill=FG, font=font(20))
        x = row_label_w
        for label, img in row:
            draw.text((x, y + 6), label, fill=(170, 170, 180), font=font(16))
            if img:
                canvas.paste(img, (x, y + LABEL_H))
            else:
                draw.text((x, y + LABEL_H + 10), "missing", fill=(200, 90, 90), font=font(16))
            x += width + GAP
        y += h + LABEL_H + GAP
    canvas.save(out, optimize=True)
    print(out)


def main(shots_dir, sheets_dir):
    sheets_dir.mkdir(parents=True, exist_ok=True)
    shots = [s for s in map(parse, sorted(shots_dir.glob("*.png"))) if s]
    index = {(s["group"], s["state"], s["host"], s["device"], s["appearance"], s["orientation"]): s for s in shots}
    keyboard = [s for s in shots if s["group"] == "keyboard"]
    app = [s for s in shots if s["group"] == "app"]

    # States sort in capture order, which follows the seed table.
    order = defaultdict(lambda: len(order))
    for s in sorted(keyboard, key=lambda s: s["path"].stat().st_mtime):
        order[s["state"]]

    by_host = defaultdict(set)
    for s in keyboard:
        by_host[(s["host"], s["device"], s["orientation"])].add(s["state"])
    for (host, device, orientation), states in sorted(by_host.items()):
        width = 300 if orientation == "portrait" else 460
        columns = 6 if orientation == "portrait" else 4
        cells = [(f"{state} · {appearance}", index.get(("keyboard", state, host, device, appearance, orientation)))
                 for state in sorted(states, key=lambda st: (st != "apple", order[st]))
                 for appearance in ("light", "dark")]
        cells = [cell for cell in cells if cell[1]]
        per_sheet = columns * 4
        for start in range(0, len(cells), per_sheet):
            chunk = cells[start:start + per_sheet]
            rows = [("", chunk[i:i + columns]) for i in range(0, len(chunk), columns)]
            part = start // per_sheet + 1
            sheet(rows, f"Keyboard states · host {host} · {device} · {orientation} · part {part}",
                  sheets_dir / f"keyboard-states-{host}-{device}-{orientation}-{part}.png", width, True, row_label_w=GAP)

    hosts = sorted({s["host"] for s in keyboard})
    for device in sorted({s["device"] for s in keyboard}):
        for appearance in ("light", "dark"):
            states = sorted({s["state"] for s in keyboard if s["device"] == device and s["appearance"] == appearance
                             and s["orientation"] == "portrait" and s["host"] != "message"} | {"apple"},
                            key=lambda st: (st != "apple", order[st]))
            rows = [(state, [(host, index.get(("keyboard", state, host, device, appearance, "portrait"))) for host in hosts])
                    for state in states]
            if any(cell for _, row in rows for _, cell in row):
                sheet(rows, f"Keyboard by host · {device} · {appearance}",
                      sheets_dir / f"keyboard-hosts-{device}-{appearance}.png", 300, True)

    for device in sorted({s["device"] for s in app}):
        screens = list(dict.fromkeys(s["state"] for s in sorted(app, key=lambda s: s["path"].stat().st_mtime) if s["device"] == device))
        for start in range(0, len(screens), 8):
            chunk = screens[start:start + 8]
            rows = [(appearance, [(screen, index.get(("app", screen, "app", device, appearance, "portrait")))
                                  for screen in chunk]) for appearance in ("light", "dark")]
            sheet(rows, f"App screens · {device} · part {start // 8 + 1}",
                  sheets_dir / f"app-{device}-{start // 8 + 1}.png", 300, False)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
