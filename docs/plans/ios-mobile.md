# YapStack on iOS: dictation keyboard, meetings app, Watch

Status: **draft for owner review** (2026-11-05). Research inputs: five Opus investigations (stack portability, feature inventory, iOS platform limits, competitor teardown, sync/AI). Raw reports live in the session scratchpad and are not committed.

## TL;DR

- **Feasible, and the FluidAudio work is what makes it so.** FluidAudio supports iOS 17+, runs Parakeet TDT v3 on the ANE on an iPhone 13 and later, and ships its own CoreML Sortformer diarizer. iOS calls it straight from Swift; the Rust sidecar and its `@_cdecl` shim stay desktop-only.
- **Architecture: native SwiftUI app + a narrow Rust core (UniFFI) for crypto, sync and the schema.** Tauri mobile is rejected: audio, ML, the keyboard and the Watch would all be native Swift anyway, and the React UI is desktop-shaped.
- **v1 is local-only, using the desktop's exact synced-table schema; v1.1 becomes a full sync peer.** A partial "transcripts only" peer doesn't work with the wire format (mixed-table ciphertext, rows quarantined forever).
- **The keyboard can't use the microphone (still true on iOS 27).** Every shipping dictation keyboard bounces to its containing app to record. Since iOS 26.4 there is no public way to send the user back; competitors coach a swipe right on the home bar. We design for that honestly instead of using private APIs.
- **Hard owner gates first:** AGPL-3.0 on the App Store, re-ruling "mobile keyboards: out of scope" from the Oct gap review, and the hosted relay (B1).

## What carries over and what doesn't

