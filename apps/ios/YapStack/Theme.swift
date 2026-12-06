import SwiftUI

/// Monochrome system colours plus one hue. Capture (amber) marks a recording in progress and
/// nothing else, apart from the desktop's dark-mode chat bubble. Failure (red) marks errors only.
/// Success is a checkmark in ink, never green.
extension ShapeStyle where Self == Color {
    static var canvas: Color { Color(.systemBackground) }
    static var ink: Color { Color(.label) }
    static var inkSecondary: Color { Color(.secondaryLabel) }
    static var inkTertiary: Color { Color(.tertiaryLabel) }
    /// Text and glyphs on an ink-filled primary button.
    static var onInk: Color { Color(.systemBackground) }
    static var controlFill: Color { Color(.tertiarySystemFill) }
    static var capture: Color { Color("Capture") }
    static var failure: Color { Color(.systemRed) }
    /// The user's AI chat bubble: the desktop's `--chat-bubble` tokens, ink in light and amber in
    /// dark, by the owner's call for the desktop chat. Used for that bubble and nothing else.
    static var chatBubble: Color { Color("ChatBubble") }
    static var onChatBubble: Color { Color("ChatBubbleForeground") }
}

extension Animation {
    /// Label and phase swaps.
    static let state = Animation.snappy(duration: 0.26)
    /// Expansions and presentations.
    static let morph = Animation.spring(duration: 0.42, bounce: 0.12)
}

/// A solid ink capsule: the one primary action on a screen.
struct InkCapsuleStyle: ButtonStyle {
    var height: CGFloat = 56
    var expands = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(height < 56 ? .subheadline.weight(.semibold) : .headline)
            .padding(.horizontal, height < 56 ? 18 : 24)
            .frame(maxWidth: expands ? .infinity : nil, minHeight: height)
            .foregroundStyle(.onInk)
            .background(.ink, in: .capsule)
            .pressScale(configuration.isPressed)
    }
}

/// The system switch in the system green. The app's ink tint would draw an On switch in dark
/// mode as a white track under a white knob.
struct SystemSwitchStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Toggle(configuration)
            .toggleStyle(.switch)
            .tint(.green)
    }
}

/// Any custom-drawn button: shrinks a little while pressed.
struct PressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.pressScale(configuration.isPressed)
    }
}

/// A grey fill capsule for secondary actions.
struct FillCapsuleStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.semibold))
            .padding(.horizontal, 18)
            .frame(minHeight: 44)
            .foregroundStyle(.ink)
            .background(Color(.secondarySystemFill), in: .capsule)
            .pressScale(configuration.isPressed)
    }
}

private struct PressScale: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let isPressed: Bool

    func body(content: Content) -> some View {
        content
            .scaleEffect(isPressed && !reduceMotion ? 0.96 : 1)
            .opacity(isPressed && reduceMotion ? 0.7 : 1)
            .animation(reduceMotion ? .easeInOut(duration: 0.2) : .spring(duration: 0.18, bounce: 0), value: isPressed)
    }
}

extension View {
    func pressScale(_ isPressed: Bool) -> some View {
        modifier(PressScale(isPressed: isPressed))
    }
}

extension TimeInterval {
    var clockText: String {
        let duration = Duration.seconds(self)
        return self >= 3_600
            ? duration.formatted(.time(pattern: .hourMinuteSecond))
            : duration.formatted(.time(pattern: .minuteSecond))
    }

    var lengthText: String {
        Duration.seconds(self).formatted(.units(allowed: [.hours, .minutes, .seconds], width: .abbreviated, maximumUnitCount: 2))
    }
}
