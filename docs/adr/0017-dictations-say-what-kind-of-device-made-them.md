# 0017. Dictations say what kind of device made them

- **Status**: Accepted
- **Date**: 2026-12-27
- **Companion**: ADR 0006 (synced schema evolution), ADR 0014 (Rust owns the schema), ADR 0016 (the same way of adding a synced column).

## Context

"How many words did I dictate on my phone?" has no answer: a dictation doesn't record where it was made. A synced column is permanent, since versions that write it stay in use, so each one has to earn its place.

## Decision

A synced fact is added only if it can't be recovered later, a named question needs it, and a screen in this release or the next reads it.

`dictation_history.recording_device_type` (v38) passes: `mac`, `windows` or `iphone`. `NULL`, or a value this version doesn't know, is an unknown device.

- **Written once, when the row is made.** Nothing updates it, so merging never has two values to choose from.
- **The iPhone labels the dictations it already has,** in the transaction that adds the column, so a reinstall, a restored backup or an update cut short can't leave it half done. It has no sync, so all of them are its own. When it gets sync, a library must still pass v38 before its first download.
- **Computers leave the rows they already have unknown.** Theirs may have come from any device.

`yapstack_schema::DeviceType` is the list. The desktop's TypeScript writes its own rows, and both are tested against `crates/yapstack-schema/vectors/device_types.json`. The iPhone's rows are written by Rust.

iPhone dictations also start saving `wav_duration_seconds`, a column that exists. It means what it does on the desktop: the length of all the audio captured, silence included. There is no audio file behind it, so only `wav_file_path` says whether there is something to play.

### Left out

- **A device id.** No screen asks which of two Macs made a dictation. The id that exists is a sync fingerprint: empty without sync, and only a name while the device is on the account's list.
- **The same column on `sessions`.** Nothing reads it, and a recording can be resumed on another device, so one value would credit the wrong one.

## Consequences

- No sync version change. A device on an older version sets the new column's changes aside, one per new row, shows and edits those rows as before, and applies the type once it updates (SYNC_SPEC §4.3). Dictations it makes meanwhile are unknown everywhere.
- Two devices of the same kind can't be told apart: two Macs are both `mac`.
- The relay learns nothing: the type travels inside the encrypted changes.
