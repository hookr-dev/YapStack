import CoreGraphics
import Foundation
import Observation
import YapCore
#if canImport(UIKit)
import UIKit
#endif

/// A panel that takes the key area's place while the strip stays.
public enum KeyboardPanel: Equatable, Sendable {
    /// The recent dictations. Opened from the menu's See all, its Done goes back to the menu.
    case recents(fromMenu: Bool)
    case menu
    /// The turned-on dictation slots, to pick the one the mic dictates with.
    case slots
    /// The emoji, by category, with search.
    case emoji

    public var isRecents: Bool {
        if case .recents = self { true } else { false }
    }
}

/// A stretch of the emoji panel's grid, and a place on its category bar.
public enum EmojiSection: Hashable, Sendable {
    case recents
    case category(EmojiCategory)
    /// Search's results, which have no place on the bar.
    case results

    public static let all: [EmojiSection] = [.recents] + EmojiCategory.allCases.map { .category($0) }
}

/// The emoji whose skin tones are showing, held in one section: the same emoji can show in Frequently
/// used and in its category.
public struct EmojiTonePicker: Equatable, Sendable {
    public let section: EmojiSection
    public let glyph: String

    public init(section: EmojiSection, glyph: String) {
        self.section = section
        self.glyph = glyph
    }
}

/// What the menu's Keyboard dictation row offers while it is off.
public enum SessionStart: Equatable, Sendable {
    /// Start opens YapStack once to turn the microphone on.
    case start
    /// Without Full Access the keyboard can't see whether Keyboard dictation is Ready.
    case allowFullAccess
    /// The microphone was refused; only Settings can allow it.
    case allowMicrophone
}

/// One slot as the keyboard lists it: its name, and its style and AI in a few words.
public struct SlotOption: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let detail: String
    /// The shipped "Dictate" slot as it ships, which the strip shows no chip for.
    public let isUntouchedDefault: Bool

    public init(id: String, name: String, detail: String, isUntouchedDefault: Bool = false) {
        self.id = id
        self.name = name
        self.detail = detail
        self.isUntouchedDefault = isUntouchedDefault
    }
}

/// Why the last insert is the polished text rather than the slot's AI rewrite. The receipt
/// shows `headline`; the slot list repeats it with `detail`.
public struct AINotice: Equatable, Sendable {
    public let headline: String
    public let detail: String

    public init(headline: String, detail: String) {
        self.headline = headline
        self.detail = detail
    }
}

/// What the fingers are doing on the keys: which keys are down, which one shows its balloon, and
/// the long-press alternates or space-bar trackpad when one is active.
public struct KeyPress: Equatable, Sendable {
    public struct Alternates: Equatable, Sendable {
        public let key: KeyGrid.Key
        public let options: [String]
        public var selected: Int

        public init(key: KeyGrid.Key, options: [String], selected: Int) {
            self.key = key
            self.options = options
            self.selected = selected
        }
    }

    public var down: Set<KeyGrid.Key> = []
    public var balloon: KeyGrid.Key?
    public var alternates: Alternates?
    public var isTrackpad = false

    public init() {}
}

/// A dictation that finished while the keyboard was away, waiting in the strip for one tap.
public struct RescuedDictation: Equatable, Sendable {
    public let text: String
    /// Why the text isn't the slot's rewrite, shown after it goes in.
    public let notice: AINotice?

    public init(text: String, notice: AINotice? = nil) {
        self.text = text
        self.notice = notice
    }
}

public enum DictationPhase: Equatable, Sendable {
    case idle
    /// The app was asked to open and arm a warm session.
    case opening
    /// The keyboard is opening its own microphone.
    case starting
    /// `startedAt` is shifted forward by any pause, as in the session file.
    case listening(startedAt: Date)
    case paused(elapsed: TimeInterval)
    case finishing(elapsed: TimeInterval)
    /// The slot's AI rewrite is running at `provider`.
    case rewriting(provider: String)
    case inserted(text: String)
    /// Undo removed the insert; Redo puts it back.
    case undone(text: String)
    /// Undo was refused because the text before the cursor no longer ends with the insertion.
    case kept
    case failed(KeyboardFailure)
}

