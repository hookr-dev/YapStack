#if canImport(UIKit)
import SwiftUI
import YapCore

/// The last day's dictations, newest first. One tap inserts again through the same single
/// insert path as a fresh dictation.
struct RecentPanel: View {
    let state: KeyboardState

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "clock").font(.footnote.weight(.semibold))
                Text("\(Text("Recent dictations").fontWeight(.semibold)) \(Text("· tap one to insert it").foregroundStyle(KeyboardPalette.secondaryGlyph))")
                    .font(.footnote)
                    .lineLimit(1)
                Spacer(minLength: 0)
                Button("Done") { state.phase = .idle }
                    .buttonStyle(TextAction())
            }
            .foregroundStyle(KeyboardPalette.glyph)
            .padding(.leading, 16)
            .padding(.trailing, 8)
            .frame(height: KeyboardBar.height)
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(state.recent, id: \.self) { item in
                        Button { state.onInsertRecent(item) } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(item.text)
                                    .font(.body)
                                    .foregroundStyle(KeyboardPalette.glyph)
                                    .lineLimit(2)
                                    .multilineTextAlignment(.leading)
                                Text(item.createdAt, format: .relative(presentation: .named, unitsStyle: .abbreviated))
                                    .font(.caption)
                                    .foregroundStyle(KeyboardPalette.secondaryGlyph)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.vertical, 8)
                            .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .accessibilityHint("Inserts it again")
                        Rectangle().fill(KeyboardPalette.hairline).frame(height: 0.33)
                    }
                }
                .padding(.horizontal, 16)
            }
            .scrollEdgeEffectHidden(true, for: .all)
        }
    }
}

/// The next-keyboard key. Touches go to the controller's `handleInputModeList(from:with:)`, so a
/// tap switches keyboards and a long press shows the system list.
struct GlobeKey: View {
    let state: KeyboardState
    let width: CGFloat
    let height: CGFloat

    var body: some View {
        Image(systemName: "globe")
            .font(.system(size: 18))
            .foregroundStyle(KeyboardPalette.glyph)
            .frame(width: width, height: height)
            .background(KeyboardPalette.functionKey, in: RoundedRectangle(cornerRadius: 8.5, style: .continuous))
            .shadow(color: KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
            .overlay(InputModeListTarget(controller: state.inputModeController))
            .accessibilityElement()
            .accessibilityLabel("Next keyboard")
            .accessibilityAddTraits([.isButton, .isKeyboardKey])
    }
}

private struct InputModeListTarget: UIViewRepresentable {
    weak var controller: UIInputViewController?

    func makeUIView(context: Context) -> UIButton {
        let button = UIButton(type: .custom)
        if let controller {
            button.addTarget(controller, action: #selector(UIInputViewController.handleInputModeList(from:with:)), for: .allTouchEvents)
        }
        return button
    }

    func updateUIView(_ button: UIButton, context: Context) {}
}
#endif
