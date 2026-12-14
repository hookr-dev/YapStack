### Fixed

- **An interrupted sync setup never leaves you with an empty library.** If YapStack can't put your library back after turning on sync was cut short (a full disk, say), it no longer opens an empty one in its place. It tries again the next time you open the app.
- **YapStack tells you when it can't open your library.** If the library is damaged, unreadable or held by another program, the app used to crash at launch. Now a message says what to try, where the library is and why it wouldn't open.
