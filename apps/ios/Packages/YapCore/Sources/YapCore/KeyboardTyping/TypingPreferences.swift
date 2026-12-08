import Foundation

/// The typing switches in Settings › Keyboard, as the keyboard reads them from the App Group.
/// Without Full Access the App Group is unreachable, and both read as on.
public struct TypingPreferences: Equatable, Sendable {
    /// Off: space and punctuation never replace the typed word; suggestions still show.
    public var autocorrects: Bool
    public var playsHaptics: Bool

    public init(autocorrects: Bool = true, playsHaptics: Bool = true) {
        self.autocorrects = autocorrects
        self.playsHaptics = playsHaptics
    }

    public init(in defaults: UserDefaults?) {
        self.init(
            autocorrects: defaults?.object(forKey: KeyboardPreference.autocorrects) as? Bool ?? true,
            playsHaptics: defaults?.object(forKey: KeyboardPreference.haptics) as? Bool ?? true
        )
    }

    /// Whether space may replace the typed word: Autocorrect is on and the document is in English,
    /// the only language the corrections are for.
    public func appliesCorrections(documentIsEnglish: Bool) -> Bool {
        autocorrects && documentIsEnglish
    }
}
