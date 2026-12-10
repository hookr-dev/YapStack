#if DEBUG
/// Every keyboard capture seed by name, shared by the keyboard's harness and the UI capture tests.
enum KeyboardSeedNames {
    static let errors = [
        "appNotRunning", "captureInProgress", "microphoneUnavailable", "noSpeech", "recognitionFailed",
        "speechModelMissing", "appClosed", "kbMicrophone", "kbRecognition", "kbStoppedEarly",
        "needsMicrophone", "lowMemory", "speechNotInstalled", "speechUnavailable", "failedTwice",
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

    /// Not shots on their own: they switch the face the way the face key does, so the choice persists.
    static let faceSwitches = ["switchToCompact", "switchToTyping"]

    static let all = typingFace + errors + compactFace + faceSwitches
}
#endif
