# Recipes

## Recap a day

1. `list_sessions` with `when` set to the day.
2. `get_notes` for the sessions that have notes (`has_notes: true`).
3. For each session without notes, `get_transcript` and skim the turns.
4. `list_dictations` with the same `when`.
5. Write one short section per session: what it was, what was decided,
   what's open, with `[seg:ID]` citations. Then a line on the dictations.

## Summarize a meeting

1. Find it: `list_sessions` (`type: recorded`, newest first), or
   `search_library` with words from its title.
2. `get_notes` for it, then `get_transcript`, paging with `next_cursor`
   until `more` is false.
3. Report decisions, open questions and action items with owners. Cite each
   with `[seg:ID]`.

## Find who said what

1. `search_library` with the words, `kinds: ["transcripts"]`.
2. Each hit names the speaker, the offset and the segment. A hit with
   `more_in_session` has further matches in that session: call
   `get_transcript` with `query` set to the words.
3. Quote briefly and cite.

## What did I say I would do

1. `get_transcript` with `speaker: "me"` for each session in the window,
   and `list_dictations` for the window.
2. Pick out commitments in the person's own words ("I'll", "I will",
   "let me"). Cite each.

## Prepare for a meeting

1. `search_library` for the person or topic.
2. Read the notes and the relevant transcript passages of the latest two or
   three matching sessions.
3. List what was agreed last time, what is still open, and what the person
   said they would bring.
