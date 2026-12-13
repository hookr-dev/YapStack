# Ubiquitous Language

The shared vocabulary for YapStack. Use these terms verbatim in code, docs, PRDs, issues, and UI copy. When a synonym appears in the "Aliases to avoid" column, prefer the canonical term.

## Capture

| Term                | Definition                                                                                                                | Aliases to avoid                  |
| ------------------- | ------------------------------------------------------------------------------------------------------------------------- | --------------------------------- |
| **Capture**         | The act of acquiring raw audio frames from one or more devices into a ring buffer.                                        | Recording, listening              |
| **Capture source**  | Which audio inputs are being captured: `MicOnly`, `SystemOnly`, or `Mixed`.                                               | Input mode, audio source          |
| **Mic**             | The user's selected microphone input device.                                                                              | Microphone, input device          |
| **System audio**    | Loopback capture of the system output device. Also the UI term ("System audio only", "Mic and system audio").             | Loopback, desktop audio, speakers, computer sound, this computer's sound/audio |
| **Ring buffer**     | The lock-free SPSC in-memory rolling audio store, sized by `capture_history_seconds`.                                     | Audio buffer, queue               |
| **Capture history** | The rolling window of audio retained in the ring buffer (default 300 s frontend / 180 s Rust).                            | Buffer window                     |
| **Stream**          | A single cpal input stream bound to one device. A capture may own a mic stream and/or a system stream.                    | Audio stream                      |
| **Stream restart**  | Recovering a cpal stream in place, reusing the existing ring buffer so no audio is lost. May rebind to the previously bound device (e.g. on a same-device retry) or to a different device (auto-failover); the resulting `bound_device_name` is surfaced on `stream-health`. | Reconnect, reset                  |
| **Stream health**   | The frontend-visible status of stream supervision: `restarted`, `restart_failed`, `restart_abandoned`.                    | Stream state                      |
| **Auto-failover**   | A **Stream restart** triggered by an OS device-change event (default-device change or a previously bound device leaving the device list), which re-binds the affected **Source** to the new system default. Drives the "Switched to {name}" toast on the FE. | Failover, hot-swap                |
| **Device broker**   | The always-on Tauri-side task that owns the receiving end of the audio crate's runtime-agnostic device-event sink. Debounces bursty Core Audio listener events in a 250 ms window, emits `devices-changed` to the FE, and dispatches **Auto-failover** restart intents through the live-transcription loop (or directly to `AudioManager` when no live session is active). | Device manager                    |

## Sessions and segments

| Term                  | Definition                                                                                                            | Aliases to avoid          |
| --------------------- | --------------------------------------------------------------------------------------------------------------------- | ------------------------- |
| **Session**           | A bounded recording with its captured audio and ordered list of segments, persisted in SQLite.                        | Recording, take           |
| **Segment**           | A single transcribed utterance with start/end timestamps, text, confidence, and optional speaker ID.                  | Chunk, transcript line    |
| **Backfill**          | Re-transcription of audio captured *before* live transcription started, emitted as `origin: "backfill"` segments.     | History, replay, prefill  |
| **Session audio**       | The umbrella term for a session's persisted audio. A session's audio is composed of one or more **Session audio parts**; each part is one file in the user's chosen format. | Audio file, recording file |
| **Session audio part**  | One ordered slice of a session's audio (`part_index = 0, 1, 2…`), persisted as one file at `{audio_dir}/{session_id}.{part_index}.{wav\|mp3}` and recorded as one row in `session_audio_parts`. A fresh session has `part_index = 0`; resuming appends `part_index = N`. The DB row is the durable source of truth — written from Rust at finalize time before any FE event. | Audio chunk, segment audio |
| **Resume**              | Continuing a paused/stopped session by appending a new **Session audio part** rather than overwriting. Segments and parts both continue numbering from where the prior run left off. | Re-open, re-record         |
| **Session WAV**         | The WAV form of a single **Session audio part** (16-bit PCM mono). Always streamed to disk during recording; survives finalization only when **Audio export format** is `wav`. | Wav file                   |
| **Session MP3**         | The MP3 form of a single **Session audio part**, produced at finalization by encoding the streamed WAV and **deleting** the WAV. The part row keeps only the `.mp3`. | Compressed audio           |
| **Audio export format** | The user's choice of persisted session-audio encoding: `wav` or `mp3`. Applied at part finalization (and to user-triggered re-saves).             | Output format, save format |
| **MP3 bitrate**         | The user-configurable encode quality for the MP3 form (8–320 kbps).                                                                                  | Quality, kbps              |
| **Audio save location** | The user-overridden filesystem path where session audio parts are written (default `$APP_DATA_DIR/audio/`). Tracked in `audio_save_locations` so reconciliation can recover orphans on next startup. | Export path                |
| **Trusted audio dir**   | A directory in the runtime allow-list that the `audio-stream://` handler is willing to serve files from. Seeded at startup from `session_audio_parts.file_path` parents and `audio_save_locations`, then extended at finalize time. | Audio root                 |

## Transcription engines

| Term                | Definition                                                                                                          | Aliases to avoid                |
| ------------------- | ------------------------------------------------------------------------------------------------------------------- | ------------------------------- |
| **Engine**          | A transcription backend the sidecar can run. Today only `Parakeet` (ADR 0005).                                      | Backend, model type, provider   |
| **Variant**         | A specific weights bundle for an engine, e.g. a Parakeet TDT v3 directory.                                          | Model size, flavor              |
| **Model**           | The downloaded weights on disk: a multi-file ONNX directory (Parakeet) or a single ONNX file (Sortformer).          | Weights, checkpoint             |
| **Speech model**    | UI name for the downloadable speech-to-text **Model**, on iOS described by size, speed and accuracy rather than by engine name. "Speech recognition" names only the Settings page. | Speech recognition (for the download), model (alone), engine |
| **Sidecar**         | A standalone worker process spawned by the desktop app that speaks JSON-line IPC. Generic pattern; today the only sidecar is the transcription sidecar. | Worker, helper process          |
| **Transcription sidecar** | The `yapstack-transcription-sidecar` binary that hosts the engine (Parakeet) for one session.                 | Whisper sidecar, ASR worker     |
| **Embedding sidecar** | Reserved name (`yapstack-embedding-sidecar`) for the planned embedding worker. Not yet implemented.              | Vectorizer, embedder            |
| **Execution provider** | The ORT runtime backend for Parakeet: `cpu` or `webgpu`. Chosen per spawn: `auto` (default) picks per model and platform, `YAPSTACK_PARAKEET_ACCEL` overrides. | Accelerator, EP only            |
| **Transcription client** | The Rust-side handle that owns the sidecar process and sends transcribe/load/shutdown requests.                | Whisper client (legacy alias)   |

