### Changed

- iPhone: the speech model stays loaded while the dictation session is ready, so text arrives sooner after Stop. A dictation goes ahead of recordings waiting to be transcribed, and the app never loads a second copy of the model.
- iPhone: when the iPhone runs low on memory, YapStack unloads the idle speech model and notes it in the recording log.
