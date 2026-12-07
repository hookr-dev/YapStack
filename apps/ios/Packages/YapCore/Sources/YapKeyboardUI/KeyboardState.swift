import Foundation
import Observation
import YapCore
#if canImport(UIKit)
import UIKit
#endif

public enum ShiftState: Sendable {
    case off, once, locked
}

/// The dictation face replaces the letter rows at the same height; the letters face is the
/// ordinary keyboard with the mark in its bar.
public enum KeyboardFace: String, Sendable {
    case dictation
    case letters
}

public enum DictationPhase: Equatable, Sendable {
    case idle
    case recent
    /// The app was asked to open and arm a warm session.
    case opening
    /// The keyboard is opening its own microphone.
    case starting
    /// `startedAt` is shifted forward by any pause, as in the session file.
    case listening(startedAt: Date)
    case paused(elapsed: TimeInterval)
    case finishing(elapsed: TimeInterval)
    case inserted(text: String)
    /// Undo was refused because the text before the cursor no longer ends with the insertion.
    case kept
    case failed(KeyboardFailure)
}

public enum KeyboardFailure: Equatable, Sendable {
    case needsFullAccess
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
        case openSettings
        case retry
    }

    var headline: String {
        switch self {
        case .needsFullAccess: "Full Access is off."
        case .appNotRunning: "YapStack isn't running."
        case .dictation(.captureInProgress): "YapStack is recording."
        case .dictation(.microphoneUnavailable): "YapStack couldn't use the microphone."
        case let .dictation(.transcription(failure)): "\(failure.reason)."
        case .inKeyboard(.microphone): "The keyboard couldn't use the microphone."
        case .inKeyboard(.recognition): "The keyboard couldn't transcribe that."
        case .inKeyboard(.stoppedEarly): "Recording stopped early."
        case let .cannotDictateHere(blocker): blocker.handoffReason?.headline ?? "The keyboard can't dictate here."
        }
    }

    var detail: String {
        switch self {
        case .needsFullAccess: "Allow it in Settings to dictate."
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

    public var action: Action {
        switch self {
        case .needsFullAccess: .openSettings
        case .appNotRunning: .dictateInApp
        case .dictation(.transcription(.noSpeech)), .dictation(.transcription(.recognitionFailed)): .retry
        case .dictation: .openApp
        case .inKeyboard(.microphone): .dictateInApp
        case .inKeyboard: .openApp
        case .cannotDictateHere: .dictateInApp
        }
    }
}

/// Who is recording the current dictation, so the keyboard names the right one.
public enum DictationSource: Sendable {
    case app
    case keyboard
}

/// The keyboard's own recognizer's text so far: settled words, then the guess still changing.
public struct LiveText: Equatable, Sendable {
    public var settled: String
    public var volatile: String

    public init(settled: String = "", volatile: String = "") {
        self.settled = settled
        self.volatile = volatile
    }

    public var isEmpty: Bool { settled.isEmpty && volatile.isEmpty }
}

/// A moment the user should feel. Haptics need Full Access, so without it they stay silent.
public enum KeyboardHaptic: Sendable {
    case started
    case stopped
    case discarded
    case inserted
    case undone
    case faceChanged
    case failed
}

public struct KeyboardHapticCue: Equatable, Sendable {
    public let haptic: KeyboardHaptic
    let serial: Int
}

@MainActor
@Observable
public final class KeyboardState {
    public var phase: DictationPhase = .idle {
        didSet { haptic(for: oldValue) }
    }
    public var face: KeyboardFace = .dictation
    /// Whether a warm session holds the microphone, so a tap dictates here instead of opening YapStack.
    public var availability: DictationAvailability = .cold
    /// With no warm session, whether a tap dictates in the keyboard itself rather than opening YapStack.
    public var dictatesHere = false
    public var source: DictationSource = .app
    /// The keyboard's own recognizer's text while it dictates; empty for the app's dictations.
    public var liveText = LiveText()
    /// The warm session's input level history, oldest first, at most `levelHistory` samples.
    public private(set) var levels: [Double] = []
    public var recent: [RecentDictation] = []
    public var showsGlobeKey = true
    public var shift: ShiftState = .once
    /// Title for the return key when the field asks for one ("send", "go"); nil shows "return".
    public var returnKeyTitle: String?
    public private(set) var hapticCue: KeyboardHapticCue?

    public static let levelHistory = 64

    @ObservationIgnored public var onDictate: () -> Void = {}
    @ObservationIgnored public var onStop: () -> Void = {}
    @ObservationIgnored public var onDiscard: () -> Void = {}
    /// Ends the warm session, releasing the microphone.
    @ObservationIgnored public var onEndSession: () -> Void = {}
    @ObservationIgnored public var onUndo: () -> Void = {}
    @ObservationIgnored public var onFailureAction: (KeyboardFailure.Action) -> Void = { _ in }
    @ObservationIgnored public var onInsertRecent: (RecentDictation) -> Void = { _ in }
    @ObservationIgnored public var onText: (String) -> Void = { _ in }
    @ObservationIgnored public var onDeleteBackward: () -> Void = {}
    @ObservationIgnored public var onFaceChange: (KeyboardFace) -> Void = { _ in }
    /// Plays the system key click; every key calls it.
    @ObservationIgnored public var onKeyClick: () -> Void = {}
    #if canImport(UIKit)
    /// The globe key sends its touches here, so a long press shows the system keyboard list.
    @ObservationIgnored public weak var inputModeController: UIInputViewController?
    #endif

    public init() {}

    public func appendLevel(_ level: Double) {
        if levels.count == Self.levelHistory { levels.removeFirst() }
        levels.append(level)
    }

    public func clearLevels() {
        levels = []
    }

    public func show(_ face: KeyboardFace) {
        guard face != self.face else { return }
        self.face = face
        play(.faceChanged)
        onFaceChange(face)
    }

    public func play(_ haptic: KeyboardHaptic) {
        hapticCue = KeyboardHapticCue(haptic: haptic, serial: (hapticCue?.serial ?? 0) + 1)
    }

    /// The start cue plays when the app confirms the microphone is open, never on the tap.
    private func haptic(for previous: DictationPhase) {
        switch (previous, phase) {
        case (.listening, _), (.paused, _):
            if case .finishing = phase { play(.stopped) }
        case (_, .listening): play(.started)
        case (.inserted, .inserted), (.failed, .failed): break
        case (_, .inserted): play(.inserted)
        case (_, .failed): play(.failed)
        default: break
        }
    }
}