## Live transcription

| Term                  | Definition                                                                                                                  | Aliases to avoid          |
| --------------------- | --------------------------------------------------------------------------------------------------------------------------- | ------------------------- |
| **Live transcription** | The async loop that polls the ring buffer, runs VAD, dispatches chunks to the sidecar, and emits segments in real time.    | Streaming transcription   |
| **VAD**               | Voice Activity Detection. YapStack uses Silero V5 ONNX, one shared session, with per-source LSTM state.                     | Speech detection          |
| **Source**            | One audio origin in the live loop, either `mic` or `system`. Each source has independent VAD state and cursors.             | Channel, track            |
| **Chunk**             | A contiguous span of speech extracted from one source between VAD start and end, sent as one transcribe request.            | Segment (in raw audio)    |
| **Pre-roll**          | Audio retained before VAD start to avoid clipping the first phoneme (250 ms).                                               | Lookback, lead-in         |
| **Hallucination filter** | The sidecar's reject pass: drops `[BLANK_AUDIO]`-style tokens, low-confidence noise (< 0.4), canned outros at any confidence ("thanks for watching"), and short fillers ("yeah", "thank you") below 0.6. | Output filter, blacklist  |

## Overlay windows

| Term | Definition | Aliases to avoid |
|---|---|---|
| **Overlay window** | A small Tauri NSPanel that lives outside the main window — always-on-top, decorationless, transparent, visible across spaces, non-activating. YapStack has two: the **Dictation bubble** and the **Insight card**. | HUD, widget, floater |
| **Ambient surface** | The one recording indicator outside the app: a true-black extension of the notch on a notched Mac, a pill under the menu bar on other Mac displays, a pill above the taskbar on Windows. Its own window, not an **Overlay window**. Hangs the **Insight drawer** while live insights are docked. | Recording indicator (retired floating window), notch widget |
| **Active display** | The display the user works on: whichever the pointer or, on macOS, the frontmost app's window moved to last, so Cmd-Tab or a Space switch counts as much as a mouse move. The **Ambient surface**, the **Dictation bubble** and the **Insight card** appear on it and follow it. | Pointer display, current screen |
| **Dictation bubble** | The 220×96 **Overlay window** that appears center-bottom during a **Dictation**, showing its state (`listening` / `transcribing` / `processing` / `done` / `error`). | Dictation HUD |

## Diarization

| Term             | Definition                                                                                                  | Aliases to avoid       |
| ---------------- | ----------------------------------------------------------------------------------------------------------- | ---------------------- |
| **Diarization**  | Assigning each segment to a speaker. Available only when engine is Parakeet and `diarizationEnabled` is on. | Speaker separation     |
| **Sortformer**   | The ONNX speaker-diarization model that runs as a post-pass after Parakeet transcription.                   | Diarization model      |
| **Speaker ID**   | A small integer (0, 1, 2…) assigned by Sortformer to a contiguous audio range.                              | Speaker index, voice ID |
| **Speaker label** | The display name for a speaker — defaults to `Speaker N`, user-renamable per-session.                      | Speaker name (ok)      |

## Dictation

