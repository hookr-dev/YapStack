# Architecture

## Overview

YapStack is a desktop app for real-time audio capture and transcription. Built with Tauri v2 (Rust backend) + React 19 (TypeScript frontend). Audio is captured via `cpal`, stored in lock-free ring buffers, exported to WAV, and transcribed by a sidecar process running **NVIDIA Parakeet TDT v3** (parakeet-rs + ONNX Runtime, 25 European languages, optional Sortformer speaker diarization). Parakeet is the only engine (Whisper was removed per ADR 0005). The sidecar is spawned with `--engine parakeet` and dispatches IPC requests through a `TranscriptionBackend` trait, so adding another engine is one feature flag plus one impl. Sessions and segments are persisted to SQLite through a repo-owned command layer (`db_service`, single writer + reader pool); when the optional `sync` feature is enabled the same database is CRDT-tracked (cr-sqlite) and synchronized end-to-end-encrypted through a self-hosted blind relay — see `CRYPTO_SPEC.md` for the cryptographic design and `self-hosting.md` for running the relay.

## Workspace Layout

```
yapstack/
├── Cargo.toml                  # Workspace root
├── crates/
│   ├── yapstack-common/           # Shared types, config, IPC protocol
│   ├── yapstack-audio/            # Audio capture, ring buffers, mixing, WAV export
│   ├── yapstack-transcription/    # Model management, sidecar client
│   ├── yapstack-transcription-sidecar/  # Standalone Parakeet inference binary
│   ├── yapstack-crypto/           # E2E primitives: AEAD envelopes, KDFs, roster signing, device pairing, vault-key rotation (the relay's part is built, no app uses it yet), KATs
│   ├── yapstack-sync/             # Sync engine: CRDT capture/merge, outbox, audio blobs, transport
│   ├── yapstack-sync-client/      # What every app shares to talk to a relay: session type and its sealed file, device identity, turning sync on and recovering from a stop halfway, requests, renewing the sign-in, the sync loop, sync status and wake-ups, what a device remembers about each account and its signed device list, saving a sign-in, the pairing requests to the relay, the new device's side of pairing up to its owner's answer, probe, key wrapping, device-list checks
│   ├── yapstack-schema/           # Local SQLite schema: migration list, open policy, read-only open
│   ├── yapstack-duplicates/       # Which microphone lines repeat the system audio
│   ├── yapstack-library/          # Read-only queries over the local library, for agent access, search and stats
│   ├── yapstack-mcp/              # Read-only stdio MCP server binary over yapstack-library
│   ├── yapstack-server/           # Self-hostable blind relay (axum + Postgres + MinIO)
│   └── yapstack-entitlements/     # Typed quantitative limits (Limit::Unlimited | Max) + admin contract
├── apps/
│   └── desktop/
│       ├── src/                # React frontend
│       └── src-tauri/          # Tauri backend (commands, state management)
└── scripts/
    ├── build-sidecars.sh                  # Wrapper: builds every bundled binary
    ├── build-transcription-sidecar.sh     # Build the transcription sidecar for target triples
    ├── build-mcp-server.sh                # Build and stage yapstack-mcp for target triples
    ├── staging.sh                         # Shared helpers for staging binaries into binaries/
    └── download-test-fixtures.sh
```

## Crate Dependency Graph

```
yapstack-desktop
├── yapstack-audio
│   └── yapstack-common
├── yapstack-transcription
│   └── yapstack-common
├── yapstack-common
├── yapstack-library
│   ├── yapstack-duplicates
│   └── yapstack-schema
├── yapstack-schema
└── (feature `sync`) yapstack-sync-client
    ├── yapstack-sync
    │   ├── yapstack-crypto
    │   └── yapstack-common
    ├── yapstack-crypto
    └── yapstack-common
    (+ yapstack-sync directly, for the engine)
    (+ yapstack-crypto directly, for the auth ceremonies)

yapstack-transcription-sidecar (standalone binary)
└── yapstack-common

yapstack-mcp (standalone binary, bundled beside the app)
└── yapstack-library (read-only queries, no Tauri)
    ├── yapstack-duplicates
    └── yapstack-schema

yapstack-server (standalone binary, the relay)
├── yapstack-common
├── yapstack-crypto (verifier hashing, roster/proof verification — never decrypts content)
└── yapstack-entitlements
```

`yapstack-transcription-sidecar` is a separate binary, not linked into the desktop app. It communicates via JSON-line IPC over stdin/stdout.

## Module Responsibilities

### yapstack-common
Shared types used across all crates. No business logic.
- `audio.rs` — `deinterleave_to_mono()`, `resample()` (rubato sinc, no-op when from_rate == to_rate). Used by `yapstack-audio` internally, `live_transcription.rs` directly, and the Parakeet/Sortformer backends in `yapstack-transcription-sidecar`.
- `config.rs` — `AppConfig`, `AudioConfig` (only `capture_history_seconds`), `TranscriptionConfig` with serde
- `types.rs` — Domain types (`CaptureState`, `CaptureSource`, `PermissionStatus`, `EngineKind`, etc.). `TranscriptSegment` carries an optional `speaker_id` for Parakeet+Sortformer output. IPC protocol (`SidecarRequest`, `SidecarResponse`) is engine-agnostic; `Transcribe` carries an optional `diarization: bool`.
- `engines.rs` — Static `engine_catalogue()` exposing `EngineDescriptor { kind, display_name, languages, supports_diarization }` per engine (one entry today: Parakeet). Single source of truth for engine capabilities + supported languages, consumed by both backend validation and the frontend (via the `get_engine_catalogue` Tauri command).
- `hallucination.rs` — Two-tier filler/outro pattern tables: `is_always_reject(text)` (canned outros, dropped at any confidence) and `is_marginal_reject(text)` (short fillers, dropped only at low confidence by the caller).

### yapstack-schema
The local `yapstack.db` schema (ADR 0014). Pure Rust on `rusqlite`; no Tauri. Depended on by the desktop app, `yapstack-library` and the iPhone's `yapstack-mobile-ffi`.
- `migrations.rs` — `migrations()`, the numbered migration list, with `Migration`, `MigrationKind` and `SchemaObject`.
- `runner.rs` — `run_migrations`, the one runner, for the desktop's library and the iPhone's. It applies the versions a library hasn't recorded in `_sqlx_migrations` (`SQLX_MIGRATIONS_DDL`), each in a transaction with its record, and never reads the checksums older releases stored. The `sync` feature adds the cr-sqlite handling (SYNC_SPEC §4.3); the desktop's `sync` turns it on, the iPhone doesn't yet. The caller decides what a failure means: the desktop logs it and goes on (`db_service::run_migrations`), the iPhone refuses to open the library, and refuses one newer than itself.
- `search_index.rs` — how `segments_fts` rows are numbered by session (ADR 0015), and `renumber_step`, the resumable step that moves the rows of a library from before v33. The desktop runs it on a background thread after launch (`DbService::renumber_search_in_background`).
- `lib.rs` — the open policy: `apply_pragmas` (WAL, `foreign_keys`, `BUSY_TIMEOUT`), and `open_read_only` for processes other than the app, which refuses a database migrated past `newest_version()`.

### yapstack-duplicates
Finds the microphone lines that are copies of the system audio, as happens when a call plays through speakers (ADR 0016). Pure Rust: two lists of timed lines in, a verdict per microphone line out; no database, no Tauri.
- `lib.rs` — `match_lines` and `Settings`, the one place for its thresholds. Words are matched in order within a short time window. A copy has no words of the user's own; one that has is `Partial` and is never hidden. Lines under four words count only inside a run of copies.
- `words.rs` — Unicode words; text without spaces is compared by character.

### yapstack-library
Read-only queries over `yapstack.db`. The app passes its own connection for search, stats and copied lines. `Library` is for processes other than the desktop app (ADR 0009): every call opens its own connection through `open_read_only`, with a 2 s busy timeout and a 3 s call budget, and drops it before returning. It refuses to open during the sync cutover swap.
- `view.rs` — `View`: the kinds a client sees, whether pasted or copied dictations and raw dictation text are included, and hidden folders with their descendants. While any folder is hidden, a note dictation whose session is gone is hidden too. Applied as SQL predicates inside every query.
- `sessions.rs`, `search.rs`, `transcript.rs`, `notes.rs`, `dictations.rs`, `status.rs` — the bounded, paged queries. Search goes through the FTS5 tables; `EXPLAIN QUERY PLAN` tests pin index use.
- `search.rs`, `fts.rs` — the search (ADR 0015). Any word matches. Every result, whatever its kind, is scored on one scale: how rare the query's words in that passage are, plus how much its whole session (transcript, notes and title together) is about them for its length. A fixed order above that puts a passage with everything typed first, then a passage with every word, then (for up to three significant words) a session with every word somewhere, then a quoted phrase. In longer queries a session has every word by chance too often for that to lead. Word rarity counts visible matches only. `search(&Connection, …)` takes the caller's connection, as the app does for ⌘K and AI chat (`commands/search.rs`); `Library::search` opens one, for the agent server.
- `time.rs` — `Window`: `when` keywords and ISO bounds in local time, echoed back with each result.
- `stats.rs` — the person's own dictation and recording stats, for the app's Stats page. Takes the app's connection and the time now, whose zone decides the days. No text leaves it: words are counted in memory. See [Personal stats](#personal-stats).
- `copied_lines.rs` — reads a session's lines and has `yapstack-duplicates` find the copies, for the app's review and for `conversation.rs`.
- `conversation.rs` — the person's own part in a recorded call, and their share of recent ones. See [Personal stats](#personal-stats).
- `markdown.rs` — note HTML to Markdown; segment pills become `[seg:ID]`.
- `speakers.rs` — the speaker-label rule the app's TypeScript also implements; `vectors/speaker_labels.json` runs in both cargo and vitest.
- `fixture.rs` (feature `fixture`) — a migrated library on disk for tests.
- `agents.rs` — `Access`: reads the app-owned `agents.json` (master switch, default view, per-client views) and fails closed when it is missing, unreadable or of another version.
- `connections.rs` — which AI apps are connected. `register` (the server) locks a new file in `agents-connected/` for as long as its client stays connected; `connected` (the app) counts the held locks per client and deletes free files older than a minute.

### yapstack-mcp
The `yapstack-mcp` stdio MCP server (ADR 0009). It ships as a second `externalBin` beside the transcription sidecar (`Contents/MacOS/` on macOS, the install directory on Windows) and speaks MCP, not the sidecar IPC. Each AI app launches its own copy with `--client <id>`. It opens no port and links no HTTP, TLS or socket crate (`scripts/check-mcp-no-network.sh`, run in CI).
- `server.rs` — the `rmcp` handler. Every request re-reads `agents.json`; when access is off only `yapstack_status` is listed, with no prompts or resources. A watcher checks the file every 2 s and sends the tool, prompt and resource `list_changed` notifications. Library calls run on the blocking pool.
- `tools.rs` — the six read-only tools: names, descriptions, argument schemas (unknown arguments are refused) and their mapping onto `yapstack-library`. Responses are capped at 100,000 characters.
- `prompts.rs` — seven prompts (`recap-day`, `last-meeting`, …), each a request in the person's voice naming the tools to use. A prompt is listed only when the view holds a kind it needs.
- `resources.rs` — `yapstack://` Markdown resources (`today`, `day/{date}`, `session/latest`, `session/{id}`, `dictations/recent`), capped at 50,000 characters, and the skill (`skill/SKILL.md` plus references, from `crates/yapstack-mcp/skill/`).
- `instructions.rs` — the `initialize` instructions and the description of a client's view.
- `activity.rs` — appends one line per tool call, prompt or resource read to `agents-activity.jsonl`: time, client, what was asked for by name, result count, returned ids. No query text, no content.
- `main.rs` — once the client has initialized, registers it through `yapstack_library::connections` on its own thread. A failure goes to stderr and never delays a request. The app's Test button, known by its MCP client name, isn't registered.

### yapstack-audio
All audio capture and processing. Core of the application.
- `ring_buffer.rs` — Lock-free SPSC ring buffer for real-time audio. `UnsafeCell` + atomics. Producer API is zero-alloc (safe for audio callbacks). Consumer API allocates snapshots, including bounded `snapshot_range()` reads for hard stop boundaries.
- `device.rs` — Device enumeration via `cpal`
- `mic.rs` — Microphone capture stream management. `stream_error: Arc<AtomicBool>` for cpal error propagation.
- `system/` — System audio capture (macOS via cpal loopback on default output device, Windows stub, fallback `Unavailable`)
- `manager.rs` — `AudioManager` orchestrates mic + system capture and exposes the position-based extraction API (`buffer_positions`, `extract_since`, `extract_since_until`, `extract_sources_since`, `peek_energy_rms`) consumed by the live-transcription loop. Stream restart (`restart_mic`, `restart_system_audio`) preserves ring buffers across device rebinds.
- `mixer.rs` — Pure functions for mixing mic + system audio with gain/normalization
- `export.rs` — WAV file export via `hound` (16-bit PCM, f32 clamping). `SessionWavWriter` for incremental streaming WAV during live sessions.
- `capture.rs` — Data types: `BufferPositions`, `SeparateExtraction` (the position-based extraction shapes consumed by the live-transcription loop)
- `error.rs` — `AudioError` enum with `From` impls for cpal and hound errors

