# 0016. The user's hides and the app's are separate columns

- **Status**: Accepted
- **Date**: 2026-12-27
- **Companion**: ADR 0006 (synced schema evolution), ADR 0014 (Rust owns the schema), ADR 0015 (only visible segments are indexed).

## Context

A call is recorded as two channels, the microphone and the system audio. On laptop speakers the microphone also hears the other people, so their lines are stored twice, the second time as the user's. Those copies fill search results, AI context and exports, and credit the user with words they never said.

The app can find the copies and hide them. Hiding must be reversible: undo has to bring back exactly the lines a repair hid, on any device and after a restart, and never a line the user hid. The user's own choice about a line has to win whether it was made before the repair, after it, or on another device that hadn't heard of it.

`segments.hidden` can't carry that. It is one synced value where the last write wins, so a repair on one device and an unhide on another would settle by which row had changed more often, and an undo couldn't tell whose hide it was removing.

## Decision

### 1. One writer per column
| Column | Written by | Meaning |
|--------|-----------|---------|
| `hidden` | the user | 1: they hid the line |
| `keep_visible` (v36) | the user | 1: they showed the line, so the app never hides it |
| `auto_hidden_by` (v35) | the app | `<reason>:<run id>` while a repair hides the line, else `NULL` |

A line is visible when `deleted_at IS NULL AND hidden = 0 AND (auto_hidden_by IS NULL OR keep_visible IS 1)`. `yapstack_schema::VISIBLE_SEGMENT` is the SQL that queries share, v37's triggers index by the same rule, and `isSegmentHidden` is its only spelling in TypeScript. All three are tested against `crates/yapstack-schema/vectors/visible_segments.json`. The session list's line count is a different rule: it also counts the lines the user hid, which the transcript shows dimmed.

- The user hides a line: `hidden = 1`. Shows it: `hidden = 0, keep_visible = 1`.
- A repair marks only lines that are visible and that the user hasn't edited or shown. An undo clears the marks of the runs it names, and nothing else.

Because no column has two kinds of writer, merging can't set a repair against the user. Two devices that repair the same session at once each write a mark; one wins per line, and an undo clears whichever is there.

### 2. No sync version change
Both columns are nullable and start empty, so adding them sends nothing for existing lines. Every line recorded afterwards does send two empty values, one per column, like any other column of a new row. A device on an older version sets aside changes to columns it doesn't have in the schema quarantine, checks them again as it does everything there, and applies them once it updates (SYNC_SPEC §4.3). So its quarantine grows by two entries per new line until then.

Until then it shows the copies, as it does today. A line hidden there is `hidden = 1`, which every device honours and no undo removes.

### 3. The matcher is a crate of its own
`yapstack-duplicates` takes two lists of timed lines and says which microphone lines are copies. It knows nothing of the database or the app, so a check during recording can use the same rules. Its thresholds are one struct, `Settings`. Only near-complete copies are ever hidden. When in doubt a line counts as partly copied and stays:

- Words that differ from the system audio count as the user's own when they are at the start or end of a line, or two or more in a row. One different word inside a line passes as a recogniser's mistake, unless either track has a yes or a no there ("not", "never", "yeah", "don't"). "gonna" and "going to", "15" and "fifteen", or a plural are not differences. Those word lists are English: other languages keep a few more copies, and a single yes or no inside a line can pass there.
- A call can send the user's voice back, and then the microphone has the original. One line can't show that, so the typical delay of the session's copies decides, measured between the starts of lines that begin with the same word. The times of words inside a line are estimates and can point the wrong way. Speakers can only be heard after they play, so if the microphone isn't clearly the later one, or no line starts can be compared, nothing is offered. Speakers so close that they add only about a hundredth of a second look the same as a returned voice, so their copies stay visible. In any session, a line well before its match stays.

### 4. The user decides, one session at a time
Nothing is hidden without being shown first, and a line the user keeps in that review gets `keep_visible = 1`. A session that is recording is left alone. The commands work on a session, so a pass over the whole library is a loop over them if we want one.

## Consequences

- The matcher can still be wrong. It can't see one word of the user's in the middle of a copied line, unless it's an English yes or no, or tell a single returned line less than half a second late from a copy in a session that has real ones. The review before hiding is the safeguard, and it asks the user to check that the lines aren't their own words.
- **Showing a line again on an older version doesn't protect it.** An older version writes only `hidden = 0`, which looks like a line never touched. A later repair can offer that line again, and one already hidden by a repair stays hidden on updated devices. The preview is the safeguard, and showing the line on an updated device settles it. The same goes for a line hidden and shown again before v36.
- Older devices still search and send the copies to AI until they update.
- Every query that reads segments for search, AI, export or statistics must use the visibility rule. A bare `hidden = 0` now counts copies.
- `sessions.total_segments` counts recorded lines, hidden ones included, as before.

## Alternatives considered

- **Hide with `hidden = 1` and keep a list of what each repair hid.** Older devices would hide the copies too, but the list and the flag merge separately: a line the user hid after the repair looks the same as one the repair hid, so an undo would show it.
- **More values for `hidden`** (2 for the app). Older versions test both `hidden = 0` and `hidden != 1`, so they would disagree with themselves, and one column would still have two writers.
- **Delete the copies.** Not reversible, and a wrong match would lose something the user said.