| Term                       | Definition                                                                                                              | Aliases to avoid          |
| -------------------------- | ----------------------------------------------------------------------------------------------------------------------- | ------------------------- |
| **Dictation**              | A short voice-to-text capture optimized for dropping text into the active app or clipboard. Runs through the same live-transcription pipeline as a session, under a synthetic dictation id (not a real `sessions.id`), and finalizes one **Session audio part** at `{dictation_id}.0.{wav\|mp3}`. The audio is kept on the `dictation_history` row regardless of **Output action**; only cancel deletes it.                | Quick note, voice command |
| **Dictation slot**         | A named, reusable dictation preset. Carries id, name, enabled flag, AI rewrite model choice (**off**, **Use default** or a **Model reference**), prompt, output action, and default binding. The slots array is unlimited; one slot ("Raw Dictation") ships by default. | Preset, profile           |
| **Dictation activation mode** | How a slot's hotkey behaves: `hold` (push-to-talk, recording while held) or `toggle` (press to start/stop).          | Trigger mode              |
| **Output action**          | What to do with a finished dictation: `paste` into the focused field, `clipboard`, or `new-note` (create a session).    | Insertion mode, sink      |
| **Dictation history**      | Persisted log of past dictation outputs, distinct from sessions and exposed in the sidebar's `dictation` list filter.   | Recents                   |
| **Keyboard dictation**     | iOS: the mode where the app keeps the microphone on so the YapStack keyboard dictates in any app without opening YapStack. Started from the Keyboard dictation control, its Shortcut, or by opening the app once from the keyboard; a Live Activity shows while it lasts. Nothing is kept outside a dictation. Code calls it the dictation session (`DictationSession`). | Dictation session, session, standby, warm mic, "Keep microphone ready", "Microphone held" |
| **Ready**                  | iOS: the on-state of **Keyboard dictation**. Ending it is **End**. | On, held, armed, End Session, release |
| **Stay ready for**         | iOS: the choice of how long **Keyboard dictation** stays **Ready** after it starts or after the last dictation: 5 minutes, 15 minutes, 1 hour, or Until ended (the keyboard menu's chips shorten them to 5 min, 15 min, 1 hr). Set in Settings › Keyboard or the keyboard's menu; stored as `dictationSessionLength` in the App Group. With Until ended, the status reads "Ready · until you end it". | Keep microphone ready, session length, Until I end it |
| **Volume duck**            | Temporarily lowering the system output volume during a dictation so the user can hear themselves over earphone playback. Snapshots `(device_id, prior_level)` at apply and restores that *original* device on release, so a default-output change mid-duck (AirPods connect, USB DAC unplug) doesn't strand the original device at the ducked level. Only ever lowers — never raises. macOS only; no-op elsewhere. | Volume lowering, attenuation |
| **Duck target**            | The volume level (0.0–1.0) the system output is reduced to during a **Volume duck**. Persisted as `dictationDuckTarget`. | Duck level, ducked volume |

## Shortcuts and permissions

| Term                         | Definition                                                                                                  | Aliases to avoid           |
| ---------------------------- | ----------------------------------------------------------------------------------------------------------- | -------------------------- |
| **Shortcut**                 | A named, user-rebindable in-app action (e.g. `command-palette`, `new-note`, `filter-all`).                  | Hotkey (in app), command   |
| **Binding**                  | The actual key combination assigned to a shortcut or dictation slot.                                        | Keybind, accelerator       |
| **Default binding**          | The factory-assigned binding for a shortcut or dictation slot before user customization.                    | Default keybind            |
| **Global hotkey**            | A system-wide keybinding registered with the OS (used by dictation slots even when YapStack is unfocused).  | System shortcut            |
| **Command palette**          | The Cmd+K overlay that searches sessions, notes, segments, folders, and runs shortcut actions.              | Quick switcher, Cmd+K menu |
| **Screen capture permission** | The macOS TCC grant required to capture system audio loopback on recent macOS versions.                    | Screen recording perm      |

## Notes and organization

| Term             | Definition                                                                                                                    | Aliases to avoid               |
| ---------------- | ----------------------------------------------------------------------------------------------------------------------------- | ------------------------------ |
| **Note**         | A rich-text document attached to exactly one session (UNIQUE `notes.session_id` FK), stored as HTML and edited via Tiptap.    | Document, markdown, write-up   |
| **Note version** | A historical snapshot of a note's content.                                                                                    | Revision, history entry        |
| **Folder**       | A user-created container for grouping sessions. Supports nesting. Folders contain sessions, not notes directly.              | Group, tag, collection         |
| **Pin**          | A boolean flag promoting a session into the "Pinned" list filter.                                                            | Star, favorite                 |
| **Share**        | A folder-scoped sharing record (table exists from migration v6, currently unused by the app).                                 | Export, public link            |
| **List filter**  | The sidebar's view scope: `all`, `pinned`, `folder`, or `dictation`.                                                          | View, tab                      |

## AI providers and models

| Term                  | Definition                                                                                                                                                                                                                                                  | Aliases to avoid                                                            |
| --------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------- |
| **Provider kind** | The *kind* of backend a **Provider** talks to: the cloud accounts `openai`, `anthropic`, `gemini` and `openrouter`, the local servers `ollama`, `lmstudio` and `llamacpp`, or `custom` (any other OpenAI-compatible server). A fixed enum, not an instance. | Vendor, backend type |
| **Provider** | One configured AI backend on this device: a cloud account or a local server. Carries a device-local id, a **Provider kind**, an **Account label**, an address, an optional **API key**, an on/off switch and its **Available models**. It is created only by a successful **Connect**. Several providers of one kind are allowed ("OpenAI" and "OpenAI (work)"). Replaced the old Connection. | Connection, provider config, endpoint |
| **Account label** | A provider's name, unique among this device's providers of the same kind. It is what a **Model reference** names, so renaming a provider moves this device's choices with it. A removed provider's label stays taken while a stored choice names it; only the same cloud or local kind can take it back, when both the removed provider and the new one are at the kind's default address. | Provider name, connection name |
| **Model reference** | A portable value `(provider kind, account label, model id)` stored inline wherever a model is chosen. It never carries a device-local provider id. Each device resolves it to its own provider with the same kind and label; no match makes the choice **Unavailable**. Replaced the old Profile. | Profile, model profile |
| **Default model** | The main default: the model chat uses, and every usage left on **Use default** follows. Unset means AI isn't set up. The usages with their own optional default are AI actions & summaries, Dictation AI rewrite and Live insights. | Chat assignment, Assignment |
| **Available models** | The cached list of models a **Provider** reports via `/v1/models`. Advisory: a model id missing from it is still attempted, and the **Model picker** accepts a typed model id. The picker shows it through the **Model catalogue**, never raw. Opening a picker checks again, in the background, every provider that's on and whose list is over a day old (an hour after a failed check); a failed check keeps the old list. | Model catalog (legacy), fetched models |
| **Model catalogue** | The bundled data (`lib/model-catalogue.json`, shared with the iPhone) and rules that turn **Available models** into what a picker offers: the newest listed version of each **Model family** as **Recommended**, then **More models** (current but not named) and **Older models** (dated snapshots, superseded versions and older families) folded away. With no family listed, up to three of the newest known models stand in as **Newest available**. A provider with five models or fewer shows them all. Models that can't write text (embeddings, speech, live voice, images, moderation, realtime, and models that need another API) are left out of every text feature. `scripts/check-model-catalogue.mjs`, run weekly by its own workflow, reports when the data falls behind; the apps never contact models.dev. | Model manifest, model list |
| **Model family** | A line of models in the **Model catalogue** that keeps its name across versions, such as GPT Luna or Claude Sonnet, with a role label ("Fast", "Balanced"). Its pattern captures the version from an id, so a new version is recommended as soon as the provider lists it. A newer version never replaces a stored choice. | Curated model, model tier |
| **Recent models** | The models last picked on this device, as **Model references**. The **Model picker** shows up to three that would otherwise be folded away. | History |
| **Favorites** | Starred **Model references**, kept on the AI config. The **Model picker** opens on them when one can be picked. A favorite whose provider is off or gone stays listed as **Unavailable**. | Pinned models, quick list |
| **Hidden model** | A model id the user hid from every picker in a provider's **Models** dialog. Hiding never changes a stored choice; a hidden model that a choice still names shows as "Hidden". | Disabled model |
| **Added model** | A model id the user added by hand to a provider's **Models** dialog. Always offered, listed or not. | Custom model (in UI copy) |
| **Use default** | A stored choice (`"inherit"`) that follows its parent default: an Insight or chat override follows its usage default, a usage default follows the **Default model**. | No profile assigned |
| **Connect** | Adding a **Provider** by listing its models. Success saves it, turned on, and offers the **Use it** step: the **Default model** and each usage's model, each with a Test, plus the dictation consent switch. Failure shows the reason and saves nothing. | Add provider, save connection |
| **Unavailable** | A stored choice that can't run on this device because no provider has its kind and label, or that provider is off. It stays stored, the picker shows it with the reason, and the feature fails visibly. It is never re-pointed to another provider. | Missing profile, dangling id |
| **Model picker** | The one component that chooses a model everywhere (`ModelPicker`): the chat bar, the Models section, the **Use it** step, each dictation slot and each Insight. A fixed-size popover: a rail of **Favorites** and providers, search across every provider, and one row shape (provider icon, name, role or id, state, star, check). The current choice is never folded away. Each provider shows its **Model catalogue** with a locality line ("On this computer" for a loopback address, otherwise "Sent to <label>"). | Profile picker, chat profile picker |
| **Provider mark** | How a provider is drawn: its kind's logo mark (OpenAI, OpenRouter, Ollama, LM Studio), or a monogram tile for llama.cpp, custom servers and any second account of a kind. No two providers on one device are drawn alike. The same on desktop and iPhone. | Provider icon, sparkle |
| **API key** | A user-supplied secret authenticating one **Provider**. Stored on the provider in app settings (ADR 0003); the OS keychain move is the next AI ADR. | Token, credential |
| **Chat override** | The chat bar's **Model picker** choice for one chat context, stored as a **Model reference** in `chat_context_settings.model_ref`. It wins for typed messages and actions sent from that bar; **Use default** deletes the row. | Model switcher, profile selector |

## Live insights

| Term | Definition | Aliases to avoid |
|---|---|---|
| **Insight** | A user-defined extraction unit that runs an LLM call against the live session transcript on a cadence trigger and renders its output in the **Insight drawer** or the **Insight card**. Bundles `{ id, name, type, model, prompt, trigger }`. Two orthogonal axes: **Insight type** (*what* it extracts) and **cadence** (*when* it fires). | Watcher, lens, recap, live profile, extraction profile |
| **Insight type** | *What* an Insight extracts. A template (`summary` / `glossary` / `action-items` / `decisions` / `questions` / `topic`) that seeds a starter prompt + a recommended **cadence**, or `custom` for a freeform prompt. Editing a templated prompt flips the type to `custom` (same pattern as a cadence preset → custom). Distinct from **cadence**: type is content, cadence is timing. | Template, category, kind, mode |
| **Default Insight** | The **Insight** persisted in `settings.insights.defaultInsightId` that auto-loads as the **Current Insight** at the start of every session. `null` means "no auto-start." Edited only from Settings → AI → Insights. | Active insight (legacy), preferred insight |
| **Current Insight** | The runtime, session-scoped **Insight** producing output right now. Initialized from the **Default Insight** at session start; mutated only from the drawer's or card's header (the picker, "Off for this recording"). Cleared on session end. Diverging from the Default mid-session does NOT update the Default. | Active insight (legacy), running insight |
| **Insight trigger** | The per-Insight rule that decides when an Insight **fires**. A **cadence preset** plus four levers: **threshold** `thresholdWords`, **settle** `settleSeconds`, **floor** `minIntervalSeconds`, **ceiling** `maxWaitSeconds`. Stored as `trigger` on the Insight. Replaces the legacy fixed `heartbeatSeconds`. | Heartbeat (legacy), interval, polling rate |
| **Cadence** | *When* an Insight fires — a rhythm, orthogonal to content. A monotonic tempo scale: `responsive` (clause-level, fast) / `balanced` (sentence-level, default) / `relaxed` (passage-level, patient) resolve to a fixed lever set from `TRIGGER_PRESETS` (the source of truth — retunable without a data migration); `custom` uses the Insight's own stored levers. | Heartbeat (legacy), cadence preset, summary/jargon/topic (legacy names) |
| **Threshold (W)** | Trigger lever — fire after ~W new words accumulate since the last fire. `0` disables the accumulation path (interval-only). | Word cap, buffer size |
| **Settle (P)** | Trigger lever — once the threshold is met, wait for P seconds of no new speech before firing (fire on the pause, not mid-sentence). `0` = fire immediately. | Debounce, pause, quiet |
| **Floor (F)** | Trigger lever — cooldown; never fire more often than once per F seconds. | Min interval, rate limit |
| **Ceiling (M)** | Trigger lever — liveness guarantee; force a fire after M seconds even if the threshold is unmet. Also the sole retry cadence after an error. | Max wait, timeout |
| **Insight tick** | A single firing of the ~1 s **Insight** scheduler — cheap (arithmetic + store read, no LLM) — that evaluates the **Insight trigger** and may produce an **Insight fire**. | Heartbeat fire, poll |
| **Insight fire** | The LLM call an **Insight tick** triggers when the trigger's threshold+settle **or** ceiling condition is met. At most one in flight (ticks during a call are dropped); after an error, retries only at the **ceiling**. | Run, call, request |
| **Insight result** | The latest LLM response for the **Current Insight** — `{ content, generatedAt, segmentCountAtRun }`. Replaced on each successful **Insight fire**. v1 keeps latest-only (not persisted to SQLite). | Output, extraction, response |
| **Insight drawer** | The latest **Insight result** hung from the **Ambient surface** under its wings (above them on a taskbar pill) while recording, shown when (Insights enabled) AND (Live transcription active) AND (Current Insight set) and the insight is docked. Folds into the wings, peeks on hover, pins on click. | Insight overlay (retired), insight widget, HUD |
| **Insight card** | The **Insight drawer** broken away into its own **Overlay window**: dragged by its header, follows the **Active display**, docked back from its button or by dropping it near the notch or taskbar. Whether insights are docked or torn off is runtime state (`insightPlacement`). | Detached overlay, floating insight |
| **Insight backfill** | The one-time immediate **Insight fire** against the session-so-far transcript when the **Current Insight** changes (or at session start). Implemented by resetting the fire clock so the next tick meets the **ceiling** at once — the drawer or card shows fresh output without waiting out the normal cadence. | Catchup run, primer, switch backfill |

## AI chat

| Term              | Definition                                                                                                                          | Aliases to avoid       |
| ----------------- | ----------------------------------------------------------------------------------------------------------------------------------- | ---------------------- |
| **Chat**          | A conversation with an LLM scoped to a context (a session, a folder, the pinned set, dictation history, or global), exposed via the floating chat bar. Uses the **Default model** unless a **Chat override** is set for its context. | Assistant, copilot     |
| **Context key**   | The string that scopes a chat: `global`, `pinned`, `dictation`, `folder:{id}`, or a session id. Determines what content the LLM sees and where messages are filed. | Scope, channel         |
| **Chat message**  | One turn (user or assistant) in a chat, persisted in SQLite with its context key.                                                   | Reply, exchange        |
| **Tool**          | A typed function the LLM can invoke via OpenAI tool calling. Each tool declares a `kind` (`"read"` or `"mutate"`) and an optional `affects` effect set; only `mutate` tools enter the Undo window. The current registry has ten: `update_title`, `save_to_notes`, `pin_session`, `tag_session`, `add_session_to_folder`, `replace_in_transcript` (mutating); `search_folders`, `search_sessions`, `search_dictations`, `get_session_context` (retrieval). | Action, function call  |
| **Citation**      | An inline `[[seg:ID]]` reference in chat output that resolves to a clickable timestamp chip on a segment.                           | Reference, link        |
| **Undo window**   | The 10-second period after a tool mutation during which the user can revert it.                                                     | Grace period, rollback |

## Lifecycle and states

| Term                | Definition                                                                                                   | Aliases to avoid             |
| ------------------- | ------------------------------------------------------------------------------------------------------------ | ---------------------------- |
| **Engine phase**    | The transcription engine's current readiness: `idle` → `downloading` → `initializing` → `ready` or `error`.  | Engine status, model status  |
| **Live phase**      | The live-transcription stream's UI state: streaming, stopped, or error.                                      | Streaming state              |
| **Session stopping** | The grace period after the user ends a session during which the WAV is finalized and the engine is released. | Finalizing                   |
| **Onboarding flow** | A named first-run setup sequence (e.g. picking an engine, granting permissions). Completion is timestamped.  | Setup wizard, first-run flow |
| **Update available** | The notification payload signaling a new app version is ready, with version and release notes.              | New version banner           |

## Audio mixing

| Term            | Definition                                                                                  | Aliases to avoid    |
| --------------- | ------------------------------------------------------------------------------------------- | ------------------- |
| **Mix config**  | The mic/system blend parameters applied when capture source is `Mixed`.                     | Mixer settings      |
| **Mic gain**    | The mic-channel multiplier in the mix config (1.0 = unity).                                 | Mic level, mic vol  |
| **System gain** | The system-audio-channel multiplier in the mix config.                                      | System level        |
| **Normalize**   | A flag that rescales the mixed output to avoid clipping after gains are applied.            | Auto-level          |

## Relationships

- A **Session** owns zero or more **Session audio parts** (one row per resume, ordered by `part_index` in `session_audio_parts`) and many **Segments**. Each part is exactly one file — a **Session WAV** *or* a **Session MP3**, never both — at the user's chosen **Audio export format** at finalize time. Choosing `mp3` re-encodes the streamed WAV and deletes it. Parts are concatenated at playback time, never on disk.
- A **Session** has zero or one **Note** (enforced by `UNIQUE` on `notes.session_id`); a **Note** has zero or many **Note versions**.
- A **Session** can belong to zero or many **Folders**, and a **Folder** can hold zero or many **Sessions** — many-to-many via the `session_folders` join table. **Folders do not contain Notes directly**; a note is reachable through its session.
- A **Capture** writes into one **Ring buffer** per **Source**; **Live transcription** reads from those buffers.
- An **Engine** runs inside the **Sidecar**; the **Transcription client** is its in-process handle. The engine's readiness is tracked as the **Engine phase**.
- **Diarization** assigns a **Speaker ID** to a **Segment**; the user maps it to a **Speaker label** per-session (Zustand-persisted, not in SQL).
- A **Chat** is scoped by a **Context key** (a session id, a folder id, `pinned`, `dictation`, or `global`) and resolves its model through the **Default model**, or the AI actions default for actions, unless a **Chat override** is set; the override wins for that conversation. Session-scoped chats may emit **Citations** that resolve to that session's **Segments**.
- A **Model reference** names a provider by **Provider kind** and **Account label**, never by id. One model resolver owns precedence: the **Chat override**, the item's choice, the usage default, then the **Default model**. A stage passes on only when it is **Use default**, never because a reference failed to resolve.
- Removing a **Provider** rewrites no stored choice: every choice that names it reads **Unavailable**. Renaming a provider is the one action that rewrites choices, on this device only.
- A **Provider** holds the **API key** (in app settings; OS keychain migration is a tracked follow-on) and **Available models**. Failures (auth, network, server down) surface as feature-level errors — no fallback chain is attempted.
- **Dictation** produces transcribed text without creating a **Session** unless the active **Dictation slot**'s **Output action** is `new-note`. Either way it is logged in **Dictation history** (with the finalized **Session audio part**'s path on `wav_file_path`; the `session_id` FK is set only on `new-note`).
- A **Dictation slot** owns one **Binding** (a **Global hotkey**), one **Dictation activation mode**, and a tri-state AI rewrite choice: **off** (never sends text to a model), **Use default** (follows the Dictation AI rewrite default) or a **Model reference**. The rewrite runs with the slot's **prompt**.
- **Capture source** = `Mixed` is the only mode that consults **Mix config** (mic gain, system gain, normalize).
- An **Insight** has one model choice (`Insight.model`): **Use default** (follows the Live insights default) or a **Model reference**.
- The **Insight drawer** or **Insight card** renders only when (a) **Live insights** is enabled, (b) **Live transcription** is active, and (c) a **Current Insight** is set. It hides automatically when any of those become false.
- The **Current Insight** is initialized from the **Default Insight** at every session start. Mid-session edits to the Default in Settings do not retroactively update the Current — Settings affects future sessions only.
- An **Insight fire** consumes only the segments that arrived since the last successful fire (delta), plus the prior **Insight result** in a `<previous>` block. v1 does not apply per-Insight context windows beyond this delta + previous combination.
- An **Insight backfill** fires once per **Current Insight** change. Subsequent fires are scheduled by the **Insight trigger** (threshold+settle, bounded by floor and ceiling).
- An **Overlay window** is shown/hidden by main-window-side controller hooks (`useDictation`, `useInsightController`) via the generic `show_overlay_panel(label)` / `hide_overlay_panel(label)` Tauri commands. Cross-window state flows main → overlay via Tauri events, not shared Zustand.

