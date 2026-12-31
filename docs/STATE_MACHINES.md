# State machines

Who owns each asynchronous lifecycle, what crosses the Rust ↔ renderer boundary, and which tests pin it. Read this before you change a lifecycle or add a second writer to shared state.

The type names below are the source of truth for the exact states. This doc records ownership and the rules that must survive a refactor. Event names live in `EVENTS` in [`apps/desktop/src/lib/events.ts`](../apps/desktop/src/lib/events.ts). The renderer has one Zustand store, [`apps/desktop/src/stores/appStore.ts`](../apps/desktop/src/stores/appStore.ts).

**One rule for every section.** Each piece of state has one writer. When the renderer and Rust both need it, Rust holds the truth and the renderer mirrors it from events, or the renderer holds it and Rust never infers it. A new lifecycle that needs a second writer needs a lease or a sequence number, and a line in this doc.

## Recording session

- **Owner.** Split. Rust owns the capture runtime: the `session` slot in `LiveTranscriptionSlots` (`src-tauri/src/commands/live_transcription.rs`). The renderer owns the session row and its status: `createAndStartSession`, `resumeSession` and `stopActiveSession` in `appStore.ts`, and the event hook `hooks/useLiveTranscriptionEvents.ts`.
- **States.** Rust slot `Idle → Starting → Running → Stopping → Idle`. The DB row is `recording` or `completed`. There is no pause. "Resume" starts a new audio part on a completed session.
- **Boundary.** Commands `start_live_transcription`, `stop_live_transcription("session")` and `get_live_transcription_status` (boot recovery). Events `live-transcription-status`, `live-transcription-segment`, `session-part-ready`, `session-wav-error`, `session-wav-warning`, `backfill-complete`, `stream-health`. Tray events `tray:new-session`, `tray:new-session-all`, `tray:stop-session`.
- **Rules.**
  - Rust rejects a start when the same slot is not `Idle`. A failed setup reverts `Starting` to `Idle` (`StartingSlotRevertGuard`). Stop during `Stopping` is a no-op.
  - The renderer flips the row to `recording` only after Rust accepts the start. `creatingSession` makes the start single-flight.
  - The status listener drops events from dictation and from any session that is not `activeSessionId`.
  - Segment writes are serialized before finalize. Rust inserts the audio-part row before it emits `session-part-ready`.
  - Resume refuses a row that is not `completed`, or one that another device still records (`isRecordingStale`).
  - At boot, Rust reconciles audio parts and then sweeps orphaned rows this device owns, before the webview loads.
- **Tests.** Vitest under `apps/desktop/src/`: `stores/*Session*.test.ts`, `lib/session-*.test.ts`, `components/{Session,Recording}*.test.tsx`. Rust: the `tests` modules in `src-tauri/src/commands/live_transcription*` and `transcription_scheduler.rs`. Gap: no test drives the `RuntimeSlot` transitions themselves.

ADR 0007 names `session_jobs` and `recording_runs`. Neither exists in code yet.

## Rewind capture

- **Owner.** Rust. `AudioRingBuffer` (`crates/yapstack-audio/src/ring_buffer.rs`) and `AudioManager` (`manager.rs`), driven by `src-tauri/src/commands/audio.rs`. The renderer starts capture in `autoSetup`, restarts it on a settings change, and displays it.
- **States.** `CaptureState`: `Idle`, `Capturing`, `Error`. The buffer lives in memory only. Rewind is the `backfill_seconds` a session start asks for.
- **Boundary.** Commands `start_capture` (an already-running capture is success), `stop_capture`, `get_capture_status`, `get_buffer_info`, `peek_capture_energy`. Events `capture-status` and `buffer-info` (emitted on change from the capture poll loop in `lib.rs`), `devices-changed`, `stream-health`.
- **Rules.** The renderer never restarts or pauses capture while a session is active; the first-close notice, which offers a pause, waits for a close without one. A device-broker restart during a live session goes through the live loop (`LiveSessionPresent`, `RestartIntentInbox`), not straight to the manager. A restart that fails leaves capture wanted but its stream down; the broker's retries, the next default-device change or the next recording bring it back. `stop_capture` ends the wish, also during a retry pause; under a running recording or dictation, the live loop's watchdog opens capture again and it stays on afterwards.
- **Tests.** Rust only: the `tests` modules in `crates/yapstack-audio/src/`, `src-tauri/src/commands/audio.rs` and `src-tauri/src/device_broker.rs`. Gap: no vitest covers the capture or buffer events.