### yapstack-transcription
Model management and sidecar client. No parakeet-rs / ort dependencies — those live entirely in the sidecar.
- `model.rs` — `ModelManager` manages two model families downloaded from HuggingFace, plus legacy-file cleanup. Downloads are not hash-verified yet: a file counts as present when it exists (pinning sha256s in `ParakeetVariant::files()` is planned with the next variant change). A second download of the same destination while one is running is refused with `DownloadInProgress`, because both would write the same `.download` temp file:
  - **Parakeet** (multi-file ONNX bundle in `models_dir/parakeet-<variant>/`): `ParakeetVariant::TdtV3Int8` everywhere, plus `TdtV3CoreMl` (a folder of FluidAudio `.mlmodelc` bundles, the recommended variant on Apple silicon, ADR 0008), `parakeet_model_dir`, `parakeet_is_available` (checks all required files), `download_parakeet` (loops over the variant's `files()` list, skipping files already on disk), `delete_parakeet`, `ensure_parakeet`.
  - **Sortformer** (single ONNX file, ~50MB): `SortformerVariant::V2_1`, `sortformer_model_path`, `download_sortformer`, `ensure_sortformer`.
  - **Unused files** left by earlier releases (Whisper GGML weights `ggml-{tiny,base,small,medium}.bin`, the GGML Silero VAD `ggml-silero-v6.2.0.bin`, the fp32 `parakeet-tdt-v3/` bundle and the int8 bundle's `nemo128.onnx`): `remove_unused_model_files` deletes them once at startup and logs each removal; a failed delete is a warning.
- `client.rs` — `TranscriptionClient` spawns the sidecar process and communicates via JSON-line IPC. `spawn()` takes `engine: EngineKind`, `model_path`, and `sortformer_model_path?`. `transcribe_with(audio, language, diarization)` exposes the per-call diarization flag. `respawn()` re-spawns the sidecar preserving engine + all paths + `next_id`.
- `error.rs` — `TranscriptionError` with variants for download, sidecar, timeout, IO, HTTP

### yapstack-transcription-sidecar
Standalone binary. Reads JSON-line requests from stdin, writes responses to stdout. Logging goes to stderr.

**CLI**: `yapstack-transcription-sidecar [--engine parakeet] [--model PATH] [--sortformer-model PATH]`. `--engine` defaults to `parakeet`; any other value is a startup error (exit code 2).

**Architecture**: `engines/mod.rs` defines a `TranscriptionBackend` trait + shared text-cleanup helpers. The one concrete impl is `engines/parakeet.rs` (ParakeetTDT + Sortformer post-pass + ORT EP selection). `main.rs` is a thin IPC dispatcher that builds the backend at startup and forwards every request through the trait. A `--no-default-features` build has no engine, and every IPC request returns `no transcription engine compiled in`.

**Parakeet backend (`engines/parakeet.rs`)**: Loads `ParakeetTDT::from_pretrained(model_dir, exec_config)` from a directory containing `encoder-model.onnx` + `encoder-model.onnx.data` + `decoder_joint-model.onnx` + `vocab.txt`. Resamples audio to 16 kHz mono via `yapstack_common::audio::resample` before calling `transcribe_samples` (parakeet-rs 0.3.5 rejects other rates despite its docs). Token-level timestamps grouped into segments at 0.5 s silence gaps + 12 s soft cap. Segments pass through `should_include_segment(text, confidence)`: drops empty / bracketed-token text, low-confidence repetition loops (< 0.7), anything below 0.4, `is_always_reject` matches, and `is_marginal_reject` matches below 0.6.
- **ORT execution provider** selected at startup via `YAPSTACK_PARAKEET_ACCEL=auto|cpu|webgpu` env var. `auto` resolves per model graph and platform: graphs whose heavy ops all run on WebGPU (the fp32 export) use WebGPU everywhere; the default int8 bundle (dynamic quantization, ~20% of heavy ops on WebGPU) runs on CPU on macOS, where WebGPU measured half CPU speed, and on WebGPU on Windows, where Gate C measured it faster than CPU. The placement table and policy live in `gpu_placement` / `resolve_auto` in `engines/parakeet.rs`. WebGPU registration is strict: an EP-init failure falls back to CPU explicitly, logged as `live_accel_fallback` with an honest `accel` label, so the sidecar never returns "no model loaded".
- **Sortformer post-pass** (when `Transcribe.diarization=true` and the sidecar was spawned with `--sortformer-model`): runs Sortformer on the same resampled 16 kHz audio, returns `Vec<SpeakerSegment>` with sample-range + `speaker_id`. `assign_speakers()` maps speaker ranges onto produced transcript segments by maximum-overlap (samples → ms → segment range overlap) and populates `TranscriptSegment.speaker_id`. Sortformer model is loaded lazily on first diarization request to avoid the cost when diarization is off.

### yapstack-desktop (Tauri app)
Tauri commands layer. Thin wrappers that convert between domain types and DTOs (with `specta::Type` for TypeScript generation).
- `commands/error.rs` — `CommandError` tagged union with 6 error kinds (`Audio`, `Transcription`, `NotInitialized`, `InvalidInput`, `NotFound`, `Internal`). All Tauri commands return `Result<_, CommandError>`. `From` impls for `AudioError`, `TranscriptionError`, `std::io::Error`.
- `commands/audio.rs` — Device listing, capture start/stop, capture status, buffer info, `peek_capture_energy` (RMS readout used by the recording beacon). `MixConfigDto::sanitized()` validates gain values at the command boundary.
- `commands/capture.rs` — Audio cleanup commands only (`delete_audio_files` for per-part cleanup, `delete_session_wav` for legacy session-glob cleanup). Session lifecycle and audio finalization are owned by `commands/live_transcription.rs`.
- `commands/transcription.rs` — Model management, transcription, sidecar lifecycle. Locks released before async I/O.
- `commands/live_transcription.rs` — Real-time transcription controller with per-source VAD (`SourceVadState`), concurrent backfill processing (Silero-driven `vad_chunk_historical_audio` shares boundary choices with the live loop), stream health monitoring with auto-restart. Shared `TranscriptionContext` struct for immutable config passing. Clones an `Arc<TranscriptionScheduler>` from app-level state at session start; the scheduler outlives every session. Each runtime carries a `LiveSourceKind` (`Session` or `Dictation`) that's threaded onto every emitted event so the frontend routes by source kind, not by string-matching session ids. Two-slot runtime state (`session`, `dictation`) with `Idle | Starting | Running | Stopping` lifecycle so the same kind can't double-start during finalization. Streams session WAV incrementally via `SessionWavWriter`.
- `commands/transcription_scheduler.rs` — Long-lived single-worker priority queue in front of the sidecar lane (`FinalFlush > Dictation > Live (mic/system round-robin) > Backfill`, backfill gated while *any* producer bit in `{LiveMic, LiveSystem, Dictation}` is set). Constructed once at engine init and shared by every live runtime. Sole caller of `TranscriptionClient::transcribe_with`, which makes sidecar respawn race-free. `submit()` returns `Result<Receiver, SchedulerError>` and rejects with `Shutdown` once terminal so racing `Arc<Scheduler>` clones can't enqueue into a dead worker. See "Transcription Scheduler" below.
- `commands/dictation.rs` — `clipboard_paste` command for voice dictation output. Writes text to system clipboard via `pbcopy` (macOS) or `clip` (Windows), optionally triggers auto-paste via `osascript` keystroke simulation.
- `commands/duplicate_lines.rs` — Finds, hides and brings back one session's duplicated microphone lines (ADR 0016). Marks lines in `auto_hidden_by`; never touches text, audio or the user's own `hidden`.
- `commands/system_volume.rs` — `apply_volume_duck`, `restore_volume`. Generic system-output volume control wrapping the `system_volume` mechanism module. Policy of *when* to duck lives in callers (currently dictation only); the commands themselves know nothing about dictation.
- `system_volume.rs` (mechanism, not a command module) — Snapshots `(device_id, level)` on first apply so restore targets the *originally* ducked device even if the default output changes mid-session (AirPods connect, USB DAC unplug). Only ever lowers — never raises — so a user already below the target is left alone. macOS uses CoreAudio FFI against `kAudioHardwareServiceDeviceProperty_VirtualMainVolume`; Windows / Linux are no-op `Unsupported` stubs behind the same trait.
- `commands/agents.rs` + `agents/` — Settings → Agents (ADR 0009). `agents/setup.rs` writes each AI app's setup text pointing at the bundled `yapstack-mcp`, and refuses while macOS runs the app translocated or from the disk image. `agents/handshake.rs` is the Test button: it launches the server, runs MCP `initialize` and `tools/list`, and returns a verdict without calling a tool. `agents/activity.rs` reads, follows and trims `agents-activity.jsonl`; every trim and clear goes through its `ActivityLog`, so following the log never replays old lines. `agents/monitor.rs` polls once a second off the UI thread and emits `agent-connections` (the switch, and each connected app with its session count and last successful read) when it changes, and `agent-requests` with the requests logged since the last poll. `AgentIndicator` in the title bar and Settings → Agents show both. The commands write `agents.json` through `yapstack_library::agents::AgentsSettings`, the same type the server reads, and never touch another app's configuration.
- `commands/mod.rs` — `show_overlay_panel`, `hide_overlay_panel` commands (cfg-gated: macOS uses NSPanel via `tauri-nspanel`, non-macOS falls back to WebviewWindow show/hide); each emits `overlay-panel:visibility`. `get_autostart_enabled`, `set_autostart_enabled` commands via `tauri-plugin-autostart`.
- `commands/ambient.rs` — `fit_ambient` places the `ambient` window: a notch extension on the notched screen, a pill under a display's menu bar elsewhere on macOS, a pill above the taskbar on Windows. The display is chosen per fit (`choose`: home to the notch when idle, the active display when something appears, pinned while shown; the active display is the one the pointer or, on macOS, the frontmost app's window moved to last, from `pointer_display::Recency`). Pure, unit-tested geometry (`notch_rect`, `taskbar_anchor`, `frame_at`, `menu_bar_inset`, `choose`, `window_point`). The window lets the pointer through outside the shape's rect on every platform: a pure `hit_test` (4 pt hover hysteresis) decides hover and clicks, driven by `NSEvent` mouse-moved monitors on macOS and by a 33 ms pointer poll elsewhere that runs only while the window shows a shape and toggles `set_ignore_cursor_events`.
- `commands/pointer_display.rs` — The display under the mouse pointer. Overlays are carried onto it when they show, and while the torn-off Insight card or a non-resting ambient surface is shown, a pointer watch (4 Hz, only while one is) moves them once the pointer has stayed 300 ms on another display. Pure, unit-tested `display_containing`, `carry` and `Settle`.

## Data Flow

### Audio Capture
```
Microphone/System Audio
    → cpal callback (real-time thread, zero-alloc)
    → AudioRingBuffer.write() (lock-free, Release ordering)
    → AudioRingBuffer.snapshot() (app thread, Acquire ordering)
    → Vec<f32> samples
```

### Session Capture
```
start_live_transcription(config with session_id, audio_save_location?, audio_export_format)
    → Resolves the audio dir: audioSaveLocation if set, else $APP_DATA_DIR/audio/
    → Computes part_index from existing session_audio_parts rows for this session
      (0 for fresh sessions; N when resuming a session that already has parts)
    → Creates SessionWavWriter at $AUDIO_DIR/{session_id}.{part_index}.wav
    → Every 300ms: extract_since() from ring buffer → append to WAV file
    → On stop:
        1. Snapshot BufferPositions immediately and extend them by a short
           bounded tail grace, then bound all final reads to
           [last_flush_positions, stop_positions). Samples written after
           that boundary are ignored for this session.
        2. Final flush, then finalize per audioExportFormat:
           • format = "wav" → keep the WAV
           • format = "mp3" → re-encode at mp3Bitrate (lame) and DELETE the source WAV
        3. Register parent dir with TrustedAudioDirs so the audio-stream:// handler can serve it
        4. If config.persist_audio_part is true (default for real sessions),
           insert a session_audio_parts row from Rust (durable source of truth).
           Dictation passes false here because its synthetic session_id has no
           sessions row — the path is recorded against dictation_history instead.
        5. Emit "session-part-ready" with { session_id, part_index, file_path, format,
           duration_seconds, sample_rate }
        6. Empty recordings (0 samples written) emit "session-wav-error" instead and the
           file is deleted

No audio lost regardless of session length. Each Resume produces a new part; the FE
concatenates parts in part_index order for playback and seeking. There is no
separate "instant capture" or `start_session`/`end_session` Tauri surface — every
recording (including dictation) goes through the live transcription pipeline against
its own session id.
```

### Transcription
```
Frontend: init_transcription_client(engine, parakeet_variant?, enable_diarization)
    → Validates the engine's selected model is on disk; returns NotFound if not
    → For Parakeet+diarization, also ensure_sortformer() (auto-downloads ~50MB Sortformer ONNX)
    → spawns yapstack-transcription-sidecar with: --engine, --model, [--sortformer-model]
    → JSON-line IPC over stdin/stdout

Live transcription loop (one chunk):
    → TranscriptionClient.transcribe_with(audio_path, language, diarization)
    → sends {"type":"transcribe", ..., diarization} to sidecar stdin
    → sidecar dispatches via TranscriptionBackend trait:

      Parakeet backend:
        → loads WAV at native rate
        → resamples to 16kHz mono via yapstack_common::audio::resample
        → calls ParakeetTDT.transcribe_samples (EP resolved at load: Auto policy or env var)
        → groups word-level tokens into segments at silence gaps
        → if diarization=true: also runs Sortformer on the same audio,
          assigns speaker_id by max-overlap onto produced segments

    → returns {"type":"transcription", text, segments[* speaker_id], duration_ms}
    → TranscriptionResult { text, segments, duration_ms }
```

### Live Transcription
```
Frontend: start_live_transcription(config)  // config.source_kind selects slot
    → Validates source-kind invariants (Dictation must be MicOnly,
      backfill_seconds=0, persist_audio_part=false) and same-kind double-
      start is rejected unless the target slot is Idle.
    → Clones Arc<TranscriptionScheduler> from app-level TranscriptionSchedulerState
      (the scheduler is constructed once at init_transcription_client
      and outlives every session — see "Transcription Scheduler" below).
    → If source_kind == Dictation: snapshots the current mic write_pos into
      DictationOwnsMic.acquired_at, then sets DictationOwnsMic.flag = true.
      The session's mic-side live loop reads this on its next tick, flushes
      any pending session speech up to acquired_at as a Live chunk (rising
      edge), then suspends mic processing for the dictation window.
    → Creates TranscriptionContext (immutable: scheduler handle, app_handle, config, start time, dictation_owns_mic)
    → If config.session_id set: creates SessionWavWriter at $AUDIO_DIR/{session_id}.{part_index}.wav
      (audioSaveLocation if set, else $APP_DATA_DIR/audio/; part_index resumes from existing parts)
    → Spawns async task with two concurrent tracks:

    Track 1 — Backfill (if backfill_seconds > 0):
        1. Rewind cursors by backfill_seconds from current write_pos
        2. Extract historical audio per source into owned Vec<f32> (no longer
           reads the ring buffer after this snapshot — backfill is durable
           against ring-buffer churn for the rest of the session)
        2a. Score the last 15 s of it with Silero (carry_open_tail_into_live).
           If speech is still open at its end (the rewind started while
           someone was talking), backfill stops at that utterance's start
           and the live source begins already speaking from there, with its
           max-duration clock backdated and those frames recorded for length
           cuts, so the word under the seam isn't cut in two.
           A buffer cut short there ends at a point its own length cuts
           don't know about, so a last chunk under 2 s that follows a length
           cut joins the chunk before it before the quantum split.
        3. Run vad_chunk_historical_audio() over each source — same Silero
           state machine the live loop uses, so backfill and live share
           boundary choices and there's no quality gap at the seam
        4. Skip entirely silent windows (no chunk emitted)
        5. Split each historical chunk into the fixed backfill quantum (5 s)
           before scheduler submission. Sidecar inference is not preemptible,
           so this bounds the worst-case live delay from an already-running
           backfill job. Each split ends at the quietest Silero frame in the
           2 s before the quantum bound, not exactly on it (see the length
           cuts note in Track 2). No piece of a split chunk is shorter than
           2 s: when the rest would be, the bound is pulled in so the rest
           fills a piece, and no cut lands within 2 s of the piece's start
           (Parakeet decodes nothing for most shorter fragments of running
           speech).
        6. Submit each chunk to the scheduler at JobOrigin::Backfill
           priority, interleaved across sources (chunk 0 all sources,
           chunk 1, etc.), and *await each chunk's scheduler response*
           before submitting the next. In-order segment emission
           depends on this serial wait, so
           the submitter is what's actually doing the draining. The
           scheduler still admits Backfill jobs only when it has no
           FinalFlush/Live work queued and the live loop reports idle.
        7. Emit "live-segment" events with origin="backfill"
        8. Emit "backfill-complete" event when the submitter finishes (or
           immediately on session start if effective backfill is 0 — for a
           short ring buffer or a resumed session — so the FE's
           "backfill in progress" affordance always clears)
        9. Stop does *not* cancel the submitter; the live loop waits up to
           5 min for it to drain naturally. Chunks not yet submitted at
           that timeout are lost (they live in the submitter's stack as
           Vec<f32>, not on any durable queue), and the abort handle is
           the last-resort escape hatch for a wedged submitter.

    Track 2 — Live VAD loop (runs concurrently; per-call diarization gated on
              ctx.config.diarization; fixed Parakeet profile: 500 ms silence,
              10 s max chunk, 100 ms poll, 250 ms pre-roll):
        1. Poll every tuning.poll_interval (100 ms)
        2. Single lock: per-source extract_source_audio() for Silero +
           extract_since() for WAV flush. Raw mono samples, not RMS.
        3. Outside the lock:
            a. Write WAV samples (disk I/O doesn't hold AudioManager)
            b. Feed each source's samples through the shared Silero V5
               session via score_stream() — returns one probability per
               32 ms frame, maintained across polls by per-source LSTM
               state in SileroSource. SileroSource also keeps the last
               ~33 s of frame probabilities, each tied to the ring-buffer
               position of its audio, for choosing length cuts.
        4. poll_vad() per source, once per Silero frame — state machine
           iterates every probability so intra-poll speech isn't missed.
           Best-action summary (ForceChunk > Chunk > None) picked per tick.
        5. On VadAction::Chunk (silence detected), ForceChunk (max duration),
           or force-drain after a prior max-size slice:
            a. Extract the oldest contiguous max-size range from the source.
               A chunk ended for length (ForceChunk, or more audio waiting
               than one chunk holds) ends at the quietest Silero frame in
               the 2 s before the 10 s cap instead of on the cap, and the
               audio after that cut opens the next chunk. If a full chunk's
               worth or more remains, drain one chunk per source without
               growing the scheduler queue; a shorter carry-over keeps
               growing until a pause or the next cap. Status/pressure events
               report the remaining drain backlog so slow-sidecar catch-up
               is visible in the UI.
            b. write_wav_to_temp() → temp WAV
            c. Submit JobRequest to the scheduler at JobOrigin::Live
            d. Emit "live-segment" event with segments + metadata + origin
           Length cuts: a cut on the cap almost never lands in a pause
           (in a LibriSpeech replay none of 53 did; the median VAD
           probability at the cut was 1.0), and Parakeet often returns
           nothing for a chunk that starts mid-word. Live, backfill, and
           the backfill quantum split all pick the cut with
           `silero_vad::trailing_minimum_frame` (lowest probability in
           the trailing window, ties to the latest frame). Dictation
           flushes and the final flush at stop keep their exact bounds.
        6. On stop: set the live-busy scheduler gate, skip normal VAD polling,
           idle cursor advancement, stream-health restarts, and unbounded WAV
           flushing. Wait only for the bounded tail grace, copy final source
           tails only up to the stop boundary, then exit the loop.

    → After loop exits (cleanup):
        1. Copy final pending live chunks from [speech_start_pos, stop_positions)
           into memory before waiting on in-flight tasks. A source that
           wasn't mid-utterance first scores the audio Silero hadn't seen yet
           (its own stream, so the LSTM context carries over) and copies
           nothing if no frame reaches the speech threshold: otherwise the
           ~0.4 s of room tone (last poll + stop grace) often decodes as
           "Yeah.". A pending range under 0.35 s (the 250 ms pre-roll plus
           under 100 ms of speech) is skipped, as everywhere a chunk is
           dispatched. A range over one chunk is cut at the quietest recent
           Silero frame before each 10 s cap and never leaves a piece under
           2 s.
        2. Bounded final WAV flush from [flush_positions, stop_positions)
        3. Drain in-flight chunk tasks (15 s — they hold no
           Arc<TranscriptionClient> clones under the scheduler, so no abort
           phase is needed)
        4. Submit the copied final chunks at JobOrigin::FinalFlush so closing
           words outrank pending Live and Backfill work, then clear the
           live-busy gate so copied backfill can drain.
        5. Finalize per audioExportFormat (WAV kept / MP3 re-encoded + WAV deleted)
        6. Register the parent dir as trusted; if config.persist_audio_part is true (default),
           insert the session_audio_parts row from Rust. Dictation passes false here and stores
           the path on dictation_history instead. Then emit "session-part-ready" with
           { session_id, part_index, file_path, format, duration_seconds, sample_rate }
           (or "session-wav-error" on empty recordings)
        7. Wait for the backfill submitter task to finish (capped at 5 min).
           The submitter awaits each chunk's scheduler response before
           submitting the next, so this is a wait for actual transcription,
           not for an enqueue loop. Chunks not yet submitted at submitter
           abort time are not on any durable queue and are lost.
        8. Slot transitions to Idle. The scheduler is long-lived and
           keeps running across sessions / dictations; engine-level
           shutdown is the explicit `shutdown_transcription_client`
           command (gated on every runtime slot being Idle), which
           calls `scheduler.shutdown_client()` to drain the worker and
           tear down the inner TranscriptionClient.
    → Per-source VAD: SourceVadState tracks mic/system independently
    → Per-source accumulated_text (capped at 1000 chars) feeds LiveSegmentEvent.accumulated_text; no text prompt is sent to the engine
    → Stopped via oneshot channel from stop_live_transcription()
```

### Transcription Scheduler

`commands/transcription_scheduler.rs` is a single-worker priority queue in
front of the sidecar lane. The sidecar processes IPC requests serially on the
model side, so any two `transcribe_with` calls land in stdin FIFO order with
no way to prefer fresh live speech over historical backfill. The scheduler
fixes that.

**Priorities** (highest first):
1. `FinalFlush` — closing-words chunks emitted at session stop.
2. `Live` — real-time chunks during the session, with strict mic/system
   round-robin so neither source can starve the other in mixed mode.
3. `Backfill` — historical audio, drained only when the higher tiers are idle
   and the live loop has cleared the live-busy gate.

**Single-owner client.** The scheduler owns the sole `Arc<TranscriptionClient>`
clone for the duration of a session, which makes sidecar respawn race-free:
when a transcribe call fails and the sidecar is dead, the worker's
`Arc::try_unwrap` always succeeds because no other task holds a clone. The
older design had to fall back to "another task still holds the Arc, retry on
next chunk" branches — that's gone.

**Live-busy gate.** The live loop sets a scheduler guard while speech is
active, live/final chunks are in flight, a force-drain backlog exists, or stop
finalization is copying/dispatching bounded live tails. `Backfill` jobs remain
queued during that window even if the sidecar worker becomes free; `FinalFlush`
and `Live` jobs still dispatch immediately by priority.

**Stop semantics.** `stop_live_transcription()` carries a `StopRequest` with
the current `BufferPositions` extended by a short tail grace. The live loop
stops normal ingestion and stream health work, waits only for that bounded
tail window, copies final live tails from the stop-bounded ranges, flushes the
session WAV only up to the same positions, drains in-flight live tasks, then
submits the copied tails at `FinalFlush` priority. Only after those bounded
live tasks finish does it clear the live-busy gate so the backfill submitter
can drain. The live loop then awaits the backfill submitter's join (capped at
5 min); the submitter awaits each chunk's scheduler response before submitting
the next, so this wait is a wait for actual transcription to finish, not for
an enqueue loop to drain. Anything still in the submitter's `Vec<f32>` chunk
list at the join timeout is lost — there is no durable scheduler queue that
holds chunks the submitter never submitted. After the submitter exits,
the scheduler keeps running — it's now a long-lived app-level singleton
that outlives every session, so there's no client round-trip at session
end. The session simply finalizes its WAV, releases its busy bits via
the per-producer bitmask, and the slot transitions to `Idle`. Engine
shutdown happens via the explicit `shutdown_transcription_client`
command, which calls `scheduler.shutdown_client()` to drain the worker
and tear down the inner `TranscriptionClient`; that command is gated on
both runtime slots being `Idle`. Backfill audio captured into the
submitter's `Vec<f32>` is durable against ring-buffer churn for as long
as the submitter is alive; ring-buffer audio written after the bounded
stop tail is ignored for the stopped session.