## Example dialogue

> **Dev:** "When **live transcription** runs with **Mixed** capture, do mic and system share **VAD** state?"

> **Domain expert:** "No. Each **source** has its own Silero stream state and its own **chunk** cursor. They share the Silero ONNX session, but a mic utterance ending doesn't close a system utterance."

> **Dev:** "If **diarization** is on, when does the **speaker ID** show up on a **segment**?"

> **Domain expert:** "Only when the sidecar has a **Sortformer** model. The **sidecar** runs **Sortformer** on the same chunk audio, picks the max-overlap speaker per segment, and returns it inline. The frontend then groups consecutive same-ID segments under a **speaker label** the user can rename."

> **Dev:** "And **backfill** segments — do they go through the same path?"

> **Domain expert:** "Same transcribe call, just submitted to the **scheduler** at `Backfill` priority and emitted with `origin: \"backfill\"`."

> **Dev:** "When a **Session** finalizes, what determines whether we end up with a WAV or an MP3?"

> **Domain expert:** "The **Audio export format** setting. We always stream a **Session WAV** to disk during recording — that's the working buffer. At finalization, if the format is `wav`, we keep it. If it's `mp3`, we encode at the configured **MP3 bitrate** to produce a **Session MP3** and delete the WAV. Each recording run produces one such audio artifact — the **Session audio part** for that run. A session that's resumed N times ends up with N+1 parts; the **Audio player** stitches them in `part_index` order at playback time."