## Dictation

- **Owner.** Split. The renderer owns the run: `hooks/useDictation.ts`, started by the `yapstack:dictation-start|stop|cancel|idle` window events from `hooks/useGlobalShortcuts.ts`. Rust owns the `dictation` slot in `LiveTranscriptionSlots` and the dictation mic window (`DictationOwnsMic`, `MicOwnershipGuard` in `commands/transcription.rs`).
- **States.** Renderer: each run has its own `RunState`, `recording → transcribing → processing → delivering → done`, or `cancelling`. No current run means idle. Rust slot uses the same `RuntimeSlot` as sessions. The overlay shows `BubbleState`.
- **Boundary.** Commands `start_live_transcription` with `source_kind: dictation`, `stop_live_transcription("dictation")`, `apply_volume_duck`, `restore_volume`, `clipboard_paste`, `show_overlay_panel`, `hide_overlay_panel`. `dictation:state` goes from the renderer to the overlay window only.
- **Rules.**
  - Each run has a fresh id. Listeners filter on `source_kind` and that id.
  - A stop that comes before the start resolved waits up to 5 s for it, then stops as usual or fails. A run that was cancelled or timed out by then is stopped once its start resolves, and a late failure is only logged. The next run's start is sent after that, because the stop command names no run.
  - `delivering` begins just before the output action and can't be cancelled. The history entry owns the audio from there; Escape only hides the pill.
  - Volume duck and restore are ordered. A restore never runs before its duck.
  - Dictation segments never enter the session tables (`dictationSessionId`).
  - A session start clears a stale dictation mic flag only when the dictation slot is `Idle`.
- **Tests.** `hooks/useDictation*.test.tsx`, `components/settings/Dictation*.test.tsx`; Rust `truncate_at_earliest_dictation_in_range` in `live_transcription.rs`. Gap: `useDictation.ts` has no test.

## Speech engine setup and download

- **Owner.** Split. The renderer orchestrates: `autoSetup`, `downloadParakeetModel` and `retryCoreMlSwitch` in `appStore.ts`, with `hooks/useAutoSetup.ts`, `useDownloadProgress.ts` and `usePreparingModel.ts`. Rust owns the download, the client and the sidecar (`commands/transcription.rs`, `crates/yapstack-transcription`). The sidecar owns accelerator fallback (`load_with_cpu_fallback` in `crates/yapstack-transcription-sidecar/src/engines/parakeet.rs`).
- **States.** `EnginePhase`: `idle → downloading → initializing → ready`, or `error`. The loaded engine reports its accelerator and whether it fell back (`loadedEngineInfo`).
- **Boundary.** Commands `download_parakeet_model`, `delete_parakeet_model`, `download_sortformer_model`, `init_transcription_client`, `shutdown_transcription_client`, `get_transcription_status`, `get_engine_catalogue`. Events `model-download-progress`, `transcription-engine-loaded`.
- **Rules.**
  - `autoSetup` is single-flight.
  - `init_transcription_client` is idempotent for a matching config and errors on a different one.
  - A failed switch to a new variant retries the previous variant once and records the failure for the UI. It does not try any other variant.
  - A fallback to CPU is reported in the loaded event, never silent.
- **Tests.** `stores/parakeet*.test.ts`, `hooks/use*Model*.test.ts`. Rust: the `tests` modules in `crates/yapstack-transcription/src/` and `crates/yapstack-transcription-sidecar/src/`, plus `crates/yapstack-transcription-sidecar/tests/`.

The renderer listens for `transcription-engine-dropped`, but nothing in Rust emits it.

## Sync lanes

