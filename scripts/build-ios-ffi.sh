#!/usr/bin/env bash
# Builds crates/yapstack-mobile-ffi for iOS devices and the Apple-silicon
# simulator, generates its Swift bindings, and packages both into a Swift
# package (gitignored outputs). Each build has its own package:
#
#   scripts/build-ios-ffi.sh polish   # apps/ios/Packages/YapPolish, for the keyboard (default)
#   scripts/build-ios-ffi.sh full     # apps/ios/Packages/YapLibrary, for the app
#
# The full build's C module, header folder and archive carry their own names,
# so Xcode can process both XCFrameworks in one build without their outputs
# colliding.
set -euo pipefail

FEATURES="${1:-polish}"
REPO="$(cd "$(dirname "$0")/.." && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO/target}"
LIB=libyapstack_mobile_ffi.a
TARGETS=(aarch64-apple-ios aarch64-apple-ios-sim)
# apps/ios/project.yml's deployment target. Without it the C the crates bundle
# (SQLite) builds for the installed SDK's version and links with a warning.
export IPHONEOS_DEPLOYMENT_TARGET=26.0

case "$FEATURES" in
  polish)
    CARGO_FEATURES=polish
    PACKAGE="$REPO/apps/ios/Packages/YapPolish"
    XCFRAMEWORK="$PACKAGE/YapStackMobileFFI.xcframework"
    SWIFT_TARGET=YapPolish
    FFI_MODULE=yapstack_mobile_ffiFFI
    ARCHIVE=$LIB
    ;;
  full)
    # `sync` is `full` plus cr-sqlite, which also needs its own pinned toolchain's
    # iOS targets: rustup toolchain install nightly-2023-10-05 --profile minimal
    #   --target aarch64-apple-ios,aarch64-apple-ios-sim
    CARGO_FEATURES=sync
    PACKAGE="$REPO/apps/ios/Packages/YapLibrary"
    XCFRAMEWORK="$PACKAGE/YapStackMobileFFIFull.xcframework"
    SWIFT_TARGET=YapMobileFFI
    FFI_MODULE=yapstack_mobile_ffi_fullFFI
    ARCHIVE=libyapstack_mobile_ffi_full.a
    ;;
  *)
    echo "usage: $0 [polish|full]" >&2
    exit 64
    ;;
esac

for target in "${TARGETS[@]}"; do
  cargo build --manifest-path "$REPO/Cargo.toml" -p yapstack-mobile-ffi --lib \
    --release --features "$CARGO_FEATURES" --target "$target"
done

WORK="$(mktemp -d)"
cat > "$WORK/uniffi.toml" <<EOF
[defaults.bindings.swift]
ffi_module_name = "$FFI_MODULE"
ffi_module_filename = "$FFI_MODULE"
EOF

cargo run --manifest-path "$REPO/Cargo.toml" -p yapstack-mobile-ffi \
  --features bindgen --bin uniffi-bindgen -- \
  generate "$TARGET_DIR/aarch64-apple-ios/release/$LIB" \
  --config "$WORK/uniffi.toml" --language swift --no-format --out-dir "$WORK/bindings"

# The polish build keeps its header at the include root, as it always has; the
# full build's goes in a folder named after its module.
if [ "$FEATURES" = polish ]; then
  HEADERS="$WORK/headers"
else
  HEADERS="$WORK/headers/$FFI_MODULE"
fi
mkdir -p "$HEADERS" "$PACKAGE/Sources/$SWIFT_TARGET"
cp "$WORK/bindings/$FFI_MODULE.h" "$HEADERS/"
cp "$WORK/bindings/$FFI_MODULE.modulemap" "$HEADERS/module.modulemap"
cp "$WORK/bindings/yapstack_mobile_ffi.swift" "$PACKAGE/Sources/$SWIFT_TARGET/"

LIBRARIES=()
for target in "${TARGETS[@]}"; do
  mkdir -p "$WORK/lib/$target"
  cp "$TARGET_DIR/$target/release/$LIB" "$WORK/lib/$target/$ARCHIVE"
  LIBRARIES+=(-library "$WORK/lib/$target/$ARCHIVE" -headers "$WORK/headers")
done

# create-xcframework refuses to overwrite, so the previous build moves aside.
if [ -e "$XCFRAMEWORK" ]; then
  mv "$XCFRAMEWORK" "$WORK/previous.xcframework"
fi

xcodebuild -create-xcframework "${LIBRARIES[@]}" -output "$XCFRAMEWORK"

du -h "$WORK/lib/aarch64-apple-ios/$ARCHIVE"
