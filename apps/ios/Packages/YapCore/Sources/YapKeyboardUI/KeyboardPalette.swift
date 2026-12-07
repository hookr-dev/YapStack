#if canImport(UIKit)
import SwiftUI
import UIKit

public extension Color {
    /// Capture in progress, and nothing else. The app and the keyboard both read this one value.
    static let captureAmber = Color(red: 0xE9 / 255, green: 0xA2 / 255, blue: 0x4A / 255)
}

/// The system keyboard's key fills, resolved against the host's keyboard appearance (the
/// controller sets the interface style from it). Glyphs are `label` or `secondaryLabel`, so
/// vibrancy holds over the system keyboard material, which shows through behind the keys.
enum KeyboardPalette {
    /// Dark is Apple's measured iOS 26 key fill, shared by every key.
    static let letterKey = dynamic(light: 0xFFFFFF, dark: 0x444444)
    static let functionKey = dynamic(light: 0xACB1BA, dark: 0x46464A)
    /// A pressed key lightens in dark, so it stays visible against the darker key fill.
    static let pressedLetterKey = dynamic(light: 0xACB1BA, dark: 0x6C6C70)
    /// The strip's raised capsules and marked suggestion keep the lighter dark fill: against the
    /// strip's glass the key fill would fall below 3:1.
    static let stripControl = dynamic(light: 0xFFFFFF, dark: 0x6C6C70)
    static let pressedStripControl = dynamic(light: 0xACB1BA, dark: 0x46464A)
    static let pressedFunctionKey = dynamic(light: 0xFFFFFF, dark: 0x6C6C70)
    static let keyShadow = dynamic(light: 0x898A8D, dark: 0x0B0B0C)
    static let glyph = Color(uiColor: .label)
    static let secondaryGlyph = Color(uiColor: .secondaryLabel)
    static let tertiaryGlyph = Color(uiColor: .tertiaryLabel)
    static let hairline = Color(uiColor: .separator)
    /// The stop button: ink, inverted per appearance like the app's primary action.
    static let ink = dynamic(light: 0x000000, dark: 0xFFFFFF)
    static let onInk = dynamic(light: 0xFFFFFF, dark: 0x000000)

    /// The one hue: capture in progress, and nothing else.
    static let capture = Color.captureAmber
    static let failure = Color(uiColor: .systemRed)

    private static func dynamic(light: UInt32, dark: UInt32) -> Color {
        Color(uiColor: UIColor { traits in
            UIColor(hex: traits.userInterfaceStyle == .dark ? dark : light)
        })
    }
}

private extension UIColor {
    convenience init(hex: UInt32) {
        self.init(
            red: CGFloat((hex >> 16) & 0xFF) / 255,
            green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255,
            alpha: 1
        )
    }
}
#endif
