### Fixed

- **Dictation keeps going when the microphone changes.** Connecting or removing a headset in the middle of a dictation could switch the microphone to another audio format, and everything said after that was lost. Dictation now carries on with the new microphone, on its own or during a recording.
- **Recordings keep their length after a microphone change.** When the new microphone used a lower sample rate, the saved audio came out about 5% short from then on, so playback drifted away from the transcript.
- **Both sides of a recording stay in step after a device switch.** In a recording of the mic and system audio, switching the input or output between similar devices left one side early or late for the rest of the saved audio.
- **No more tiny gaps in recordings of both sources.** When the mic and the system audio ran at different sample rates, the other side's audio dropped out for a few milliseconds ten times a second.
