import CoreGraphics
import Foundation

/// The key grid's geometry, measured against Apple's keyboard on the iOS 27.2 simulator on the
/// iPhone SE (375pt), 17 Pro (402pt) and 17 Pro Max (440pt), portrait and landscape. Widths are in
/// letter-key pitches, a letter key plus the gap after it, so each row is ten pitches wide.
///
/// The bottom row follows the field: URL fields swap the space bar for `.`, `/` and `.com`, email
/// fields shrink it for `@` and `.`, and web search fields put a `.` before a narrower return key.
/// Apple's emoji key has no counterpart here, so its room goes to the space bar, or to the URL
/// row's three keys.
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

        /// `systemGlassAbove`: the system draws a band of keyboard glass above the input view
        /// (iOS 27, in portrait), which the keyboard's own height comes on top of.
        public static func `for`(width: CGFloat, orientation: Orientation, systemGlassAbove: Bool = false) -> Metrics {
            switch orientation {
            case .portrait: portrait(width: width, underGlass: systemGlassAbove)
            case .landscape: width < 700 ? .landscapeFullWidth : .landscapeInset
            }
        }

        /// Apple's portrait rows: 42pt keys on a 54pt pitch at 375pt, 43 on 54 at 402pt, 45 on 56
        /// at 440pt. Under the glass the first row starts 3pt below the strip, 52pt below the
        /// glass's top edge as Apple's does, and the last row ends where Apple's does: 4pt above
        /// the view's bottom on the SE and 7pt on the Pro Max. On the 17 Pro Apple's last row ends
        /// 4pt below the lowest point a keyboard view reaches, so ours ends at the bottom edge.
        static func portrait(width: CGFloat, underGlass: Bool) -> Metrics {
            let (keyHeight, rowPitch, lastRowGap): (CGFloat, CGFloat, CGFloat) =
                width < 390 ? (42, 54, 4) : width < 430 ? (43, 54, 0) : (45, 56, 7)
            return Metrics(
                keyHeight: keyHeight, rowPitch: rowPitch,
                topInset: underGlass ? 3 : 4, bottomInset: underGlass ? lastRowGap : 3,
                sideInset: 6.5, keyGap: 6
            )
        }

        /// Apple's landscape rows are 32pt keys on a 40pt pitch, the first 50pt below the glass's
        /// top. A Home button phone's keyboard spans the screen and Apple keeps its keys to the
        /// middle 522pt. A Face ID phone's is about 724pt wide, above the home indicator, and its
        /// keys run 13px from the edges.
        public static let landscapeFullWidth = Metrics(keyHeight: 32, rowPitch: 40, topInset: 10, bottomInset: 4, sideInset: 72.5, keyGap: 7)
        public static let landscapeInset = Metrics(keyHeight: 32, rowPitch: 40, topInset: 10, bottomInset: 2, sideInset: 13.0 / 3, keyGap: 20.0 / 3)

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

    /// Apple's bottom row for a field, in pitches: the layer and globe keys, the middle keys, then
    /// return. Middle keys without a width share what the row has left. Only the letters get the
    /// field's keys: the other layers' punctuation already holds them.
    struct BottomRow {
        let sideKey: CGFloat
        let middle: [(key: Key, pitches: CGFloat?)]
        let returnKey: CGFloat

        init(keyboard: FieldTraits.Keyboard, orientation: Orientation) {
            let portrait = orientation == .portrait
            sideKey = portrait ? 1.25 : 1
            returnKey = keyboard == .webSearch ? (portrait ? 1.75 : 1.4) : (portrait ? 2.5 : 2)
            middle = switch keyboard {
            case .other: [(.space, nil)]
            case .url: [(.character("."), nil), (.character("/"), nil), (.character(".com"), nil)]
            case .email: [(.space, nil), (.character("@"), portrait ? 1.25 : 1), (.character("."), portrait ? 1.25 : 1)]
            case .webSearch: [(.space, nil), (.character("."), portrait ? 1 : 0.8)]
            }
        }
    }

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
        func span(_ pitches: CGFloat) -> CGFloat { pitches * (unit + metrics.keyGap) - metrics.keyGap }
        let sideKey = span(1.3)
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

        // Row 4: layer, globe when the system asks for one, the field's middle keys, return.
        let bottom = BottomRow(keyboard: layer == .letters ? keyboard : .other, orientation: orientation)
        var keys: [(key: Key, pitches: CGFloat?)] = [(.layer(layer == .letters ? .numbers : .letters), bottom.sideKey)]
        if showsGlobe { keys.append((.globe, bottom.sideKey)) }
        keys += bottom.middle
        keys.append((.return, bottom.returnKey))
        let shared = (10 - keys.compactMap(\.pitches).reduce(0, +)) / CGFloat(keys.filter { $0.pitches == nil }.count)
        var row4: [(Key, CGRect)] = []
        x = metrics.sideInset
        for (key, pitches) in keys {
            let keyWidth = span(pitches ?? shared)
            row4.append((key, rect(x, 3, keyWidth)))
            x += keyWidth + metrics.keyGap
        }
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
