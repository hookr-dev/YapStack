/// Why a dictation the keyboard started produced no text.
///
/// The strip has room for a few words and one action, so each failure has a short `stripLabel`.
/// The whole sentence (`headline` then `detail`) goes to VoiceOver, and under the strip on the
/// compact face.
public enum KeyboardFailure: Equatable, Sendable {
    /// The session file said ready, but the app didn't acknowledge the request in time.
    case appNotRunning
    case dictation(DictationFailure)
    /// `audioSaved` is false for a private field, which leaves no record.
    case inKeyboard(InKeyboardFailure, audioSaved: Bool)
    /// The keyboard's own speech is chosen but can't run. The app uses a different speech
    /// engine, so the keyboard opens it only when asked.
    case cannotDictateHere(InKeyboardReadiness.Blocker)
    /// The app moved on from the dictation but its result never arrived, as when it couldn't be
    /// written to the App Group. `audioSaved` only when the app recorded that it kept the audio.
    case resultNotReceived(audioSaved: Bool)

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
        case .dictation(.microphoneUnavailable): "Couldn't use the microphone."
        case .dictation(.interrupted): "The microphone was interrupted."
        // Sound was kept, so "no speech" would contradict the saved recording.
        case .dictation(.transcription(.noSpeech, audio: .saved)): "Couldn't make out any words."
        case let .dictation(.transcription(failure, _)): "\(failure.reason)."
        case .inKeyboard(.microphone, _): "The keyboard couldn't use the microphone."
        case .inKeyboard(.recognition, _): "The keyboard couldn't transcribe that."
        case .inKeyboard(.stoppedEarly, _): "Recording stopped early."
        case let .cannotDictateHere(blocker): blocker.handoffReason?.headline ?? "The keyboard can't dictate here."
        case .resultNotReceived: "Couldn't get the words."
        }
    }

    public var detail: String {
        switch self {
        // The headline already names YapStack.
        case .dictation(.transcription(.appClosed, audio: .saved)): "The audio is saved."
        case .dictation(.transcription(.appClosed, audio: .nothingToSave)): "Open it to try again."
        case .dictation(let failure) where failure.audio == .saved: "The audio is saved in YapStack."
        case .dictation(let failure) where failure.audio == .notSaved: "The audio couldn't be saved."
        case .appNotRunning: "Open it, then come back."
        case .dictation(.captureInProgress): "Stop that recording to dictate."
        case .dictation(.transcription(.noSpeech, _)), .dictation(.transcription(.recognitionFailed, _)), .dictation(.interrupted): "Try again."
        case .dictation(.transcription): "Open YapStack to fix it."
        case .dictation(.microphoneUnavailable), .inKeyboard(.microphone, _): "Open YapStack to dictate."
        case .inKeyboard(_, audioSaved: true), .resultNotReceived(audioSaved: true): "The audio is saved in YapStack."
        case .inKeyboard(_, audioSaved: false), .resultNotReceived(audioSaved: false): "Try again."
        case .cannotDictateHere: "Open YapStack to dictate there."
        }
    }

    public var sentence: String { "\(headline) \(detail)" }

    /// Two to four words. Each word fits the narrowest strip (an iPhone SE's typing face), and the
    /// label wraps to at most two lines there.
    public var stripLabel: String {
        switch self {
        case .dictation(let failure) where failure.audio == .notSaved: "Audio not saved"
        case .appNotRunning: "YapStack not running"
        case .dictation(.captureInProgress): "Already recording"
        case .dictation(.interrupted): "Mic interrupted"
        case .dictation(.microphoneUnavailable), .inKeyboard(.microphone, _): "Mic unavailable"
        case .dictation(.transcription(.noSpeech, audio: .saved)): "No words found"
        case .dictation(.transcription(.noSpeech, _)): "No speech"
        case .dictation(.transcription(.recognitionFailed, _)), .inKeyboard(.recognition, _): "Couldn't transcribe"
        case .dictation(.transcription(.speechModelMissing, _)): "No speech model"
        case .dictation(.transcription(.speechModelUnusable, _)): "Speech model failed"
        case .dictation(.transcription(.appClosed, _)): "YapStack closed"
        case .inKeyboard(.stoppedEarly, _): "Stopped early"
        case let .cannotDictateHere(blocker): blocker.handoffReason?.label ?? "Can't dictate here"
        case .resultNotReceived: "Words not received"
        }
    }

    public var action: Action {
        switch self {
        // In front, YapStack can restart a microphone iOS refuses it in the background.
        case .appNotRunning, .dictation(.microphoneUnavailable): .dictateInApp
        case .dictation(let failure) where failure.audio == .saved: .openApp
        case .dictation(.transcription(.noSpeech, _)), .dictation(.transcription(.recognitionFailed, _)), .dictation(.interrupted): .retry
        case .dictation: .openApp
        case .inKeyboard(.microphone, _): .dictateInApp
        case .inKeyboard(_, audioSaved: true), .resultNotReceived(audioSaved: true): .openApp
        case .inKeyboard(_, audioSaved: false), .resultNotReceived(audioSaved: false): .retry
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
    /// Why the keyboard's own speech can't run: a label that fits the strip on an iPhone SE, and
    /// the sentence VoiceOver and the compact face read.
    public struct HandoffReason: Equatable, Sendable {
        public let label: String
        public let headline: String
    }

    /// Nil when opening the app is how the person set things up: the keyboard's speech is off,
    /// or Full Access still has to be allowed.
    public var handoffReason: HandoffReason? {
        switch self {
        case .turnedOff, .noFullAccess: nil
        case .microphoneNotGranted: HandoffReason(label: "Needs microphone", headline: "The keyboard needs microphone access.")
        case .recognizerUnavailable: HandoffReason(label: "Speech unavailable", headline: "Speech recognition isn't available here.")
        case .speechAssetNotInstalled: HandoffReason(label: "Speech not installed", headline: "Speech for this language isn't installed.")
        case .lowMemory: HandoffReason(label: "Low memory", headline: "The keyboard is low on memory.")
        case .heldOffAfterFailures:
            HandoffReason(label: "Dictation paused", headline: "Dictation failed twice, so it's paused for an hour.")
        }
    }
}