extension DictationPhase {
    /// The phase once the app's session stops naming `pending`, the request the keyboard is waiting
    /// on, and no result for it was found. Nil leaves the phase as it is. The failure says the audio
    /// is saved only when the app's `undelivered` record for `pending` says so.
    ///
    /// The app posts a dictation's result before it moves on from `.finishing`, so a running
    /// session that is ready again, or names another request, means the result couldn't be
    /// written. An ended session is different: a dictation already being transcribed still posts.
    public func afterSessionLeftRequest(
        _ session: DictationSessionState?, pending: UUID, undelivered: UndeliveredResult?
    ) -> DictationPhase? {
        switch self {
        case .starting, .listening, .paused:
            session == nil ? .idle : nil
        case .finishing:
            session == nil ? nil : .failed(.resultNotReceived(audioSaved: UndeliveredResult.savedAudio(of: pending, in: undelivered)))
        default:
            nil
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

/// A moment the user should feel, unless Settings › Haptics is off. Haptics need Full Access, so
/// without it they stay silent.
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
        didSet {
            haptic(for: oldValue)
            // An armed Discard belongs to the moment it was armed in.
            if !Self.sameStage(oldValue, phase) { discardConfirmation.reset() }
        }
    }
    public var face: KeyboardFace = .typing {
        didSet { if face != oldValue { onLayoutChange() } }
    }
    public var panel: KeyboardPanel? {
        didSet {
            guard panel != oldValue else { return }
            if oldValue == .emoji {
                emojiSearch = nil
                emojiTonePicker = nil
                releaseEmojiDrawing()
                onTypingResumed()
            }
            onLayoutChange()
        }
    }
    /// Loaded when the emoji panel opens or a typed word is first looked up; nil once released.
    public var emojiCatalog: EmojiCatalog?
    /// Frequently used, as it stood when the panel opened, so nothing moves under the finger.
    public var emojiRecents: [String] = []
    public var emojiTones = EmojiSkinTones()
    /// The section the grid shows first; the category bar marks it and moves the grid to it.
    public var emojiSection: EmojiSection = .category(.smileysAndPeople)
    public var emojiTonePicker: EmojiTonePicker?
    /// The query while the emoji panel searches, typed on the keys under it; nil while browsing.
    public var emojiSearch: String? {
        didSet {
            guard (emojiSearch == nil) != (oldValue == nil) else { return }
            // A query isn't a sentence: it starts in lower case. Ending it gives the document its
            // capital back.
            if emojiSearch != nil { shift = ShiftLatch(.off) } else { onTypingResumed() }
            onLayoutChange()
        }
    }
    /// The width the keyboard lays out for; the controller sets it from its view.
    public var width: CGFloat = 402
    /// The controller sets it from the host's vertical size class.
    public var orientation: KeyGrid.Orientation = .portrait
    /// The host field's keyboard type, which picks the letters' bottom row, or a digit pad.
    public var fieldKeyboard: FieldTraits.Keyboard = .other {
        didSet {
            guard fieldKeyboard != oldValue else { return }
            // A pad has no strip to close a panel from.
            if fieldKeyboard.isDigitPad { panel = nil }
            onLayoutChange()
        }
    }
    /// The field asked for ASCII only, so the emoji key stays off its row.
    public var fieldIsASCIICapable = false {
        didSet { if fieldIsASCIICapable != oldValue { onLayoutChange() } }
    }
    /// The decimal pad's separator key, from the user's region.
    public var decimalSeparator = "."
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
    public var showsGlobeKey = true {
        didSet { if showsGlobeKey != oldValue, fieldKeyboard == .decimalPad { onLayoutChange() } }
    }
    /// The controller reads it from the screen before the first layout.
    public var phone = KeyGrid.Phone.faceID
    public var shift = ShiftLatch(.once)
    public var layer: TypingRules.Layer = .letters
    public var suggestions: SuggestionSlots = .empty
    public var rescued: RescuedDictation?
    public var warning: KeyboardStrip.Warning?
    /// The turned-on slots, and the one the mic dictates with. Empty without Full Access.
    public var slots: [SlotOption] = []
    public var slotID: String?
    public var aiNotice: AINotice?
    public var sessionStart = SessionStart.start
    /// The menu's Stay ready for choice; nil when the App Group is unreachable, as without Full Access.
    public var sessionLength: DictationSessionLength?
    /// The menu's "Dictate in the keyboard" switch (`KeyboardPreference.dictatesInKeyboard`); nil
    /// when the App Group is unreachable.
    public var dictatesInKeyboardSetting: Bool?
    /// Whether the user has held the mic to open the slot list; until then the list says so.
    public var knowsMicHold = false
    /// Cancel while capturing needs a second tap within a few seconds.
    public var discardConfirmation = DiscardConfirmation()
    /// The key under each finger, and what its long press offers.
    public var press = KeyPress()
    public var returnKey = ReturnKeyFace.plain
    /// False while the field asks for text before return works (`enablesReturnKeyAutomatically`)
    /// and has none: the key greys and does nothing, as Apple's does.
    public var returnKeyEnabled = true
    public private(set) var hapticCue: KeyboardHapticCue?
    /// Settings › Haptics: off silences the keys and every `KeyboardHaptic`.
    public var playsHaptics = true

    public static let levelHistory = 64
    /// The compact face's area under the strip.
    public static let compactHeight: CGFloat = 84

    /// Whether the system draws a band of keyboard glass, about 17pt, above the input view. iOS 27
    /// does in portrait, and adds it to the keyboard's height; nothing can draw or be touched there.
    public var systemGlassAbove = false

    /// Under the system's glass the strip is its faces' height.
    public var stripHeight: CGFloat {
        underSystemGlass ? Self.stripHeightUnderGlass : Self.stripHeightPlain
    }

    public static let stripHeightPlain: CGFloat = 40
    public static let stripHeightUnderGlass: CGFloat = 32

    /// The band only appears in portrait, so this is what the strip and the grid both follow.
    var underSystemGlass: Bool { systemGlassAbove && orientation == .portrait }

    /// From the glass's side edges to the strip's outermost faces. Under the system's glass crown it
    /// equals the crown, so those faces sit as far from the glass's sides as from its top;
    /// otherwise it is the clearance the glass's rounded corner needs.
    public var stripEdgeClearance: CGFloat { underSystemGlass ? KeyGrid.Metrics.systemBand : 12 }

    /// Under the system's glass crown the strip has equal margins: its faces sit the crown's depth
    /// below the glass's top, in from its sides, and above the first key row. That puts the first
    /// row 66pt below the glass's top, where Apple's sits at 52pt, so the strip reads centred. A digit
    /// pad has no strip, so its grid keeps its own top inset.
    var stripHasEqualMargins: Bool { underSystemGlass && !fieldKeyboard.isDigitPad }

    /// Space between the strip and the grid beyond the grid's own top inset.
    var stripExtraSpace: CGFloat {
        stripHasEqualMargins ? max(KeyGrid.Metrics.systemBand - gridMetrics.topInset, 0) : 0
    }

    /// The input view's top safe-area inset, as the controller reads it. On a device iOS 27
    /// sometimes draws its band of glass inside the view as this inset instead of above the view.
    public var reportedTopInset: CGFloat = 0 {
        didSet { if reportedTopInset != oldValue, underSystemGlass { onLayoutChange() } }
    }

    /// The inset the keyboard goes under, so the glass above the strip is the same band whether
    /// iOS draws it inside the view or above it. Only the band counts: an inset in landscape or
    /// before iOS 27 never pads the keyboard, and the orientation drops it in the same change.
    public var systemTopInset: CGFloat {
        underSystemGlass ? min(reportedTopInset, KeyGrid.Metrics.systemBand) : 0
    }

    /// What the strip carries: everything, or on a digit pad nothing, as it needs no dictation.
    /// A decimal pad's keys fill every corner, so on a phone without the system's globe its strip
    /// holds the globe and only it.
    public enum StripKind: Equatable, Sendable {
        case full
        case globeOnly
        case none
    }

    public var stripKind: StripKind {
        guard fieldKeyboard.isDigitPad else { return .full }
        return fieldKeyboard == .decimalPad && showsGlobeKey ? .globeOnly : .none
    }

    public var showsStrip: Bool { stripKind != .none }

    /// The strip's share of the height: none when the strip is hidden.
    var stripShare: CGFloat { showsStrip ? stripHeight + stripExtraSpace : 0 }

    /// The inset, then the strip plus the key area, or the compact area. A panel needs the key
    /// area's height; emoji search adds its field and results above the keys.
    public var height: CGFloat {
        systemTopInset + stripShare + emojiSearchShare + (showsKeys || panel != nil ? gridMetrics.height : Self.compactHeight)
    }

    /// The emoji search field and its row of results.
    public static let emojiSearchHeight: CGFloat = 84

    var emojiSearchShare: CGFloat { isSearchingEmoji ? Self.emojiSearchHeight : 0 }

    public var isSearchingEmoji: Bool { panel == .emoji && emojiSearch != nil }

    /// The keys show: on the typing face with no panel, or under emoji search.
    var showsKeyGrid: Bool { (panel == nil && showsKeys) || isSearchingEmoji }

    private var gridMetrics: KeyGrid.Metrics {
        KeyGrid.Metrics.for(
            width: width, orientation: orientation, systemGlassAbove: underSystemGlass, phone: phone, keyboard: fieldKeyboard,
            stripAbove: showsStrip
        )
    }

    /// The typing face's keys, which a digit pad always shows: the compact face would hide the
    /// only way to type the digits the field asks for.
    public var showsKeys: Bool { face == .typing || fieldKeyboard.isDigitPad }

    /// The key area's top in the view, below the inset, the strip and any emoji search.
    public var gridTop: CGFloat { systemTopInset + stripShare + emojiSearchShare }

    /// What holding a character key offers. Only the letters carry the field's keys, so on the
    /// other layers `.` keeps its plain alternates. A digit pad's keys offer nothing, as Apple's don't.
    public func alternates(for character: String) -> [String]? {
        guard !fieldKeyboard.isDigitPad else { return nil }
        return KeyAlternates.alternates(for: displayed(character), in: layer == .letters ? fieldKeyboard : .other)
    }

    public var grid: KeyGrid {
        KeyGrid(
            width: width, layer: layer, showsGlobe: showsGlobeKey, orientation: orientation, keyboard: fieldKeyboard,
            systemGlassAbove: underSystemGlass, phone: phone, decimalSeparator: decimalSeparator, stripAbove: showsStrip,
            showsEmoji: showsEmojiKey
        )
    }

    /// Apple's emoji key, in fields where an emoji can go. Emoji search types on the same keys, so
    /// there it would only reopen what is open.
    var showsEmojiKey: Bool {
        (fieldKeyboard == .other || fieldKeyboard == .webSearch) && !fieldIsASCIICapable && !isSearchingEmoji
    }

    /// The emoji key's and the panel's way in: loads what the panel shows, then opens it.
    public func openEmoji() {
        onOpenEmoji()
        emojiSection = emojiRecents.isEmpty ? .category(.smileysAndPeople) : .recents
        panel = .emoji
        play(.faceChanged)
    }

    /// While emoji search is open the keys type the query, not into the document. Returns false
    /// for keys that act as usual: shift, the layer keys and the globe. Return ends the search.
    public func typeIntoEmojiSearch(_ key: KeyGrid.Key, alternate: String?) -> Bool {
        guard let query = emojiSearch, panel == .emoji else { return false }
        switch key {
        case let .character(character):
            emojiSearch = query + (alternate ?? displayed(character))
            shift.typedCharacter()
        case .space: emojiSearch = query + " "
        case .delete: emojiSearch = String(query.dropLast())
        case .return: emojiSearch = nil
        case .shift, .layer, .globe, .emoji: return false
        }
        return true
    }

    /// Everything the emoji panel holds: the catalog, and the drawn emoji with the font copies that
    /// drew them. For when the keyboard leaves the screen.
    public func releaseEmoji() {
        emojiCatalog = nil
        releaseEmojiDrawing()
    }

    /// The panel's drawn emoji; the catalog stays for the suggestion bar.
    private func releaseEmojiDrawing() {
        #if canImport(UIKit)
        EmojiRenderer.shared.purge()
        #endif
    }

    /// The emoji as it goes in: in the tone chosen for it.
    public func glyph(for emoji: Emoji) -> String {
        emojiTones.glyph(for: emoji)
    }

    /// The strip's slots, from the resolver in YapCore.
    public var strip: KeyboardStrip {
        KeyboardStrip.resolve(KeyboardStrip.Input(
            dictation: stripStatus,
            hasRescued: rescued != nil || failure != nil,
            warning: warning,
            hasSuggestions: !suggestions.isEmpty,
            isComposingWord: !suggestions.typed.isEmpty,
            namesSlot: slot.map { !$0.isUntouchedDefault } ?? false,
            // A panel hides the compact face, so the strip carries the whole status again.
            face: panel == nil ? face : .typing
        ))
    }

    public var slot: SlotOption? {
        slots.first { $0.id == slotID }
    }

    /// A failure shown as a chip in the strip; Full Access is a warning instead.
    public var failure: KeyboardFailure? {
        if case let .failed(failure) = phase { failure } else { nil }
    }

    var stripStatus: KeyboardStrip.DictationStatus {
        switch phase {
        case .idle, .failed: .idle
        case .opening: .opening
        case .starting: .starting
        case .listening: .recording(pausable: source == .app)
        case .paused: .paused
        case .finishing: .transcribing
        case .rewriting: .rewriting
        case .inserted: .inserted
        case .undone: .undone
        case .kept: .kept
        }
    }

    public var isUppercase: Bool { shift.state != .off }

    /// A character key's text as it types now: upper case while shifted, on the letters. A key
    /// that types several characters, such as `.com`, never shifts.
    public func displayed(_ character: String) -> String {
        layer == .letters && isUppercase && character.count == 1 ? character.uppercased() : character
    }

    /// A keystroke clears the receipt of the last insert and any waiting chip, as typing past a
    /// suggestion does.
    public func typed() {
        switch phase {
        case .inserted, .undone, .kept, .failed: phase = .idle
        default: break
        }
        rescued = nil
        aiNotice = nil
    }

    @ObservationIgnored public var onDictate: () -> Void = {}
    @ObservationIgnored public var onStop: () -> Void = {}
    @ObservationIgnored public var onDiscard: () -> Void = {}
    /// Ends the warm session, releasing the microphone.
    @ObservationIgnored public var onEndSession: () -> Void = {}
    @ObservationIgnored public var onUndo: () -> Void = {}
    @ObservationIgnored public var onFailureAction: (KeyboardFailure.Action) -> Void = { _ in }
    @ObservationIgnored public var onInsertRecent: (RecentDictation) -> Void = { _ in }
    @ObservationIgnored public var onFaceChange: (KeyboardFace) -> Void = { _ in }
    /// The keyboard's height changes with the face or a panel; the controller animates it.
    @ObservationIgnored public var onLayoutChange: () -> Void = {}
    @ObservationIgnored public var onKey: (KeyGrid.Key, String?) -> Void = { _, _ in }
    @ObservationIgnored public var onDelete: (DeleteRepeat.Unit) -> Void = { _ in }
    @ObservationIgnored public var onMoveCursor: (Int) -> Void = { _ in }
    /// The space-bar trackpad was released: the cursor may now be in another word.
    @ObservationIgnored public var onTrackpadEnd: () -> Void = {}
    @ObservationIgnored public var onSuggestion: (SuggestionSlots.Slot) -> Void = { _ in }
    @ObservationIgnored public var onRedo: () -> Void = {}
    /// Emoji search or the panel gave the keys back to the document: its capitals and suggestions
    /// follow it again.
    @ObservationIgnored public var onTypingResumed: () -> Void = {}
    /// Loads the catalog, frequently used and the chosen tones into the state.
    @ObservationIgnored public var onOpenEmoji: () -> Void = {}
    /// Types an emoji as a key would, and counts it as used.
    @ObservationIgnored public var onInsertEmoji: (String) -> Void = { _ in }
    /// Remembers the tone picked for an emoji.
    @ObservationIgnored public var onChooseTone: (String, Emoji) -> Void = { _, _ in }
    @ObservationIgnored public var onInsertRescued: () -> Void = {}
    @ObservationIgnored public var onOpenApp: () -> Void = {}
    /// Opens YapStack once to make Keyboard dictation Ready, without dictating.
    @ObservationIgnored public var onStartSession: () -> Void = {}
    @ObservationIgnored public var onSetSessionLength: (DictationSessionLength) -> Void = { _ in }
    @ObservationIgnored public var onSetDictatesInKeyboard: (Bool) -> Void = { _ in }
    @ObservationIgnored public var onOpenSettings: () -> Void = {}
    @ObservationIgnored public var onPause: () -> Void = {}
    @ObservationIgnored public var onSelectSlot: (String) -> Void = { _ in }
    @ObservationIgnored public var onLearnedMicHold: () -> Void = {}
    /// Inserts the polished text now, without waiting for the AI rewrite.
    @ObservationIgnored public var onSkipRewrite: () -> Void = {}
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

    private static func sameStage(_ a: DictationPhase, _ b: DictationPhase) -> Bool {
        switch (a, b) {
        case (.starting, .starting), (.listening, .listening), (.paused, .paused): true
        default: false
        }
    }

    /// The start cue plays when the app confirms the microphone is open, never on the tap.
    private func haptic(for previous: DictationPhase) {
        switch (previous, phase) {
        case (.listening, _), (.paused, _):
            if case .finishing = phase { play(.stopped) }
        case (_, .listening): play(.started)
        case (.inserted, .inserted), (.failed, .failed), (.undone, .inserted): break
        case (_, .inserted): play(.inserted)
        case (_, .failed): play(.failed)
        default: break
        }
    }
}

/// The return key's face for the field's return key type, as Apple's iOS 27 keyboard draws it:
/// a symbol for every type. Where Apple fills the key with its blue, ours is an action key,
/// filled with capture amber.
public struct ReturnKeyFace: Equatable, Sendable {
    /// VoiceOver's label.
    public let label: String
    public let symbol: String
    public let isAction: Bool

