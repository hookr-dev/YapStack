#if canImport(UIKit)
import SwiftUI
import UIKit
import YapCore

/// The key area: Apple's layout drawn in SwiftUI, with a UIKit touch surface on top so several
/// fingers can type at once and every point of the grid belongs to a key.
struct KeyGridView: View {
    let state: KeyboardState

    var body: some View {
        let grid = state.grid
        ZStack(alignment: .topLeading) {
            ForEach(grid.slots, id: \.key) { slot in
                KeyCap(slot: slot, state: state)
                    .frame(width: slot.frame.width, height: slot.frame.height)
                    .offset(x: slot.frame.minX, y: slot.frame.minY)
            }
            KeyTouchSurface(grid: grid, state: state)
                .frame(width: grid.width, height: grid.height)
                .accessibilityHidden(true)
        }
        .frame(width: grid.width, height: grid.height, alignment: .topLeading)
        .opacity(state.press.isTrackpad ? 0.35 : 1)
        .accessibilityElement(children: .contain)
    }
}

/// One key: its fill, glyph and pressed state. Letters don't darken when pressed; the balloon
/// shows instead, as on Apple's keyboard.
private struct KeyCap: View {
    let slot: KeyGrid.Slot
    let state: KeyboardState

    var body: some View {
        let isDown = state.press.down.contains(slot.key)
        let showsBalloon = state.press.balloon == slot.key || state.press.alternates?.key == slot.key
        RoundedRectangle(cornerRadius: 8.5, style: .continuous)
            .fill(fill(isDown: isDown))
            .overlay { glyph.opacity(showsBalloon ? 0 : 1) }
            .accessibilityElement()
            .accessibilityLabel(accessibilityLabel)
            .accessibilityAddTraits(.isKeyboardKey)
            .accessibilityAction { activate() }
    }

    /// Every key is a letter-key face, as on Apple's iOS 26 keyboard; a pressed function key darkens.
    private func fill(isDown: Bool) -> Color {
        if case .character = slot.key { return KeyboardPalette.letterKey }
        return isDown ? KeyboardPalette.pressedLetterKey : KeyboardPalette.letterKey
    }

    @ViewBuilder private var glyph: some View {
        switch slot.key {
        case let .character(character):
            Text(state.displayed(character))
                .font(.system(size: character.count > 1 ? 18 : state.layer == .letters ? 25 : 23, weight: .regular))
                .offset(y: state.layer == .letters && !state.isUppercase ? -1.5 : 0)
        case .shift:
            Image(systemName: shiftSymbol).font(.system(size: 19, weight: .medium))
        case .delete:
            Image(systemName: "delete.left").font(.system(size: 19, weight: .regular))
        case let .layer(target):
            Text(Self.layerTitle(target, from: state.layer)).font(.system(size: 17))
        case .globe:
            Image(systemName: "globe").font(.system(size: 19))
        case .space:
            // Blank, as Apple's is.
            Color.clear
        case .return:
            if let title = state.returnKeyTitle {
                Text(title).font(.system(size: 16))
            } else {
                Image(systemName: "return").font(.system(size: 19))
            }
        }
    }

    private var shiftSymbol: String {
        switch state.shift.state {
        case .off: "shift"
        case .once: "shift.fill"
        case .locked: "capslock.fill"
        }
    }

    static func layerTitle(_ target: TypingRules.Layer, from layer: TypingRules.Layer) -> String {
        switch target {
        case .letters: "ABC"
        case .numbers: "123"
        case .symbols: "#+="
        }
    }

    private var accessibilityLabel: String {
        switch slot.key {
        case let .character(character): state.displayed(character)
        case .shift: state.shift.state == .locked ? "Caps lock" : "Shift"
        case .delete: "Delete"
        case let .layer(target): target == .letters ? "Letters" : target == .numbers ? "Numbers" : "Symbols"
        case .globe: "Next keyboard"
        case .space: "Space"
        case .return: state.returnKeyTitle ?? "Return"
        }
    }

    private func activate() {
        switch slot.key {
        case .delete: state.onDelete(.character)
        default: state.onKey(slot.key, nil)
        }
    }
}

/// Draws over the whole keyboard (strip included) so the top row's balloon has room to rise
/// into the strip: a keyboard extension can't draw above its own frame.
struct KeyPopover: View {
    let state: KeyboardState
    /// The key area's top in the keyboard's coordinates.
    let gridTop: CGFloat