- **Owner.** Rust. `crates/yapstack-sync-client` (the loop), `src-tauri/src/sync.rs` (feature `sync`; audio uploads and what the app adds) and `crates/yapstack-sync`. The renderer only reads status (`lib/sync.ts`, `lib/syncDisplay.ts`, `refreshSyncStatus` in `appStore.ts`). [`SYNC_SPEC.md`](SYNC_SPEC.md) §6.2 lists the four lanes: drain, SSE subscriber, write kick, audio uploader.
- **States.** Cutover: `SwapStarted → BackupMoved → SwapCompleted`, journaled on disk. Drain health: `DrainHealth`. The status phase is one of `disconnected`, `connecting`, `connected`, `syncing`, `catching_up`, `auth_expired`, `unreachable`. Audio upload: `UploadState` `Pending → Sealing → Uploading → Done`, or `Failed`, or `Missing` when neither this device nor the relay has the audio.
- **Boundary.** Event `sync://applied`, emitted only when peer rows merged. The `sync_*` and `audio_*` commands in `sync.rs`.
- **Rules.**
  - An interrupted cutover is recovered from its journal before the DB opens.
  - Stopping the drain stops and joins all four lanes.
  - A single failure stays quiet; a run of failures surfaces (`FailSurface`).
  - Rows with a schema gap or a crypto failure go to quarantine, never to the live tables.
  - An interrupted upload restarts from `Pending`.
  - The renderer debounces `sync://applied` with a max wait and never writes sync state.
- **Tests.** Rust: the `tests` modules in `src-tauri/src/sync.rs`, `crates/yapstack-sync-client/src/` and `crates/yapstack-sync/src/`, plus `crates/yapstack-sync/tests/` and `crates/yapstack-server/tests/`. Vitest: `stores/*Sync*.test.ts`, `stores/probeRelay.test.ts`, `lib/sync*.test.ts`, `components/Sync*.test.tsx`, `components/sync/*.test.tsx`.

## Update install

- **Owner.** Renderer. `lib/updater.ts` checks, downloads, installs and relaunches through the updater and process plugins. `hooks/useUpdateCheck.ts` checks 5 s after launch, then every 4 h. Rust only registers the plugin.
- **States.** `UpdateStatus` in `lib/updater.ts`. Download progress comes from the plugin's `Started`, `Progress` and `Finished` events.
- **Boundary.** Plugin IPC only. No app command or app event.
- **Rules.** An install during a live recording asks first. A dismissed version is held in memory, not persisted.
- **Tests.** None. Gap.

## Shared keys and files

| Key or file | Writer | Reader | Lifetime |
| --- | --- | --- | --- |
| localStorage `yapstack-settings` (Zustand persist: `settings`, non-secret `syncConfig`) | Renderer | Renderer | Until the user resets the app |
| localStorage `yapstack-window-position` | Renderer | Renderer | Until reset |
| `yapstack.db`: sessions, segments, dictation history, notes, folders, tags, chat | Renderer, through `db_execute` | Renderer; Rust for sync | Permanent |
| `yapstack.db`: `session_audio_parts`, `audio_save_locations`, boot orphan sweep | Rust | Renderer, Rust | Permanent |
| `yapstack.db`: `_yapstack_*` sync tables (outbox, meta, session, quarantine, upload queue) | Rust | Rust | Local only, never synced |
| `yapstack.db.cutover-journal`, `.crr-staging`, `.pre-sync-backup` | Rust | Rust | One cutover or its recovery |
| `sync-session.enc` (keys in the OS keychain) | Rust | Rust | Until sign-out |
| `audio-fetch-cache/`, `audio-fetch-tmp/` | Rust | Rust | Cache, cleared on demand |
| `audio-upload-tmp/`: at most two encrypted recordings | Rust | Rust | Until it is uploaded or the upload lane stops; swept at its start |
| `audio/{session}.{part}.{wav,mp3}` or the custom save location | Rust | Rust; renderer deletes through commands | Until the session is deleted |
| `models/<variant>` and the CoreML compile cache | Rust | Rust | Until the model is deleted |
| Logs and `yapstack-panic.log` | Rust (renderer forwards through `log`) | Renderer `LogsPanel` | Rolling daily |
| Rewind buffer | Rust | Rust | Memory only |
| `agents.json` | Rust | `yapstack-mcp`, Rust | Permanent |
| `agents-activity.jsonl` | `yapstack-mcp` appends; Rust trims and clears | Rust | About 30 days or 2,000 lines; rewritten at launch, then only when a day or 200 lines over |
| `agents-connected/*.lock` | `yapstack-mcp` | Rust, which also deletes ended ones | While the AI app is connected |
