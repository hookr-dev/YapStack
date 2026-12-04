#if canImport(UIKit)
import SwiftUI

/// An Apple-faithful letter and number layout. Dictation lives in the toolbar
/// above; these keys only type.
struct TypingKeys: View {
    @Bindable var state: KeyboardState
    @State private var layer: Layer = .letters
    @State private var lastShiftTap = Date.distantPast

    static let height: CGFloat = 216
    private let keyHeight: CGFloat = 42
    private let rowSpacing: CGFloat = 11
    private let keySpacing: CGFloat = 6

    private enum Layer { case letters, numbers, symbols }

    private static let letterRows = ["qwertyuiop", "asdfghjkl", "zxcvbnm"].map { $0.map(String.init) }
    private static let numberRows = [
        ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
        ["-", "/", ":", ";", "(", ")", "$", "&", "@", "\""],
        [".", ",", "?", "!", "'"],
    ]
    private static let symbolRows = [
        ["[", "]", "{", "}", "#", "%", "^", "*", "+", "="],
        ["_", "\\", "|", "~", "<", ">", "€", "£", "¥", "•"],
        [".", ",", "?", "!", "'"],
    ]

    var body: some View {
        GeometryReader { proxy in
            let unit = (proxy.size.width - 6 - keySpacing * 9) / 10
            VStack(spacing: rowSpacing) {
                characterRow(rows[0], unit: unit)
                characterRow(rows[1], unit: unit)
                HStack(spacing: keySpacing) {
                    switch layer {
                    case .letters:
                        FunctionKey(label: "Shift", width: unit * 1.3, isActive: state.shift != .off, action: tapShift) {
                            Image(systemName: shiftSymbol)
                        }
                    case .numbers:
                        FunctionKey(label: "Symbols", width: unit * 1.3, action: { switchLayer(to: .symbols) }) {
                            Text("#+=").font(.system(size: 15))
                        }
                    case .symbols:
                        FunctionKey(label: "Numbers", width: unit * 1.3, action: { switchLayer(to: .numbers) }) {
                            Text("123").font(.system(size: 15))
                        }
                    }
                    Spacer(minLength: 0)
                    HStack(spacing: keySpacing) {
                        ForEach(rows[2], id: \.self) { character in
                            CharacterKey(title: displayed(character), width: layer == .letters ? unit : unit * 1.4, height: keyHeight) {
                                type(character)
                            }
                        }
                    }
                    Spacer(minLength: 0)
                    DeleteKey(width: unit * 1.3, action: state.onDeleteBackward)
                }
                HStack(spacing: keySpacing) {
                    FunctionKey(label: layer == .letters ? "Numbers" : "Letters", width: unit * 1.3, action: toggleLayer) {
                        Text(layer == .letters ? "123" : "ABC").font(.system(size: 16))
                    }
                    if state.showsGlobeKey {
                        GlobeKey(state: state, width: unit * 1.3, height: keyHeight)
                    }
                    CharacterKey(title: "space", width: nil, height: keyHeight, fontSize: 16) { state.onText(" ") }
                    FunctionKey(label: state.returnKeyTitle ?? "Return", width: unit * 2.6, action: { state.onText("\n") }) {
                        if let title = state.returnKeyTitle {
                            Text(title).font(.system(size: 16))
                        } else {
                            Image(systemName: "return")
                        }
                    }
                }
            }
            .padding(.horizontal, 3)
            .padding(.top, 6)
        }
        .frame(height: Self.height)
    }

    private var rows: [[String]] {
        switch layer {
        case .letters: Self.letterRows
        case .numbers: Self.numberRows
        case .symbols: Self.symbolRows
        }
    }

    private var shiftSymbol: String {
        switch state.shift {
        case .off: "shift"
        case .once: "shift.fill"
        case .locked: "capslock.fill"
        }
    }

