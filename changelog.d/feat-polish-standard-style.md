### Changed

- Repeated words from a restart are collapsed, so "I I think" becomes "I think" and "in the in the box" becomes "in the box". Repeats you mean are kept: "very very", "no no no", "had had" and "that that" stay as said.
- Dictation cleanup now only runs on dictations it recognises as English. Dictations in other languages are pasted as recognised, apart from whitespace tidying.
- "Um" is now removed anywhere in an English dictation, not only next to a comma.
