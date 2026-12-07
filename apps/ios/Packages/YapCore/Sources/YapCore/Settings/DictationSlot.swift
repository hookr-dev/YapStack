/// How much the on-device rules rewrite dictated text (docs/DICTATION_STYLES.md).
public enum DictationStyle: String, Codable, CaseIterable, Sendable {
    case verbatim, standard, formal, casual

    public var title: String {
        switch self {
        case .verbatim: "Verbatim"
        case .standard: "Standard"
        case .formal: "Formal"
        case .casual: "Casual"
        }
    }

    /// The desktop's one-line description of each style.
    public var hint: String {
        switch self {
        case .verbatim: "As recognized. Only your words’ spellings are applied."
        case .standard: "Removes ums and restarts, and applies spoken punctuation, numbers and your words."
        case .formal: "Standard, plus sentence capitals, full words for gonna or wanna, and a closing period."
        case .casual: "Standard, without the closing period."
        }
    }
}

public enum DictationOutputAction: String, Codable, Sendable {
    case paste
    case clipboard
    case newNote = "new-note"
}

/// A named way to dictate: its style, its optional AI rewrite and where the text goes.
/// Ids, names and defaults match the desktop's `DictationSlot`.
public struct DictationSlot: Codable, Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var enabled: Bool
    public var style: DictationStyle
    /// The AI rewrite's model. Off never sends dictated text to a model.
    public var model: SlotModelChoice
    /// The AI rewrite's instructions. With none, the rewrite is skipped.
    public var prompt: String
    public var outputAction: DictationOutputAction
    /// The desktop keybind. The iPhone has no keybinds and keeps it only for parity.
    public var defaultBinding: String?

    /// The shipped "Dictate" slot.
    public static let defaultID = "1"

    /// Whether dictating with this slot sends the text to a model: AI is on and has instructions.
    public var rewritesText: Bool {
        model != .off && !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public static let defaults: [DictationSlot] = [
        DictationSlot(
            id: defaultID, name: "Dictate", enabled: true, style: .standard, model: .off,
            prompt: "", outputAction: .paste, defaultBinding: "Control+Shift+D"
        ),
        DictationSlot(
            id: "2", name: "Clean & Focus", enabled: true, style: .standard, model: .off,
            prompt: cleanAndFocusPrompt, outputAction: .paste, defaultBinding: "Control+Shift+C"
        ),
        DictationSlot(
            id: "3", name: "Engineer", enabled: true, style: .standard, model: .off,
            prompt: engineerPrompt, outputAction: .paste, defaultBinding: "Control+Shift+X"
        ),
    ]

    /// The shipped "Dictate" slot as it ships: not renamed, no AI rewrite, the shipped style.
    public var isUntouchedDefault: Bool {
        guard id == Self.defaultID, let shipped = Self.defaults.first(where: { $0.id == Self.defaultID }) else { return false }
        return name == shipped.name && model == shipped.model && style == shipped.style
    }

    /// The shipped slots that come with instructions: the ones the "Use it" step offers to turn on.
    public static let shippedAISlotIDs: Set<String> = Set(defaults.filter { !$0.prompt.isEmpty }.map(\.id))
}