**Concurrent dictation.** Hitting a dictation hotkey while a session is
recording opens a *mic-ownership window* in `DictationOwnsMic`: the
runtime captures the current mic ring-buffer write position as
`start_pos`, threads it into the dictation runtime's
`TranscriptionContext::dictation_start_pos`, and the dictation runtime
initializes its mic VAD cursor + WAV flush position there so audio
captured between hotkey press and live-loop spawn is included. The
dictation task's finalizer reads the final mic write position, calls
`close(end_pos)` to record a closed `[start, end)` window, and the slot
transitions to `Idle`. The session loop drives off the window list (not
edge-detection on a boolean), so a fast dictation that opens-and-closes
between two session polls still appears as a closed window and is
consumed by the next tick's window-handling block. The session's mic
dispatch is suspended while an open window exists; the WAV writer mutes
samples whose ring-buffer positions overlap any window. `MicOnly` mutes
to silence; `Mixed` zeros the overlap (loses system audio for the
dictation duration, documented as MVP behavior); `SystemOnly` is never
affected. The `JobOrigin::Dictation` priority tier puts dictation chunks
ahead of session live chunks in the scheduler queue.

**Job submission API.** `scheduler.submit(JobRequest { origin, source,
wav_path, language, diarization })` returns a
`oneshot::Receiver<JobOutcome>`. `JobOutcome` carries the
`TranscriptionResult` (or a `SchedulerError`) and the worker's `wall_ms`
for pressure telemetry.

**Pressure metrics.** The status surface exposes two related-but-distinct
numbers. `lag_seconds` is wall-clock minus the latest committed audio offset
and folds in *every* source of delay — chunking, scheduler queueing, sidecar
warmup, inference. `live_drain_backlog_seconds` is the source-local
already-captured audio that hadn't been dispatched yet at the moment a Live
chunk was sent; non-zero specifically attributes the slowness to the live tier
force-draining preserved audio because the sidecar is slower than realtime.
One can be zero while the other isn't, so both are kept.

### Stream Health Monitoring

Two coordinated paths recover from a Stream that's gone bad: a *symptom-based* in-loop watchdog for stream errors and stalls, and an *event-driven* device broker for OS device-change auto-failover.

**In-loop watchdog (`check_stream_health()`, every 300 ms tick):**
1. **cpal error callback flag** (instant) — each capture stream stores an `Arc<AtomicBool>` (`stream_error`) the cpal error callback flips on any stream error. Checked via `mic_has_stream_error()` / `system_has_stream_error()`.
2. **`write_pos` stall watchdog** (~2 s latency) — `SourceVadState` tracks `last_seen_write_pos` and `last_write_pos_advance`. Stall when `write_pos` hasn't advanced for `STREAM_STALL_THRESHOLD_SECS` (2.0 s).

The stall watchdog skips system audio on Windows, where nothing arrives while nothing plays. So when a restart of system audio fails in the middle of a Windows recording, the recording goes on without it until the next default-device change.

**Watchdog fields on `SourceVadState`**:
- `last_seen_write_pos: usize`, `last_write_pos_advance: Instant`, `restart_attempts: u32`.

**Device broker (`device_broker` module, always-on):**
- Owns the receiving end of `yapstack_audio::system::device_watcher::DeviceEventSink`. The audio crate stays sync and runtime-agnostic; the broker lives in the Tauri layer because it needs `tokio` and `AppHandle`.
- Listens on four Core Audio properties: `kAudioHardwarePropertyDevices`, `kAudioHardwarePropertyDefaultInputDevice`, `kAudioHardwarePropertyDefaultOutputDevice`, `kAudioHardwarePropertyDefaultSystemOutputDevice`.
- Coalesces bursty events in a 250 ms debounce window. On flush:
  - `DeviceListChanged` *or any default-* kind → re-enumerate, emit `devices-changed` (FE replaces its device list, reconciles `selectedMicDeviceId` if its device disappeared, and picks up refreshed `is_default` flags).
  - `DefaultInputChanged` → if Mic is following the system default OR the explicit pick is no longer alive, dispatch a Mic restart. Otherwise the explicit pick stays.
  - `DefaultOutputChanged` / `DefaultSystemOutputChanged` → coalesce both into one System audio restart.
