import CoreGraphics
import Foundation

/// The key grid's geometry, measured against Apple's keyboard on the iOS 27.2 simulator on the
/// iPhone SE (375pt), 17 Pro (402pt) and 17 Pro Max (440pt), portrait and landscape. Widths are in
/// letter-key pitches, a letter key plus the gap after it, so each row is ten pitches wide.
///
/// The bottom row follows the field: URL fields swap the space bar for `.`, `/` and `.com`, email
/// fields shrink it for `@` and `.`, and web search fields put a `.` before a narrower return key.
/// Apple's emoji key sits after the layer key in text and web search fields, and opens the emoji
/// panel; beside the globe it takes the place and width of Apple's dictation key. Elsewhere its
/// room goes to the space bar, or to the URL row's three keys.
/// Number and decimal fields get Apple's digit pad instead of the rows.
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
        /// Opens the emoji panel.
        case emoji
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

    /// What the phone itself decides about the rows, read from its screen rather than from the
    /// keyboard's width.
    public struct Phone: Equatable, Sendable {
        /// Face ID phones draw the system's globe and dictation row under the keyboard. Home
        /// button phones don't, so their keyboard reaches the screen's bottom edge.
        public let systemRowBelow: Bool
        /// Apple sizes its rows in the screen's native pixels: where the panel's native scale is
        /// below the rendering scale (2.88 against 3 on the iPhone mini), its rows are taller in
        /// points by that ratio.
        public let rowScale: CGFloat

        public init(systemRowBelow: Bool, rowScale: CGFloat = 1) {
            self.systemRowBelow = systemRowBelow
            self.rowScale = rowScale
        }

        /// Home button iPhones have 16:9 screens; every Face ID iPhone's is taller than 2:1.
        public init(screenSize: CGSize, scale: CGFloat, nativeScale: CGFloat) {
            let long = max(screenSize.width, screenSize.height), short = min(screenSize.width, screenSize.height)
            self.init(systemRowBelow: long > short * 2, rowScale: nativeScale > 0 ? max(1, scale / nativeScale) : 1)
        }

        public static let faceID = Phone(systemRowBelow: true)
        public static let homeButton = Phone(systemRowBelow: false)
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
        public static func `for`(
            width: CGFloat, orientation: Orientation, systemGlassAbove: Bool = false, phone: Phone = .faceID,
            keyboard: FieldTraits.Keyboard = .other, stripAbove: Bool = true
        ) -> Metrics {
            let letters = switch (orientation, phone.systemRowBelow) {
            case (.portrait, false): homeButtonPortrait(underGlass: systemGlassAbove)
            case (.portrait, true): faceIDPortrait(width: width, underGlass: systemGlassAbove, rowScale: phone.rowScale)
            case (.landscape, false): Metrics.landscapeFullWidth
            case (.landscape, true): faceIDLandscape(rowScale: phone.rowScale)
            }
            return keyboard.isDigitPad ? letters.digitPad(width: width, orientation: orientation, phone: phone, underGlass: systemGlassAbove, stripAbove: stripAbove) : letters
        }

        /// How far below the glass's top edge Apple's digit pad starts its first row on iOS 27, in
        /// portrait, on every phone measured. A pad has no strip, so ours starts there too.
        public static let digitPadGlassToFirstRow: CGFloat = 25

        /// Apple's digit pad keys are taller than its letters on the same pitch: 48pt on 54 in
        /// portrait (50 on 56 from 408pt wide), 34pt on 40 in landscape, on every phone measured.
        /// Under the system's band, without a strip, the first row starts
        /// `digitPadGlassToFirstRow` below the glass's top edge. Under a strip (`stripAbove`), in
        /// landscape, and before iOS 27 the pad keeps the letters' top inset. It always keeps their
        /// bottom inset, so its last row ends where theirs does.
        func digitPad(width: CGFloat, orientation: Orientation, phone: Phone, underGlass: Bool, stripAbove: Bool) -> Metrics {
            let keyHeight: CGFloat = switch orientation {
            case .portrait: (phone.systemRowBelow && width >= 408 ? 50 : 48) * phone.rowScale
            case .landscape: 34 * phone.rowScale
            }
            let top = orientation == .portrait && underGlass && !stripAbove
                ? Self.digitPadGlassToFirstRow - Self.systemBand
                : topInset
            return Metrics(
                keyHeight: keyHeight, rowPitch: rowPitch, topInset: top, bottomInset: bottomInset,
                sideInset: sideInset, keyGap: 6
            )
        }

        /// The band of keyboard glass iOS 27 draws above a keyboard in portrait, measured on the
        /// simulator and on an iPhone 18 Pro.
        public static let systemBand: CGFloat = 17

        /// Apple's portrait rows on a Home button phone: 42pt keys on a 54pt pitch, the last row
        /// 4pt above the screen's bottom edge.
        static func homeButtonPortrait(underGlass: Bool) -> Metrics {
            Metrics(keyHeight: 42, rowPitch: 54, topInset: underGlass ? 3 : 4, bottomInset: underGlass ? 4 : 3, sideInset: 6.5, keyGap: 6)
        }

        /// Apple's portrait rows on Face ID phones, by the narrowest width each applies from:
        /// key height, row pitch, and how far Apple's last key ends below the bottom edge of a
        /// keyboard view (negative when it ends above it).
        static let faceIDPortraitRows: [(minWidth: CGFloat, keyHeight: CGFloat, rowPitch: CGFloat, lastRowOverhang: CGFloat)] = [
            (0, 43, 54, 4),
            // Measured: 402pt (17 Pro) is the widest on 54pt rows, 414pt (iPhone 11) the narrowest on 56.
            (408, 45, 56, -7),
        ]

        /// Under the glass the grid's first row starts 3pt below its top; the keyboard adds the
        /// rest of the strip's equal bottom margin above the grid. Where Apple's last row ends
        /// lower than a keyboard view reaches, ours ends at the view's bottom edge.
        static func faceIDPortrait(width: CGFloat, underGlass: Bool, rowScale: CGFloat) -> Metrics {
            let rows = faceIDPortraitRows.last { width >= $0.minWidth }!
            return Metrics(
                keyHeight: rows.keyHeight * rowScale, rowPitch: rows.rowPitch * rowScale,
                topInset: underGlass ? 3 : 4, bottomInset: underGlass ? max(-rows.lastRowOverhang, 0) : 3,
                sideInset: 6.5, keyGap: 6
            )
        }

        /// Apple's landscape rows are 32pt keys on a 40pt pitch, the first 50pt below the glass's
        /// top. A Home button phone's keyboard spans the screen and Apple keeps its keys to the
        /// middle 522pt. A Face ID phone's sits between the sensor housing's margins, above the
        /// home indicator, and its keys run 13px from its edges.
        public static let landscapeFullWidth = Metrics(keyHeight: 32, rowPitch: 40, topInset: 10, bottomInset: 4, sideInset: 72.5, keyGap: 7)
        static func faceIDLandscape(rowScale: CGFloat) -> Metrics {
            Metrics(keyHeight: 32 * rowScale, rowPitch: 40 * rowScale, topInset: 10, bottomInset: 2, sideInset: 13.0 / 3, keyGap: 20.0 / 3)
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

    /// Apple's bottom row for a field, in pitches: the layer and globe keys, the middle keys, then
    /// return. Middle keys without a width share what the row has left. Only the letters get the
    /// field's keys: the other layers' punctuation already holds them.
    struct BottomRow {
        let sideKey: CGFloat
        /// Beside the globe, on a Home button phone, Apple's row has its dictation key there instead,
        /// and the emoji key takes that key's narrower width.
        let besideGlobe: CGFloat
        let middle: [(key: Key, pitches: CGFloat?)]
        let returnKey: CGFloat

        init(keyboard: FieldTraits.Keyboard, orientation: Orientation) {
            let portrait = orientation == .portrait
            sideKey = portrait ? 1.25 : 1
            besideGlobe = portrait ? 1 : 0.8
            returnKey = keyboard == .webSearch ? (portrait ? 1.75 : 1.4) : (portrait ? 2.5 : 2)
            middle = switch keyboard {
            case .other, .numberPad, .decimalPad: [(.space, nil)]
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
        systemGlassAbove: Bool = false,
        phone: Phone = .faceID,
        decimalSeparator: String = ".",
        stripAbove: Bool = true,
        showsEmoji: Bool = false
    ) {
        self.width = width
        let metrics = Metrics.for(
            width: width, orientation: orientation, systemGlassAbove: systemGlassAbove, phone: phone, keyboard: keyboard,
            stripAbove: stripAbove
        )
        self.metrics = metrics
        if keyboard.isDigitPad {
            slots = Self.digitPad(
                width: width, metrics: metrics, orientation: orientation, phone: phone,
                corner: keyboard == .decimalPad ? .character(decimalSeparator) : showsGlobe ? .globe : nil
            )
            return
        }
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
        if showsEmoji { keys.append((.emoji, showsGlobe ? bottom.besideGlobe : bottom.sideKey)) }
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

    /// Apple's digit pad: three columns of 1 to 9, then the corner key, 0 and delete. The corner
    /// holds the decimal separator on a decimal pad and is blank on a number pad, where ours puts
    /// the globe when the system asks for one. Each key's hit frame is its whole cell, and a blank
    /// cell types nothing.
    ///
    /// Columns are `(width - leading - trailing + gap) / 3` wide, each key a gap narrower, as
    /// measured: in portrait 14px from the left edge (9px on a Home button phone) and 6pt from the
    /// right; in landscape on a Face ID phone 150pt in from each side of the keyboard view; in
    /// landscape on a Home button phone from the left edge to 6pt from the right.
    private static func digitPad(width: CGFloat, metrics: Metrics, orientation: Orientation, phone: Phone, corner: Key?) -> [Slot] {
        let (leading, trailing): (CGFloat, CGFloat) = switch (orientation, phone.systemRowBelow) {
        case (.portrait, true): (14.0 / 3, 6)
        case (.portrait, false): (4.5, 6)
        case (.landscape, true): (150, 150)
        case (.landscape, false): (0, 6)
        }
        let pitch = (width - leading - trailing + metrics.keyGap) / 3
        let rows: [[Key?]] = [
            ["1", "2", "3"].map { .character($0) },
            ["4", "5", "6"].map { .character($0) },
            ["7", "8", "9"].map { .character($0) },
            [corner, .character("0"), .delete],
        ]
        let halfRowGap = (metrics.rowPitch - metrics.keyHeight) / 2
        var slots: [Slot] = []
        for (row, keys) in rows.enumerated() {
            let y = metrics.topInset + CGFloat(row) * metrics.rowPitch
            let top = row == 0 ? 0 : y - halfRowGap
            let bottom = row == rows.count - 1 ? metrics.height : y + metrics.keyHeight + halfRowGap
            for (column, key) in keys.enumerated() {
                guard let key else { continue }
                let x = leading + CGFloat(column) * pitch
                let left = column == 0 ? 0 : x - metrics.keyGap / 2
                let right = column == keys.count - 1 ? width : x + pitch - metrics.keyGap / 2
                slots.append(Slot(
                    key: key,
                    frame: CGRect(x: x, y: y, width: pitch - metrics.keyGap, height: metrics.keyHeight),
                    hitFrame: CGRect(x: left, y: top, width: right - left, height: bottom - top)
                ))
            }
        }
        return slots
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
    /// starts on the edge still types; a blank cell inside it, as on a number pad, types nothing.
    public func slot(at point: CGPoint) -> Slot? {
        if let hit = slots.first(where: { $0.hitFrame.contains(point) }) { return hit }
        guard !CGRect(x: 0, y: 0, width: width, height: height).contains(point) else { return nil }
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
