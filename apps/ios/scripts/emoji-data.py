#!/usr/bin/env python3
"""Rebuilds YapKeyboard/emoji-en.tsv from Unicode's emoji-test.txt and CLDR's English annotations
(and its derived annotations, for sequences such as flags), all pinned by version and checksum. Licences: apps/ios/THIRD_PARTY_NOTICES.md.

One line per emoji, in Unicode's order, tab-separated:
glyph, category, emoji version, name, keywords (|-separated), skin tones (5 glyphs, space-separated,
or empty), and the tones' emoji version when it is later than the emoji's own.
"""
import hashlib
import html
import re
import sys
import urllib.request
from pathlib import Path

EMOJI_TEST = (
    "https://unicode.org/Public/18.0.0/emoji/emoji-test.txt",
    "8f3735cda1f92a779d78af67cf86066bb1f07143dc22f2ac29394d9bc57ab21a",
)
CLDR_EN = (
    "https://raw.githubusercontent.com/unicode-org/cldr/96e54b273d2da4ec6fbad350ba19ff23fa24a588/common/annotations/en.xml",
    "14d0e9bb5003c085250df4ac7bd7ba1e26d92e74174d7a3a2f42dc16e07fb155",
)
CLDR_EN_DERIVED = (
    "https://raw.githubusercontent.com/unicode-org/cldr/96e54b273d2da4ec6fbad350ba19ff23fa24a588/common/annotationsDerived/en.xml",
    "a4a6c1a4c341d94179cb116623c5f44c47400a5bc55da483423ef7430ecf622e",
)
# Apple's categories, in the order its category bar shows them. Component (bare skin tones and hair) has none.
CATEGORIES = {
    "Smileys & Emotion": 0, "People & Body": 0, "Animals & Nature": 1, "Food & Drink": 2,
    "Activities": 3, "Travel & Places": 4, "Objects": 5, "Symbols": 6, "Flags": 7,
}
TONES = ["light", "medium-light", "medium", "medium-dark", "dark"]
# "man: light skin tone, red hair" is a tone of "man: red hair"; a second tone means mixed tones.
TONE_NAME = re.compile(r"^(?P<base>.+?): (?P<tone>" + "|".join(TONES) + r") skin tone(?:, (?P<rest>.+))?$")
LINE = re.compile(r"^(?P<points>[0-9A-F ]+?)\s*; fully-qualified\s*# (?P<glyph>\S+) E(?P<version>[\d.]+) (?P<name>.+)$")


def fetch(source):
    url, sha256 = source
    data = urllib.request.urlopen(url).read()
    if hashlib.sha256(data).hexdigest() != sha256:
        sys.exit(f"checksum mismatch: {url}")
    return data.decode("utf-8")


def annotations(xml):
    keywords, names = {}, {}
    for cp, kind, text in re.findall(r'<annotation cp="([^"]+)"( type="tts")?>([^<]*)</annotation>', xml):
        cp = html.unescape(cp)
        if kind:
            names[cp] = text.strip()
        else:
            keywords[cp] = [k.strip().lower() for k in html.unescape(text).split("|") if k.strip()]
    return keywords, names


def main():
    keywords, names = annotations(fetch(CLDR_EN))
    derived_keywords, derived_names = annotations(fetch(CLDR_EN_DERIVED))
    for cp, words in derived_keywords.items():
        keywords.setdefault(cp, words)
    for cp, name in derived_names.items():
        names.setdefault(cp, name)
    rows, by_name, category = [], {}, None
    for line in fetch(EMOJI_TEST).splitlines():
        if line.startswith("# group: "):
            category = CATEGORIES.get(line[len("# group: "):])
            continue
        match = LINE.match(line)
        if not match or category is None:
            continue
        glyph, version, name = match["glyph"], match["version"], match["name"]
        toned = TONE_NAME.match(name)
        if toned and "skin tone" not in (toned["rest"] or ""):
            base = toned["base"] + (f": {toned['rest']}" if toned["rest"] else "")
        else:
            base = None
        if base in by_name:
            row = by_name[base]
            row["tones"].append(glyph)
            if float(version) > float(row["toneVersion"] or row["version"]):
                row["toneVersion"] = version
            continue
        if "skin tone" in name:
            continue  # Mixed tones, as in two people of different tones: Apple's picker has them; ours doesn't.
        key = glyph.replace("️", "")
        label = names.get(key, name)
        row = {
            "glyph": glyph, "category": category, "version": version, "name": label,
            "keywords": [k for k in keywords.get(key, []) if k != label.lower()], "tones": [], "toneVersion": "",
        }
        rows.append(row)
        by_name[name] = row
    out = Path(__file__).resolve().parent.parent / "YapKeyboard" / "emoji-en.tsv"
    with out.open("w", encoding="utf-8") as f:
        for r in rows:
            tones = " ".join(r["tones"]) if len(r["tones"]) == len(TONES) else ""
            f.write("\t".join([
                r["glyph"], str(r["category"]), r["version"], r["name"], "|".join(r["keywords"]), tones,
                r["toneVersion"] if tones else "",
            ]) + "\n")
    print(f"{len(rows)} emoji, {out.stat().st_size} bytes -> {out}")


if __name__ == "__main__":
    main()
