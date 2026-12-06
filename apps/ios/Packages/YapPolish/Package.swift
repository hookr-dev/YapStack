// swift-tools-version: 6.2
import PackageDescription

// The binary and Sources/YapPolish/yapstack_mobile_ffi.swift come from
// scripts/build-ios-ffi.sh and are not committed.
let package = Package(
    name: "YapPolish",
    platforms: [.iOS(.v26)],
    products: [
        .library(name: "YapPolish", targets: ["YapPolish"]),
    ],
    targets: [
        .binaryTarget(name: "YapStackMobileFFI", path: "YapStackMobileFFI.xcframework"),
        .target(name: "YapPolish", dependencies: ["YapStackMobileFFI"]),
        .testTarget(name: "YapPolishTests", dependencies: ["YapPolish"]),
    ]
)
