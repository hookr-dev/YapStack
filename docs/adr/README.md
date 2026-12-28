# Architecture Decision Records

Append-only log of structural decisions and their rationale. Read these to understand *why* the codebase looks the way it does.

## Format

`NNNN-short-title.md` numbered sequentially. Each ADR has:

- **Title** — short verb phrase ("Adopt AGENTS.md...", "Use SQLite for...").
- **Status** — Proposed / Accepted / Deprecated / Superseded by NNNN.
- **Date** — ISO date adopted.
- **Context** — what problem prompted the decision.
- **Decision** — what we chose.
- **Consequences** — what changes for contributors as a result; trade-offs accepted.

## Append-only rule

Don't edit accepted ADRs. To change a decision, write a new ADR that supersedes the prior one and update the prior ADR's status to `Superseded by NNNN`.

## Index

- [`0001-adopt-agents-md.md`](0001-adopt-agents-md.md) — canonical AI-agent instruction file.
- [`0002-chat-context-settings-frontend-schema.md`](0002-chat-context-settings-frontend-schema.md) — per-chat Profile override table created via frontend runtime schema, not a numbered migration.
- [`0003-ai-keys-in-renderer-settings.md`](0003-ai-keys-in-renderer-settings.md) — AI provider keys stay in renderer-persisted settings for now (interim debt; keyring migration deferred).
- [`0004-cross-platform-rollout-windows-first.md`](0004-cross-platform-rollout-windows-first.md) — ship Windows first (Linux deferred/documented); Parakeet WebGPU/Dawn GPU (Whisper stays CPU on Windows); Linux mic-only + X11/Wayland-best-effort when picked up.
- [`0005-parakeet-only.md`](0005-parakeet-only.md) — Parakeet is the only transcription engine; Whisper, its IPC prompt knobs and the CI cmake setup are removed, and Whisper users migrate to Parakeet with a visible download.
- [`0006-synced-schema-evolution.md`](0006-synced-schema-evolution.md) — explicit `CreateSyncTable`/`SyncIndex` migration kinds, index-preserving cutover, table-readiness quarantine, and a relay-enforced sync capability floor for adding synced tables after cutover.
- [`0007-session-artifacts-and-derived-records.md`](0007-session-artifacts-and-derived-records.md) — per-part audio source identity, a durable background job runner, coherent synced derived records (summaries, recaps, speakers) with append-only versions, and the speech-engine/diarization boundary.
- [`0008-fluidaudio-coreml-mac-default.md`](0008-fluidaudio-coreml-mac-default.md) — Parakeet runs on FluidAudio (CoreML on the Neural Engine) on Apple silicon, gated on AE-G1; macOS 14 floor; truthful "ane" label; Sortformer, Windows and Intel stay on ORT; Burn rejected.
- [`0009-local-agent-access.md`](0009-local-agent-access.md) — **Proposed.** A read-only stdio MCP binary (`yapstack-mcp`) inside the app, off by default and failing closed, with per-client views and a copy-paste snippet plus Test button instead of editing other apps' config files.
- 0010 and 0011 are reserved (Spaces, voiceprints).
- [`0012-providers-and-portable-model-references.md`](0012-providers-and-portable-model-references.md) — **Proposed.** Providers and portable model references (provider kind + account identity + model id, resolved on each device) replace Connections, Profiles and Assignments; one resolver; a stored choice is never rewritten or re-routed.
- [`0013-deterministic-dictation-polish.md`](0013-deterministic-dictation-polish.md) — **Proposed.** Rule-based dictation polish in a shared pure Rust crate (`yapstack-polish`), written independently; rules before AI; UniFFI for iOS later, built with Cargo features.
- [`0014-rust-migrations-own-local-schema.md`](0014-rust-migrations-own-local-schema.md) — **Proposed.** Rust migrations own every table, FTS5 index and trigger; the renderer's runtime schema patches (ADR 0002) move to Rust, and the schema moves into `crates/yapstack-schema`.
- [`0015-number-the-transcript-index-by-session.md`](0015-number-the-transcript-index-by-session.md) — any-word search ranks sessions from one index whose row numbers name the session; a `SyncTrigger` migration kind; old rows move in the background.
- [`0016-the-users-hides-and-the-apps-are-separate-columns.md`](0016-the-users-hides-and-the-apps-are-separate-columns.md) — **Proposed.** Lines the app hides (microphone copies of the system audio) are marked in a column only the app writes; the user's hide and unhide are columns only they write, so neither can undo the other across devices.
- [`0017-rows-say-what-kind-of-device-made-them.md`](0017-rows-say-what-kind-of-device-made-them.md) — **Proposed.** Dictations and recordings store the kind of device that made them (Mac, Windows, iPhone), written once and readable without an account.
