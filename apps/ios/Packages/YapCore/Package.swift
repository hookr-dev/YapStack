// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "YapCore",
    platforms: [.iOS(.v26), .macOS(.v14)],
    products: [
        .library(name: "YapCore", targets: ["YapCore"]),
        .library(name: "YapKeyboardUI", targets: ["YapKeyboardUI"]),
        .library(name: "YapSpeech", targets: ["YapSpeech"]),
    ],
    dependencies: [
        // The desktop's pin (ADR 0008). `traits: []` builds it ASR-only: no TTS, no diarizer,
        // and no prebuilt text-normalization binary.
        .package(url: "https://github.com/FluidInference/FluidAudio.git", exact: "0.18.2", traits: []),
    ],
    targets: [
        // The model catalogue is a verbatim copy of the desktop's `lib/model-catalogue.json`.
        .target(name: "YapCore", resources: [.copy("Resources/model-catalogue.json")]),
        .target(name: "YapKeyboardUI", dependencies: ["YapCore"], resources: [.process("Resources")]),
        // Linked by the app only. The keyboard never loads a speech model.
        .target(name: "YapSpeech", dependencies: ["YapCore", .product(name: "FluidAudio", package: "FluidAudio")]),
        .testTarget(name: "YapCoreTests", dependencies: ["YapCore"]),
        .testTarget(name: "YapKeyboardUITests", dependencies: ["YapKeyboardUI", "YapCore"]),
        .testTarget(name: "YapSpeechTests", dependencies: ["YapSpeech"]),
    ]
)
