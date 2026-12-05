# YapStack iOS

A capture app for meetings and voice notes. v1 records on the iPhone, transcribes on the iPhone, and (from M2) lands recordings in the desktop library. The plan is in [`docs/plans/ios-mobile.md`](../../docs/plans/ios-mobile.md).

`project.yml` is the source of truth. The Xcode project, Info.plists and entitlements are generated from it and are not committed.

```bash
brew install xcodegen
scripts/build-ios-ffi.sh   # from the repo root; builds YapPolish's Rust library
cd apps/ios
xcodegen generate
open YapStack.xcodeproj

# Simulator build (the scheme also builds the keyboard extension)
xcodebuild -project YapStack.xcodeproj -scheme YapStack \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' build

# Tests, including the Swift/Rust polish parity tests (simulator only)
xcodebuild -project YapStack.xcodeproj -scheme YapStack \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' test

# Shared logic: runs on the Mac host
cd Packages/YapCore && swift test

# Colours: regenerate from the desktop tokens, or check for drift
python3 scripts/generate_colors.py [--check]
```

Requires Xcode 26 or later with its first-launch components installed (`sudo xcodebuild -runFirstLaunch`).

Debug builds take launch arguments for screenshots: `-captureOnLaunch meeting|voiceNote` starts a recording, and `-galleryPhase <phase>` shows the keyboard gallery.

## Layout

- `YapStack/`: the app. `Capture/CaptureModel.swift` owns the one recording in progress. Audio streams to a 16 kHz PCM file from the first sample, and transcription only runs after Stop. No speech engine is wired yet, so recordings keep their audio and say so; the app never substitutes Apple's recognizer.
- `YapKeyboard/`: the keyboard extension. It builds with the scheme but isn't embedded in the app: the keyboard waits for spike G0.6.
- `Packages/YapPolish/`: dictation polish from `crates/yapstack-polish`, called through UniFFI. `scripts/build-ios-ffi.sh` writes its XCFramework and generated Swift bindings (both gitignored), so run it before `xcodegen generate` and again after the polish crate changes. Its parity tests run the crate's `tests/vectors.json` and the `docs/DICTATION_STYLES.md` examples through the bindings and expect the Rust output byte for byte.
- `Packages/YapCore/`: Swift code shared by every target: the recording model, store and words-free journal, and the keyboard's dictation handoff.
- `scripts/generate_colors.py`: writes `YapStack/Colors.xcassets` from `apps/desktop/src/index.css`.