> **Dev:** "And **Dictation** — does it write to `session_audio_parts`?"

> **Domain expert:** "It uses the same live-transcription pipeline so the chunking, VAD, and streaming-WAV machinery are reused, but it sets `persist_audio_part: false` so finalize *skips* the `session_audio_parts` insert — that table is keyed on `sessions.id` and the dictation id is synthetic. Capture finalizes the file at `{dictation_id}.0.{wav|mp3}` regardless of **Output action**, and the path lands on the `dictation_history` row (`wav_file_path`, `wav_duration_seconds`) so the user can replay it. The difference between actions is what happens to the *text* — `paste` and `clipboard` route it out of the app, `new-note` also creates a real **Session** and links it via `dictation_history.session_id`. The audio is only deleted on cancel."

> **Dev:** "If I drag a **Session** into a **Folder**, does it leave its current folder?"

> **Domain expert:** "No — a session can sit in many folders at once. The relationship is many-to-many through the `session_folders` join table. Adding to a new folder doesn't remove it from any existing one; you have to remove it explicitly."

> **Dev:** "And the **Note** for that session — does it move with the folder, or have its own folder?"

> **Domain expert:** "A **Note** has no folder of its own. It's pinned 1:1 to a single **Session** by `notes.session_id`, and you reach it through the session. Folders contain sessions; notes ride along."