    private func characterRow(_ characters: [String], unit: CGFloat) -> some View {
        HStack(spacing: keySpacing) {
            ForEach(characters, id: \.self) { character in
                CharacterKey(title: displayed(character), width: unit, height: keyHeight) { type(character) }
            }
        }
    }

    private func displayed(_ character: String) -> String {
        layer == .letters && state.shift != .off ? character.uppercased() : character
    }

    private func type(_ character: String) {
        state.onText(displayed(character))
        if state.shift == .once { state.shift = .off }
    }

    /// Apple's rule: a tap toggles shift, a double tap locks caps.
    private func tapShift() {
        state.onKeyClick()
        let now = Date()
        let isDoubleTap = now.timeIntervalSince(lastShiftTap) < 0.3
        lastShiftTap = now
        if isDoubleTap {
            state.shift = .locked
        } else {
            state.shift = state.shift == .off ? .once : .off
        }
    }

    private func toggleLayer() {
        switchLayer(to: layer == .letters ? .numbers : .letters)
    }

    private func switchLayer(to layer: Layer) {
        state.onKeyClick()
        self.layer = layer
    }
}

struct KeyFace: ButtonStyle {
    let fill: Color
    let pressedFill: Color

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(KeyboardPalette.glyph)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(configuration.isPressed ? pressedFill : fill, in: RoundedRectangle(cornerRadius: 8.5, style: .continuous))
            .shadow(color: KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
            .contentShape(Rectangle())
    }
}

struct CharacterKey: View {
    let title: String
    let width: CGFloat?
    let height: CGFloat
    var fontSize: CGFloat = 23
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title).font(.system(size: fontSize))
        }
        .buttonStyle(KeyFace(fill: KeyboardPalette.letterKey, pressedFill: KeyboardPalette.pressedLetterKey))
        .frame(width: width, height: height)
        .frame(maxWidth: width == nil ? .infinity : nil)
        .accessibilityLabel(title)
        .accessibilityAddTraits(.isKeyboardKey)
    }
}

struct FunctionKey<Glyph: View>: View {
    let label: String
    let width: CGFloat
    var height: CGFloat = 42
    var isActive = false
    let action: () -> Void
    @ViewBuilder let glyph: Glyph

    var body: some View {
        Button(action: action) {
            glyph.font(.system(size: 18, weight: .regular))
        }
        .buttonStyle(KeyFace(
            fill: isActive ? KeyboardPalette.letterKey : KeyboardPalette.functionKey,
            pressedFill: KeyboardPalette.pressedFunctionKey
        ))
        .frame(width: width, height: height)
        .accessibilityLabel(label)
        .accessibilityAddTraits(.isKeyboardKey)
    }
}

struct DeleteKey: View {
    let width: CGFloat
    var height: CGFloat = 42
    let action: () -> Void
    @State private var repeatTask: Task<Void, Never>?

    var body: some View {
        Image(systemName: "delete.left")
            .font(.system(size: 18))
            .foregroundStyle(KeyboardPalette.glyph)
            .frame(width: width, height: height)
            .background(repeatTask == nil ? KeyboardPalette.functionKey : KeyboardPalette.pressedFunctionKey,
                        in: RoundedRectangle(cornerRadius: 8.5, style: .continuous))
            .shadow(color: KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
            .contentShape(Rectangle())
            .onLongPressGesture(minimumDuration: .infinity, perform: {}, onPressingChanged: { pressing in
                repeatTask?.cancel()
                repeatTask = nil
                guard pressing else { return }
                action()
                repeatTask = Task { @MainActor in
                    try? await Task.sleep(for: .milliseconds(450))
                    while !Task.isCancelled {
                        action()
                        try? await Task.sleep(for: .milliseconds(90))
                    }
                }
            })
            .accessibilityLabel("Delete")
            .accessibilityAddTraits([.isButton, .isKeyboardKey])
            .accessibilityAction { action() }
    }
}
#endif