- Dispatch is `kAudioDevicePropertyDeviceIsAlive`-gated (one re-check at +250 ms) to absorb the AirPods/Bluetooth revert window — replaces the previous unconditional 200 ms `thread::sleep` workaround.
- Routing: prefers a `RestartIntent` channel into the live-transcription loop when a session is active, so `SourceVadState.cursor`, Silero stream state, and the session-WAV flush position are reset by the loop's existing bookkeeping. Falls back to `AudioManager::restart_*` directly when no live loop is running but a non-live Capture is.
- A failed direct restart is tried again after each of `RETRY_PAUSES`, and then again on the next default-device change. The audio lock is free during the pauses. A newer default-device change replaces pending retries, and they end when a recording starts, which tries once itself before its first read. When the last retry fails, the broker emits one `stream-health` event. A bare device-list change never triggers a restart, because opening the loopback can change the list itself.

**Wanted is not the same as running.** `AudioManager` keeps, per Source, whether capture is meant to be on (`mic_wanted()`, `system_audio_wanted()`). A start or restart that opens the stream sets it, a failed restart leaves it as it was, and only `stop_all` clears it. The broker checks it under the same lock as its own restarts, so with no recording or dictation running a dead stream is brought back and a stopped one never is. A live loop doesn't check it: a capture stopped under a recording or dictation looks like any dead stream, so the watchdog opens it again, and it then counts as wanted.

**Restart behavior**: in a live loop, up to `STREAM_RESTART_MAX_ATTEMPTS` (3) attempts per Source, counted afresh from each device change. `AudioManager::restart_mic()` / `restart_system_audio()` stop the old stream and start a new one on the same ring buffer when the format matches, and mark where its audio begins (`mark_stream_restart`). When the rate or channel count changes, the stream gets a new ring buffer. Each live loop (session or dictation) keeps the buffer it reads and compares it with the manager's before each tick's reads and the final ones (`follow_buffer_replacements`), so it notices the change whoever restarted the stream: it transcribes what was left in the old buffer, then reads the new one from its start. After any restart in a `Mixed` recording, with or without a new buffer, the side that kept capturing has more audio waiting. Once the restarted stream delivers, `realign_mixed_wav` writes that extra audio alone, so both sides of the saved file stay in step. On `Mixed` Capture, terminal restart-failed on either Source stops both Sources fail-fast.

**Events**: emits `"stream-health"` (`StreamHealthEvent { source, status, message, bound_device_name? }`) and `"devices-changed"` (`AudioDeviceInfoDto[]`). Status values: `"restarted"` (success), `"restart_failed"` (will retry), `"restart_abandoned"` (max attempts reached). The FE turns successful restarts into "Switched to {bound_device_name}" toasts.

## State Management

### Backend (Rust)
Five `Arc<Mutex<T>>` (or `Arc<T>`) states managed by Tauri:
- `AudioManagerState` — audio capture lifecycle, ring buffers, sessions
- `ModelManagerState` — model download/delete (Parakeet + Sortformer) and legacy model file list/delete
- `TranscriptionSchedulerState` — `Arc<Mutex<Option<InitializedEngine>>>`, the single source of truth for engine initialization. The scheduler owns the `Arc<TranscriptionClient>` for its full lifetime as the sole `transcribe_with` caller; both the session and dictation runtimes clone `Arc<TranscriptionScheduler>` from here. `init_transcription_client` is idempotent on a matching engine config; engine swap is an explicit two-step (`shutdown_transcription_client` first, then re-init).
- `LiveTranscriptionState` — `Arc<Mutex<LiveTranscriptionSlots>>` with `session` and `dictation` slots, each carrying explicit `Idle | Starting | Running | Stopping` lifecycle. Same-kind double-start is rejected even during finalization.
- `DictationOwnsMicState` — `Arc<DictationOwnsMic>` (mutex-protected window list). Records the open dictation window's start position and a list of closed `[start, end)` windows. Drives session mic suspension, WAV muting, and dictation-runtime cursor initialization.

Startup also runs `db::ensure_runtime_schema()` *before* the command backend serves queries — it opens the SQLite DB directly via `rusqlite`, creates the `audio_save_locations` table, recovers part rows for audio files a crash left without one, and only then sweeps stale `recording`-status sessions, because the sweep deletes a recording that has neither a transcript nor a part row. Every other schema object comes from the numbered migrations; the frontend runs no DDL.