> **Dev:** "If a user wants their local llama.cpp for dictation rewrite but OpenAI for chat, what do they set up?"

> **Domain expert:** "Two **Providers**: one of kind `custom` for the llama.cpp box and one of kind `openai`. They pick the OpenAI model as the **Default model**, and pick the local model in the Dictation slot's **Model picker**. The picker says which runs **On this computer** and which is **Sent to OpenAI**."

> **Dev:** "And if they remove the local provider?"

> **Domain expert:** "The slot keeps its choice and shows it as **Unavailable**. Dictation still delivers the raw text and says the rewrite didn't run. Nothing is silently switched to OpenAI; the user picks another model."

> **Dev:** "When the user changes the **Current Insight** mid-session, do they wait out the cadence?"
>
> **Domain expert:** "No — an **Insight backfill** fires immediately: we reset the fire clock, so the next ~1 s **Insight tick** meets the **ceiling** and fires one run against the session-so-far transcript via `assembleTranscriptContext`. After that, the new Insight's **Insight trigger** takes over — fire on ~`threshold` new words plus a `settle` pause, no sooner than the `floor`, at least every `ceiling`."

> **Dev:** "Why split **Insight type** from **cadence**? Aren't 'summary' and 'jargon' just… what it is?"
>
> **Domain expert:** "They're the *content* (the **type** / its prompt), not the *timing* (the **cadence**). Conflating them was the old mistake — 'Cadence: Jargon' doesn't parse, jargon isn't a rhythm. Now a **Glossary** type runs well on a **Responsive** cadence and a **Rolling Summary** on a **Relaxed** one, but you can pair any type with any cadence. Picking a type seeds a starter prompt and a recommended cadence; both stay editable."
>
> **Dev:** "10 seconds felt wrong — sometimes too fast, sometimes too slow. How does the cadence help?"
>
> **Domain expert:** "It's content-aware, not just clock-aware. **Responsive** fires after ~40 new words and a 0.8 s clause break — a couple of dense sentences surface fast. **Relaxed** waits for ~150 words (≈1 min of talk) and a 2.5 s discourse break, with a 2 min **ceiling** so a monologue still refreshes. Settles are short because our segments are already emitted on Silero-VAD pauses (≥500 ms), so a segment landing *is* a boundary — settle is just the extra trailing quiet on top. The **floor** stops it spamming; the **ceiling** stops it stalling. **Custom** exposes all four levers."

