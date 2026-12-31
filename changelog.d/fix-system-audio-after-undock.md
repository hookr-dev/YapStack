### Fixed
- **System audio and the microphone come back after undocking.** When the computer refused to reopen system audio or the microphone right after a device change, Rewind kept running without it, and a recording started later could miss one side of a call. YapStack now tries again a few times, on the next device change and when a recording starts, and tells you if it still can't.