### Frontend (TypeScript)
- **State**: Zustand store (`stores/appStore.ts`) with persisted settings (**version 37**, migrations for schema changes). Settings include capture source, **selected engine** (`"Parakeet"`, the only engine per ADR 0005; v33 rewrites any other persisted value), **selected Parakeet variant** (`"TdtV3Int8"`, the only one; v33 rewrites a persisted `"TdtV3"`), **diarization enabled**, **per-session `speakerNames` map** (renames `Speaker N` → custom labels, persisted client-side), language (kept even when the engine doesn't list it), theme, sidebar state, buffer size, AI settings, shortcut bindings, audio save location, dictation settings (v37 drops the retired `showRecordingIndicator`). The store also caches the engine catalogue (`engineCatalogue: EngineDescriptorDto[]`) and Parakeet/Sortformer download status (`parakeetModels`, `sortformerStatus`) loaded on `autoSetup`.
- **Persistence**: SQLite through the repo-owned command backend (`db_service.rs` + `lib/db-backend.ts`, consumed by `lib/db.ts`) for sessions, segments, notes, note versions, folders, session_folders (many-to-many), chat messages, dictation history, tags, session_tags, FTS5 search tables, and `session_audio_parts`. DB file at app data dir. Every table, index, FTS5 table and trigger comes from the numbered migrations in `crates/yapstack-schema`.
- **Type generation**: Specta-generated types in `src/lib/types.ts` (auto-generated, excluded from tsconfig). Tauri command wrappers in `src/lib/tauri.ts`.
- **Serialization queue**: `onLiveSegment` uses a promise queue (`segmentQueueTail`) to prevent concurrent backfill + live events from racing on DB writes.
- **Hooks**: `useAutoSetup` (engine init), `useCaptureEvents` (backend status push), `useLiveTranscriptionEvents` (segment/phase/backfill/session-part-ready/session-wav-error events), `useCreateSession` (session creation guard), `useDownloadProgress` (model download), `useKeyboardShortcuts` (in-app capture-phase keydown in AppLayout), `useGlobalShortcuts` (Tauri global-shortcut plugin in App.tsx), `useDictation` (hold-to-talk or toggle mode voice dictation lifecycle in App.tsx; also registers Escape as a global hotkey while non-idle for cancel), `useDictationEntry` (per-row state for `DictationFeedEntry` and `DictationTrayItem` — copy/play/move-to-note/delete handlers), `useInsightController` (live insights' picks from the surfaces, and the torn-off Insight card's window, in App.tsx), `useTrayEvents` (listen for tray menu actions, in AppLayout), `useChatMessages` (chat message lifecycle: send, stream, tool execution, undo, DB persistence).
- **Navigation**: Three views: `"note-list"` | `"note-detail"` | `"settings"`. `ListFilter` supports `{ type: "all" | "pinned" | "folder" | "dictation" | "stats", folderId?: string }`, plus the day Dictation History starts at, where its Back goes, and what the Stats page shows.
- **Views**: `AppLayout` → `AppSidebar` + main content (`NoteCardList` | `NoteDetailView` | `SettingsPanel`). `NoteDetailView` handles multiple layouts:
  - **Active recording**: `SessionHeader` + `AutoTagSuggestions` + resizable split pane (`ChatView` left with backfill indicator, `NoteEditor` right). Stop / pause-style controls live in `SessionHeader`; the ambient surface (notch, menu-bar pill or taskbar pill) is the one recording indicator outside the app, and its card holds the cross-app Stop.
  - **Completed transcription**: `SessionHeader` + `AudioPlayer` + resizable split pane (`ChatView` left, `NoteEditor` + `NoteHistoryPanel` right)
  - **Manual notes**: `SessionHeader` + full-width `NoteEditor` + `NoteHistoryPanel`
- **Settings UI**: Tabbed pages listed in `SettingsPanel.tsx`. There is no Transcription page: the speech engine has no user settings. Settings › Advanced › Speech details (`SpeechDetails.tsx`) names the model and where it runs, downloads and deletes Parakeet models, and shows the speech setup failures with their one action: Retry re-runs `autoSetup({ retry: true })` when `enginePhase` is `"error"`, and Try again calls `retryCoreMlSwitch` after a failed switch to the Neural Engine model (macOS only). The title-bar status card also offers Retry while speech setup has failed. `GeneralTab` manages theme and launch at login. `DictationTab` manages dictation enable/disable and the dictation slots.
- **Transcript view (`components/transcript/`)**: `ChatView` renders the flat row list built by `rows.ts::buildTranscriptRows`: segment rows, speaker-header rows and the backfill "Processing prior audio" divider, each with a stable key. Segments with blank text get no row. When no segment in a half (backfill or live) carries a `speaker_id`, that half is a flat segment list; otherwise each run of consecutive same-speaker segments gets a `Speaker N` header with a 4-color palette. Runs are keyed by `SpeakerKey` (`lib/speakers.ts`: `mic` / `system`, or `<channel>:c<N>` per diarization cluster), so mic and system clusters with the same number stay separate. `TranscriptRowView.tsx` renders one row (`EditableSegment`, `SpeakerHeader` or the divider). Speaker headers are inline-editable; renames persist to the per-session `speakerNames` Zustand map, keyed by `SpeakerKey`.
- **Copied lines (`CompletedTranscript.tsx`)**: a finished recording's `ChatView` with one line above it when the microphone picked up the speakers: an offer (dismissible per session on this device, `settings.dismissedCopiedLines`), a review (each copy marked beside its original, step through them, keep any) and, afterwards, Show and Bring back. The session menu also opens the review. `useCopiedLines` holds the check and the review; `CopyReviewContext` lets rows mark themselves. Lines the app hid are out of a finished transcript (`withoutHiddenByApp`); live, resumed and interrupted ones, which have no such line above them, show them dimmed, as lines the user hid are everywhere. `isSegmentHidden` (`lib/segment-visibility.ts`) decides what counts as hidden for AI, copy and export.
- **AI prompts**: `ai-prompts.ts::getSystemPrompt(directive, ..., { hasSpeakers })` injects a `SPEAKER_INSTRUCTION` paragraph telling the model to attribute statements correctly when the active session has diarization data. `ai.ts::assembleTranscriptContext(segments, speakers?)` adds `(label)` prefixes per segment.
- **Speaker labels (`lib/speakers.ts`)**: `resolveSpeakerLabel(seg, speakers, audience)` is the one source of speaker labels for AI context, search snippets, insights, export and transcript headers. Self → "You" (model) / "Me" (human); a named speaker → its name; a cluster → "Speaker N"; else "Other" / "Them". Only the undiarized mic channel is the user by default; a diarized mic cluster is not. `speaker_key_override` (per segment) and `is_self_override` (per speaker) win over the automatic values.
- **Global features**: `SearchCommand` (Cmd+K search via the `search_library` command, in a `cmdk` palette), drag-and-drop sessions into folders via `@dnd-kit`.
- **AI Chat**: `AIContextProvider` wraps `FloatingChatBar` to provide context-dependent AI chat. `FloatingChatBar` delegates chat logic to the `useChatMessages` hook and input UI to `ChatInputBar` (with `ContextPill` and `ModelPickerPill` sub-components in `components/chat/`). Factory functions in `ai-context.ts` assemble sources/tools/prompts for session vs. multi-session (folder) contexts. `resolveListContext()` centralizes context resolution for non-session views (all, pinned, folder, dictation). `ListContextBar` renders the floating chat bar for list-level contexts. See [AI Chat & Tool Calling](#ai-chat--tool-calling) below.
- **Dictation**: shows in the notch's wings on a built-in notched display and in `DictationPill`, a separate Tauri window, everywhere else (see [Where a dictation shows](#where-a-dictation-shows)). `YapStackIcon` provides a reusable SVG mask-based icon component. See [Dictation](#dictation) below.
- **System Tray**: Icon, tooltip and menu follow the Rust-derived shell presence (`commands/presence.rs`). Four glyph shapes in `icons/tray/` (mark only, hollow dot for Rewind on, solid dot for capture, exclamation for needs you): monochrome templates on macOS, coloured on Windows; `scripts/generate-tray-icons.py` regenerates them. Menu: Open YapStack → presence words → Turn Rewind On / Pause Rewind (disabled while recording or saving) → Start Recording + Start from Earlier submenu → Stop Recording → Quit. Events dispatched via Tauri `emit`/`listen` to `useTrayEvents` hook.
- **Close-to-minimize**: Main window `closeRequested` event is intercepted — window hides instead of closing. Cmd+Q still exits (OS-level). Tray "Quit" calls `app.exit(0)`.
- **Cross-platform overlay windows**: The dictation and Insight card windows are converted to NSPanels on macOS via `tauri-nspanel` (`#[cfg(target_os = "macos")]`). NSPanel config: `PanelLevel::MainMenu`, non-activating (`StyleMask::nonactivating_panel`), stationary + `move_to_active_space` + `full_screen_auxiliary` collection behavior. On non-macOS: `visibleOnAllWorkspaces: true` in `tauri.conf.json` + standard WebviewWindow show/hide. Frontend uses `commands.showOverlayPanel(label)` / `commands.hideOverlayPanel(label)` — platform-agnostic.
- **Ambient surface**: one store-less window (`ambient.html`, `components/ambient/`) that speaks only while something is live or just happened. A pure model (`model.ts`) turns presence, the recording snapshot, a timed flash (Saved, a dictation's delivery, Update ready) and a mode (`collapsed`, `glance`, `card`) into one face (`hidden`, `rest`, `wings`, `card`) and its shape. On a notched Mac the face is a true-black SVG notch (`--notch`) whose wings carry the live parts; elsewhere it is a `--hud` pill. The shape springs inside the window (`spring.ts`, interruptible, stops when settled, snaps under Reduce Motion). On a notch the window is sized once per display (`fixedEnvelope`) and every face draws inside it, because each resize shows a stale, offset frame; a pill's window grows to hold both shapes before a move and shrinks when the spring settles, so it never resizes mid-spring. Glances lift and settle on a critically damped spring; outgoing content stays mounted, inert, and fades out in 80 ms while the shape closes. Idle costs nothing: no timers, frames or level stream, and on pill displays the window is hidden. Hover comes from Rust's hit test against the shape's rect on macOS (300 ms dwell to glance, 400 ms grace to close, and a glance holds at least 600 ms); click opens a compact card with the one action that matters (Stop, the fix, Open YapStack). A blocked mic opens the card once for 3.2 s, then holds a red wing. A delivery toast (`toast.ts`) says where the words went when the user can't see it ("Copied · ⌘V to paste") for 2.5 s; a plain paste or a new note gets none, as the words appearing or the note opening say it already; when the AI rewrite failed it is the one place that says so: a red glyph, "Pasted as spoken" (or copied, or saved), the short reason (the API key rejected, the model not found, rate limited, the provider unreachable, or the error cut to 60 characters) and an Open provider wing button that opens Settings on the AI tab, for 6 s. A new dictation's pill drops the toast. When the paste fails too, the pill keeps the reason beside its error. Every flash's countdown stops while the pointer rests on the shape and resumes with at least 1.2 s left; Open provider sends `dictation:open-ai-settings` to main and closes the toast. Content-protected: the app asks the system to leave it out of screen capture. This is the one recording indicator; the floating indicator window it replaced is gone.
- **Live insights drawer**: while live insights are on and docked, the ambient snapshot carries the Current Insight (main renders its Markdown, so the ambient bundle stays free of the store and the AI stack), and a recording's face becomes a `drawer`: the wings with the insight hung below them (above them on a taskbar pill), 440 pt wide, its body capped at `DRAWER_BODY_MAX` before it scrolls. Precedence: the card beats the drawer, the drawer beats a flash. On a notch the fixed window grows once, top-centre, to room for the tallest drawer as soon as insights dock, before the drawer opens, and never shrinks back mid-use; the drawer is a face drawn inside it, and its rect is the hit rect, so only the drawn drawer takes clicks. The drawer folds into the wings (a dot marks a result that landed since), peeks on hover, pins on click, and follows the active display like the rest of the surface; only the card holds a move. Breaking away (its button, or pulling the header 24 pt away from the notch or taskbar) sets the runtime `insightPlacement` to `torn`: the drawer leaves the snapshot and `useInsightController` shows the `insight` window, a fixed-width card exactly its own size whose height follows its content. The card follows the active display through `pointer_display` (gaps to the edges kept, never while the pointer is on it), and docks back from its button or when a drag ends centred near the edge the surface hangs from (`inDockZone`).

### Primitives

The persisted domain model. All writes flow through the repo-owned command backend via `lib/db.ts`; the DB file lives in the app data dir.

- **Sessions** (`sessions`) — capture + transcription root. Owns a title, pinned flag, start/end timestamps, zero-or-more `session_audio_parts` rows (one per recording run; resumed sessions append a new part), and optional note via `notes.session_id` FK. `session_type` distinguishes `"transcription"` (recorded + transcribed) from `"manual"` (no transcript — note-only).
- **Segments** (`segments`) — transcript rows keyed by session, with timestamps, text, and an optional `speaker_id`. Writes serialize through the `segmentQueueTail` promise queue to prevent backfill / live races. `speaker_id` comes from migration v31.
- **Notes** (`notes`) + **note versions** (`note_versions`) — rich-text body (Tiptap HTML). Versions persist the history for restore. One note per session.
- **Folders** (`folders`) — nested via `parent_id` (root has null). Carry `icon`, `color`, `description`. The `description` feeds the AI multi-session system prompt as an organizational layer (see `AI_CONTEXT.md`).
- **Session ↔ folder junction** (`session_folders`) — many-to-many. A session can live in multiple folders; branch conflicts detected by `findBranchConflicts()` in `lib/folder-tree.ts`.
- **Chat messages** (`chat_messages`) — per-session and per-list history (session, folder, all, pinned, dictation). Keyed by `chatContextKey()`.
- **Dictation history** (`dictation_history`) — per-slot entries with audio path, transcript, and AI-processed output.
- **Tags** (`tags`, `session_tags`) — flat, AI-applied metadata layered on top of folders. Migration v11 added `tags` (id, name, color, created_at) and `session_tags` (session_id, tag_id, source `manual`/`ai`, confidence, created_at). Folders remain the primary organizational primitive; tags are deliberately non-hierarchical and don't carry descriptions. See [`AI_CONTEXT.md`](./AI_CONTEXT.md) § Tags for the design rationale.

### See also

- [`FRONTEND.md`](./FRONTEND.md) — Tailwind tokens, shadcn inventory, framework stack, keyboard shortcuts, UX interaction language.
- [`AI_CONTEXT.md`](./AI_CONTEXT.md) — AI chat context surfaces, tool registry, how to add a new tool, folder hierarchy → prompt mapping, tags schema and auto-folder suggestions.
- [`PRINCIPLES.md`](./PRINCIPLES.md) — Design, testing, and coding posture.

## AI Chat & Tool Calling

### Overview

The AI chat system uses OpenAI-compatible APIs (OpenAI, OpenRouter, or custom endpoints) with **function/tool calling** to let the AI directly mutate session data. This creates a two-way bridge: the AI reads transcript + notes + folder context, and writes back title changes, note updates, pin state, folder classification, and tags.

The system is designed around two self-contained registries — **actions** (prompt directives with phased tool chaining) and **tools** (mutations with undo and structured results) — so that extending the AI requires minimal file changes.

### Architecture

```
User triggers action (quick action button) or freeform message
    → useChatMessages.handleSend(actionDef?: ActionDefinition)
    → Resolve directive: actionDef.directive ?? GENERAL_DIRECTIVE
    → Assemble context from enabled sources (transcript, notes)
    → If action + session context: inject folder tree via assembleFolderTreeForActions()
    → buildSystemPrompt(directive, contextParts, attachments)
        → getSystemPromptWithToolContext(directive, transcript, notes, attachments, sessionMeta, folderTree?)
    → Multi-turn tool execution loop (up to MAX_TOOL_ROUNDS=3):
        → streamChatWithTools(client, model, messages, tools)
            → OpenAI streaming API with tool schemas
            → yields: token events (streamed text) + tool_call events (accumulated)
        → If tool_calls present:
            → Update ToolExecution[] state (status: "running" → per-tool spinners in UI)
            → For each tool_call: executeTool(name, args, toolContext)
                → Mutates DB (title, notes, pin, folders, tags)
                → Returns ExecutedTool with undoData + result string
                → Update ToolExecution status → "done" (checkmark) or "error"
            → Build tool-role messages with result strings
            → Append assistant + tool messages to conversation
            → Loop: make new streaming call with full conversation
        → If no tool_calls: break (LLM finished)
    → Prepend [tool:name] badge lines to message content (DB persistence format)
    → Persist to chat_messages DB
    → Post-tool refresh via onToolsExecuted → getToolEffects() → refresh by effect category
    → Show toast with 10s undo window
```

### File Structure

| File | Responsibility |
|------|---------------|
| `lib/ai-actions.ts` | Self-contained action definitions — each carries phased `directive` string with tool chaining instructions |
| `lib/ai-tools.ts` | Self-contained tool registry — schema + executor + undo + `affects` + `result` per tool. Ten tools. |
| `lib/ai-prompts.ts` | Prompt assembly: `GENERAL_DIRECTIVE`, `getSystemPrompt(directive, ...)`, citation/notes guidance |
| `lib/ai-context.ts` | Context provider types, factory functions for session/multi-session context assembly, `assembleFolderTreeForActions()` |
| `lib/ai.ts` | OpenAI client, streaming (with and without tools), context assembly, `ToolExecution` types, markdown→HTML via `marked` |
| `lib/auto-tag.ts` | `FolderSuggestionTracker` — keyword matching for folder suggestion chips during recording |
| `components/AIContextProvider.tsx` | React context provider, source toggle state management |
| `components/FloatingChatBar.tsx` | Chat UI shell, delegates chat logic to `useChatMessages` hook and input to `ChatInputBar` |
| `components/chat/ChatInputBar.tsx` | Input textarea, file attachments, action buttons, context/model pills |
| `components/chat/ContextPill.tsx` | Toggleable context source pill (transcript, notes) |
| `components/chat/ModelPickerPill.tsx` | Popover-based model selector grouped by provider |
| `hooks/useChatMessages.ts` | Chat message lifecycle: send, stream, multi-turn tool execution, undo, DB persistence |
| `hooks/useAutoTag.ts` | Folder suggestion hook — processes live segments, manages suggestion state, pushes vocab updates |
| `components/AIChatMessage.tsx` | Message rendering with `ToolExecutionBlock` and citation chips |
| `components/ToolExecutionBlock.tsx` | Tool execution status rows — per-tool icon, spinner/checkmark, label, detail |
| `components/AutoTagSuggestions.tsx` | Inline folder suggestion chips below session header during recording |

### Action Definitions (`ai-actions.ts`)

Actions are self-contained `ActionDefinition` objects. Each carries its own system prompt directive — no external lookup table needed.

```typescript
interface ActionDefinition {
  id: string;              // e.g. "summarize", "key-points", or a custom ID
  label: string;           // Display label in the action menu
  description: string;     // Tooltip / secondary text
  icon: LucideIcon;        // Icon component
  requiresTranscript?: boolean;  // Hide from manual (notes-only) sessions
  directive: string;       // The full system prompt directive for this action
}
```

Built-in actions (all use **two-phase tool chaining**):

| Action | Phase 1 (classify) | Phase 2 (write) | Behavior |
|--------|-------------------|-----------------|----------|
| `summarize` | `search_folders` → `add_session_to_folder` | `update_title` + `tag_session` + `save_to_notes` | Structured summary informed by folder context. `requiresTranscript: true`. |
| `key-points` | `search_folders` → `add_session_to_folder` | `tag_session` + `save_to_notes` (append) | 5-15 bullet points, appended to existing notes |
| `action-items` | `search_folders` → `add_session_to_folder` | `tag_session` + `save_to_notes` (append) | Numbered action items, appended |
| `meeting-minutes` | `search_folders` → `add_session_to_folder` | `update_title` + `tag_session` + `save_to_notes` | Professional minutes format. `requiresTranscript: true`. |

Phase 1 directives explicitly say "Do NOT call other tools yet — wait for folder context results." This forces the multi-turn loop to execute, sending the folder description chain back before Phase 2.

When no action is selected (freeform chat), `GENERAL_DIRECTIVE` from `ai-prompts.ts` is used as the fallback directive. Freeform chat does NOT inject the folder tree — it's action-only context.

`getActionsForSession(sessionType)` filters actions — manual sessions hide `requiresTranscript` actions (summarize, meeting-minutes) since there's no transcript to process.

`AIActionType` is `string` (not a closed union), so custom action IDs pass typecheck without modification.

**Adding a custom action** requires only creating an `ActionDefinition` object with a `directive` string and passing it via the `actions` prop on `AIContextProvider`. No core files need modification.

### Tool Registry (`ai-tools.ts`)

Tools are self-contained `ToolDefinition` objects registered at module load. Each has:
- **`schema`** — OpenAI `ChatCompletionTool` (JSON Schema for the function parameters)
- **`execute(args, ctx)`** — Performs the mutation, captures previous state for undo, returns `ExecutedTool`
- **`undo(undoData, ctx)`** — Reverts the mutation using captured state
- **`affects`** — Array of `ToolEffect` categories for declarative post-execution refresh

```typescript
type ToolKind = "read" | "mutate";  // gates Undo eligibility + "Session updated" toast
type ToolEffect = "session-meta" | "notes" | "organization" | "transcript";

interface ToolDefinition {
  kind: ToolKind;
  schema: ChatCompletionTool;
  execute: (args, ctx: ToolContext) => Promise<ExecutedTool | null>;
  undo: (undoData, ctx: { sessionId: string }) => Promise<void>;  // no-op for kind: "read"
  affects?: ToolEffect[];
}

interface ExecutedTool {
  name: string;
  label: string;
  detail: string;            // Human-facing badge text
  observation?: string;      // Text the LLM sees as the tool result for multi-turn chains
  toolCallId?: string;       // OpenAI tool_call ID for multi-turn
  result?: string;           // Mirrored into observation when omitted (legacy compat)
  undoData?: unknown;        // Required for kind: "mutate"
}
```

`ToolContext` is itself a discriminated union — `SessionToolContext { scope: "session", ... }` for single-session chats and `RetrievalToolContext { scope: "retrieval", allowedSessionIds }` for folder/pinned/all chats. Mutating tools narrow with `requireSessionContext(ctx)` so the multi-session path never has to fabricate empty `sessionId`/`currentTitle` values.

Built-in tools (registered in `ai-tools.ts`):

| Tool | Params | Effects | What it does |
|------|--------|---------|-------------|
| `update_title` | `{ title: string }` | `session-meta` | Sets session title (max 80 chars). Undo restores previous title. |
| `save_to_notes` | `{ content: string, mode: "replace" \| "append" \| "prepend" \| "find_replace", find?: string }` | `notes` | Converts markdown → HTML via `marked`. `replace` overwrites, `append` adds below with separator, `prepend` adds above with separator, `find_replace` does a surgical substring swap (requires `find`, plain-text replacement only — markdown won't render). Undo restores previous note content. |
| `pin_session` | `{ pinned: boolean }` | `session-meta` | Pins/unpins session (only toggles if state differs). Undo restores previous pin state. |
| `tag_session` | `{ add: string[], remove?: string[] }` | `organization` | Adds/removes tags. Creates new tags on-the-fly if they don't exist. Source tracked as `"ai"`. |
| `search_folders` | `{ query?: string }` | (none) | Read-only. Returns folder tree (or matches against `query`) with descriptions and `folder_id`s for the LLM to choose from. Phase 1 of folder-aware actions. |
| `add_session_to_folder` | `{ folder_id: string }` | `organization` | Classifies session into a folder by id (chosen from `search_folders` results). Handles branch conflicts. Returns the folder's hierarchical description chain in `result` so Phase 2 of two-phase actions sees the parent context. |
| `search_sessions` | `{ query: string, filters: { folder_id: string \| null, pinned: boolean \| null } \| null, limit?: number }` | (none) | Read-only. Any-word search across session titles, segment text, and notes, best first, one result per session (`searchLibrary`, the shared search in `yapstack-library`). `filters` is `null` for an unfiltered search or an object with both keys (each may be null individually). |
| `search_dictations` | `{ query: string, limit?: number }` | (none) | Read-only. Any-word search across `dictation_history`, best first. |
| `get_session_context` | `{ session_ids: string[], scope: "segments" \| "notes" \| "summary" \| "all" }` | (none) | Read-only. Expands a list of `session_ids` returned by `search_sessions` into the requested artifact (transcript chunks, notes, both, or a future summary). Hard-capped at 5 ids per call. When the chat context carries `allowedSessionIds`, out-of-scope ids are rejected. |
| `replace_in_transcript` | `{ find: string, replace: string, case_sensitive: boolean }` | `transcript` (refresh segments) | Edits segment text in the durable DB rows — fixes typos / mis-transcriptions surgically. Capped at 50 affected segments per call. Undo restores the pre-call text on every touched segment. |

**Post-tool refresh** uses `getToolEffects(toolNames)` to determine what to refresh based on `affects` metadata:
- `"session-meta"` → refresh sessions list + viewSession
- `"notes"` → increment note refresh counter
- `"organization"` → refresh session folders, session tags, and tags list
- `"transcript"` → refresh segments (used by `replace_in_transcript` so the live transcript view picks up the durable edits)

**Adding a new tool** requires only a `registerTool({...})` call in `ai-tools.ts` with an `affects` tag. No changes needed in `FloatingChatBar.tsx`, `NoteDetailView.tsx`, or `AIChatMessage.tsx`.

### Tool Context

Before executing tools, `useChatMessages` fetches a `ToolContext` via the provider's `getToolContext()`:
```typescript
// Single-session chat:
{ scope: "session", sessionId, currentTitle, currentNote, isPinned, segments?, tags?, folderNames?, folderIds?, allowedSessionIds? }
// Folder / pinned / all chat:
{ scope: "retrieval", allowedSessionIds }
```
Re-fetched each turn of the multi-turn loop so mutations from previous turns are reflected. `tags`, `folderNames`, `folderIds` are populated via parallel DB queries (`getSessionTagIds`, `listTags`, `listAllSessionFolders`). `segments` are used by `save_to_notes` to convert `[[seg:ID]]` citations to interactive `<span>` elements and by `replace_in_transcript` to plan per-segment edits.

### Prompt Assembly (`ai-prompts.ts`)

The prompt system is **directive-first** — the caller passes a `directive: string` (from an `ActionDefinition` or `GENERAL_DIRECTIVE`) rather than an action ID.

```typescript
getSystemPrompt(directive: string, transcriptText, noteText, attachments) → string
getSystemPromptWithToolContext(directive: string, ..., sessionMeta, folderTreeContext?) → string
```

Assembly layers:
1. **Directive** — the action-specific system prompt (from `ActionDefinition.directive` or `GENERAL_DIRECTIVE`)
2. **Citation instruction** — appended only when transcript is present (instructs `[[seg:ID]]` format)
3. **Notes guidance** — always appended (instructs append vs. replace mode)
4. **Context sections** — `## Session Transcript`, `## Notes`, `## Attached Files` (only when non-empty)
5. **Session metadata** — current title, pin state, notes presence
6. **Folder tree** (actions only) — full folder hierarchy with descriptions, injected as a `"folder-tree"` context part by `useChatMessages` when an action is triggered. Built by `assembleFolderTreeForActions()` → `assembleFolderTreeContext()`. Not included in regular freeform chat to keep prompts lean.

For multi-session contexts, `getMultiSessionSystemPrompt(sessionsContext, attachments, folderContext?)` builds a read-only prompt with optional `FolderContextLayer[]` hierarchy (folder name + description pairs from root to leaf).

### Streaming with Tool Calls

### Multi-Turn Tool Execution

`streamChatWithTools()` is an async generator that yields typed `StreamEvent`s:
- `{ type: "token", content }` — Text delta from the model (rendered incrementally)
- `{ type: "tool_calls", calls }` — Accumulated tool calls (emitted after stream ends, before `done`)
- `{ type: "done" }` — Stream complete

The consumer (`useChatMessages`) wraps this in a **multi-turn loop** (up to `MAX_TOOL_ROUNDS=3`):

1. Stream a response — accumulate tokens and tool calls
2. If tool calls present: execute them, build `tool`-role messages with results, append to conversation
3. Make a new streaming call with the extended conversation
4. Repeat until the LLM produces text without tool calls, or max rounds hit

This enables **phased tool chaining**: the LLM calls `search_folders` in turn 1, picks a `folder_id`, calls `add_session_to_folder` in turn 2, receives the folder context chain as a tool result, then uses that context to write an informed summary in turn 3.

**Tool execution state** is tracked via `ToolExecution[]` on `ChatMessage`:
```typescript
type ToolExecutionStatus = "running" | "done" | "error";
interface ToolExecution { name: string; label: string; detail?: string; status: ToolExecutionStatus; }
```

Each tool gets a `"running"` entry when the turn starts (showing a spinner in the UI), then transitions to `"done"` (checkmark) or `"error"` as execution completes. Updates are per-tool, not per-turn — the user sees individual tools resolve one by one.

**Null tool results**: When `executeTool` returns null (no-op, e.g., title already matches), a `"No action needed."` result is still sent as the tool-role message. The OpenAI API requires a response for every `tool_call` ID.

**Abort propagation**: The abort signal is checked between turns and between individual tool executions within a turn.

### Undo System

Every tool execution captures `undoData` (the previous state). After tools execute:
1. A toast appears: "Session updated: Title, Notes [Undo]"
2. The undo window lasts 10 seconds (`UNDO_TIMEOUT_MS`)
3. Clicking Undo calls `undoToolCalls()` which reverses tools in LIFO order
4. The `[tool:...]` badge lines are stripped from the persisted message
5. Post-tool refresh fires via `onToolsExecuted` → `getToolEffects()`

### Transcript Citations

Segments are passed to the AI with IDs embedded in the timestamp: `[seg:abc123 0:30] Hello everyone...`. The system prompt instructs the AI to cite segments using `[[seg:ID]]` markers. In `AIChatMessage`, these are parsed and rendered as:
- Clickable pill buttons showing the timestamp (e.g., "1:15")
- Tooltip on hover showing the segment text preview (first 80 chars)
- Click seeks audio to that segment's `audio_offset_seconds` via `handleSeek`

In saved notes (via `save_to_notes` tool), citations are converted to `<span data-segment-ref>` elements that the Tiptap `SegmentReference` extension renders as interactive pills.

Both paths go through `lib/citations/` (parse → resolve → render), the one owner of citation handling:
- `parse.ts` tolerates the shapes models actually emit (truncated, hedged or quoted IDs, `[[seg:m:ss]]`, several IDs per bracket, `[seg:ID m:ss]`, missing brackets, case/spacing variants). Unbracketed markers need `seg:`/`seg_` plus a 6+ hex ID, and `segment:` needs an ID or timestamp, so prose ("segment 3", "12:30 pm", "[3]") never matches. `trimPartialCitation` holds back an unclosed marker while a reply streams.
- `resolve.ts` resolves against a `SegmentIndex`: an ID resolves by exact match, or by unique 6+ character prefix within a single-session index; a time-only citation resolves to the segment spanning it (single session only). An unresolved ID is never swapped for the segment at its timestamp, and IDs are never matched by edit distance.
- `render.ts` `splitCitations` is the core; never a raw code or a hex-labelled pill:
  - **Display (chat)** rewrites mdast `text` nodes in a remark plugin (so code of any kind is untouched) and removes unresolved markers; chat rows keep the original text. With no index (folder / multi-session chat) every marker is removed.
  - **Persisted (notes)**: `html.ts` `convertCitationsInHtml` walks DOM text nodes (skipping `code`, `pre`, existing pills and all attributes) and keeps each unresolved marker as a *pending pill* (`toPendingPillHtml`: `span[data-segment-ref]` with the original ID and timestamp and an empty `data-timestamp`), rendered as a muted "Source unavailable" node. Pending pills re-resolve on note load once the segment exists. Persisting never destroys a citation.
- **Notes are never rewritten on load**: `notes.content` is a last-writer-wins cell, so a background write could overwrite a concurrent edit on another device. Load-time conversion and pending-pill resolution happen in the editor only, and reach the DB with the user's next real edit. `save_to_notes` converts at write time, because that write is an explicit user action.

### Tool Badge Persistence

When tools execute, badge lines are prepended to the assistant message content for DB persistence:
```
[tool:add_session_to_folder] Added to "ConsignR"
[tool:update_title] Q1 Budget Planning
[tool:tag_session] Added: meeting, planning
[tool:save_to_notes] Notes saved

Here's a summary of your session...
```
These persist in `chat_messages` DB. On load, `AIChatMessage.parseToolBadges()` converts them to `ToolExecution[]` (all `status: "done"`). During live streaming, the structured `toolExecutions` field on `ChatMessage` takes precedence — the component renders `ToolExecutionBlock` with per-tool status (spinning loader → checkmark). Both live and persisted messages render through the same `ToolExecutionBlock` component.

### Context Provider Pattern

`AIContextProvider` wraps `FloatingChatBar` and provides `AIContextValue` via React context. Factory functions in `ai-context.ts` create sources, tools, actions, and system prompt builders for different contexts:

- **Session context** (`createSessionSources`, `createSessionTools`, `createSessionSystemPromptBuilder`) — Single session with toggleable transcript and notes sources. All ten tools available. Actions filtered by `getActionsForSession(sessionType)`. `ToolContext.scope = "session"`.
- **Multi-session context** (`createMultiSessionSources`, `createMultiSessionTools`, `createMultiSessionSystemPromptBuilder`) — Folder / pinned / all chat. Exposes the four retrieval tools (`search_sessions`, `get_session_context`, `search_folders`, `search_dictations`); mutating tools are intentionally absent because they need a single `sessionId`. `allowedSessionIds` pins retrieval to the chat's filter. `ToolContext.scope = "retrieval"`.
- **Dictation context** (`createDictationSources`, `createDictationTools`, `createDictationSystemPromptBuilder`) — Dictation history chat. Exposes `search_dictations` only — folder/session retrieval tools are deliberately *not* surfaced because dictation lives in its own table and reusing the multi-session toolset would have leaked unrelated session search into a dictation-scoped chat.
- **List context** — `resolveListContext(filter, sessions, folders)` returns a `ListChatContext` (contextKey, sources, tools, systemPromptBuilder, placeholder) for any `ListFilter` type. `ListContextBar` renders the `AIContextProvider` + `FloatingChatBar` for non-session views.

Sources are toggleable via `toggleSource()` — users can enable/disable transcript and notes context independently. The `contextKey` (from `chatContextKey()`) determines chat message identity — switching sessions or folders resets the chat history. `AIContextValue` includes a `placeholder` string for context-specific input hints.

`SystemPromptBuilder` takes `(directive: string, contextParts, attachments)` — the directive is resolved by `FloatingChatBar` from the `ActionDefinition` before calling the builder.

### Markdown → HTML

Notes content in Tiptap is HTML. The AI generates markdown. Conversion uses `marked` (the `markdownToBasicHtml` function). Prompts explicitly instruct the AI to use `**bold text**` for section labels instead of `#` headings, because Tiptap renders `<h1>`/`<h2>` tags disproportionately large in the notes editor.

### Provider Compatibility

The system uses the OpenAI SDK with configurable `baseURL`, supporting:
- **OpenAI** (direct) — Full tool calling support
- **OpenRouter** — Routes to Claude, GPT, etc. with OpenAI-compatible tool calling
- **Custom** — Any OpenAI-compatible endpoint (e.g., local Ollama, LM Studio)

OpenRouter requests include `HTTP-Referer` and `X-Title` headers per their requirements.

### Extensibility

The system is designed so that user-created actions and tools require minimal file changes:

**Custom action** — just data:
```typescript
const customAction: ActionDefinition = {
  id: "my-analysis",
  label: "My Analysis",
  description: "Custom analysis prompt",
  icon: Sparkles,
  directive: "You are a specialized analyst that...",
};
// Pass via actions={[...builtIns, ...customActions]} to AIContextProvider
```

**Custom tool** — one `registerTool()` call in `ai-tools.ts`:
```typescript
registerTool({
  affects: ["session-meta"],
  schema: { type: "function", function: { name: "my_tool", ... } },
  execute: async (args, ctx) => { /* ... */ },
  undo: async (undoData, ctx) => { /* ... */ },
});
// Automatically picked up by getRegisteredTools() and getToolEffects()
```

### Key Design Decisions

1. **Self-contained action definitions** — Each `ActionDefinition` carries its own `directive` string. No separate lookup table or closed enum. Custom actions are just data objects.
2. **`AIActionType` is `string`** — Not a closed union. Any action ID passes typecheck. Built-in IDs documented in JSDoc.
3. **Directive-first prompt assembly** — `getSystemPrompt` takes a `directive: string`, not an action ID. The caller resolves the directive from the action definition. This decouples prompt construction from the action registry.
4. **Tool effect categories** — `affects: ToolEffect[]` on each `ToolDefinition` declares what side effects a tool has. `getToolEffects()` aggregates effects from executed tools. Post-tool refresh is driven by effects, not hardcoded tool names.
5. **Multi-turn tool calling** — Tool results are sent back to the model as `tool`-role messages, enabling phased workflows. The LLM classifies a session into a folder (turn 1), receives the folder context chain, then writes an informed summary (turn 2). Capped at `MAX_TOOL_ROUNDS=3` to prevent runaway loops. Each tool returns a `result` string (for the LLM) distinct from `detail` (for the human-facing badge).
6. **Modular tool registry** — Tools are self-contained objects with schema + executor + undo + affects. Adding a tool touches one file. The registry pattern avoids a switch statement in the execution path.
7. **Undo via captured state** — Each tool captures the previous value (not a diff). This makes undo reliable even if other mutations happen between execute and undo.
8. **Badge lines in message content** — Tool metadata is stored as `[tool:name] detail` prefix lines in the DB message content. This is a simple, persistent format that survives reload without a separate DB column or join table.
9. **`marked` for markdown→HTML** — Replaced a hand-rolled line parser with `marked` for correct handling of all markdown edge cases (nested lists, inline formatting, etc.).
10. **Bold instead of headings for notes** — AI prompts explicitly forbid `#` headings because Tiptap's StarterKit renders them oversized in the notes editor. `**Bold**` labels provide visual structure without layout problems.
11. **Segment IDs in transcript context** — The `[seg:ID timestamp]` format lets the AI reference specific segments. Citations are rendered as interactive chips, not raw text. The AI is instructed to cite selectively.
12. **Modular AI context via factory functions** — Session and multi-session contexts use the same `FloatingChatBar` component but different sources/tools/prompts, assembled via factory functions in `ai-context.ts`. Adding a new context type (e.g., cross-folder analysis) only requires new factory functions.

## Keyboard Shortcuts

### Two-Tier Architecture

Shortcuts are split into two tiers with different mechanisms:

**In-app shortcuts** (`useKeyboardShortcuts`, mounted in `AppLayout`):
- Capture-phase `keydown` listener on `document`
- `mod+key` format (where `mod` = Cmd on macOS, Ctrl on Windows)
- Suppressed when input/textarea/contenteditable is focused
- 11 actions across Recording, Navigation, and Editor categories

**Global shortcuts** (`useGlobalShortcuts`, mounted in `App.tsx`):
- `@tauri-apps/plugin-global-shortcut` — work even when app is unfocused
- `CmdOrCtrl+Key` format (Tauri's platform-independent modifier)
- 4 static shortcuts (new session, new session with backfill, stop recording, new note) + dynamic dictation shortcuts from `dictation.slots`
- `focusWindow()` brings app to front before executing actions

### Registry (`lib/shortcuts.ts`)

Static `SHORTCUTS` array defines 17 shortcuts across 5 categories (`ShortcutCategory`): Recording, Navigation, Editor, General, Dictation. Each `ShortcutDefinition` has `id`, `label`, `description`, `category`, `defaultBinding`, optional `isGlobal` and `isDictation` flags.

`SHORTCUT_MAP` provides fast lookup by ID. `getBinding(id, overrides)` returns the user override or default binding.

### Override System

`shortcutBindings: Record<string, string>` in persisted settings maps shortcut IDs to custom bindings. `ShortcutsTab` provides a capture-mode UI for rebinding. A shared `shortcutCaptureActive` ref prevents shortcuts from firing while the user is rebinding.

### Binding Conversion

- `eventToBinding(e: KeyboardEvent)` → `"mod+shift+k"` format (in-app)
- `eventToGlobalBinding(e: KeyboardEvent)` → `"CommandOrControl+Shift+N"` format (Tauri global)
- `formatShortcutDisplay(binding)` → platform-specific symbols (⌘⇧N vs Ctrl+Shift+N)

### Custom Events

Decoupled side effects via custom DOM events:
- `yapstack:toggle-chat` — Toggles the floating chat bar
- `yapstack:toggle-search` — Toggles the command palette
- `yapstack:confirm-delete-session` — Triggers delete confirmation dialog
- `yapstack:dictation-start` — Starts dictation recording (with `{ slotId }` detail)
- `yapstack:dictation-stop` — Stops dictation recording
- `yapstack:dictation-cancel` — Aborts the active Dictation regardless of phase (dispatched by the Escape Global hotkey while a Dictation is non-idle; see "Cancellation" below)
- `yapstack:dictation-idle` — Signals dictation has returned to idle (used for toggle mode cleanup)

## Dictation

### Overview

Voice dictation via global shortcuts. Supports two activation modes: hold-to-talk (press and hold to record, release to stop) and toggle (press once to start, press again to stop). Dictation operates independently of the main recording feature but shares the `TranscriptionClient` (V1 limitation: unavailable during active recording).

### Activation Modes

`DictationActivationMode: "hold" | "toggle"` — configurable in settings.

- **Hold mode** (default): Global shortcut Pressed → start recording, Released → stop and transcribe. Natural for short dictation.
- **Toggle mode**: First press → start recording, second press → stop and transcribe. Toggle state tracked via module-level `toggleActiveSlots: Set<string>` in `useGlobalShortcuts`. On stop, dispatches `yapstack:dictation-idle` for cleanup after processing completes.

### No-Input Detection

When 3 seconds pass with no sound and no words yet, the pill shows "No sound from the mic" while recording carries on; in the notch it is a toast for 2.5 s. Sound or the first words send `recording` again, which clears it.

### Dictation History

Dictation entries are persisted to SQLite via the `dictation_history` table (DB migration v10). Each entry stores: slot metadata (name, AI config, output action), input/output text, optional WAV file path and duration, optional session ID correlation, and the kind of device it was made on (ADR 0017).

- **DB CRUD**: `insertDictationHistory`, `listDictationHistory`, `listDictationAudio`, `deleteDictations`, `updateDictationHistorySessionId` in `lib/db.ts`
- **Store**: `dictationHistory` state with `loadDictationHistory`, `deleteDictationHistoryEntry`, `clearDictationHistory` actions. Both read the audio paths from the database, delete the audio, then the rows. A row whose audio couldn't be deleted stays
- **WAV correlation**: On the `session-part-ready` event, matches by UUID to update the history entry's `wav_file_path`/`wav_duration_seconds` (and `session_id` when the dictation slot's output action is `new-note`).
- **UI**: `DictationHistoryList` (grouped by day, clear all button) + `DictationFeedEntry` (full-width entries in the history list — badges for slot/AI/action, audio playback, context menu with delete/move-to-note). The compact `DictationTrayItem` variant appears in the tray/popover surface; both share state via the `useDictationEntry` hook.
- **Navigation**: "Dictation" button in `AppSidebar` sets `ListFilter { type: "dictation" }`. `NoteCardList` routes to `DictationHistoryList` when filter is dictation. With a `day`, the list starts at that day and reads its own entries (`listDictationHistoryFromDay`), because the store holds only the newest 200.

### Personal stats

The Stats page (`ListFilter { type: "stats" }`). Unrelated to the anonymous product analytics (`lib/analytics.ts`): nothing here is sent or logged. No tables: `get_personal_stats` works it all out from `dictation_history` and `sessions` on each call, in `yapstack-library`'s `stats.rs`.

- **Days** are local days on this computer. A row belongs to the day its UTC timestamp falls in under the offset in force at that moment, so a day with a clock change is 23 or 25 hours long. Weeks start on Monday. "Last 4 weeks" is this week and the three before it.
- **Words** are Unicode words of `input_text`, what was said rather than what AI made of it. An entry with no text doesn't count as a dictation.
- **Pace** is total words over total minutes across the newest 100 dictations of 3 seconds and 5 words or more, shown from 10 dictations and 200 words. iPhone dictations saved before v38 have no length, so they count everywhere but here and in the time spent dictating, which says how many it comes from.
- **Devices** are kinds, from `recording_device_type` (ADR 0017). The page splits the words by device only once two kinds have dictated in the four weeks. Pace isn't split: the iPhone keyboard hasn't been compared with a computer on the same passages.
- **Recordings** are completed `transcription` sessions. A session with no stored duration uses the sum of its audio parts.
- **Calls** (`conversation.rs`) are finished recordings of 10 minutes or more with both sides and at least 5 minutes of speech. Only visible lines count, by `VISIBLE_SEGMENT`. It is always the user's own part: nobody else is measured or compared.
  - *Share*: the user's speech over all speech, in time, with overlapping lines of one side counted once. A line's length is its first word to its last. Windows and Intel Macs lose the last word's length, on both sides alike, so a share of time is nearer the truth than a share of words. The microphone hears anyone near it, so their speech counts as the user's; the popover says so.
  - *Usual share*: the median of the newest 20 calls within 90 days, and one typical deviation either side, worked out as log-odds. Shown from 10 calls. The popover sets a call against the others, leaving it out of its own range.
  - *No share* for an iPhone recording (one line holds everyone), one where a side was not recorded or says nothing (`sessions.source` tells which), or one where at least 5 lines, and 10% of the user's words, are copied. Partly copied lines count toward that for the words that are copied, and lines the user chose to keep don't. Fewer copied lines are left in, and count toward the share as the user's. The popover promises the share back only if the call still has one with the copies hidden.
  - `get_session_stats` works out one session. `get_call_stats` reads the calls of the four weeks, and older ones only until it has 20. The session list never asks for either, so it isn't slowed.
- **Refresh**: `usePersonalStats` reloads while mounted when the dictation list, a finished session, the local date or the time zone changes. Sync batches share one reload per 5 seconds. New lines in a recording in progress cause none. `loadPersonalStats` runs one load at a time, and once more for changes during it. `useCallStats` does the same for calls, separately, because it reads transcripts. The popover works it out when it opens, and again whenever the session's lines change.
- **UI**: `components/stats/`. `DayGrid` shades a day in thirds of the four weeks' busiest day. `SessionStatsButton` is the popover in `SessionHeader`. `ListFilter.focus` says where the keyboard starts on the page: at the usual share, or at the day or session Back came from.

### Dynamic Slots

Dictation uses configurable slots (not a fixed count). Each `DictationSlot` has:
- `id` (UUID), `name`, `enabled` flag
- `aiEnabled` + `prompt` — optional AI post-processing via OpenAI-compatible API
- `outputAction: "paste" | "clipboard" | "new-note"` — determines where transcribed text goes

Slots are stored in `dictation.slots` in persisted settings. Keybinds are stored in the existing `shortcutBindings` map (keys: `global.dictation-{slotId}`). `useGlobalShortcuts` subscribes to both `shortcutBindings` and `dictation.slots` for re-registration.

### State Machine

`useDictation` hook (mounted in `App.tsx`, main window only) manages the lifecycle:

```
idle → recording → transcribing → processing → done → idle
  │      │              │               │
  │      └──────────────┴───────────────┴────► cancelling → idle  (Escape)
  ↑                                                ↓
(key press)                                  (450ms display)
```

1. **recording**: Key pressed → validate (dictation enabled, engine ready, not in active recording) → start a live transcription against a synthetic per-dictation session id (reuses the live VAD / chunk / streaming-WAV pipeline) → show bubble, start timing
2. **transcribing**: Key released → `stopLiveTranscription()` finalizes the part → wait up to 1.5 s for the loop's `session-part-ready` event → collect the live segments accumulated during recording into the dictation transcript
   - **No words**: the `Stopped` status's `speech_outcome` decides. `no_speech`: show "Didn't catch that" and delete the audio. `heard`, which includes sounds too faint to transcribe: show "Didn't catch that" and keep the audio, since the engine can return no text for real words. `incomplete`, or no status within 5 s: show "Dictation failed" and keep the audio, adding "audio kept" once the file is saved.
   - **Quick tap**: the backend refuses a stop until the start is through, so `handleStop` waits for the start before it stops, for up to 5 s.
3. **processing**: If `slot.aiEnabled && slot.prompt` → call AI API with transcription + system prompt
4. **done**: Route output based on `slot.outputAction`:
   - `"paste"`: `clipboard_paste(text, true)` — copies to clipboard + auto-pastes via osascript
   - `"clipboard"`: `clipboard_paste(text, false)` — copies to clipboard only
   - `"new-note"`: Creates a manual session, saves transcription as notes, opens in main window
5. **cancelling**: User pressed Escape → see "Cancellation" below. Suppresses the Output action and the Dictation history write before returning to `idle`.

### Cancellation

Pressing **Escape** while a Dictation is in any non-idle phase (`recording`, `transcribing`, `processing`, or post-failure `done`) fully aborts the Dictation. Once the output action begins (`delivering`), Escape only hides the pill: the words go out, and the history entry and its audio are saved. Implemented entirely in the frontend — no backend changes.

- **Hotkey scope**: `useDictation` registers Escape as a Global hotkey via `@tauri-apps/plugin-global-shortcut` only while a Dictation is non-idle, and unregisters it in `setIdle`. While idle, Escape behaves as the OS / focused app would normally handle it. This is what makes cancel work while the user is focused in another app (the realistic dictation case for `paste` and `clipboard` Output actions).
- **Cancel reducer** (`handleCancel`): takes ownership by setting `phase = "cancelling"` synchronously, then runs a single linear teardown: abort the AI `AbortController`, resolve the stop-deferred so any waiting `handleStop` unblocks, emit the `cancelled` Bubble state, call `commands.stopLiveTranscription()`, wait up to 1.5 s for the part to finalize (`session-part-ready`), delete it via `commands.deleteAudioFiles` (tried once more after 2 s if the file is left behind, then logged), hold the Bubble for 450 ms, hide, idle.
- **Cooperative bail-points**: every `await` in `handleStop` and the ghost-transcription guard in `handleStart` are followed by `if (isCancelled(run)) return;`, so a cancel that arrives mid-stop bails cleanly without double-running teardown.
- **What is suppressed**: the Output action (`paste` / `clipboard` / `new-note`) does not fire, no `dictation_history` row is written, the finalized session part is deleted, and toggle-mode state is cleared via the existing `dictation-idle` event.
- **Late audio**: a part finished after the reducer stopped waiting for it is deleted when `session-part-ready` arrives.
- **What still happens**: the Sidecar's currently-in-flight Chunk transcribe is allowed to finish; its result is discarded by the cancel reducer (no per-request abort IPC). Capture itself is app-wide and stays running, so the next Dictation can start immediately.
- **Scope**: a regular Session and a Dictation cannot run concurrently (`LiveTranscriptionState` is single-occupancy on the Rust side), so cancel cannot affect a Session's stream. Pressing Escape during a Session does nothing dictation-related — the hotkey isn't registered.

### Where a dictation shows

Decided once per dictation, as it starts, from the display it will show on: the active display, the one the pointer or the frontmost app's window moved to last, where both the ambient surface and the pill go (`chooseDictationSurface` in `useDictation.ts`, which asks Rust's `active_ambient_display`).

| Display | Live states (recording, transcribing) | No sound / Didn't catch that / Dictation failed | Delivery toasts (Copied, Saved as a note, the fixes) |
|---|---|---|---|
| Built-in notched display | Notch wings, with the slot's name in a bottom hat | Notch toasts | Ambient surface |
| Any other Mac display (no notch, or an external display on a notched Mac) | Floating bottom pill, as before | Bottom pill | Ambient surface |
| Windows | Floating bottom pill, as before (the taskbar pill gives way to it) | Bottom pill | Ambient surface |

The ambient surface shows nothing for a dictation in the pill: it no longer reads capture presence without a recording as dictating. A plain paste gets no toast anywhere; the words appearing say it.

**In the notch.** `useDictation` sends `ambient:dictation` (`{ state: "recording" | "transcribing" | "processing" | "idle", slotName }`) to the `ambient` window instead of `dictation:state`, never shows the pill window, and sends its issues as `ambient:flash` `{ kind: "dictation-issue", issue: "no-input" | "no-speech" | "error", retry }`. The ambient model turns them into a `dictating` or `finishing` activity, which outranks a running recording's wings; `nextDictation` keeps the start across a repeated `recording`, and every live phase ends any toast on the surface. The left wing has the amber capture dot and four live level bars; the right wing the elapsed time; a spinner and "Transcribing" / "Processing" follow. The slot's name hangs centred below the notch in a **bottom hat**: the pill's name tab turned over (18 pt, `text-2xs`, 10 pt padding, 10 pt corners, truncated at 192 pt), drawn as part of the notch's own path (`notchPath`'s `hw` × `hh`) so it reads as one black shape, with 4 pt concave fillets where it leaves the notch. The hat is in the spring's shape (`Shape.hw`, `Shape.hh`), so it enters and leaves with the wings and snaps under Reduce Motion, and it is inside the reported hit rect, so it takes clicks and the 4 pt hover hysteresis applies to it. It shows through the whole dictation, a no-sound toast included, and goes with the dictation's wings. "No sound from the mic" (neutral glyph, 2.5 s) leaves the recording running; "Didn't catch that" (neutral glyph) and "Dictation failed" (red warning) carry "hold ⌃⇧D to try again" (or "press" in toggle mode) and stay 5 s. A cancel drops the wings at once with no toast. While a dictation is in the notch, the surface holds a move to another display, as the card does, so it stays in the notch it started in.

### Dictation Pill Window

Used on every display without a notch and on Windows (see above). Separate Tauri window (`?window=dictation`) configured as:
- 360×104px (room for the pill's shadow), transparent, no decorations, no shadow, always-on-top, skip taskbar, no focus steal
- Positioned at bottom-center of screen while a dictation runs, and briefly after one fails or is cancelled
- `DictationPill` is a 32px dark capsule (the `--hud` tokens, the same in both themes) with the slot's name in a small tab on top. While dictating it shows an amber dot, live mic level bars from the `audio-level` event and the elapsed time; then a spinner, or a red xmark with the shortcut to try again. A delivered dictation (pasted, copied, saved as a note) closes the pill at once: `announceDelivery` hides it and sends a `delivered` flash to the ambient surface, which toasts the outcome; the history row keeps it. Its width follows its content on the `--ease-spring` curve, which Reduce Motion turns off
- `showBubble()` uses `commands.showOverlayPanel("dictation")`, `hideBubble()` uses `commands.hideOverlayPanel("dictation")` — platform-agnostic (macOS: NSPanel, others: WebviewWindow)
- `App.tsx` routes to `DictationPill` when `?window=dictation` is detected, avoiding hook violations

### Backend Command

`clipboard_paste(text, auto_paste)` in `commands/dictation.rs`:
- Writes text to clipboard via `pbcopy` (macOS) / `clip` (Windows)
- If `auto_paste`: waits 50ms, then simulates Cmd+V via `osascript` (macOS)

## Analytics

Privacy-first usage analytics via [Aptabase](https://aptabase.com) — no user IDs, no fingerprinting. The Aptabase Tauri plugin automatically attaches app version (from `tauri.conf.json`), OS, and locale to every event.

### Setup

- **Rust**: `tauri-plugin-aptabase` registered in `lib.rs` with `env!("APTABASE_KEY")` (compile-time). On `RunEvent::Exit`, flushes pending events via `flush_events_blocking()`.
- **Frontend**: `@aptabase/tauri` JS SDK. All calls go through `src/lib/analytics.ts` — typed wrappers around `trackEvent()`, fire-and-forget (no awaiting).
- **ACL**: `aptabase:allow-track-event` in `capabilities/default.json`.
- **Build**: `APTABASE_KEY` sourced from `.env` (local) or GitHub Secrets (CI). Optional for dev — analytics silently disabled when unset.

### Event Taxonomy (~35 events)

| Category | Events | Key Props |
|----------|--------|-----------|
| App lifecycle | `app_launched`, `app_exited` | capture_source, theme, ai_provider, dictation_slot_count |
| Sessions | `session_created`, `session_stopped`, `session_deleted`, `sessions_cleared`, `manual_note_created` | source, trigger (sidebar/tray/shortcut), duration_seconds, segment_count |
| Dictation | `dictation_started`, `dictation_completed`, `dictation_failed`, `dictation_cancelled`, `dictation_slot_created/deleted/configured`, `dictation_history_cleared`, `dictation_history_entry_deleted`, `dictation_moved_to_note` | slot_id, duration_ms, ai_processed, output_action, error_reason, phase (cancelled-from) |
| AI chat | `chat_message_sent`, `chat_tool_executed`, `chat_tool_undone`, `chat_cleared` | context, action_id, tool_name |
| Navigation | `search_used`, `folder_created`, `session_pinned/unpinned`, `session_moved_to_folder` | — |
| Shortcuts | `shortcut_used` | shortcut_id |
| Engine | `engine_error` | error, phase |
| Settings | `setting_changed`, `ai_provider_changed`, `ai_connection_tested` | setting_name, new_value, provider, success |
| Content | `audio_playback_started`, `segment_edited`, `segment_hidden` | duration_seconds |
| Stream health | `stream_health_event` | source, status |

### Design Principles

- **No content tracking**: Never log transcript text, note content, or AI messages. Only structural metadata (counts, durations, IDs).
- **Booleans as 0/1**: Aptabase props only support strings and numbers — no booleans.
- **Truncation**: Error messages capped at 100 chars to avoid PII leakage.
- **Fire-and-forget**: Analytics never blocks UI or throws. All `trackEvent` calls are caught silently.
- **Single file**: Adding a new event = add a typed export to `analytics.ts` + one call at the integration point. No other files need to change.

## Ring Buffer Design

The `AudioRingBuffer` is the performance-critical component:
- **Single-producer, single-consumer** (SPSC) pattern
- **Producer** (audio callback): writes via `UnsafeCell`, stores `write_pos` with `Release`
- **Consumer** (app thread): loads `write_pos` with `Acquire`, reads from buffer
- **Monotonic counter**: `write_pos` never resets (wraps via modulo), enabling `snapshot_since()`
- **Silence fill** (Windows system audio only): WASAPI loopback delivers nothing while nothing plays, so `start_silence_fill()` puts the buffer on the PC's clock. When more than 100 ms is missing, the next callback (`begin_delivery()`, placed by the packet's capture timestamp) or the next read, whichever comes first, writes the missing time as zeros. A read claims the gap with a compare-and-swap before zeroing it, so a callback never waits: if it loses the race it writes its packet after the claim. The clock leaves out sleep, when the mic buffer doesn't advance either. Other buffers never start a fill and have one writer.
- **Bounded reads**: `snapshot_range(from, until)` reads only the requested half-open cursor range, caps to committed samples, and reports `overrun` when the ring buffer has already overwritten the requested start. Hard-stop finalization and bounded live draining use this instead of implicitly reading to the current write head.
- **Per-buffer format**: Each ring buffer is created with its device's native sample rate and channel count. `start_mic()` does not mutate `AudioManager.config` — the buffer carries its own format. All extraction methods read each buffer's `sample_rate()` / `channels()` and deinterleave multi-channel data to mono before mixing or WAV export.
- **Default config**: `capture_history_seconds` (Rust default 180, frontend default 300 via `bufferMaxSeconds`). Devices typically operate at 48kHz (mono for mic, stereo for system audio on macOS). Ring buffer size is calculated from the actual device rate. `DEFAULT_SAMPLE_RATE` (16kHz) in `yapstack_common::config` is a fallback when no buffer is active.

## IPC Protocol (Sidecar)

JSON-line protocol over stdin/stdout. Each message is a single JSON object followed by `\n`.

**Requests** (tagged union via `#[serde(tag = "type")]`):
- `{"type":"transcribe", "id": 1, "audio_path": "/path/to/file.wav", "language": "en", "diarization": false}`
- `{"type":"load_model", "id": 2, "model_path": "/path/to/models/parakeet-tdt-v3-int8"}`
- `{"type":"shutdown"}`

**Responses**:
- `{"type":"transcription", "id": 1, "text": "...", "segments": [...], "duration_ms": 500}`
- `{"type":"model_loaded", "id": 2}`
- `{"type":"error", "id": 1, "message": "..."}`
- `{"type":"progress", "id": 1, "percent": 0.5}`

## Platform Support

| Feature | macOS | Windows (x64 MSVC) | Linux |
|---------|-------|---------------------|-------|
| Microphone capture | cpal (CoreAudio) | cpal (WASAPI) | cpal (ALSA) |
| System audio capture | cpal loopback (always available) | cpal loopback (WASAPI) | Unavailable |
| Parakeet transcription | parakeet-rs + ORT (WebGPU / CPU) | parakeet-rs + ORT (WebGPU / CPU) | parakeet-rs + ORT (CPU) |
| Entitlements | audio-input, screen-capture | N/A | N/A |

### Windows WASAPI notes

- **System audio loopback** uses WASAPI event-driven loopback capture. When no application is producing audio, the loopback stream delivers zero packets — this is expected WASAPI behavior, not a stream error. The ring buffer counts that time as silence (see Ring Buffer Design), and mixed extraction waits for it so the saved file stays in step.
- The stream health watchdog skips write-position stall detection for system audio on Windows, because filled silence advances the position even without a stream. System streams rely solely on the cpal error callback flag for failure detection.
- Microphone privacy settings on Windows 10/11 can block desktop app access. Capture-start failures surface as `CaptureState::Error` with an error message visible in the title bar and via toast notification.

## Audio Playback

Session audio is stored under each session's tracked audio directory as one file per part: `{session_id}.{part_index}.wav` (or `.mp3` if the session was finalized in MP3 format). The default audio dir is `$APP_DATA_DIR/audio/`; users can override it via the `audioSaveLocation` setting, in which case each session's parts live there. Playback uses a custom URI scheme protocol:

```
audio-stream://localhost/{filename}
```

### Why a custom protocol?
The `convertFileSrc()` asset protocol URL (`asset://localhost/...`) works for `<audio>` elements in production builds but fails cross-origin in dev mode (`localhost:5173` vs `asset.localhost`). The custom `audio-stream` protocol is registered in `lib.rs` and serves audio files from any directory listed in `TrustedAudioDirs`. The trust list is seeded on startup from the app's audio folder and the `audio_save_locations` table, then extended when a recording starts. `own_audio.rs` holds the checks every use of a recording's path goes through.

### Range request support
The protocol supports HTTP `Range` headers for audio seeking. Returns `206 Partial Content` for range requests with `Content-Range` header, or `200` with full file for non-range requests. Content type is set per extension (`audio/wav` for `.wav`, `audio/mpeg` for `.mp3`). Security: only files inside a trusted dir are served, and path traversal is rejected.

### Multi-part playback and seeking
`session_audio_parts` is the durable source of truth for which files belong to a session. The frontend reads parts in `part_index` order, and playback / timestamp seeking treats them as a single continuous timeline by routing through a parts-aware `seekTo` (segments carry their per-session offset, not per-file). On a session resume, the new part's `audio_offset_seconds` base is set to the cumulative duration of prior parts.

### Playback sync
`AudioPlayer` provides time updates via `requestAnimationFrame`. `ChatView` highlights the active segment by matching `currentPlaybackTime` against `audio_offset_seconds`. Clicking a segment timestamp seeks the audio via the parts-aware `handleSeek`.

## Sync (optional feature)

Behind the off-by-default `sync` cargo feature the live SQLite database is converted to
cr-sqlite CRRs and synchronized end-to-end encrypted through a self-hosted blind relay.
The full system specification — user contract, device lifecycle, drain and audio lanes,
relay endpoints, invariants and their tests, and the register of where the design
documents and the implementation differ — is [`SYNC_SPEC.md`](SYNC_SPEC.md). The
cryptography is normative in [`CRYPTO_SPEC.md`](CRYPTO_SPEC.md); running the relay is
[`self-hosting.md`](self-hosting.md). `CRYPTO_SPEC.md` still cites `architecture §N`
(the original decision report); `SYNC_SPEC.md` §13 maps those section numbers, and code
comments now cite `SYNC_SPEC` / `CRYPTO_SPEC` sections directly.

## Key Design Decisions

1. **Sidecar process for inference** — Isolates the heavy native ML runtime (parakeet-rs + ONNX Runtime) from the main app binary. Crash isolation. Can be updated independently.
2. **Lock-free ring buffer** — Audio callbacks cannot block. SPSC with atomics avoids mutex contention.
3. **DTO layer in Tauri commands** — Domain types don't derive `specta::Type`. DTOs add the TypeScript generation derive and convert via `From` impls.
4. **Feature flags for optional native deps** — `webgpu` on yapstack-transcription-sidecar is opt-in on top of the default `parakeet` feature. System audio is always compiled in via cpal loopback (no feature flag).
5. **16-bit PCM WAV export** — WAV files are written at the configured capture source's output rate (mic for `MicOnly`, system for `SystemOnly`, mic-rate mixed output for `Mixed` when mic is present). The sidecar resamples to 16kHz mono before inference. 16-bit quantization is sufficient (-96 dB noise floor).
6. **Session tracking via write_pos** — Sessions record the ring buffer's monotonic write position at start and stop. `SessionWavWriter` streams audio incrementally to disk every poll, and stop-time tails are flushed with `snapshot_range()` so post-stop samples never enter the finalized part.
7. **Custom URI scheme for audio** — `audio-stream://` protocol serves session audio (WAV or MP3) from any allow-listed directory with range request support, avoiding cross-origin issues with the default asset protocol during development.
8. **`session_audio_parts` is the durable source of truth for session audio** — Each session has zero or more part rows (`part_index = 0, 1, 2…`); when `LiveTranscriptionConfig.persist_audio_part` is true (default for actual sessions) the row is inserted from Rust at finalize time *before* `session-part-ready` is emitted, so a missed FE event can't lose the file. Dictation flips the flag off — its synthetic per-utterance id has no `sessions.id` row, so the path goes onto `dictation_history` instead and the parts table only ever holds rows that round-trip to a real session. Resuming a session appends a new part rather than overwriting; the FE concatenates parts at playback time. `audio_save_locations` tracks every directory the app has ever written into so reconciliation on next startup can recover orphans even if the row insert was missed.
9. **`useDictation` registers Escape as a global hotkey only while non-idle** — Escape cancels an in-flight Dictation, suppresses the Output action, deletes the streamed audio, and skips the `dictation_history` write. The hotkey is unregistered when idle so it doesn't override the focused app's normal Escape handling.
