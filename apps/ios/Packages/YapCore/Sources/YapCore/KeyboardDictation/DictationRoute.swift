import Foundation

/// Where a dictation tap goes. Decided once per tap, before any audio is captured; a failure on
/// the chosen route is shown, never retried on another route. The keyboard never switches speech
/// engines by itself: when its own speech is chosen but can't run, it says why.
public enum DictationRoute: Equatable, Sendable {
    /// The app's warm session records and transcribes, and posts the text back.
    case warmSession
    /// The keyboard records and transcribes by itself.
    case inKeyboard
    /// The keyboard's own speech is chosen but can't run; the strip shows why and opens the app
    /// only when asked.
    case cannotDictateHere(InKeyboardReadiness.Blocker)
    /// The app opens to arm a warm session.
    case openApp

    /// First match wins: a live warm session, then the keyboard when every gate passes, then the
    /// reason it can't, then the app.
    public static func decide(warmSessionReady: Bool, inKeyboard: InKeyboardReadiness) -> DictationRoute {
        if warmSessionReady { return .warmSession }
        guard let blocker = inKeyboard.blocker else { return .inKeyboard }
        return blocker.handoffReason == nil ? .openApp : .cannotDictateHere(blocker)
    }
}

/// Everything the keyboard must know before it records by itself.
public struct InKeyboardReadiness: Equatable, Sendable {
    public enum Blocker: Equatable, Sendable {
        case turnedOff
        case noFullAccess
        case microphoneNotGranted
        case recognizerUnavailable
        /// The keyboard never downloads speech assets; the user's dictation settings do.
        case speechAssetNotInstalled
        case lowMemory
        case heldOffAfterFailures
    }

    /// The keyboard runs at about 20–24 MB while capturing and recognizing; below this headroom
    /// it would risk being killed mid-dictation.
    public static let minimumAvailableMemory: UInt64 = 32 * 1_048_576

    public var isEnabled: Bool
    public var hasFullAccess: Bool
    public var microphoneGranted: Bool
    public var recognizerAvailable: Bool
    public var speechAssetInstalled: Bool
    public var availableMemory: UInt64
    public var isHeldOff: Bool

    public init(
        isEnabled: Bool, hasFullAccess: Bool, microphoneGranted: Bool, recognizerAvailable: Bool,
        speechAssetInstalled: Bool, availableMemory: UInt64, isHeldOff: Bool
    ) {
        self.isEnabled = isEnabled
        self.hasFullAccess = hasFullAccess
        self.microphoneGranted = microphoneGranted
        self.recognizerAvailable = recognizerAvailable
        self.speechAssetInstalled = speechAssetInstalled
        self.availableMemory = availableMemory
        self.isHeldOff = isHeldOff
    }

    /// The first gate that fails, or nil when the keyboard can dictate by itself.
    public var blocker: Blocker? {
        if !isEnabled { return .turnedOff }
        if !hasFullAccess { return .noFullAccess }
        if !microphoneGranted { return .microphoneNotGranted }
        if !recognizerAvailable { return .recognizerUnavailable }
        if !speechAssetInstalled { return .speechAssetNotInstalled }
        if availableMemory < Self.minimumAvailableMemory { return .lowMemory }
        if isHeldOff { return .heldOffAfterFailures }
        return nil
    }

    /// Nothing known yet: every gate closed.
    public static let unknown = InKeyboardReadiness(
        isEnabled: false, hasFullAccess: false, microphoneGranted: false, recognizerAvailable: false,
        speechAssetInstalled: false, availableMemory: 0, isHeldOff: false
    )
}

/// Preferences shared by the app and the keyboard, in the App Group's shared defaults. The
/// keyboard writes them only with Full Access, when the App Group is reachable.
public enum KeyboardPreference {
    /// Whether a tap with no warm session records in the keyboard rather than opening the app.
    public static let dictatesInKeyboard = "dictatesInKeyboard"
    public static let dictatesInKeyboardDefault = true
    /// How long Keyboard dictation stays Ready (`DictationSessionLength`), set in Settings or the
    /// keyboard's menu.
    public static let sessionLength = "dictationSessionLength"
    /// The app's microphone permission as the app last saw it, for the keyboard's gate.
    public static let microphoneGranted = "microphoneGranted"
    /// Set when the microphone was refused, so the keyboard's menu offers Settings instead of Start.
    public static let microphoneDenied = "microphoneDenied"
    /// The keyboard's face, "typing" or "compact", written by the keyboard itself.
    public static let keyboardFace = "keyboardFace"
    /// The id of the slot the keyboard dictates with, written by the keyboard (`SlotSelection`).
    public static let dictationSlot = "keyboardDictationSlot"
    /// Set once the user has opened the slot list by holding the mic, which retires its hint.
    public static let knowsMicHold = "keyboardKnowsMicHold"
    /// Words the keyboard taught its spell checker when the user kept them as typed.
    public static let learnedWords = "keyboardLearnedWords"
    /// Set by the app to have the keyboard forget `learnedWords` the next time it opens: the
    /// keyboard's spell checker keeps its words in the keyboard's own container.
    public static let forgetLearnedWords = "keyboardForgetLearnedWords"
    /// Temporary strip tuner on the Try page: remove these two once the owner picks the values.
    /// The gap from the strip's faces to the first key row under the system's glass, in points.
    public static let stripSpaceBelow = "stripSpaceBelow"
    public static let stripSpaceBelowChoices: [Double] = [3, 8, 11, 17]
    /// Whether the strip's outermost faces line up with the key rows' side inset.
    public static let stripSidesFollowKeys = "stripSidesFollowKeys"

    /// Nil when the App Group is unreachable, as it is to a keyboard without Full Access.
    public static var shared: UserDefaults? { UserDefaults(suiteName: AppGroup.identifier) }

    /// Moves a value kept in `source` to `destination` unless it already holds one.
    public static func moveStoredValue(forKey key: String, from source: UserDefaults, to destination: UserDefaults) {
        guard let stored = source.object(forKey: key) else { return }
        if destination.object(forKey: key) == nil {
            destination.set(stored, forKey: key)
        }
        source.removeObject(forKey: key)
    }

    public static func dictatesInKeyboard(in defaults: UserDefaults?) -> Bool {
        defaults?.object(forKey: dictatesInKeyboard) as? Bool ?? dictatesInKeyboardDefault
    }
}
