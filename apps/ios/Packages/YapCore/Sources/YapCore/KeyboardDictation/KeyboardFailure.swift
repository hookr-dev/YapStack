/// Why a dictation the keyboard started produced no text.
///
/// The strip has room for a few words and one action, so each failure has a short `stripLabel`.
/// The whole sentence (`headline` then `detail`) goes to VoiceOver, and under the strip on the
/// compact face.
public enum KeyboardFailure: Equatable, Sendable {
    /// The session file said ready, but the app didn't acknowledge the request in time.
    case appNotRunning
    case dictation(DictationFailure)
    case inKeyboard(InKeyboardFailure)
    /// The keyboard's own speech is chosen but can't run. The app uses a different speech
    /// engine, so the keyboard opens it only when asked.
    case cannotDictateHere(InKeyboardReadiness.Blocker)

    public enum Action: Sendable {
        /// Open the app with a fresh dictation request, so it arms a warm session.
        case dictateInApp
        case openApp
        case retry
    }

    public var headline: String {
        switch self {
        case .appNotRunning: "YapStack isn't running."
        case .dictation(.captureInProgress): "YapStack is recording."
        case .dictation(.microphoneUnavailable): "YapStack couldn't use the microphone."
        case let .dictation(.transcription(failure)): "\(failure.reason)."
        case .inKeyboard(.microphone): "The keyboard couldn't use the microphone."
        case .inKeyboard(.recognition): "The keyboard couldn't transcribe that."
        case .inKeyboard(.stoppedEarly): "Recording stopped early."
        case let .cannotDictateHere(blocker): "\(blocker.handoffReason ?? "Can't dictate here")."
        }
    }

    public var detail: String {
        switch self {
        case .appNotRunning: "Open it, then come back."
        case .dictation(.captureInProgress): "Stop that recording to dictate."
        case .dictation(.microphoneUnavailable): "Open it to check."
        case .dictation(.transcription(.noSpeech)), .dictation(.transcription(.recognitionFailed)): "Try again."
        case .dictation(.transcription): "Open YapStack to fix it."
        case .inKeyboard(.microphone): "Dictate in YapStack instead."
        case .inKeyboard(.recognition), .inKeyboard(.stoppedEarly): "The audio is saved in YapStack."
        case .cannotDictateHere: "Open YapStack to dictate there."
        }
    }

    public var sentence: String { "\(headline) \(detail)" }

    /// Two to four words. Each word fits the narrowest strip (an iPhone SE's typing face), and the
    /// label wraps to at most two lines there.
    public var stripLabel: String {
        switch self {
        case .appNotRunning: "YapStack not running"
        case .dictation(.captureInProgress): "Already recording"
        case .dictation(.microphoneUnavailable), .inKeyboard(.microphone): "Mic unavailable"
        case .dictation(.transcription(.noSpeech)): "No speech"
        case .dictation(.transcription(.recognitionFailed)), .inKeyboard(.recognition): "Couldn't transcribe"
        case .dictation(.transcription(.speechModelMissing)): "Model missing"
        case .dictation(.transcription(.speechModelUnusable)): "Model failed"
        case .dictation(.transcription(.appClosed)): "YapStack closed"
        case .inKeyboard(.stoppedEarly): "Stopped early"
        case let .cannotDictateHere(blocker): blocker.handoffReason ?? "Can't dictate here"
        }
    }

    public var action: Action {
        switch self {
        case .appNotRunning: .dictateInApp
        case .dictation(.transcription(.noSpeech)), .dictation(.transcription(.recognitionFailed)): .retry
        case .dictation: .openApp
        case .inKeyboard(.microphone): .dictateInApp
        case .inKeyboard: .openApp
        case .cannotDictateHere: .dictateInApp
        }
    }
}

extension KeyboardFailure.Action {
    /// The button's visible title; `accessibilityLabel` names what it acts on.
    public var title: String {
        switch self {
        case .dictateInApp, .openApp: "Open"
        case .retry: "Retry"
        }
    }

    public var accessibilityLabel: String {
        switch self {
        case .dictateInApp, .openApp: "Open YapStack"
        case .retry: "Retry dictation"
        }
    }
}

extension InKeyboardReadiness.Blocker {
    /// Why the keyboard's own speech can't run, short enough for the strip's label on an iPhone
    /// SE. Nil when opening the app is how the person set things up: the keyboard's speech is
    /// off, or Full Access or the microphone still has to be allowed there.
    public var handoffReason: String? {
        switch self {
        case .turnedOff, .noFullAccess, .microphoneNotGranted: nil
        case .recognizerUnavailable: "Speech unavailable"
        case .speechAssetNotInstalled: "Speech not installed"
        case .lowMemory: "Low memory"
        case .heldOffAfterFailures: "Failed twice"
        }
    }
}
