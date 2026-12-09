/// Darwin notification names shared by the app and the keyboard. Each carries no payload;
/// receivers read the data from the App Group container.
public enum DictationSignal {
    /// The keyboard wrote its pending request and asks the warm session to start it.
    public static let startRequested = "dev.yapstack.dictation.start-requested"
    public static let stopRequested = "dev.yapstack.dictation.stop-requested"
    /// Pauses the warm session's dictation, or resumes it if paused.
    public static let pauseToggleRequested = "dev.yapstack.dictation.pause-toggle-requested"
    public static let discardRequested = "dev.yapstack.dictation.discard-requested"
    /// The keyboard asks the app to end the warm session and release the microphone.
    public static let endRequested = "dev.yapstack.dictation.end-requested"
    /// The app rewrote the session file.
    public static let sessionChanged = "dev.yapstack.dictation.session-changed"
    public static let resultPosted = "dev.yapstack.dictation.result-posted"
    /// The keyboard put a finished dictation in the history outbox (`DictationOutbox`).
    public static let dictationRecorded = "dev.yapstack.dictation.recorded"
    /// The app rewrote the keyboard's Recents after saving dictations.
    public static let recentsChanged = "dev.yapstack.dictation.recents-changed"
    /// The app changed `KeyboardPreference.stripSpaceBelow` or `stripSidesFollowKeys`. Temporary,
    /// with the strip tuner.
    public static let stripSpacingChanged = "dev.yapstack.keyboard.strip-spacing-changed"
    /// Notify state rather than a signal: the dictation input level, which the keyboard polls.
    public static let level = "dev.yapstack.dictation.level"
}
