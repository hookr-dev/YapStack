import Foundation

/// Folds a UI-rate level stream into a few coarse bars, for a surface with an update budget such
/// as a Live Activity. Each bar is the loudest level over one window, quantized to `steps`, so a
/// syllable inside the window still shows and silence repeats the same bars, which needs no update.
public struct CoarseLevels: Sendable, Equatable {
    public static let barCount = 24
    public static let steps: UInt8 = 6

    public let window: TimeInterval
    public private(set) var bars = [UInt8](repeating: 0, count: barCount)
    private var peak = 0.0
    private var windowStart: Date?

    public init(window: TimeInterval) {
        self.window = window
    }

    /// Returns the new bars when a window closes with bars that differ from the last ones.
    public mutating func feed(_ level: Double, at now: Date) -> [UInt8]? {
        let start = windowStart ?? now
        windowStart = start
        peak = max(peak, level)
        guard now.timeIntervalSince(start) >= window else { return nil }
        let previous = bars
        bars.removeFirst()
        bars.append(UInt8((min(max(peak, 0), 1) * Double(Self.steps)).rounded()))
        peak = 0
        windowStart = now
        return bars == previous ? nil : bars
    }
}
