import Foundation

/// Why the keyboard's own dictation produced no text. Audio that was captured is sealed for the
/// app, which lists it as a keyboard recording and transcribes it.
public enum InKeyboardFailure: Equatable, Sendable {
    case microphone
    case recognition
    /// The page stopped the microphone itself, or another app took it.
    case stoppedEarly
}

/// How one dictation recorded inside the keyboard ended.
public enum InKeyboardOutcome: Equatable, Sendable {
    case text(String)
    case noSpeech
    case failed(InKeyboardFailure)
    case discarded
    /// The keyboard went away mid-dictation; the sealed audio stays for the app.
    case setAside

    /// A capture whose loudest sample stays under this holds no speech worth keeping.
    public static let voicedPeak: Float = 0.02

    /// After the user's Stop. Sound with no text is a recognition failure; silence is no speech.
    public static func finished(text: String, peak: Float) -> InKeyboardOutcome {
        if !text.isEmpty { return .text(text) }
        return peak < voicedPeak ? .noSpeech : .failed(.recognition)
    }

    /// The microphone failed. With nothing captured the keyboard couldn't use it; otherwise the
    /// recording stopped early.
    public static func microphoneFailed(framesWritten: Int) -> InKeyboardOutcome {
        framesWritten == 0 ? .failed(.microphone) : .failed(.stoppedEarly)
    }

    /// Whether the captured audio stays sealed for the app to transcribe.
    public var keepsAudio: Bool {
        switch self {
        case .text, .noSpeech, .discarded, .failed(.microphone): false
        case .failed, .setAside: true
        }
    }
}

extension FailureHoldOff {
    /// Text forgets the failures, a failure counts one, and anything else leaves the hold-off alone.
    public mutating func record(_ outcome: InKeyboardOutcome, at now: Date = Date()) {
        switch outcome {
        case .text: recordSuccess()
        case .failed: recordFailure(at: now)
        case .noSpeech, .discarded, .setAside: break
        }
    }
}