| Area | Desktop today | iOS |
|---|---|---|
| ASR | Rust sidecar → `@_cdecl` shim → FluidAudio | FluidAudio from Swift in the **main app**. Port ~300 lines of pure logic (retry ladder `parakeet.rs:784-880`, segment grouping `:886-935`, timestamp clamp `fluidaudio.rs:113-130`, text filters `engines/mod.rs:157-300`) with shared test vectors. |
| Live chunker / VAD | `live_transcription.rs` (~7k lines, Tauri/cpal-bound), ORT Silero | Rewrite on AVAudioEngine with the same constants (`:1854-1908`); FluidAudio `VadManager` (Silero on CoreML). |
| Diarization | Sortformer on ORT, effectively off (`parakeet.rs:407-427`) | FluidAudio `SortformerDiarizer` (CoreML, streaming). Needs an iPhone memory measurement; the +1.59 GB desktop spike figure was ORT. |
| Domain logic | **TypeScript**: `lib/db.ts` SQL, `lib/ai.ts` providers, `ai-prompts.ts`, ~30 chat tools in `ai-tools.ts`, slots in `appStore.ts` | Port to Swift. This is the bulk of the app work. |
| Schema + sync | Rust migrations `db.rs:649-1240` **plus** TS runtime patches/FTS `db.ts:237-572`; sync integration in an 11k-line `sync.rs` | Extract a `yapstack-schema` crate and a `yapstack-sync-client` crate, exposed via UniFFI. Consolidating schema ownership needs an ADR. |
| Crypto | Pure RustCrypto, stable toolchain | Should build for `aarch64-apple-ios` as is. Argon2 params stay locked (64 MiB, t=3, p=4); main app only, never the keyboard. |
| AI keys | localStorage (ADR 0003 interim debt) | Keychain from day one, `ThisDeviceOnly`, access group shared with the keyboard only if the keyboard ever needs it (v1: it doesn't). |
| Desktop-only | System audio, global hotkeys, synthetic paste, ducking, tray, updater | N/A on iOS. |

## Product 1: dictation keyboard

### Mechanics (constrained by the platform)

1. The keyboard extension (~50–60 MB memory budget, no mic) is a thin UI. It needs **Full Access** for the App Group and must still work as a plain keyboard without it (guideline 4.4.1).
2. Tap mic → the keyboard opens the containing app → the app starts a foreground `playAndRecord` session (UIBackgroundModes `audio`) → the user swipes back → the app keeps recording in the background, transcribes with FluidAudio, runs AI cleanup, and posts the result through the App Group + a Darwin notification → the keyboard `insertText`s it.
3. **Warm session.** After the first bounce the session stays live for a user-visible, short window, so the next dictations skip the bounce. Default short (owner call; Wispr defaults to 5 min), always shown, one tap to end. The orange mic dot is the honest cost.
4. **Bounce-free entry points from day one:** Action button, Control Center control, Lock Screen control, Shortcut/App Intent (`AudioRecordingIntent` requires a Live Activity for the whole recording). The keyboard then just inserts the result.
5. **Never lose audio.** A failed transcription or cleanup keeps the audio and offers Retry.
6. **No silent AI fallback.** If cleanup fails, insert nothing automatically: show "Your AI provider didn't respond: insert raw / retry", and keep "transcribed on this iPhone" visually distinct from "provider unreachable". (Desktop violates this today: `useDictation.ts:451-484` pastes raw text and only `console.error`s. Fix it on desktop as a standalone bug PR.)

### Design direction (input to the impeccable pass, not final)

The reference has two dense control rows. Cut to the essentials:

- **Idle:** the normal keyboard plus one mic affordance and one current-slot chip ("Clean", "Casual", …). Long-press the mic to open history.
- **Recording:** a single calm bar: live waveform, ✕ cancel, a large Done/Insert. No pause, no always-on timer (show elapsed time only past ~30 s), no separate keyboard toggle.
- **After insert:** a transient chip for ~5 s: **Undo** (deletes the inserted text via `textDocumentProxy`) and **Raw** (swaps to the stored raw transcript). Then it gets out of the way.
- **First run:** an honest one-time "swipe back to your app" coach, plus a prompt to set up the Action button.

Keyboard tones are **dictation slots**: each one is a prompt plus an optional AI Profile; there is no separate tone setting. Mobile needs message-oriented default slots: both current defaults say the output "will be sent to an LLM as a prompt", which is wrong for texting. Candidates: Raw, Clean, Casual message, Email, Engineer.

## Product 2: meetings app (Granola-style)

Priorities, in order:

1. **One-tap capture** from the Lock Screen, Control Center, the Action button and a Live Activity/Dynamic Island timer (8 h active limit).
2. **Notes-first live view:** typed notes alongside a live transcript; resume across interruptions (calls, Siri) using the new iOS 27 audio-session lifecycle notifications.
3. **Calendar "Coming up"** via EventKit (all calendars, not only Google like Granola), with a reminder just before the meeting starts.
4. **In-person-first positioning.** iOS can't capture other apps' audio and CallKit exposes no call audio; speakerphone into the mic is the honest limit.
5. **Summaries and chat over meetings** with BYO AI plus an on-device option (Apple Foundation Models, 4k context: fine for cleanup, chunk for summaries). Never switch from on-device to cloud automatically.
6. **Templates that can be made on mobile**, search (FTS rebuilt locally), share-sheet export.
7. **Speaker separation** via FluidAudio Sortformer, behind a measured memory gate. Without it a phone transcript has no "you vs them": desktop gets that from separate mic and system channels.

## Product 3: Apple Watch (later, thin)

Start/stop/mark the iPhone recorder plus a complication. On-watch recording is possible but fragile (foreground start, screen-off issues). Transfer with `WCSession.transferFile` and transcribe on the phone. No on-watch ASR (no FluidAudio or SpeechTranscriber on watchOS; 75 MB app cap).

## Model delivery

- iOS encoder bundles: ~446 MB (int8), ~299 MB (int4). ADR 0008 pins int8 `Encoder_v2` on Mac, but FluidAudio documents an int8 encoder that fails to load on A16 and recommends fp16 on iOS. **The iOS variant is gated by an AE-G1-equivalent run on real A-series devices**, never by assumption.
- Deliver via Apple-hosted Background Assets (iOS 26+), stored in the App Group's Application Support folder. Load only in the main app.
- `SpeechTranscriber` (iOS 26+) is a possible zero-download fallback **only as an explicit user choice**, never an automatic substitute.

## Phases and gates

**G0: spikes (go/no-go, before any product code)**
- G0.1 Encoder on iPhone: `Encoder_v2` int8 vs fp16 vs int4 on A15, A16 and A17/A18: loads, cold compile time, WER vs the desktop corpus (AE-G1 bar), zero empty/truncated outputs, word timestamps.
- G0.2 Endurance: 60 min of live Parakeet in the background on an A15: memory peak, thermal state, battery per hour.
- G0.3 Keyboard round trip: the bounce, warm session, Darwin notification and insert on iOS 27, measured end to end, plus a TestFlight/App Review probe.
- G0.4 cr-sqlite for `aarch64-apple-ios`: patch the nested build to pass `--target` (`yapstack-sync/build.rs:79-121`) on the 2023-10-05 nightly with current Xcode. Fail → the engine upgrade path changes the protocol and needs an ADR.

**M1: local-only v1.** SwiftUI app + keyboard: dictation slots, history, undo/raw, the Action button/Control Center/Shortcut entry points, mic-only meetings with a live transcript, notes, BYO AI summaries, Keychain keys, model download. The exact desktop schema, no sync.

**M2: meetings depth.** Calendar, templates, speaker separation (if G0 memory passes), the Foundation Models provider.

**M3: sync peer (v1.1).** Schema + sync-client crates via UniFFI, device approval on the phone, settings sync (needed for slots to follow users), a phone-friendly audio lane (no forced upload of all local audio, an evicting cache).

**M4: Watch.**

## Desktop work that both platforms need (start in parallel)

1. Surface dictation AI failures (bug; owner already ruled Q-AI1/AI3).
2. Settings sync (slots/prompts are localStorage-only, `appStore.ts:3316`).
3. Schema single-ownership ADR (Rust migrations vs TS patches).
4. Extract `yapstack-schema` and `yapstack-sync-client` crates out of `sync.rs`.
5. AI keys into the Keychain (retires ADR 0003's debt).
6. Relay compaction ratification: a new phone otherwise replays ~490 MB.

## Owner decisions needed

1. **AGPL-3.0 on the App Store.** A known terms conflict; needs counsel before any submission. Options: dual-license the iOS target, a contributor-agreement relicense, or distribute outside the App Store (EU only).
2. **Re-rule scope.** The Oct 2026 gap review says "mobile keyboards: out of scope".
3. **Hosted relay (B1).** App Store users can't self-host; M3 depends on it.
4. **Return-to-app.** Recommendation: public API only, with a swipe-back coach. Private-API tricks (`_UIRemoteKeyboards`, swizzling) risk rejection and breakage.
5. **Warm-session default length** and whether it shows a Live Activity.
6. **iOS minimum.** Recommendation: iOS 26 (Background Assets, SpeechTranscriber, Foundation Models). FluidAudio alone would allow 17.
7. **Watch in v1 or later.** Recommendation: later.
8. **Analytics on iOS.** Recommendation: zero in the keyboard, and the privacy label and README "what leaves your device" table updated for the app.

## Known gaps in the research

- I couldn't identify the keyboard in the reference screenshots; a store link would settle it.
- There are no measured iPhone memory/thermal numbers for an hour of Parakeet; G0.2 exists for this.
- Nothing has been built for iOS yet: this Mac has no iOS SDK or Rust iOS targets installed, so cross-compile findings come from reading the code.
- I didn't have the iOS 27 UIKit release notes; there's no evidence of a new keyboard mic API, but that is absence of evidence.
