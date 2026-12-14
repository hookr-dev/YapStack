// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "YapCore",
    platforms: [.iOS(.v26), .macOS(.v14)],
    products: [
        .library(name: "YapCore", targets: ["YapCore"]),
        .library(name: "YapKeyboardUI", targets: ["YapKeyboardUI"]),
    ],
    targets: [
        .target(name: "YapCore"),
        .target(name: "YapKeyboardUI", dependencies: ["YapCore"], resources: [.process("Resources")]),
        .testTarget(name: "YapCoreTests", dependencies: ["YapCore"]),
    ]
)
