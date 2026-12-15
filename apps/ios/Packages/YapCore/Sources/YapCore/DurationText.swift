import Foundation

public extension TimeInterval {
    /// A time in a recording or a running clock: "0:42", "48:20", or "1:02:05" from an hour.
    var clockText: String {
        let total = Self.wholeSeconds(self)
        let (h, m, s) = (total / 3_600, total / 60 % 60, total % 60)
        return h > 0 ? String(format: "%d:%02d:%02d", h, m, s) : String(format: "%d:%02d", m, s)
    }

    /// A length: "11 sec" under a minute, then whole minutes, "48 min" or "1 hr 13 min".
    var lengthText: String {
        let seconds = Self.wholeSeconds(rounded())
        if seconds < 60 { return "\(seconds) sec" }
        let minutes = seconds / 60
        if minutes < 60 { return "\(minutes) min" }
        let remainder = minutes % 60
        return remainder == 0 ? "\(minutes / 60) hr" : "\(minutes / 60) hr \(remainder) min"
    }

    /// Whole seconds, clamped: NaN, infinity and negatives read as 0, and the rest as at most a
    /// year, so the conversion never traps.
    private static func wholeSeconds(_ value: TimeInterval) -> Int {
        guard value.isFinite, value > 0 else { return 0 }
        return Int(min(value, 31_536_000))
    }
}
