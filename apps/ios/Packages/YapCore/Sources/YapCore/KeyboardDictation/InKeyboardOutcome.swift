import Foundation

/// Why the keyboard's own dictation produced no text. Audio that was captured is sealed for the
/// app, which lists it as a keyboard recording and transcribes it.
public enum InKeyboardFailure: Equatable, Sendable {
    case microphone
    /// The recognizer, or writing the audio, threw.
    case recognition
    /// The page stopped the microphone itself, or another app took it.
    case stoppedEarly
}

/// How one dictation recorded inside the keyboard ended.
public enum InKeyboardOutcome: Equatable, Sendable {
    /// The words, and how long the captured audio was.
    case text(String, duration: TimeInterval)
    /// Silence: nothing worth keeping.
    case noSpeech
    /// Sound, but the recognizer heard no words. The audio stays sealed for the app, which may
    /// still make out speech the keyboard's recognizer missed.
    case noWords
    case failed(InKeyboardFailure)
    case discarded

    /// A capture whose loudest sample stays under this holds no speech worth keeping.
    public static let voicedPeak: Float = 0.02

    /// After the user's Stop. Silence is no speech; sound without text is no words, not a failure.
    public static func finished(text: String, peak: Float, duration: TimeInterval) -> InKeyboardOutcome {
        if !text.isEmpty { return .text(text, duration: duration) }
        return peak < voicedPeak ? .noSpeech : .noWords
    }

    /// The microphone failed. With nothing captured the keyboard couldn't use it; otherwise the
    /// recording stopped early.
    public static func microphoneFailed(framesCaptured: Int) -> InKeyboardOutcome {
        framesCaptured == 0 ? .failed(.microphone) : .failed(.stoppedEarly)
    }

    /// Whether the captured audio, if the dictation kept any, stays sealed for the app to transcribe.
    public var keepsAudio: Bool {
        switch self {
        case .text, .noSpeech, .discarded, .failed(.microphone): false
        case .noWords, .failed: true
        }
    }
}

extension FailureHoldOff {
    /// Text forgets the failures. Only the keyboard's own faults count: a microphone it couldn't
    /// open and a recognizer that threw. A call or route change stopping the take early, and a
    /// take with no words, leave the hold-off alone.
    public mutating func record(_ outcome: InKeyboardOutcome, at now: Date = Date()) {
        switch outcome {
        case .text: recordSuccess()
        case .failed(.microphone), .failed(.recognition): recordFailure(at: now)
        case .failed(.stoppedEarly), .noSpeech, .noWords, .discarded: break
        }
    }
}