    public init(label: String, symbol: String, isAction: Bool = false) {
        self.label = label
        self.symbol = symbol
        self.isAction = isAction
    }

    public static let plain = ReturnKeyFace(label: "Return", symbol: "return")

    /// A field with `enablesReturnKeyAutomatically` disables return until it has text.
    public static func isEnabled(enablesAutomatically: Bool, hasText: Bool) -> Bool {
        !enablesAutomatically || hasText
    }
    public static let go = ReturnKeyFace(label: "go", symbol: "arrow.right", isAction: true)

    /// Apple's iOS 27 return key for a `UIReturnKeyType` raw value. Nil for the default type.
    public static func forReturnKeyType(_ rawValue: Int) -> ReturnKeyFace? {
        let search = ReturnKeyFace(label: "search", symbol: "magnifyingglass", isAction: true)
        return switch rawValue {
        case 1: go
        case 2, 6, 8: search
        case 3: ReturnKeyFace(label: "join", symbol: "arrow.right", isAction: true)
        case 4: ReturnKeyFace(label: "next", symbol: "chevron.right")
        case 5: ReturnKeyFace(label: "route", symbol: "arrow.right", isAction: true)
        case 7: ReturnKeyFace(label: "send", symbol: "arrow.up", isAction: true)
        case 9: ReturnKeyFace(label: "done", symbol: "checkmark", isAction: true)
        case 10: ReturnKeyFace(label: "emergency call", symbol: "phone", isAction: true)
        case 11: ReturnKeyFace(label: "continue", symbol: "chevron.right")
        default: nil
        }
    }
}
