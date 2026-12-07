import Foundation
import Observation
import YapCore

public enum ShiftState: Sendable {
    case off, once, locked
}

public enum DictationPhase: Equatable, Sendable {
    case idle
    case needsFullAccess
    case openingApp
    case listening(startedAt: Date, levels: [Float])
    case finishing(slotName: String)
    case inserted(wordCount: Int)
    case failed(reason: String)
}

@MainActor
@Observable
public final class KeyboardState {
    public var phase: DictationPhase = .idle
    public var slots: [DictationSlot]
    public var selectedSlot: DictationSlot
    public var showsGlobeKey = true
    public var shift: ShiftState = .once
    public var isPickingSlot = false
    /// Title for the return key when the field asks for one ("send", "go"); nil shows the return glyph.
    public var returnKeyTitle: String?

    @ObservationIgnored public var onDictate: () -> Void = {}
    @ObservationIgnored public var onStopAndInsert: () -> Void = {}
    @ObservationIgnored public var onUndo: () -> Void = {}
    @ObservationIgnored public var onInsertRaw: () -> Void = {}
    @ObservationIgnored public var onRetry: () -> Void = {}
    @ObservationIgnored public var onText: (String) -> Void = { _ in }
    @ObservationIgnored public var onDeleteBackward: () -> Void = {}
    @ObservationIgnored public var onNextKeyboard: () -> Void = {}
    @ObservationIgnored public var onOpenApp: () -> Void = {}

    public init(slots: [DictationSlot] = DictationSlot.defaults, selectedSlotID: String = "clean") {
        self.slots = slots
        self.selectedSlot = slots.first { $0.id == selectedSlotID } ?? slots[0]
    }
}
