import SwiftUI

/// Colours come from Colors.xcassets, generated from the desktop tokens by scripts/generate_colors.py.
/// Capture (amber) marks a recording in progress and nothing else. Failure (red) marks errors only.
extension ShapeStyle where Self == Color {
    static var paper: Color { Color("Paper") }
    static var surface: Color { Color("Surface") }
    static var ink: Color { Color("Ink") }
    static var inkMuted: Color { Color("InkMuted") }
    static var onInk: Color { Color("OnInk") }
    static var hairline: Color { Color("Hairline") }
    static var capture: Color { Color("Capture") }
    static var failure: Color { Color("Failure") }
}

extension Animation {
    /// The one state-change duration, shared with the desktop.
    static let stateChange = Animation.easeOut(duration: 0.2)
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
