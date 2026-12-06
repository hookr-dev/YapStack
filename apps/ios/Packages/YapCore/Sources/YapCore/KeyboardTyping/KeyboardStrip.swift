import Foundation

/// Under the strip: the full typing keyboard (the default), or the compact dictation face the
/// user can fold it into. The choice persists in the App Group.
public enum KeyboardFace: String, Sendable {
    case typing
    case compact
}

/// The 40pt strip above the keys. Its slots never move or resize; this decides what each one
/// shows, so the strip can't collapse and the keys under it never jump.
///
/// `[ mark · mode ] [ lane ] [ recents | pause ] [ mic ]`
///
/// A long press on the mic opens the slot list from any lane.
public struct KeyboardStrip: Equatable, Sendable {
    /// What the middle lane shows, highest priority first.
    public enum Lane: Equatable, Sendable {
        /// Starting, recording (with cancel, time and level), paused, transcribing, or the receipt
        /// of the last insert (words and Undo, or Redo).
        case dictation
        /// A dictation that finished without being inserted, or failed: one chip and its action.
        case rescued
        /// Dictation can't work until a setting changes: one line and a Settings action.
        case warning
        /// Three typing suggestions.
        case suggestions
        /// Nothing else to show and a slot other than the default is chosen: its name, which opens
        /// the slot list. The default slot needs no chip; holding the mic still opens the list.
        case slot
        case empty
    }

    /// The trailing key. It never moves: the key that starts a dictation is the key that ends it.
    public enum MicKey: Equatable, Sendable {
        case microphone
        case stop
        /// Waiting on the microphone or the transcript; disabled.
        case processing
    }

    /// The slot just before the mic.
    public enum Companion: Equatable, Sendable {
        case recents
        case pause
        case resume
        /// Nothing, so the lane keeps its width and nothing invites a tap that can't work.
        case none
    }

    public var lane: Lane
    /// Whether the dictation lane draws its status words and the level. The compact face draws
    /// both under the strip, so there the lane keeps only what the face can't show: ×, the time,
    /// Skip, Undo and the receipt.
    public var showsProgress: Bool
    public var mic: MicKey
    public var companion: Companion

    /// Everything the strip needs to know, already reduced from the keyboard's state.
    public struct Input: Equatable, Sendable {
        public var dictation: DictationStatus
        /// A finished-but-not-inserted dictation or a failed one is waiting.
        public var hasRescued: Bool
        public var warning: Warning?
        /// At least one suggestion for the word being typed.
        public var hasSuggestions: Bool
        /// The cursor sits at the end of a partly typed word.
        public var isComposingWord: Bool
        public var slot: SlotChoice
        public var face: KeyboardFace

        public init(
            dictation: DictationStatus = .idle, hasRescued: Bool = false, warning: Warning? = nil,
            hasSuggestions: Bool = false, isComposingWord: Bool = false, slot: SlotChoice = .unknown,
            face: KeyboardFace = .typing
        ) {
            self.dictation = dictation
            self.hasRescued = hasRescued
            self.warning = warning
            self.hasSuggestions = hasSuggestions
            self.isComposingWord = isComposingWord
            self.slot = slot
            self.face = face
        }
    }

    /// The slot the mic dictates with, as far as the strip cares.
    public enum SlotChoice: Equatable, Sendable {
        /// The keyboard can't read the slots (it needs Full Access).
        case unknown
        /// The shipped "Dictate" slot.
        case standard
        case other

        /// The default slot is the shipped "Dictate" one, whatever the user has renamed it to.
        public init(slotID: String?) {
            guard let slotID else {
                self = .unknown
                return
            }
            self = slotID == DictationSlot.defaults.first?.id ? .standard : .other
        }
    }

    public enum DictationStatus: Equatable, Sendable {
        case idle
        /// YapStack is opening to arm a session.
        case opening
        /// The microphone is opening.
        case starting
        /// `pausable` is false for the keyboard's own microphone, which can't pause.
        case recording(pausable: Bool)
        case paused
        case transcribing
        /// The slot's AI rewrite is running; Skip inserts the polished text now.
        case rewriting
        /// The receipt after an insert, an undo, or an undo refused because the text was edited.
        case inserted
        case undone
        case kept

        var isCapturing: Bool {
            switch self {
            case .starting, .recording, .paused: true
            default: false
            }
        }
    }

    public enum Warning: Equatable, Sendable {
        /// Without Full Access the keyboard can't reach the App Group or the microphone. A missing
        /// microphone permission or speech model isn't a warning: the tap opens YapStack, which
        /// asks for it.
        case fullAccess

        /// Typing works without any of these, so a warning steps aside while a word is being typed
        /// and comes back at the next word boundary. Typing must never lose its suggestions to a
        /// dictation setting.
        public var yieldsToTyping: Bool { true }
    }

    public static func resolve(_ input: Input) -> KeyboardStrip {
        KeyboardStrip(
            lane: lane(input), showsProgress: input.face == .typing,
            mic: mic(input.dictation), companion: companion(input)
        )
    }

    private static func lane(_ input: Input) -> Lane {
        // The compact face's sweep line says all there is to say while it transcribes.
        if input.face == .compact, input.dictation == .transcribing { return .empty }
        if input.dictation != .idle { return .dictation }
        if input.hasRescued { return .rescued }
        if let warning = input.warning, !(warning.yieldsToTyping && input.isComposingWord) { return .warning }
        if input.hasSuggestions { return .suggestions }
        return input.slot == .other ? .slot : .empty
    }

    private static func mic(_ dictation: DictationStatus) -> MicKey {
        switch dictation {
        case .recording, .paused: .stop
        case .opening, .starting, .transcribing, .rewriting: .processing
        case .idle, .inserted, .undone, .kept: .microphone
        }
    }

    private static func companion(_ input: Input) -> Companion {
        switch input.dictation {
        case .recording(pausable: true): return .pause
        case .paused: return .resume
        case .recording(pausable: false), .starting, .opening, .transcribing, .rewriting: return .none
        case .idle, .inserted, .undone, .kept: return .recents
        }
    }
}

/// Discard while recording takes two taps: the first arms it for a few seconds and the label
/// becomes "Discard?". VoiceOver gets a single action instead.
public struct DiscardConfirmation: Equatable, Sendable {
    public static let window: TimeInterval = 3

    public private(set) var armedAt: Date?

    public init() {}

    public func isArmed(at now: Date) -> Bool {
        guard let armedAt else { return false }
        return now.timeIntervalSince(armedAt) < Self.window
    }

    /// Returns true when this tap should discard.
    public mutating func tap(at now: Date) -> Bool {
        if isArmed(at: now) {
            armedAt = nil
            return true
        }
        armedAt = now
        return false
    }

    public mutating func reset() {
        armedAt = nil
    }
}
