import CoreGraphics
import Foundation

/// The key grid's geometry, measured against Apple's keyboard on iOS 26 (iPhone 17 Pro, 402pt):
/// 43pt keys on a 54pt row pitch, about 6pt between keys, shift and delete about 1.35 letter keys
/// wide with a wider gap to the letters, and a return key about 2.8 letter keys wide. Hosts
/// narrower than 380pt get 38pt keys on a 50pt pitch. In landscape every phone gets the same
/// short rows, so the keyboard, strip included, is as tall as Apple's: 206pt.
///
/// URL, web search and email fields put their extra keys between space and return. The return key
/// gives up width for them first, so the space bar stays wide and keeps its left edge.
///
/// Every key has a hit frame as well as its drawn frame. Hit frames tile the whole grid, so a
/// touch in the gap between two keys goes to the nearer one and no touch is dead.
public struct KeyGrid: Equatable, Sendable {
    public enum Key: Hashable, Sendable {
        case character(String)
        case shift
        case delete
        /// Switches to a layer: "123", "#+=", "ABC".
        case layer(TypingRules.Layer)
        case globe
        case space
        case `return`
    }

    public struct Slot: Equatable, Sendable {
        public let key: Key
        public let frame: CGRect
        public let hitFrame: CGRect
    }

    /// Landscape on a phone is the host's compact vertical size class.
    public enum Orientation: Sendable {
        case portrait
        case landscape
    }

    public struct Metrics: Equatable, Sendable {
        public let keyHeight: CGFloat
        public let rowPitch: CGFloat
        public let topInset: CGFloat
        public let bottomInset: CGFloat
        public let sideInset: CGFloat
        public let keyGap: CGFloat

        public static let regular = Metrics(keyHeight: 43, rowPitch: 54, topInset: 4, bottomInset: 3, sideInset: 6, keyGap: 6)
        public static let narrow = Metrics(keyHeight: 38, rowPitch: 50, topInset: 4, bottomInset: 3, sideInset: 4, keyGap: 6)
        /// Under system glass above the keyboard, Apple's bottom row sits lower than a custom
        /// keyboard's view reaches, so the last row runs to the view's bottom edge.
        public static let regularUnderGlass = Metrics(keyHeight: 43, rowPitch: 54, topInset: 4, bottomInset: 0, sideInset: 6, keyGap: 6)
        public static let narrowUnderGlass = Metrics(keyHeight: 38, rowPitch: 50, topInset: 4, bottomInset: 0, sideInset: 4, keyGap: 6)

        /// Apple's landscape rows are 32pt keys on a 40pt pitch, the first 49pt below the
        /// keyboard's top and the last 4pt above its bottom. Under a 40pt strip that leaves 166pt,
        /// so the keys are a point taller and the strip sits 6pt above them.
        public static let landscape = Metrics(keyHeight: 33, rowPitch: 41, topInset: 6, bottomInset: 4, sideInset: 6, keyGap: 6)

        /// `systemGlassAbove`: the system draws a band of keyboard glass above the input view
        /// (iOS 27, in portrait), which the keyboard's own height comes on top of.
        public static func `for`(width: CGFloat, orientation: Orientation, systemGlassAbove: Bool = false) -> Metrics {
            switch (orientation, systemGlassAbove) {
            case (.landscape, _): .landscape
            case (.portrait, false): width < 380 ? .narrow : .regular
            case (.portrait, true): width < 380 ? .narrowUnderGlass : .regularUnderGlass
            }
        }

        /// Four rows, so the grid's height never depends on the layer.
        public var height: CGFloat { topInset + rowPitch * 3 + keyHeight + bottomInset }
    }

    public let width: CGFloat
    public let metrics: Metrics
    public let slots: [Slot]

    public var height: CGFloat { metrics.height }

    public static let letterRows = ["qwertyuiop", "asdfghjkl", "zxcvbnm"].map { $0.map(String.init) }
    public static let numberRows = [
        ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
        ["-", "/", ":", ";", "(", ")", "$", "&", "@", "\""],
        [".", ",", "?", "!", "'"],
    ]
    public static let symbolRows = [
        ["[", "]", "{", "}", "#", "%", "^", "*", "+", "="],
        ["_", "\\", "|", "~", "<", ">", "€", "£", "¥", "•"],
        [".", ",", "?", "!", "'"],
    ]

    /// The letters' bottom row keys between space and return, each one letter key wide. Holding
    /// `.` offers the common domain endings (`KeyAlternates`). The other layers keep the plain row:
    /// their punctuation already holds these characters.
    public static func bottomRowExtras(for keyboard: FieldTraits.Keyboard) -> [String] {
        switch keyboard {
        case .url: [".", "/"]
        case .webSearch: ["."]
        case .email: ["@", "."]
        case .other: []
        }
    }

    /// The return key's width in letter keys: its usual width, and the narrowest it gets when the
    /// field's extra keys need the room.
    static let returnUnits: CGFloat = 2.78
    static let narrowReturnUnits: CGFloat = 1.8

