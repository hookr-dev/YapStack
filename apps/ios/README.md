# YapStack iOS

A capture app for meetings and voice notes. v1 records on the iPhone, transcribes on the iPhone, and (from M2) lands recordings in the desktop library. The plan is in [`docs/plans/ios-mobile.md`](../../docs/plans/ios-mobile.md).

`project.yml` is the source of truth. The Xcode project, Info.plists and entitlements are generated from it and are not committed.

```bash
brew install xcodegen
scripts/build-ios-ffi.sh        # from the repo root; YapPolish's Rust library (the keyboard's)
scripts/build-ios-ffi.sh full   # YapLibrary's (the app's)
cd apps/ios
xcodegen generate
open YapStack.xcodeproj

# Simulator build (the scheme also builds and embeds the keyboard and widget extensions)
xcodebuild -project YapStack.xcodeproj -scheme YapStack \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' build

# App tests (App Intents against a fake router), the notes editor UI test, plus the package tests, including the
# Swift/Rust polish parity tests, on the simulator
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
- `-galleryPhase idle|typing|keyPop|accents|numbers|symbols|shifted|recent|menu|ready|opening|starting|listening|paused|finishing|inserted|undone|kept|rescued|error|errorHere|fullAccess|compact|compactListening|homeButton` shows the keyboard in that state (`idle` has no session, so the first tap opens YapStack; `ready` has one with a countdown; `compact` is the opt-in dictation face);
- `-keyboardHost YES` shows a focused text field, so the simulator shows whichever keyboard is current (add YapStack under Settings › General › Keyboard › Keyboards), and `-keyboardHostDark YES` makes the field ask for a dark keyboard;
- `-activityGallery recording|paused|dictating|ready|readyOpenEnded|saved` shows the Lock Screen card, since the simulator can't be locked from the command line, and `-expandActivityOnLaunch YES` (with `-captureOnLaunch`) expands the island through an alerting update;
- `-dictateOnLaunch <uuid>` starts a dictation as `yapstack://dictate?id=<uuid>` does, without the simulator's "Open in YapStack?" prompt;
- `-coachGallery full|compact` shows the swipe-back sheet the app presents when the keyboard opened it;
- `-openSettings root|providers|<page>` opens Settings, the AI providers list, or one page (`general`, `recording`, `speechRecognition`, `keyboard`, `dictation`, `ai`, `sync`, `about`), and `-settingsSearch <text>` fills the settings search;
- `-seedAI YES` fills the AI settings in memory with a working, a failing and a turned-off provider. Then `-openSettings provider-<id>|slot-<id>|picker-<slot id>` opens a provider (`seed-ollama`), a slot or a slot's model picker; `-connectKind <kind>` (with `-openSettings providers`) opens Connect, `-connectKey <text>` types a key into it, `-connectFailure <text>` shows a Connect failure, and `-rewriteFailure <text>` shows a failed Try it on a slot;
- `-openChat YES` (with `-openRecording <index>`) opens a session's chat. `-seedChat YES` writes a short conversation into it, `-chatAsk <text>` asks a question once AI is set up (the chat starts empty unless it was seeded), and `-chatStub reply|streaming|error` answers without a provider: a canned reply, an answer still streaming, or a rejected key. With `-seedAI YES` these show each state; without it, Chat shows its no-provider state.
- `-downloadSpeechModel YES` starts the speech model download, as the Download button does;
- `-transcribeFile <path>` saves a 16 kHz mono `.caf` from the Mac as a voice note, transcribes it and opens it. The simulator can read Mac paths, so `say -o note.caf --data-format=LEI16@16000 "…"` makes a test recording.
- `TEST_RUNNER_YAPSTACK_SHOTS_DIR=<folder>` (optionally `TEST_RUNNER_YAPSTACK_SHOTS_SUFFIX=dark`) on `xcodebuild test -only-testing:YapStackUITests/NoteScreenshots` saves screenshots of a new note, the editor, Export and Share; erase the simulator first so `-seedLibrary` can seed.
- `-benchmarkTranscription <path> -benchmarkModels 1|2` times the shared transcriber on a clip, cold and with the model kept loaded, and prints the peak memory. With `2` it loads two model copies at once instead, as the app did before one scheduler owned the model. Use a new launch for each mode, because peak memory never falls.

