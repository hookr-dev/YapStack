# 0017. Rows say what kind of device made them

- **Status**: Proposed
- **Date**: 2026-12-27
- **Companion**: ADR 0006 (synced schema evolution), ADR 0014 (Rust owns the schema), ADR 0016 (the same way of adding a synced column).

## Context

"How many words did I dictate on my phone?" has no answer: a dictation doesn't record where it was made. `sessions.recording_device_id` holds a sync fingerprint, which is empty without sync, needs the account's device list to mean anything, and means nothing once the device leaves that list. It also decides which device may finish an interrupted recording, so it isn't free to reuse.

## Decision

`dictation_history` (v38) and `sessions` (v39) each get one nullable column, `recording_device_type`: `mac`, `windows` or `iphone`. `NULL`, or a value this version doesn't know, is an unknown device.

- **Written once, when the row is made.** Nothing updates it, so merging never has two values to choose from. A session resumed on another device keeps the type it started with, while `recording_device_id` moves to the device that resumed it.
- **The type alone.** It answers the question without an account and after a device is removed. A device id on dictations would add an identity that is empty without sync, to answer a question nobody has asked: which of two Macs.
- **Recordings and dictations only.** Typed notes leave it `NULL`.
- **No backfill.** Rows from before stay unknown.
- **The iPhone leaves `recording_device_id` empty.** It has no sync identity yet, and its sessions are saved finished, so the rules that read the id have nothing to protect there.

`yapstack_schema::DeviceType` is the list. The desktop's TypeScript writes its own rows, and both are tested against `crates/yapstack-schema/vectors/device_types.json`. The iPhone's rows are written by Rust.

iPhone dictations also start saving `wav_duration_seconds`. It means what it does on the desktop: the length of all the audio captured, silence included. There is no audio file behind it, so only `wav_file_path` says whether there is something to play.

## Consequences

- No sync version change. A device on an older version sets the new column's changes aside, one per new row, shows and edits those rows as before, and applies the type once it updates (SYNC_SPEC §4.3). Rows it makes meanwhile are unknown everywhere.
- The relay learns nothing: the type travels inside the encrypted changes.
- Two devices of one kind can't be told apart. If that is wanted, an id is another column, and rows made until then won't have it.
