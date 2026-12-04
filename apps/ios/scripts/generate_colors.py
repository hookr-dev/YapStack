#!/usr/bin/env python3
"""Generate the iOS colour assets from the desktop tokens in apps/desktop/src/index.css.

Run from anywhere: `python3 apps/ios/scripts/generate_colors.py`. Pass `--check` to fail
when the committed colour sets have drifted from the desktop tokens.
"""

import json
import math
import re
import sys
from pathlib import Path

IOS = Path(__file__).resolve().parent.parent
CSS = IOS.parent / "desktop" / "src" / "index.css"
OUT = IOS / "YapStack" / "Colors.xcassets"

# iOS colour name -> (desktop token in light mode, desktop token in dark mode).
# Capture is the desktop's dark-mode primary in both appearances: amber always means
# "capture in progress" on the phone.
TOKENS = {
    "Paper": (("root", "background"), ("dark", "background")),
    "Surface": (("root", "card"), ("dark", "card")),
    "Ink": (("root", "foreground"), ("dark", "foreground")),
    "InkMuted": (("root", "muted-foreground"), ("dark", "muted-foreground")),
    "OnInk": (("root", "primary-foreground"), ("dark", "primary-foreground")),
    "Hairline": (("root", "border"), ("dark", "border")),
    "Capture": (("dark", "primary"), ("dark", "primary")),
    "Failure": (("root", "destructive"), ("dark", "destructive")),
}


def blocks(css: str) -> dict[str, dict[str, str]]:
    found = {}
    for name, selector in (("root", r":root"), ("dark", r"\.dark")):
        body = re.search(rf"^{selector}\s*\{{(.*?)^\}}", css, re.S | re.M).group(1)
        found[name] = dict(re.findall(r"--([a-z0-9-]+):\s*([^;]+);", body))
    return found


def oklch_to_srgb(value: str) -> tuple[float, float, float, float]:
    match = re.fullmatch(r"oklch\(([\d.]+) ([\d.]+) ([\d.]+)(?: / ([\d.]+)%)?\)", value.strip())
    lightness, chroma, hue, alpha = match.groups()
    lightness, chroma, hue = float(lightness), float(chroma), math.radians(float(hue))
    a, b = chroma * math.cos(hue), chroma * math.sin(hue)
    l_ = (lightness + 0.3963377774 * a + 0.2158037573 * b) ** 3
    m_ = (lightness - 0.1055613458 * a - 0.0638541728 * b) ** 3
    s_ = (lightness - 0.0894841775 * a - 1.2914855480 * b) ** 3
    linear = (
        4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
        -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
        -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_,
    )

    def encode(channel: float) -> float:
        channel = min(max(channel, 0.0), 1.0)
        return 12.92 * channel if channel <= 0.0031308 else 1.055 * channel ** (1 / 2.4) - 0.055

    red, green, blue = (round(encode(c), 4) for c in linear)
    return red, green, blue, (float(alpha) / 100 if alpha else 1.0)


def colour(rgba: tuple[float, float, float, float]) -> dict:
    red, green, blue, alpha = rgba
    components = {"red": f"{red:.4f}", "green": f"{green:.4f}", "blue": f"{blue:.4f}", "alpha": f"{alpha:.3f}"}
    return {"color-space": "srgb", "components": components}


def colour_sets() -> dict[Path, str]:
    tokens = blocks(CSS.read_text())
    files = {OUT / "Contents.json": json.dumps({"info": {"author": "xcode", "version": 1}}, indent=2) + "\n"}
    for name, (light, dark) in TOKENS.items():
        contents = {
            "colors": [
                {"idiom": "universal", "color": colour(oklch_to_srgb(tokens[light[0]][light[1]]))},
                {
                    "idiom": "universal",
                    "appearances": [{"appearance": "luminosity", "value": "dark"}],
                    "color": colour(oklch_to_srgb(tokens[dark[0]][dark[1]])),
                },
            ],
            "info": {"author": "xcode", "version": 1},
        }
        files[OUT / f"{name}.colorset" / "Contents.json"] = json.dumps(contents, indent=2) + "\n"
    return files


def main() -> int:
    files = colour_sets()
    if "--check" in sys.argv:
        stale = [p for p, text in files.items() if not p.exists() or p.read_text() != text]
        for path in stale:
            print(f"stale: {path.relative_to(IOS)}", file=sys.stderr)
        return 1 if stale else 0
    for path, text in files.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