`swift test` also runs a real transcription when `YAPSTACK_SPEECH_MODELS` names a folder holding `parakeet-tdt-v3-coreml` (the desktop's lives in `~/Library/Application Support/dev.yapstack.app/models`) and `YAPSTACK_SPEECH_FIXTURE` is a recording of "the quick brown fox jumps over the lazy dog".

## Layout

- `YapStack/`: the app. `Capture/CaptureModel.swift` owns the one recording in progress and the transcription queue. Audio streams to a 16 kHz PCM file from the first sample, and transcription runs after Stop, one recording at a time. A failure keeps the audio and offers Retry; the app never substitutes Apple's recognizer.
- `YapKeyboard/`: the keyboard. It opens on an Apple-metric typing keyboard with a 40pt dictation strip on top (the strip's content comes from `KeyboardStrip` in YapCore); a compact dictation face is an opt-in the keyboard remembers. Dictation goes to the app's warm session, else records in the keyboard, else opens the app. Its views live in `Packages/YapCore/Sources/YapKeyboardUI/`, its typing rules and key geometry in `Packages/YapCore/Sources/YapCore/KeyboardTyping/`.
- `YapStack/Dictation/`: the warm dictation session. While it lasts (Settings › Keyboard, 15 minutes by default, after it was armed or last used; "Until I end it" stops at the Live Activity's eight-hour limit) the app holds the microphone with a Live Activity saying so, keeps the speech model loaded, discards every buffer outside a dictation, transcribes on the iPhone and posts the text through the App Group. `CaptureRouter` gives the microphone one owner: recording a meeting or voice note ends the session, and the keyboard is refused while one records. The keyboard arms a session by opening the app once (which shows the swipe-back sheet, in full the first three times); the Keyboard dictation control and its intent (`SetDictationSessionIntent`, an `AudioRecordingIntent`) arm one without opening it, unless the microphone permission still needs asking.
- `YapWidgets/`: the Live Activity (Dynamic Island and Lock Screen) and the Control Center controls. `Shared/CaptureIntents.swift` holds the App Intents both targets compile; the system runs them in the app.
- `Packages/YapCore/`: Swift code shared by every target: the recording model, store and words-free journal, the keyboard's dictation exchange (`DictationExchange`: one writer per App Group file, plus Darwin signals and the level in Darwin notify state), the Live Activity's attributes, and `TranscriptionScheduler`. The scheduler owns the app's one speech model. It runs dictations before recordings waiting in the backlog, one job at a time. It unloads the model when no job is waiting and nothing keeps the model loaded, or on a memory warning when the model is idle.
- `Packages/YapCore/Sources/YapSpeech/`: linked by the app only. Parakeet TDT v3 on CoreML through FluidAudio, pinned to the desktop's version and model revision (ADR 0008), and the installer that downloads the model after the user agrees and checks every file's SHA-256.
- `Packages/YapPolish/`: dictation polish from `crates/yapstack-polish`, called through UniFFI. `scripts/build-ios-ffi.sh` writes its XCFramework and generated Swift bindings (both gitignored), so run it before `xcodegen generate` and again after the polish crate changes. Its parity tests run the crate's `tests/vectors.json` and the `docs/DICTATION_STYLES.md` examples through the bindings and expect the Rust output byte for byte.
- `Packages/YapLibrary/`: the app's library, kept in the desktop's `yapstack.db` schema through the `full` build of `crates/yapstack-mobile-ffi` (migrations from `yapstack-schema`, reads and full-text search from `yapstack-library`). Linked by the app only. Recordings on their way to a transcript stay in the device-local `recordings.json`; a finished transcript moves into the database, and its audio stays a device-local file named by its id. Each launch moves any transcribed recording the index still holds, which is how the first launch imports the old index and how a move cut short finishes. Meeting or voice note isn't in the desktop's schema, so it stays device-local in `recording-kinds.json`. Its tests run the desktop's `fts_match.json` vectors and an import cut short and relaunched. Notes are edited as Markdown (`YapStack/Screens/NoteEditor.swift`, with the editing rules in `YapCore/Notes/NoteMarkdown.swift`) and saved as the desktop editor's HTML through `markdown_to_note_html` in `crates/yapstack-library`; `vectors/note_markdown.json` pins that conversion for both Rust and the desktop editor. A save never writes an unchanged note, and the first save of each visit keeps the note it replaces in `note_versions`.
- `YapStack/Theme.swift`: the palette is the system's monochrome label, fill and background colours plus one hue, capture amber (`Colors.xcassets`), which means a recording is in progress and nothing else. Red is for errors only, and there is no green.
- `YapStack/Screens/SettingsView.swift`: Settings mirrors the desktop's settings pages. `Packages/YapCore/Sources/YapCore/Settings/` holds the search index (the desktop's keywords and ranking) and `DictationSlot` with the desktop's default slots, which `Tests/Fixtures/dictation-slots.json` pins (see `Tests/Fixtures/README.md`).
- `Packages/YapCore/Sources/YapCore/AI/`: AI providers and the AI rewrite, made in Swift. One OpenAI-compatible client (`OpenAIClient.swift`) covers OpenAI, OpenRouter, Ollama, LM Studio and llama.cpp on the computer, and custom servers; Apple's on-device model is its own kind (`OnDeviceModel.swift`). `Resolver.swift` is the desktop's model resolver, checked against its vectors in `Tests/Fixtures/model-resolver-vectors.json`. `ModelCatalogue.swift` applies the desktop's model catalogue (`Sources/YapCore/Resources/model-catalogue.json`, a verbatim copy of `apps/desktop/src/lib/model-catalogue.json`): what each picker offers up front, what it folds into More and Older models, and which models it leaves out because they can't write text, checked against `Tests/Fixtures/model-catalogue-vectors.json`. A failed rewrite keeps the text and says why; nothing ever tries another provider. Storage is shared with the keyboard by design: provider records (no keys) and slots are JSON in the App Group (`Settings/ai-config.json`, `Settings/dictation-slots.json`), and each key is a Keychain item (service `dev.yapstack.ai-provider`, account = the provider's device-local id, `AfterFirstUnlockThisDeviceOnly`) in the App Group's access group, which every target already holds. Only the app writes them. The screens are in `YapStack/Screens/Settings/`.
- `Packages/YapCore/Sources/YapCore/Chat/` and `YapStack/Screens/ChatSheet.swift`: AI chat over one session, as the desktop's chat bar without its tools. The model reads the transcript in the desktop's chat lines and the notes as Markdown, built and cut to a budget by `chat_context` in the `full` FFI build (`crates/yapstack-mobile-ffi/src/chat.rs`): the desktop sends everything and documents about 100k tokens, so the iPhone allows 400,000 characters, and 6,000 for Apple's on-device model. The notes come first; the transcript keeps whole lines from the start, and the chat says where it stops. The system prompt is the desktop's without the tools. A chat uses its own model (the pill, kept in `chat_context_settings.model_ref`) or the default model, as typed desktop chat does, and streams the answer. Messages are `chat_messages` rows keyed by the session id, the desktop's `context_key`: the question is saved before the request, the answer once it has arrived, and a failure saves nothing, says why and offers Retry, never another provider.
- `Packages/YapCore/Sources/YapCore/Level/`: the audio-to-level mapping, envelope and peak-bin waveform summary every level graphic shares. `Tests/Fixtures/level-vectors.json` holds the vectors each platform's helper must reproduce.

## Live Activity budget

ActivityKit limits what an activity can carry and how often it changes, so the level never streams to it:

- Each update's content state must stay under 4 KB. Ours is a phase plus 24 one-byte bars, about 100 bytes.
- The system throttles frequent updates from the app and may drop them, and every animated change must finish within 2 s.
- On an always-on display the system stops animating, so the strip lies flat rather than showing stale peaks.
- An activity ends on its own after 8 hours.

`CoarseLevels` folds the 15 Hz level into one bar per 2 s window, the loudest level in it quantized to six steps. The app pushes an update only when a window closes and the bars changed, so silence costs nothing. Phase changes (pause, resume, stop, transcript ready) update at once. Elapsed time is a self-updating `Text(timerInterval:)`, so the clock never needs an update.
