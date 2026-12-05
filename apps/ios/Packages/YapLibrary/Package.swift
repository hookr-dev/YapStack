// swift-tools-version: 6.2
import PackageDescription

// The app's library on the desktop's schema, through the `full` build of
// crates/yapstack-mobile-ffi. The binary and Sources/YapMobileFFI/yapstack_mobile_ffi.swift
// come from `scripts/build-ios-ffi.sh full` and are not committed. Linked by the app only:
// the keyboard links YapPolish's small `polish` build.
let package = Package(
    name: "YapLibrary",
    platforms: [.iOS(.v26)],
    products: [
        .library(name: "YapLibrary", targets: ["YapLibrary"]),
    ],
    dependencies: [
        .package(path: "../YapCore"),
    ],
    targets: [
        .binaryTarget(name: "YapStackMobileFFIFull", path: "YapStackMobileFFIFull.xcframework"),
        .target(name: "YapMobileFFI", dependencies: ["YapStackMobileFFIFull"]),
        .target(name: "YapLibrary", dependencies: [
            "YapMobileFFI",
            .product(name: "YapCore", package: "YapCore"),
        ]),
        .testTarget(name: "YapLibraryTests", dependencies: ["YapLibrary"]),
    ]
)
