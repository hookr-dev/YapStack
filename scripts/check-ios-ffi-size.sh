#!/usr/bin/env bash
# Measures what each mobile FFI build adds to an iOS binary, and fails when the
# keyboard's polish build passes its budget. Run scripts/build-ios-ffi.sh for
# both builds first.
#
# The static archive counts every object in Rust's standard library, most of
# which no app links. So each build is linked, the way Xcode links a Release
# binary, into a minimal arm64 program that keeps every exported function,
# then stripped; the size an empty program reaches the same way is taken off.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
POLISH_BUDGET=$((3 * 1024 * 1024))
WORK="$(mktemp -d)"
SDK="$(xcrun --sdk iphoneos --show-sdk-path)"
LINK=(xcrun --sdk iphoneos clang -arch arm64 -miphoneos-version-min=26.0 -isysroot "$SDK"
  -Wl,-dead_strip -framework CoreFoundation -framework Security -liconv)

printf 'int main(void) { return 0; }\n' > "$WORK/empty.c"
"${LINK[@]}" "$WORK/empty.c" -o "$WORK/empty"
strip -x "$WORK/empty"
EMPTY=$(stat -f %z "$WORK/empty")

# Prints the bytes the archive adds to a stripped, dead-stripped program.
linked_cost() {
  local name=$1 xcframework=$2
  local slice="$xcframework/ios-arm64"
  local archive header
  archive=$(find "$slice" -name '*.a' | head -1)
  header=$(find "$slice/Headers" -name '*.h' | head -1)
  {
    printf '#include "%s"\n#include <stdio.h>\nint main(void) {\n' "$header"
    grep -oE '\b(uniffi|ffi)_yapstack_mobile_ffi_[a-z0-9_]+\b' "$header" | sort -u |
      sed 's/.*/  printf("%p", (void *)\&&);/'
    printf '  return 0;\n}\n'
  } > "$WORK/$name.c"
  "${LINK[@]}" "$WORK/$name.c" "$archive" -o "$WORK/$name"
  strip -x "$WORK/$name"
  echo $(( $(stat -f %z "$WORK/$name") - EMPTY ))
}

POLISH=$(linked_cost polish "$REPO/apps/ios/Packages/YapPolish/YapStackMobileFFI.xcframework")
printf 'polish (keyboard): %d bytes linked (budget %d)\n' "$POLISH" "$POLISH_BUDGET"

FULL_XCFRAMEWORK="$REPO/apps/ios/Packages/YapLibrary/YapStackMobileFFIFull.xcframework"
if [ -d "$FULL_XCFRAMEWORK" ]; then
  FULL=$(linked_cost full "$FULL_XCFRAMEWORK")
  printf 'full (app):         %d bytes linked\n' "$FULL"
fi

if [ "$POLISH" -gt "$POLISH_BUDGET" ]; then
  echo "The keyboard's polish build is over its budget." >&2
  exit 1
fi