    public init(
        width: CGFloat,
        layer: TypingRules.Layer,
        showsGlobe: Bool,
        orientation: Orientation = .portrait,
        keyboard: FieldTraits.Keyboard = .other,
        systemGlassAbove: Bool = false
    ) {
        self.width = width
        let metrics = Metrics.for(width: width, orientation: orientation, systemGlassAbove: systemGlassAbove)
        self.metrics = metrics
        let rows = switch layer {
        case .letters: Self.letterRows
        case .numbers: Self.numberRows
        case .symbols: Self.symbolRows
        }
        let unit = (width - metrics.sideInset * 2 - metrics.keyGap * 9) / 10
        let sideKey = (unit * 1.36).rounded()
        let wideGap = (unit * 0.42).rounded()

        var rowFrames: [[(Key, CGRect)]] = []
        func y(_ row: Int) -> CGFloat { metrics.topInset + CGFloat(row) * metrics.rowPitch }
        func rect(_ x: CGFloat, _ row: Int, _ w: CGFloat) -> CGRect {
            CGRect(x: x, y: y(row), width: w, height: metrics.keyHeight)
        }

        // Rows 1 and 2: equal keys, centred.
        for row in 0..<2 {
            let count = CGFloat(rows[row].count)
            let rowWidth = count * unit + (count - 1) * metrics.keyGap
            var x = (width - rowWidth) / 2
            rowFrames.append(rows[row].map { character in
                defer { x += unit + metrics.keyGap }
                return (.character(character), rect(x, row, unit))
            })
        }

        // Row 3: shift (or a layer key), the characters, delete.
        let third: Key = switch layer {
        case .letters: .shift
        case .numbers: .layer(.symbols)
        case .symbols: .layer(.numbers)
        }
        var row3: [(Key, CGRect)] = [(third, rect(metrics.sideInset, 2, sideKey))]
        let deleteX = width - metrics.sideInset - sideKey
        let middleStart = metrics.sideInset + sideKey + wideGap
        let middleWidth = deleteX - wideGap - middleStart
        let characters = rows[2]
        let count = CGFloat(characters.count)
        let characterWidth = layer == .letters ? unit : (middleWidth - (count - 1) * metrics.keyGap) / count
        let charactersWidth = count * characterWidth + (count - 1) * metrics.keyGap
        var x = middleStart + (middleWidth - charactersWidth) / 2
        for character in characters {
            row3.append((.character(character), rect(x, 2, characterWidth)))
            x += characterWidth + metrics.keyGap
        }
        row3.append((.delete, rect(deleteX, 2, sideKey)))
        rowFrames.append(row3)

        // Row 4: layer, globe when the system asks for one, space, the field's extras, return.
        // The extras take their room from return first, down to its narrowest, then from space.
        let extras = layer == .letters ? Self.bottomRowExtras(for: keyboard) : []
        let extraWidth = unit.rounded()
        let extrasWidth = CGFloat(extras.count) * (extraWidth + metrics.keyGap)
        let fullReturn = (unit * Self.returnUnits).rounded()
        let returnWidth = max(fullReturn - extrasWidth, (unit * Self.narrowReturnUnits).rounded())
        var row4: [(Key, CGRect)] = []
        x = metrics.sideInset
        row4.append((.layer(layer == .letters ? .numbers : .letters), rect(x, 3, sideKey)))
        x += sideKey + metrics.keyGap
        if showsGlobe {
            row4.append((.globe, rect(x, 3, sideKey)))
            x += sideKey + metrics.keyGap
        }
        let returnX = width - metrics.sideInset - returnWidth
        row4.append((.space, rect(x, 3, returnX - metrics.keyGap - extrasWidth - x)))
        x = returnX - extrasWidth
        for extra in extras {
            row4.append((.character(extra), rect(x, 3, extraWidth)))
            x += extraWidth + metrics.keyGap
        }
        row4.append((.return, rect(returnX, 3, returnWidth)))
        rowFrames.append(row4)

        slots = Self.tile(rowFrames, width: width, metrics: metrics)
    }

    /// Hit frames: each row's band reaches halfway into the gaps above and below (the outer rows
    /// to the grid's edges), and each key reaches halfway to its neighbours (the outer keys to
    /// the sides).
    private static func tile(_ rows: [[(Key, CGRect)]], width: CGFloat, metrics: Metrics) -> [Slot] {
        let halfRowGap = (metrics.rowPitch - metrics.keyHeight) / 2
        var slots: [Slot] = []
        for (index, row) in rows.enumerated() {
            guard let first = row.first?.1 else { continue }
            let top = index == 0 ? 0 : first.minY - halfRowGap
            let bottom = index == rows.count - 1 ? metrics.height : first.maxY + halfRowGap
            for (position, (key, frame)) in row.enumerated() {
                let left = position == 0 ? 0 : (row[position - 1].1.maxX + frame.minX) / 2
                let right = position == row.count - 1 ? width : (frame.maxX + row[position + 1].1.minX) / 2
                slots.append(Slot(key: key, frame: frame, hitFrame: CGRect(x: left, y: top, width: right - left, height: bottom - top)))
            }
        }
        return slots
    }

    /// The key under a touch. A point outside the grid goes to the nearest key, so a touch that
    /// starts on the edge still types.
    public func slot(at point: CGPoint) -> Slot? {
        if let hit = slots.first(where: { $0.hitFrame.contains(point) }) { return hit }
        return slots.min { distance($0.hitFrame, point) < distance($1.hitFrame, point) }
    }

    public func slot(for key: Key) -> Slot? {
        slots.first { $0.key == key }
    }

    private func distance(_ rect: CGRect, _ point: CGPoint) -> CGFloat {
        let dx = max(rect.minX - point.x, 0, point.x - rect.maxX)
        let dy = max(rect.minY - point.y, 0, point.y - rect.maxY)
        return dx * dx + dy * dy
    }
}
