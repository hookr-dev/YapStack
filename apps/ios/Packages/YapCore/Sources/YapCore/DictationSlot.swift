import Foundation

/// A named cleanup preset. Same concept as the desktop's dictation slots: a
/// prompt plus an optional AI profile; `Raw` runs no AI.
public struct DictationSlot: Identifiable, Hashable, Sendable {
    public let id: String
    public let name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }

    public static let defaults: [DictationSlot] = [
        DictationSlot(id: "raw", name: "Raw"),
        DictationSlot(id: "clean", name: "Clean"),
        DictationSlot(id: "casual", name: "Casual"),
        DictationSlot(id: "email", name: "Email"),
        DictationSlot(id: "engineer", name: "Engineer"),
    ]
}
