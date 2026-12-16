import CoreGraphics

/// Where a key's long-press options sit: a row of cells above the key, with the key's own option
/// in the cell over the key. The row opens rightward, or leftward when that would leave the
/// keyboard, as Apple's does, so the option under the finger at the press is always the key's own.
public struct AlternatesLayout: Equatable, Sendable {
    public static let height: CGFloat = 46
    /// Padding between the row's edge and its cells.
    public static let inset: CGFloat = 4
    static let edgeMargin: CGFloat = 2

    public let frame: CGRect
    public let cellWidth: CGFloat
    /// The options run right to left, so the first sits at the right end.
    public let opensLeftward: Bool
    public let count: Int

    public init(options: [String], key: CGRect, width: CGFloat) {
        // Single characters get Apple's 34pt cells; endings such as `.org` need room for four.
        let cellWidth: CGFloat = options.contains { $0.count > 1 } ? 52 : 34
        let rowWidth = CGFloat(options.count) * cellWidth + 2 * Self.inset
        let rightward = key.midX - cellWidth / 2 - Self.inset
        let opensLeftward = rightward + rowWidth > width - Self.edgeMargin
        var x = opensLeftward ? key.midX + cellWidth / 2 + Self.inset - rowWidth : rightward
        x = min(max(x, Self.edgeMargin), width - rowWidth - Self.edgeMargin)
        self.cellWidth = cellWidth
        self.opensLeftward = opensLeftward
        self.count = options.count
        frame = CGRect(x: x, y: max(key.minY - Self.height - 2, 0), width: rowWidth, height: Self.height)
    }

    /// The option whose cell is under `x`, clamped to the row's ends.
    public func option(atX x: CGFloat) -> Int {
        let cell = min(max(Int(((x - frame.minX - Self.inset) / cellWidth).rounded(.down)), 0), count - 1)
        return opensLeftward ? count - 1 - cell : cell
    }

    /// The option a finger at `x` selects when the row opened with it at `anchorX`. The finger
    /// starts on the key's own option even where the row had to shift to fit, and each cell's
    /// width of travel moves one option.
    public func option(atX x: CGFloat, anchoredAt anchorX: CGFloat) -> Int {
        option(atX: x - anchorX + cellMidX(of: 0))
    }

    public func cellMidX(of option: Int) -> CGFloat {
        let cell = opensLeftward ? count - 1 - option : option
        return frame.minX + Self.inset + (CGFloat(cell) + 0.5) * cellWidth
    }

    /// The options' indices in the order the row draws them, left to right.
    public var drawOrder: [Int] {
        opensLeftward ? Array((0..<count).reversed()) : Array(0..<count)
    }
}
