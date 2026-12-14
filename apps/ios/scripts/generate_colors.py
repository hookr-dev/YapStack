#!/usr/bin/env python3
"""Generate the iOS colour assets from the desktop tokens in apps/desktop/src/index.css.

Run from anywhere: `python3 apps/ios/scripts/generate_colors.py`. Pass `--check` to fail
when the committed colour sets have drifted from the desktop tokens; CI runs the check in the
Frontend job, so a change to index.css that moves an iOS colour fails until the colour sets are
regenerated and committed. Pass `--css PATH` to read another index.css (for example one from an
unmerged branch) instead of the checked-out file.
"""

import json
import math
import re
import sys
from pathlib import Path

IOS = Path(__file__).resolve().parent.parent
CSS = IOS.parent / "desktop" / "src" / "index.css"
OUT = IOS / "YapStack" / "Colors.xcassets"

# Amber as main's desktop CSS has it: the dark-mode primary, oklch(0.78 0.14 65). Capture falls
# back to it while index.css has no `--capture` token, so the phone's capture colour stays amber
# whether or not the desktop's capture token has landed, and never follows a primary that changes
# role (the desktop's dark primary is ink, not amber, once the status-colour tokens land).
MAIN_AMBER = "oklch(0.78 0.14 65)"

# iOS colour name -> (desktop token in light mode, desktop token in dark mode).
# Capture is the desktop's dark-mode capture amber in both appearances: amber always means
# "capture in progress" on the phone.
TOKENS = {
    "Paper": (("root", "background"), ("dark", "background")),
    "Surface": (("root", "card"), ("dark", "card")),
    "Ink": (("root", "foreground"), ("dark", "foreground")),
    "InkMuted": (("root", "muted-foreground"), ("dark", "muted-foreground")),
    "OnInk": (("root", "primary-foreground"), ("dark", "primary-foreground")),
    "Hairline": (("root", "border"), ("dark", "border")),
    "Capture": (("dark", "capture"), ("dark", "capture")),
    "Failure": (("root", "destructive"), ("dark", "destructive")),
}


def top_level_rules(css: str) -> list[tuple[str, str]]:
    """Every top-level `selector { body }` rule, in source order. Rules nested in an at-rule
    (`@media`, `@layer`, `@theme`) are not top level and are skipped with their parent."""
    css = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
    rules, depth, start, selector = [], 0, 0, ""
    for index, char in enumerate(css):
        if char == "{":
            if depth == 0:
                selector, start = css[start:index].strip(), index + 1
            depth += 1
        elif char == "}":
            depth -= 1
            if depth == 0:
                rules.append((selector, css[start:index]))
                start = index + 1
        elif char == ";" and depth == 0:
            start = index + 1  # top-level statements such as @import and @custom-variant
    return rules


def blocks(css: str) -> dict[str, dict[str, str]]:
    """Custom properties from every top-level `:root` and `.dark` rule, merged in source order so
    a later declaration wins as it does in the cascade. Qualified selectors such as
    `:root[data-platform="windows"]` are platform overrides, not the theme, and are left out."""
    found: dict[str, dict[str, str]] = {"root": {}, "dark": {}}
    for selector, body in top_level_rules(css):
        name = {":root": "root", ".dark": "dark"}.get(selector)
        if name:
            found[name].update(re.findall(r"--([a-z0-9-]+):\s*([^;]+);", body))
    return found


def token(tokens: dict[str, dict[str, str]], block: str, name: str) -> str:
    if name == "capture" and name not in tokens[block]:
        return MAIN_AMBER
    if name not in tokens[block]:
        raise SystemExit(f"generate_colors.py: index.css has no --{name} in a top-level {block} block")
    return tokens[block][name]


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


def colour_sets(css: Path) -> dict[Path, str]:
    tokens = blocks(css.read_text())
    files = {OUT / "Contents.json": json.dumps({"info": {"author": "xcode", "version": 1}}, indent=2) + "\n"}
    for name, (light, dark) in TOKENS.items():
        contents = {
            "colors": [
                {"idiom": "universal", "color": colour(oklch_to_srgb(token(tokens, *light)))},
                {
                    "idiom": "universal",
                    "appearances": [{"appearance": "luminosity", "value": "dark"}],
                    "color": colour(oklch_to_srgb(token(tokens, *dark))),
                },
            ],
            "info": {"author": "xcode", "version": 1},
        }
        files[OUT / f"{name}.colorset" / "Contents.json"] = json.dumps(contents, indent=2) + "\n"
    return files


def main() -> int:
    css = Path(sys.argv[sys.argv.index("--css") + 1]) if "--css" in sys.argv else CSS
    files = colour_sets(css)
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
