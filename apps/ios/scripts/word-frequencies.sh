#!/bin/sh
# Rebuilds YapKeyboard/word-frequencies-en.txt from SymSpell's English frequency dictionary, pinned
# by commit and checksum: lowercase "word count" lines in byte order, for WordFrequencies' binary
# search. Licences: apps/ios/THIRD_PARTY_NOTICES.md.
set -eu
commit=91fe939e9c1259813ee817e95239629c5badf8ec
sha256=c604e1121e398ae7c7fbf777f11e0a0f2fa66eda932cb9fba1321466cf3acd7b
url="https://raw.githubusercontent.com/wolfgarbe/SymSpell/$commit/SymSpell/frequency_dictionary_en_82_765.txt"
out="$(dirname "$0")/../YapKeyboard/word-frequencies-en.txt"
source=$(mktemp)
curl -fsSL "$url" -o "$source"
echo "$sha256  $source" | shasum -a 256 -c - >/dev/null
# The pinned file starts with a UTF-8 byte-order mark.
tail -c +4 "$source" | tr -d '\r' | grep -E "^[a-z']+ [0-9]+$" | LC_ALL=C sort -u -k1,1 > "$out"
wc -l "$out"
