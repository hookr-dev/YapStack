#if canImport(UIKit)
import SwiftUI
import UIKit

public extension Color {
    /// Capture in progress, and nothing else. The app and the keyboard both read this one value.
    static let captureAmber = Color(red: 0xE9 / 255, green: 0xA2 / 255, blue: 0x4A / 255)
}

enum KeyboardPalette {
    static let letterKey = dynamic(light: 0xFFFFFF, dark: 0x6C6C70)
    static let functionKey = dynamic(light: 0xACB1BA, dark: 0x46464A)
    static let pressedLetterKey = dynamic(light: 0xACB1BA, dark: 0x46464A)
    static let pressedFunctionKey = dynamic(light: 0xFFFFFF, dark: 0x6C6C70)
    static let keyShadow = dynamic(light: 0x898A8D, dark: 0x0B0B0C)
    static let glyph = Color(uiColor: .label)
    static let secondaryGlyph = Color(uiColor: .secondaryLabel)
    static let chip = dynamic(light: 0xFFFFFF, dark: 0x46464A, lightAlpha: 0.9)
    /// The status capsule is raised like a key.
    static let capsule = letterKey
    static let hairline = Color(uiColor: .separator)
    /// The YapStack mark button: monochrome like the app icon, inverted per appearance.
    static let mark = dynamic(light: 0x1C1C1E, dark: 0xF5F5F7)
    static let onMark = dynamic(light: 0xFFFFFF, dark: 0x1C1C1E)

    /// The one brand colour on the keyboard: it means "your voice".
    static let voice = Color.captureAmber
    static let onVoice = Color(red: 0x1C / 255, green: 0x14 / 255, blue: 0x08 / 255)
    static let success = Color(uiColor: .systemGreen)
    static let failure = Color(uiColor: .systemRed)

    private static func dynamic(light: UInt32, dark: UInt32, lightAlpha: CGFloat = 1) -> Color {
        Color(uiColor: UIColor { traits in
            traits.userInterfaceStyle == .dark ? UIColor(hex: dark) : UIColor(hex: light, alpha: lightAlpha)
        })
    }
}

private extension UIColor {
    convenience init(hex: UInt32, alpha: CGFloat = 1) {
        self.init(
            red: CGFloat((hex >> 16) & 0xFF) / 255,
            green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255,
            alpha: alpha
        )
    }
}
#endif
