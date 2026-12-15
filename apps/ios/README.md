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
```

Requires Xcode 26 or later with its first-launch components installed (`sudo xcodebuild -runFirstLaunch`).

Debug builds take launch arguments for screenshots and simulator runs:
- `-firstRunDone NO` shows first run again, and `-firstRunStep microphone|microphoneOff|speechModel|firstRecording` opens it at a step; `-simulateCellular YES` shows the cellular warning;
- `-seedLibrary YES` fills an empty library with one recording in each state, and `-openRecording <index>` opens one;
- `-captureOnLaunch meeting|voiceNote` starts a recording, then `-pauseOnLaunch YES`, `-interruptOnLaunch YES` (plus `-resumeOnLaunch YES`) or `-minimizeRecorder YES` show its other states;
- `-galleryPhase <phase>` shows the keyboard gallery;
- `-downloadSpeechModel YES` starts the speech model download, as the Download button does;
- `-transcribeFile <path>` saves a 16 kHz mono `.caf` from the Mac as a voice note, transcribes it and opens it. The simulator can read Mac paths, so `say -o note.caf --data-format=LEI16@16000 "…"` makes a test recording.

`swift test` also runs a real transcription when `YAPSTACK_SPEECH_MODELS` names a folder holding `parakeet-tdt-v3-coreml` (the desktop's lives in `~/Library/Application Support/dev.yapstack.app/models`) and `YAPSTACK_SPEECH_FIXTURE` is a recording of "the quick brown fox jumps over the lazy dog".

## Layout

- `YapStack/`: the app. `Capture/CaptureModel.swift` owns the one recording in progress and the transcription queue. Audio streams to a 16 kHz PCM file from the first sample, and transcription runs after Stop, one recording at a time. A failure keeps the audio and offers Retry; the app never substitutes Apple's recognizer.
- `YapKeyboard/`: the keyboard extension. It builds with the scheme but isn't embedded in the app: the keyboard waits for spike G0.6.
- `Packages/YapPolish/`: dictation polish from `crates/yapstack-polish`, called through UniFFI. `scripts/build-ios-ffi.sh` writes its XCFramework and generated Swift bindings (both gitignored), so run it before `xcodegen generate` and again after the polish crate changes. Its parity tests run the crate's `tests/vectors.json` and the `docs/DICTATION_STYLES.md` examples through the bindings and expect the Rust output byte for byte.
- `Packages/YapCore/`: Swift code shared by every target: the recording model, store and words-free journal, and the keyboard's dictation handoff.
- `Packages/YapCore/Sources/YapSpeech/`: linked by the app only. Parakeet TDT v3 on CoreML through FluidAudio, pinned to the desktop's version and model revision (ADR 0008), and the installer that downloads the model after the user agrees and checks every file's SHA-256.
- `YapStack/Theme.swift`: the palette is the system's monochrome label, fill and background colours plus one hue, capture amber (`Colors.xcassets`), which means a recording is in progress and nothing else. Red is for errors only, and there is no green.
- `Packages/YapCore/Sources/YapCore/Level/`: the audio-to-level mapping, envelope and peak-bin waveform summary every level graphic shares. `Tests/Fixtures/level-vectors.json` holds the vectors each platform's helper must reproduce.
