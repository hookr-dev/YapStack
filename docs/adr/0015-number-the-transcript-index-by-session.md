# 0015. Number the transcript index by session

- **Status**: Proposed
- **Date**: 2026-12-13
- **Companion**: ADR 0006 (migration kinds on a synced database), ADR 0009 (the agent server's read layer), ADR 0014 (Rust owns the schema).

## Context

A search matched only when one transcript segment, about 11 words long, held every word. People remember some of the words, spread over a conversation. Measured on public meetings, ranking by any word over passages and whole sessions together finds far more of the right sessions.

Ranking whole sessions needs to know which session each match is in. `segments_fts` numbered its rows in writing order, so that took a lookup for every match. On a library of 1,100 hours a common question has over 100,000 matches, and the lookups alone took 350 ms at the 95th percentile.

The obvious alternative is a second index with one document per session. It holds a second copy of every transcript, it must be rewritten whenever any segment changes, so it has to lag behind, and until it catches up it still holds text the person has just hidden or deleted.

## Decision

### 1. The row number names the session
A `segments_fts` rowid is `block * 2^24 + slot`. `segments_fts_blocks` gives each session a block. A search reads only the matching row numbers and adds up each session from them. There is no second index and nothing that lags: the index changes in the same transaction as the segment.

### 2. Only visible segments are indexed
Hidden segments leave the index, as deleted ones already did. A change to a segment now scans its session's rows rather than the whole index, and a change to anything but its text, session, hidden or deleted state doesn't touch the index.

### 3. A `SyncTrigger` migration kind
v33 replaces the three triggers on `segments`, a synced table, which the runner refused as `Plain` on a synced database. `SyncTrigger` allows the app's own triggers on synced tables and the local tables they fill. The runner checks the effect instead of parsing the SQL, because trigger bodies contain statements: no row written, and nothing about a synced table changed except the app's triggers.

### 4. Old rows move in the background
v33 itself only creates the table and the triggers, so it takes milliseconds whatever the library's size. `renumber_step` then moves a few hundred rows per transaction. Until a row moves, search looks its segment up the old way. Results are complete throughout, so there is nothing to warn about; searches are only slower for that minute.

Progress is the rows themselves: block 0 is what is left. An app stopped at any point carries on from there, which iOS needs.

## Consequences

- The index takes the same space as before. `segments_fts_blocks` is one short row per session.
- Both tables are local-only and never synced. A trigger fills them from local edits and merged changes alike.
- A `segments_fts` rowid means something now. Nothing may insert into it without a rowid.
- The 2^24 slots in a block are also used up by edits. That is 16 million per session.
- The cutover compares every table's row count, the index's internal tables included, so it holds renumbering off until it is done.
- Text that leaves the index stops being found at once, but SQLite may keep its words in free space in the file, as it does for any deleted row.
- A trigger on a synced table must not name another synced table in its body, or cutover's table rebuild fails.
- `BLOCK_SIZE` is written out in v33's SQL, so changing it needs a new migration.
- The other three indexes keep FTS5's own numbering. v34 gives them an ordinary index on the ids in their `_content` tables instead, which SQLite keeps in step.

## Alternatives considered

- **A whole-session text index:** rejected for the reasons above: a second copy, about 70 MB per 1,000 hours, always behind.
- **A column or table mapping each index row to its session:** rejected. It still costs a lookup per match.
- **Renumbering inside the migration:** rejected. It would hold up launch for 20 seconds or more on a large library.
- **`segments.rowid` as the index's rowid:** rejected. SQLite may renumber it on VACUUM, and the cutover rebuild does.
