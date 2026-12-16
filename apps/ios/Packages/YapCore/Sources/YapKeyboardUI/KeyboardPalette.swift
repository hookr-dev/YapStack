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
    /// A return key waiting for text: Apple greys it, grey on grey, rather than fill it.
    static let disabledKey = pressedLetterKey
    /// A control raised off glass (the strip's capsules and marked suggestion) keeps the lighter
    /// dark fill: against the glass the key fill would fall below 3:1.
    static let raisedControl = dynamic(light: 0xFFFFFF, dark: 0x6C6C70)
    static let pressedRaisedControl = dynamic(light: 0xACB1BA, dark: 0x46464A)
    static let keyShadow = dynamic(light: 0x898A8D, dark: 0x0B0B0C)
    static let glyph = Color(uiColor: .label)
    static let secondaryGlyph = Color(uiColor: .secondaryLabel)
    static let tertiaryGlyph = Color(uiColor: .tertiaryLabel)
    static let hairline = Color(uiColor: .separator)
    /// Looks clear, but isn't: a keyboard extension gets no touches on fully clear pixels, so a
    /// surface that must take a touch anywhere, such as a panel's empty space, sits on this.
    static let touchableClear = Color.black.opacity(0.001)
    /// Ink, inverted per appearance like the app's primary action: an armed Cancel and a chosen
    /// alternate.
    static let ink = dynamic(light: 0x000000, dark: 0xFFFFFF)
    static let onInk = dynamic(light: 0xFFFFFF, dark: 0x000000)

    /// The one hue. Amber fills the mic button and the action return key (go, search and the
    /// other types Apple's keyboard fills, the role Apple's blue plays there), and marks capture.
    static let capture = Color.captureAmber
    static let actionKey = Color.captureAmber
    /// Pressed, the amber darkens in light and lightens in dark, as the other keys' fills move.
    static let pressedActionKey = Color(uiColor: UIColor { traits in
        UIColor(Color.captureAmber).blended(toward: traits.userInterfaceStyle == .dark ? 1 : 0, by: 0.18)
    })
    /// The mic's and the action return key's glyph. Black on the amber is 9.7:1, 6.6:1 pressed in light and 11.2:1 pressed in dark. White would
    /// be 2.2:1, so the glyph stays black in both appearances.
    static let onActionKey = Color.black
    static let failure = Color(uiColor: .systemRed)

    private static func dynamic(light: UInt32, dark: UInt32) -> Color {
        Color(uiColor: UIColor { traits in
            UIColor(hex: traits.userInterfaceStyle == .dark ? dark : light)
        })
    }
}

private extension UIColor {
    /// Each channel moved `amount` of the way to `level` (0 is black, 1 white).
    func blended(toward level: CGFloat, by amount: CGFloat) -> UIColor {
        var red: CGFloat = 0, green: CGFloat = 0, blue: CGFloat = 0, alpha: CGFloat = 0
        getRed(&red, green: &green, blue: &blue, alpha: &alpha)
        func move(_ channel: CGFloat) -> CGFloat { channel + (level - channel) * amount }
        return UIColor(red: move(red), green: move(green), blue: move(blue), alpha: alpha)
    }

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
