import Foundation

/// The slot the keyboard dictates with. The keyboard stores the chosen id in the App Group's
/// defaults (`KeyboardPreference.dictationSlot`); this picks the slot it names, or the first
/// turned-on slot when that one is gone or turned off.
public enum SlotSelection {
    /// The slots the keyboard offers: the turned-on ones, in order.
    public static func offered(_ slots: [DictationSlot]) -> [DictationSlot] {
        slots.filter(\.enabled)
    }

    /// Nil only when every slot is off.
    public static func current(_ slots: [DictationSlot], storedID: String?) -> DictationSlot? {
        let offered = offered(slots)
        return offered.first { $0.id == storedID } ?? offered.first
    }
}
