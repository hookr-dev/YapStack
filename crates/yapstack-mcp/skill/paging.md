# Paging, limits and time windows

## Time windows

`when` takes `today`, `yesterday`, `this week`, `last week`, `last N days`,
a weekday name (the most recent one, today included), or `YYYY-MM-DD`. A
single day can end with `morning` (05:00–12:00), `afternoon` (12:00–17:00)
or `evening` (17:00–24:00): `yesterday morning`, `this evening`. Anything
else is refused with the accepted forms; don't guess another phrasing,
convert it to ISO `start` and `end` instead. A date-only `end` includes that
whole day. Every result echoes the window it used, in local time.

A session is in a window when it overlapped it, so a call that started the
evening before can appear.

## Pages

| Tool | Page | Most |
|---|---|---|
| `list_sessions` | 25 | 100 |
| `search_library` | 20 | 100 |
| `list_dictations` | 50 | 200 |
| `get_transcript` | about 24,000 characters, cut between turns | |
| `get_notes` | 20,000 characters a note, 60,000 a call | 10 sessions |

When `more` is true, pass `next_cursor` back unchanged as `cursor`. A cut
note has `truncated: true`; pass its `next_offset` as `offset`. No response
is over 100,000 characters.

## Search

Any word can match, so a full question works as well as keywords. Sessions
with every word come first and say `matched: "all words"`; the words may be
spread over the session. The rest say `matched: "any word"`; weigh them lower.
Put an exact phrase in double quotes to rank it first. Only the last word
matches longer words it starts.

`search_library` returns at most one transcript hit per session, its best
passage. `more_in_session` counts further passages with as many of the words.

## Resources

- `yapstack://today` and `yapstack://day/{YYYY-MM-DD}`: the day's sessions
  and dictations.
- `yapstack://session/latest` and `yapstack://session/{id}`: title, notes,
  then the transcript's first page.
- `yapstack://dictations/recent`: the latest dictations.

Each is at most 50,000 characters and ends by naming the tool to continue
with.
