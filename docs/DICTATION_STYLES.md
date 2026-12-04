# Dictation styles

Every dictation slot has a **style**. The style decides how much the on-device
polish rules (`crates/yapstack-polish`) change the recognizer's text before it
is delivered or sent to the slot's optional AI rewrite. Styles are rule-based
and conservative: they change casing, punctuation and a few informal words,
never meaning.

This document is the specification. The examples table at the end is a test:
`crates/yapstack-polish/tests/styles.rs` reads it and checks every row, so
changing a style means changing this file, and the other way round.

## What each style does

Every style drops a dictation that is empty or only hesitations, and passes
links, email addresses, file paths, code and versions through unchanged.
Rules marked *English* run only on text the language gate classes as English.
Other text gets saved spellings and whitespace tidying only.

| Rule | Verbatim | Standard | Formal | Casual |
|---|---|---|---|---|
| Hesitations ("um", "uh") removed (*English*) | no | yes | yes | yes |
| Restarts collapsed ("the the") (*English*) | no | yes | yes | yes |
| Spoken commands ("comma", "new line") (*English*) | no | yes | yes | yes |
| Numbers as digits where typed that way (*English*) | no | yes | yes | yes |
| Personal words: saved spelling in any case | yes | yes | yes | yes |
| Personal words: sounds-like phrases (*English*) | no | yes | yes | yes |
| Informal words spelled out (*English*) | no | no | yes | no |
| Sentence case (*English*) | no | no | yes | no |
| "!!" and "!!!" written as "!" (*English*) | no | no | yes | no |
| Closing period (*English*) | as said | as said | added | dropped |

The rules in detail:

- **Verbatim** is the recognizer's text as it is delivered today. Only
  whitespace is tidied and saved spellings are applied. Hesitations stay.
- **Standard** is "clean, don't restyle". It trusts the recognizer's
  punctuation and casing and removes only clear noise.
- **Informal words** (Formal): gonna → going to, wanna → want to, gotta → got
  to, kinda → kind of, sorta → sort of, lemme → let me, gimme → give me,
  dunno → don't know, cuz and coz → because. A capitalized word keeps its
  capital. Ordinary contractions such as "don't" and "it's" stay.
- **Sentence case** (Formal): the first word of the text, and the first word
  after ".", "?" or "!", starts with a capital letter, and the pronoun "i"
  ("i'm", "i'll", "i've", "i'd") is written "I". An ellipsis doesn't start a
  new sentence. Nothing is lowercased, and protected text keeps its case.
- **Closing period, Formal:** added when the text ends on a word. Text that
  ends on a link, code, a closing quote or bracket, or any other mark is left
  alone.
- **Closing period, Casual:** a single "." at the very end is dropped. An
  ellipsis, "?", "!" and a spoken "period" stay.
- **Small numbers** stay as words in every style ("two people"). Recognizer
  commas are kept in every style.

## Examples

<!-- examples:start -->
| Said | Verbatim | Standard | Formal | Casual |
|---|---|---|---|---|
| Um, I think we should ship it. | Um, I think we should ship it. | I think we should ship it. | I think we should ship it. | I think we should ship it |
| i'm gonna send the the report tomorrow | i'm gonna send the the report tomorrow | i'm gonna send the report tomorrow | I'm going to send the report tomorrow. | i'm gonna send the report tomorrow |
| I wanna know, are you coming? | I wanna know, are you coming? | I wanna know, are you coming? | I want to know, are you coming? | I wanna know, are you coming? |
| that was great!!! thanks for the help | that was great!!! thanks for the help | that was great!!! thanks for the help | That was great! Thanks for the help. | that was great!!! thanks for the help |
| we need twenty people by friday period | we need twenty people by friday period | we need 20 people by friday. | We need 20 people by friday. | we need 20 people by friday. |
| wait... I think we can do it | wait... I think we can do it | wait... I think we can do it | Wait... I think we can do it. | wait... I think we can do it |
| I put the notes at https://example.com/docs | I put the notes at https://example.com/docs | I put the notes at https://example.com/docs | I put the notes at https://example.com/docs | I put the notes at https://example.com/docs |
| Je pense que nous devons partir. | Je pense que nous devons partir. | Je pense que nous devons partir. | Je pense que nous devons partir. | Je pense que nous devons partir. |
<!-- examples:end -->