> **Dev:** "If the user picks a different Insight from the overlay header during a session, does Settings reflect the change?"
>
> **Domain expert:** "No — the overlay only edits the **Current Insight** (runtime, ephemeral). The **Default Insight** in Settings is what drives session-start auto-load; the only way to change the Default is from Settings → AI → Insights. Mid-session switches are session-scoped by design — once the session ends, the next one starts fresh on the Default again."

> **Dev:** "What does the × button on the overlay do?"
>
> **Domain expert:** "Clears the **Current Insight** for this session. The overlay hides because the gate fails. The feature toggle and the **Default Insight** are both untouched — when the user starts another session, the overlay returns auto-loaded with the Default."

> **Dev:** "If two Insights both use the same OpenAI model, do they run in parallel?"
>
> **Domain expert:** "No. v1 is single-active — only the **Current Insight** runs. The other one is dormant, zero LLM calls. Parallel insights is a v2 engine change with no data-model migration."

## Flagged ambiguities

- **"Whisper client"** (legacy, no longer in code) vs **Transcription client** (current). The engine-agnostic Rust type is `TranscriptionClient` and the Tauri managed-state alias is `TranscriptionClientState`. The legacy `WhisperClient` / `WhisperClientState` aliases have been removed; "Whisper client" is dead terminology — always say **Transcription client**.
- **"Segment"** is overloaded: it means both a transcribed unit (the domain segment, persisted in SQLite) and, internally, an engine library's raw output unit. In domain language, **Segment** always means the persisted transcribed unit. Use "raw segment" when referring to the library type.
- **"Chunk"** vs **Segment**: a **chunk** is the *audio slice* sent to the sidecar between VAD start/end; a **segment** is what comes back transcribed. Don't use "chunk" to mean transcribed text.
- **"Source"** has two distinct meanings: (1) a **Capture source** enum (`MicOnly`/`SystemOnly`/`Mixed`) chosen at session start, and (2) a single audio origin (`mic` or `system`) within the live loop. The first is a *configuration*, the second is a *runtime entity* with its own VAD and cursor. Prefer **Capture source** for the enum and **Source** alone only inside the live-transcription context.
- **"Model"** vs **Variant** vs **Engine**: an **Engine** is the algorithm family (today only Parakeet); a **Variant** is a specific weights bundle for that engine; a **Model** is the on-disk artifact. "Switching models" is ambiguous — say "switching engine" or "switching variant" depending on intent.
- **"Speaker name"** vs **Speaker label**: code uses `speakerNames` (the persisted Zustand map). In domain prose prefer **Speaker label** to make clear it's a user-facing display string mapped from a numeric **Speaker ID**.
- **"Recording"** is used loosely in UI copy. In domain language a **Session** is the persisted record and a **Capture** is the live act. Avoid "recording" as a noun unless quoting UI text.
- **"Record"** is the UI action that starts a capture and creates a **Session**: **Record** on buttons, command palette and tooltips, **Start Recording** in native menus and shortcut names. Avoid "New session" for the action.
- **"Session WAV"** vs **"Session audio"** vs **"Session MP3"** vs **"Session audio part"**: **Session audio** is the umbrella term for a session's persisted audio. A session is composed of one or more **Session audio parts** (one row per resume in `session_audio_parts`); each part is exactly one file — a **Session WAV** *or* a **Session MP3**, never both — at the user's chosen **Audio export format** at the time that part finalized. Different parts can have different formats if the user changed `audioExportFormat` between resumes. Don't say "the session's audio file" generically — say **Session audio part** when you mean one file, **Session audio** when you mean the whole concatenated thing, and **Session WAV** / **Session MP3** when the format matters.
- **"Hotkey"** vs **Shortcut** vs **Global hotkey** vs **Binding**: a **Shortcut** is a named in-app action; a **Binding** is the key combination assigned to it; a **Global hotkey** is a binding registered with the OS so it fires while YapStack is unfocused (used for **Dictation slots**). Don't use "hotkey" alone — qualify it.
- **"Output"** in dictation context means **Output action** (`paste`/`clipboard`/`new-note`), not the audio output device. Audio output as a *capture target* is **System audio**.
- **"Provider"** has two senses we keep distinct: the AI **Provider** (OpenAI, OpenRouter, a local server or a custom server) for chat, and the ORT **Execution provider** (cpu/webgpu) for the Parakeet engine. Always qualify which one you mean.
- **"Connection"**, **"Profile"** and **"Assignment"** are retired (ADR 0012, persist v35). Say **Provider**, **Model reference** and **Default model** / **Use default**. In UI copy a provider is never called a connection.
- **"Slot"** is reserved for **Dictation slot**. The early design framing "provider slot" was rejected for exactly this collision.
- **"Model catalog"** is legacy terminology. A provider's selectable models are its **Available models**, sourced from `/v1/models` at runtime.
- **"aiEnabled"** is dead. A dictation slot's AI rewrite is its tri-state model choice (**off**, **Use default**, or a **Model reference**).
- **"Active provider"** is legacy. The pre-refactor `AISettings.activeProvider` flag is gone; the **Default model** and per-usage defaults replace it.
- **"Fallback"** is not a YapStack concept for AI routing. If a provider fails, the error surfaces and the user fixes it — there is no automatic retry against another model or provider. Don't propose fallback behavior in plans or PRDs.
- **"Engine phase"** vs **"Live phase"**: the **Engine phase** describes whether the *engine's model* is loaded and ready (idle → downloading → initializing → ready); the **Live phase** describes whether a *live transcription stream* is currently running. They're independent — the engine can be `ready` with no live stream active.
- **"Folder contains notes"** — false. **Folders** contain **Sessions** (many-to-many via `session_folders`); a session has at most one **Note**, and that note is reachable only through its session. There is no `note_folders` table.
- **"Chat is per-session"** — incomplete. A **Chat** is scoped by a **Context key** that can be a session id but can also be `global`, `pinned`, `dictation`, or `folder:{id}`. Don't say "the session's chat" if you actually mean any chat keyed off something other than a session.
- **"Sortformer is a NVIDIA model"** — true upstream, but YapStack pulls weights from the `altunenes/parakeet-rs` redistribution, not directly from NVIDIA. Don't assert NVIDIA-as-source in domain prose.
- **"Share"** is currently a **dormant concept** — the `shares` table is defined (folder-scoped) but no app code reads or writes it. Treat it as planned future work, not a live feature, until that changes.
- **"Profile"** is retired for AI routing. Reference PRDs that call extraction units "profiles" must be translated to **Insight**.
- **"Slot"** is reserved for **Dictation slot**. The PRD framing "Slot" for hotbar-bound extraction units was rejected; an **Insight** is its own entity and is *not* called an "Insight slot".
- **"Backfill"** has two distinct senses, always qualified: **Backfill** (re-transcription of audio captured *before* live transcription started — see "Sessions and segments") vs **Insight backfill** (one-time LLM run against the session-so-far transcript triggered by a **Current Insight** change). Never use unqualified "backfill" in insights context.
- **"Heartbeat"** is legacy. The fixed per-Insight `heartbeatSeconds` interval was replaced by the **Insight trigger** (`threshold` / `settle` / `floor` / `ceiling` + **cadence preset**) in persist version 28; the old value migrates to a `custom` trigger with `floor == ceiling == heartbeat` (interval-equivalent). Say **Insight trigger** / **cadence**, not "heartbeat". Cadence is still per-**Insight**, never global.
- **"Active Insight"** is legacy terminology. The pre-rework `activeInsightId` field on `settings.insights` conflated two distinct concepts (persisted default vs. session-scoped current). Always say **Default Insight** (the persisted Settings field) or **Current Insight** (the runtime state) so it's clear which lifetime you mean. The store field was renamed to `defaultInsightId` in persist version 27.
- **"Off for this recording"** (in the drawer's or card's picker) is NOT the same as **turning the feature off**. It clears the **Current Insight** for the session only; `settings.insights.enabled` and `settings.insights.defaultInsightId` are untouched. The feature on/off toggle lives only in Settings.
- **"Tick"** vs **"Fire"**: an **Insight tick** is the cheap ~1 s scheduler evaluation (no LLM); an **Insight fire** is the LLM call a tick may trigger. Don't conflate them — most ticks do not fire. "Tick" stays reserved for this Insight sense; qualify any other periodic mechanism (e.g. "metrics tick").
- **Insight type** (content) vs **cadence** (timing) are orthogonal and must not be conflated. "Summary", "Glossary", "Jargon" name a *type* (what it extracts) — never a cadence. The earlier presets ("summary" / "jargon" / "topic") wrongly labeled the *timing* lever with content nouns; cadence tiers are now `responsive` / `balanced` / `relaxed` (a tempo scale), and content lives in **Insight type**. Picking a type seeds a prompt + recommended cadence but the two remain independently editable.
- **"Overlay"** alone is ambiguous; prefer **Overlay window** when referring to one of the two Tauri NSPanels and qualify with the specific window name (**Dictation bubble** / **Insight card**) when context matters.