    var body: some View {
        let grid = state.grid
        ZStack(alignment: .topLeading) {
            if let alternates = state.press.alternates, let slot = grid.slot(for: alternates.key) {
                AlternatesStrip(alternates: alternates, key: slot.frame.offsetBy(dx: 0, dy: gridTop), width: state.width)
            } else if let key = state.press.balloon, case let .character(character) = key, let slot = grid.slot(for: key) {
                Balloon(text: state.displayed(character), key: slot.frame.offsetBy(dx: 0, dy: gridTop), width: state.width)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// Apple's key pop: a wider bubble above the key, joined to it by a neck.
private struct Balloon: View {
    let text: String
    let key: CGRect
    let width: CGFloat

    var body: some View {
        let shape = BalloonShape(key: key, width: width)
        let bubble = shape.bubble
        ZStack(alignment: .topLeading) {
            shape
                .fill(KeyboardPalette.letterKey)
                .shadow(color: KeyboardPalette.keyShadow.opacity(0.6), radius: 1.5, x: 0, y: 1)
            Text(text)
                .font(.system(size: 34, weight: .regular))
                .foregroundStyle(KeyboardPalette.glyph)
                .frame(width: bubble.width, height: bubble.height)
                .offset(x: bubble.minX, y: bubble.minY)
        }
    }
}

struct BalloonShape: Shape {
    let key: CGRect
    let width: CGFloat

    /// The bubble: 1.5 keys wide, rising as far as the keyboard's top edge allows.
    var bubble: CGRect {
        let bubbleWidth = max(key.width * 1.5, key.width + 18)
        let height = min(52, key.minY - 2)
        var x = key.midX - bubbleWidth / 2
        x = min(max(x, 1), width - bubbleWidth - 1)
        return CGRect(x: x, y: key.minY - height, width: bubbleWidth, height: height + 4)
    }

    func path(in _: CGRect) -> Path {
        let bubble = bubble
        let keyRadius: CGFloat = 8.5
        let radius: CGFloat = 11
        let neck = key.minY + 12
        var path = Path()
        path.move(to: CGPoint(x: bubble.minX + radius, y: bubble.minY))
        path.addArc(tangent1End: CGPoint(x: bubble.maxX, y: bubble.minY), tangent2End: CGPoint(x: bubble.maxX, y: bubble.maxY), radius: radius)
        path.addLine(to: CGPoint(x: bubble.maxX, y: bubble.maxY - 4))
        path.addCurve(
            to: CGPoint(x: key.maxX, y: neck),
            control1: CGPoint(x: bubble.maxX, y: bubble.maxY + 4),
            control2: CGPoint(x: key.maxX, y: neck - 6)
        )
        path.addArc(tangent1End: CGPoint(x: key.maxX, y: key.maxY), tangent2End: CGPoint(x: key.minX, y: key.maxY), radius: keyRadius)
        path.addArc(tangent1End: CGPoint(x: key.minX, y: key.maxY), tangent2End: CGPoint(x: key.minX, y: neck), radius: keyRadius)
        path.addLine(to: CGPoint(x: key.minX, y: neck))
        path.addCurve(
            to: CGPoint(x: bubble.minX, y: bubble.maxY - 4),
            control1: CGPoint(x: key.minX, y: neck - 6),
            control2: CGPoint(x: bubble.minX, y: bubble.maxY + 4)
        )
        path.addArc(tangent1End: CGPoint(x: bubble.minX, y: bubble.minY), tangent2End: CGPoint(x: bubble.maxX, y: bubble.minY), radius: radius)
        path.closeSubpath()
        return path
    }
}

/// The long-press row of accents above a key; the selected one is inverted, never coloured.
private struct AlternatesStrip: View {
    let alternates: KeyPress.Alternates
    let key: CGRect
    let width: CGFloat

    static let height: CGFloat = 46

    /// Single characters get Apple's 34pt cells; endings such as `.org` need room for four.
    static func cellWidth(_ options: [String]) -> CGFloat {
        options.contains { $0.count > 1 } ? 52 : 34
    }

    var body: some View {
        let frame = Self.frame(options: alternates.options, key: key, width: width)
        let cellWidth = Self.cellWidth(alternates.options)
        HStack(spacing: 0) {
            ForEach(Array(alternates.options.enumerated()), id: \.offset) { index, option in
                Text(option)
                    .font(.system(size: cellWidth > 34 ? 19 : 24))
                    .foregroundStyle(index == alternates.selected ? KeyboardPalette.onInk : KeyboardPalette.glyph)
                    .frame(width: cellWidth, height: Self.height - 8)
                    .background(index == alternates.selected ? KeyboardPalette.ink : .clear, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            }
        }
        .padding(4)
        .background(KeyboardPalette.letterKey, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
        .shadow(color: KeyboardPalette.keyShadow.opacity(0.6), radius: 1.5, x: 0, y: 1)
        .offset(x: frame.minX, y: frame.minY)
    }

    /// Above the key, starting at its left edge and moving left when it would leave the keyboard.
    static func frame(options: [String], key: CGRect, width: CGFloat) -> CGRect {
        let cellWidth = cellWidth(options)
        let stripWidth = CGFloat(options.count) * cellWidth + 8
        var x = key.midX - cellWidth / 2 - 4
        x = min(max(x, 2), width - stripWidth - 2)
        let y = max(key.minY - height - 2, 0)
        return CGRect(x: x, y: y, width: stripWidth, height: height)
    }
}

// MARK: Touches

/// A UIKit view over the keys. Each finger keeps its own key; a new finger commits the keys
/// already down (rollover, so fast two-thumb typing never drops a letter). Letters commit on
/// release, so a finger can slide to the right key; delete, shift and the layer keys act on touch
/// down, as Apple's do.
private struct KeyTouchSurface: UIViewRepresentable {
    let grid: KeyGrid
    let state: KeyboardState

    func makeUIView(context: Context) -> KeyTouchView {
        let view = KeyTouchView()
        view.state = state
        view.grid = grid
        return view
    }

    func updateUIView(_ view: KeyTouchView, context: Context) {
        view.grid = grid
        view.state = state
    }
}

final class KeyTouchView: UIView {
    weak var state: KeyboardState?
    var grid: KeyGrid?

    private struct Tracked {
        var key: KeyGrid.Key
        var start: CGPoint
        var longPress: Timer?
        var trackpadX: CGFloat?
    }

    private var touches: [ObjectIdentifier: Tracked] = [:]
    private var deleteRepeat: Timer?
    private var deleteStep = 0
    private let haptics = UIImpactFeedbackGenerator(style: .light)

    static let alternatesDelay: TimeInterval = 0.4
    static let trackpadDelay: TimeInterval = 0.5
    /// Points of drag per character the cursor moves.
    static let trackpadStep: CGFloat = 9

    override init(frame: CGRect) {
        super.init(frame: frame)
        isMultipleTouchEnabled = true
        // Not clear: fully clear pixels receive no touches.
        backgroundColor = UIColor(white: 0, alpha: 0.001)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil { endAll(commit: false) } else { haptics.prepare() }
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let grid, let state else { return }
        for touch in touches {
            guard let slot = grid.slot(at: touch.location(in: self)) else { continue }
            // Rollover: a new finger commits the letters already down.
            for (id, tracked) in self.touches where Self.commitsOnRelease(tracked.key) && tracked.trackpadX == nil
                && state.press.alternates?.key != tracked.key {
                commit(tracked)
                self.touches[id] = nil
            }
            haptics.impactOccurred()
            haptics.prepare()
            UIDevice.current.playInputClick()
            var tracked = Tracked(key: slot.key, start: touch.location(in: self))
            switch slot.key {
            case .delete:
                startDeleteRepeat()
            case .shift, .layer:
                state.onKey(slot.key, nil)
            case .globe:
                state.inputModeController?.handleInputModeList(from: self, with: event ?? UIEvent())
            case let .character(character):
                state.press.balloon = slot.key
                if KeyAlternates.alternates(for: state.displayed(character)) != nil {
                    tracked.longPress = timer(after: Self.alternatesDelay) { [weak self] in self?.showAlternates(for: touch) }
                }
            case .space:
                tracked.longPress = timer(after: Self.trackpadDelay) { [weak self] in self?.startTrackpad(for: touch) }
            case .return:
                break
            }
            state.press.down.insert(slot.key)
            self.touches[ObjectIdentifier(touch)] = tracked
        }
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let grid, let state else { return }
        for touch in touches {
            let id = ObjectIdentifier(touch)
            guard var tracked = self.touches[id] else { continue }
            let point = touch.location(in: self)
            if tracked.key == .globe {
                state.inputModeController?.handleInputModeList(from: self, with: event ?? UIEvent())
            } else if var alternates = state.press.alternates, alternates.key == tracked.key, let slot = grid.slot(for: tracked.key) {
                let frame = AlternatesStrip.frame(options: alternates.options, key: slot.frame, width: grid.width)
                let index = Int((point.x - frame.minX - 4) / AlternatesStrip.cellWidth(alternates.options))
                alternates.selected = min(max(index, 0), alternates.options.count - 1)
                state.press.alternates = alternates
            } else if let anchor = tracked.trackpadX {
                let steps = Int((point.x - anchor) / Self.trackpadStep)
                if steps != 0 {
                    state.onMoveCursor(steps)
                    tracked.trackpadX = anchor + CGFloat(steps) * Self.trackpadStep
                    self.touches[id] = tracked
                }
            } else if case .character = tracked.key, let slot = grid.slot(at: point), slot.key != tracked.key, case .character = slot.key {
                // Sliding to a neighbouring letter retargets the press.
                tracked.longPress?.invalidate()
                state.press.down.remove(tracked.key)
                state.press.down.insert(slot.key)
                state.press.balloon = slot.key
                tracked.key = slot.key
                self.touches[id] = tracked
            } else if tracked.key == .space, tracked.longPress != nil, abs(point.x - tracked.start.x) > 16 {
                // A quick drag along space starts the trackpad without waiting.
                tracked.longPress?.invalidate()
                tracked.longPress = nil
                self.touches[id] = tracked
                startTrackpad(for: touch)
            }
        }
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        for touch in touches {
            guard let tracked = self.touches.removeValue(forKey: ObjectIdentifier(touch)) else { continue }
            if tracked.key == .globe {
                state?.inputModeController?.handleInputModeList(from: self, with: event ?? UIEvent())
            }
            finish(tracked, commit: true)
        }
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        for touch in touches {
            guard let tracked = self.touches.removeValue(forKey: ObjectIdentifier(touch)) else { continue }
            finish(tracked, commit: false)
        }
    }

    private static func commitsOnRelease(_ key: KeyGrid.Key) -> Bool {
        switch key {
        case .character, .space, .return: true
        default: false
        }
    }

    private func finish(_ tracked: Tracked, commit shouldCommit: Bool) {
        tracked.longPress?.invalidate()
        guard let state else { return }
        if shouldCommit {
            if let alternates = state.press.alternates, alternates.key == tracked.key {
                state.onKey(tracked.key, alternates.options[alternates.selected])
            } else if tracked.trackpadX == nil {
                commit(tracked)
            }
        }
        if tracked.key == .delete { stopDeleteRepeat() }
        if state.press.alternates?.key == tracked.key { state.press.alternates = nil }
        if tracked.trackpadX != nil {
            state.press.isTrackpad = false
            state.onTrackpadEnd()
        }
        state.press.down.remove(tracked.key)
        if state.press.balloon == tracked.key { state.press.balloon = nil }
    }

    private func commit(_ tracked: Tracked) {
        guard let state else { return }
        tracked.longPress?.invalidate()
        switch tracked.key {
        case .character, .space, .return: state.onKey(tracked.key, nil)
        default: break
        }
        if state.press.balloon == tracked.key { state.press.balloon = nil }
        state.press.down.remove(tracked.key)
    }

    private func endAll(commit: Bool) {
        for tracked in touches.values { finish(tracked, commit: commit) }
        touches = [:]
        stopDeleteRepeat()
    }

    private func showAlternates(for touch: UITouch) {
        guard let state, let tracked = touches[ObjectIdentifier(touch)], case let .character(character) = tracked.key,
              let options = KeyAlternates.alternates(for: state.displayed(character)) else { return }
        state.press.balloon = nil
        state.press.alternates = KeyPress.Alternates(key: tracked.key, options: options, selected: 0)
        haptics.impactOccurred(intensity: 0.5)
    }

    private func startTrackpad(for touch: UITouch) {
        let id = ObjectIdentifier(touch)
        guard let state, var tracked = touches[id], tracked.key == .space else { return }
        tracked.trackpadX = touch.location(in: self).x
        tracked.longPress = nil
        touches[id] = tracked
        state.press.isTrackpad = true
        haptics.impactOccurred(intensity: 0.5)
    }

    private func startDeleteRepeat() {
        stopDeleteRepeat()
        deleteStep = 0
        state?.onDelete(.character)
        scheduleNextDelete()
    }

    private func scheduleNextDelete() {
        deleteStep += 1
        let step = DeleteRepeat.step(deleteStep)
        deleteRepeat = timer(after: step.delay) { [weak self] in
            guard let self else { return }
            state?.onDelete(step.unit)
            scheduleNextDelete()
        }
    }

    private func stopDeleteRepeat() {
        deleteRepeat?.invalidate()
        deleteRepeat = nil
    }

    private func timer(after delay: TimeInterval, _ action: @escaping @MainActor () -> Void) -> Timer {
        let timer = Timer(timeInterval: delay, repeats: false) { _ in MainActor.assumeIsolated { action() } }
        RunLoop.main.add(timer, forMode: .common)
        return timer
    }
}
#endif
