#if DEBUG
/// Every keyboard capture seed by name, shared by the keyboard's harness and the UI capture tests.
enum KeyboardSeedNames {
    static let errors = [
        "appNotRunning", "captureInProgress", "microphoneUnavailable", "noSpeech", "recognitionFailed",
        "speechModelMissing", "appClosed", "kbMicrophone", "kbRecognition", "kbStoppedEarly",
        "needsMicrophone", "lowMemory", "speechNotInstalled", "speechUnavailable", "failedTwice",
        "resultNotReceived",
    ].map { "error-\($0)" }

    static let typingFace = [
        "idle", "idleNoSlot", "ready", "typing", "autocorrect", "numbers", "symbols", "opening", "starting",
        "recording", "recordingHere", "paused", "transcribing", "rewriting", "inserted", "undone", "kept",
        "aiFailed", "fullAccess", "rescued", "recents", "menu", "menuNoFullAccess", "menuMicDenied", "menuReady", "slots", "predictions", "memory",
        "slotsAIFailed",
    ]

    static let compactFace = [
        "compact", "compactReady", "compactRecording", "compactRecordingHere", "compactTranscribing",
        "compactRewriting", "compactInserted", "compactAIFailed", "compactError", "compactErrorHere",
        "compactFullAccess", "compactRecents", "compactSlots",
    ]

    /// The emoji panel: browsing from Frequently used, each category, a skin tone row, search, and the
    /// suggestion bar's emoji. `emojiMemory` logs the footprint as the panel loads, opens and searches.
    static let emoji = ["emoji"] + emojiCategories.map { "emoji-\($0)" } + ["emojiTones", "emojiSearch", "emojiSuggestion"]
    static let emojiCategories = ["people", "animals", "food", "activity", "travel", "objects", "symbols", "flags"]

    /// Not shots on their own: they switch the face the way the face key does, so the choice persists.
    static let faceSwitches = ["switchToCompact", "switchToTyping"]

    static let all = typingFace + errors + compactFace + faceSwitches + emoji + ["emojiMemory"]
}
#endif