## Sync

Spec: [`SYNC_SPEC.md`](SYNC_SPEC.md). Definitions in [`GLOSSARY.md`](GLOSSARY.md#sync).

| Term | Definition | Avoid |
|---|---|---|
| **Relay** | The blind sync server the user hosts. "Relay" is also the UI term ("Relay address", "Can't reach Relay"). | Sync server, cloud, backend, "the server" (ambiguous with the AI server) |
| **Set up sync** | The wizard: server → account → approval → turn on. | Connect, link, pair |
| **Turn on sync** | Cutover + drain start on this device (`sync_enable`). Distinct from signing in. | Enable account, activate |
| **Approve a device** | An active device re-signs the roster to admit a pending one after the out-of-band code comparison. | Trust, verify, pair |
| **Security code** | Roster fingerprint + key epoch shown on both screens at approval. | Fingerprint (that is the *device* fingerprint), hash |
| **Recovery code** | The one-time 8×4 code that unwraps the vault key. | Backup key, secret key, password reset |
| **Up to date** | Outbox empty, pull at the relay tip, no error, no unreadable changes, relay reachable. | Synced (as a durable badge), connected |
| **Unreadable changes** | Crypto-quarantined peer changesets ("Synced — N changes unreadable"). | Corrupt, failed sync, changeset (in copy) |
| **Pending / active / revoked** | The relay's three device states: signed in but unapproved; approved; removed by another device. | Unverified, trusted, banned, deleted |
| **Turn off sync** | Stop syncing on this device while staying signed in (`sync_disable`); turning it back on resumes in place. | Pause, disconnect, disable account |
| **Change password** | Re-wrap the vault key under a new password; every other device is signed out and asks for the new one. | Reset password (there is no reset), rotate key |
| **Remove a device** | An active device re-signs the roster without another device; that device loses relay access and must be approved again to rejoin. | Revoke (in copy), unpair, kick |
| **Recovery grant** | The one-shot permission a recovery-code sign-in gives a device to admit itself when no approver is left (A7). | Recovery token, bypass |
| **Proof of possession** | The signed sign-in challenge that shows a device holds its own key (A10). | 2FA, device attestation |
| **Account anchor** | The per-(relay, email) baseline a device keeps across sign-outs so it recognises the account. | Cache, trust store |
| **Backed up** (audio) | The relay confirms it holds the blob. | Uploaded to the cloud, mirrored |
| **Downloaded audio** | The local fetch cache of audio recorded elsewhere. | Cached, synced audio |
