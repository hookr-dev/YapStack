#!/usr/bin/env bash
# Builds crates/yapstack-mobile-ffi for iOS devices and the Apple-silicon
# simulator, generates its Swift bindings, and packages both into
# apps/ios/Packages/YapPolish (gitignored outputs).
#
#   scripts/build-ios-ffi.sh [features]   # default: polish
set -euo pipefail

FEATURES="${1:-polish}"
REPO="$(cd "$(dirname "$0")/.." && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO/target}"
PACKAGE="$REPO/apps/ios/Packages/YapPolish"
XCFRAMEWORK="$PACKAGE/YapStackMobileFFI.xcframework"
LIB=libyapstack_mobile_ffi.a
TARGETS=(aarch64-apple-ios aarch64-apple-ios-sim)

for target in "${TARGETS[@]}"; do
  cargo build --manifest-path "$REPO/Cargo.toml" -p yapstack-mobile-ffi --lib \
    --release --features "$FEATURES" --target "$target"
done

WORK="$(mktemp -d)"
cargo run --manifest-path "$REPO/Cargo.toml" -p yapstack-mobile-ffi \
  --features bindgen --bin uniffi-bindgen -- \
  generate --library "$TARGET_DIR/aarch64-apple-ios/release/$LIB" \
  --language swift --no-format --out-dir "$WORK/bindings"

mkdir -p "$WORK/headers" "$PACKAGE/Sources/YapPolish"
cp "$WORK/bindings/yapstack_mobile_ffiFFI.h" "$WORK/headers/"
cp "$WORK/bindings/yapstack_mobile_ffiFFI.modulemap" "$WORK/headers/module.modulemap"
cp "$WORK/bindings/yapstack_mobile_ffi.swift" "$PACKAGE/Sources/YapPolish/"

# create-xcframework refuses to overwrite, so the previous build moves aside.
if [ -e "$XCFRAMEWORK" ]; then
  mv "$XCFRAMEWORK" "$WORK/previous.xcframework"
fi

xcodebuild -create-xcframework \
  -library "$TARGET_DIR/aarch64-apple-ios/release/$LIB" -headers "$WORK/headers" \
  -library "$TARGET_DIR/aarch64-apple-ios-sim/release/$LIB" -headers "$WORK/headers" \
  -output "$XCFRAMEWORK"

du -h "$TARGET_DIR/aarch64-apple-ios/release/$LIB"
