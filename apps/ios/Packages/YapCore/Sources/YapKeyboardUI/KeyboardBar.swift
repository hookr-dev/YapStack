#if canImport(UIKit)
import SwiftUI
import YapCore

/// The 48pt bar above either face. At rest it carries recent dictations as chips (or, over the
/// letters, the mark that folds them away); otherwise one status line and at most one action.
struct KeyboardBar: View {
    let state: KeyboardState

    static let height: CGFloat = 48

    var body: some View {
        content
            .frame(maxWidth: .infinity, alignment: .leading)
            .frame(height: Self.height)
    }

    @ViewBuilder private var content: some View {
        switch state.phase {
        case .idle, .recent:
            if state.face == .letters {
                MarkChip(state: state)
            } else {
                RecentChips(state: state)
            }
        case .opening:
            StatusLine(headline: "Opening YapStack…", detail: "Swipe back here when it's ready.") {
                Image.yapStackMark.resizable().renderingMode(.template).scaledToFit()
                    .frame(height: 16)
                    .foregroundStyle(KeyboardPalette.glyph)
            } action: {
                Button("Cancel", action: state.onDiscard)
                    .buttonStyle(TextAction())
            }
        case .starting:
            StatusLine(headline: "Dictating here", detail: "· Apple speech recognition") {
                Circle().strokeBorder(KeyboardPalette.secondaryGlyph, lineWidth: 1.5).frame(width: 7, height: 7)
            }
        case .listening:
            StatusLine(headline: "Dictating", detail: state.source == .keyboard ? "· Apple speech recognition" : "· level from the YapStack app") {
                Circle().fill(KeyboardPalette.capture).frame(width: 7, height: 7)
            }
        case .paused:
            StatusLine(headline: "Paused", detail: "· resume from the Dynamic Island") {
                Circle().strokeBorder(KeyboardPalette.secondaryGlyph, lineWidth: 1.5).frame(width: 7, height: 7)
            }
        case .finishing:
            StatusLine(headline: "Transcribing…", detail: "on this iPhone")
        case let .inserted(text):
            let words = text.split(whereSeparator: \.isWhitespace).count
            StatusLine(headline: "Inserted \(words) \(words == 1 ? "word" : "words")", detail: "") {
                Image(systemName: "checkmark").font(.footnote.weight(.semibold)).foregroundStyle(KeyboardPalette.glyph)
            } action: {
                Button(action: state.onUndo) {
                    Label("Undo", systemImage: "arrow.uturn.backward")
                }
                .buttonStyle(CapsuleAction())
                .accessibilityLabel("Undo dictation")
            }
        case .kept:
            StatusLine(headline: "Edited, so kept.", detail: "") {
                Image(systemName: "checkmark").font(.footnote.weight(.semibold)).foregroundStyle(KeyboardPalette.glyph)
            }
        case let .failed(failure):
            StatusLine(headline: failure.headline, detail: failure.detail) {
                Image(systemName: "exclamationmark.circle").font(.footnote.weight(.semibold)).foregroundStyle(KeyboardPalette.failure)
            } action: {
                Button(failure.actionTitle) { state.onFailureAction(failure.action) }
                    .buttonStyle(CapsuleAction())
            }
        }
    }
}

extension KeyboardFailure {
    var actionTitle: String {
        switch action {
        case .dictateInApp, .openApp: "Open"
        case .openSettings: "Settings"
        case .retry: "Retry"
        }
    }
}

private struct StatusLine<Icon: View, Action: View>: View {
    let headline: String
    let detail: String
    @ViewBuilder var icon: Icon
    @ViewBuilder var action: Action

    init(
        headline: String,
        detail: String,
        @ViewBuilder icon: () -> Icon = { EmptyView() },
        @ViewBuilder action: () -> Action = { EmptyView() }
    ) {
        self.headline = headline
        self.detail = detail
        self.icon = icon()
        self.action = action()
    }

    var body: some View {
        HStack(spacing: 8) {
            icon.frame(width: 16)
            Text("\(Text(headline).fontWeight(.semibold).foregroundStyle(KeyboardPalette.glyph)) \(Text(detail).foregroundStyle(KeyboardPalette.secondaryGlyph))")
                .font(.footnote)
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)
            action
        }
        .padding(.leading, 12)
        .padding(.trailing, 8)
        .accessibilityElement(children: .contain)
    }
}

private struct RecentChips: View {
    let state: KeyboardState

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(state.recent, id: \.self) { item in
                    Button { state.onInsertRecent(item) } label: {
                        HStack(spacing: 8) {
                            Text(item.text)
                                .font(.callout)
                                .foregroundStyle(KeyboardPalette.glyph)
                                .lineLimit(1)
                                .frame(maxWidth: 150, alignment: .leading)
                            TimelineView(.everyMinute) { context in
                                Text(Self.age(of: item, at: context.date))
                                    .font(.caption)
                                    .foregroundStyle(KeyboardPalette.secondaryGlyph)
                            }
                        }
                        .padding(.horizontal, 14)
                        .frame(height: 36)
                        .background(KeyboardPalette.letterKey, in: .capsule)
                        .shadow(color: KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
                        .frame(minHeight: 44)
                        .contentShape(.capsule)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Insert again: \(item.text)")
                }
            }
            .padding(.horizontal, 8)
        }
        .mask(LinearGradient(stops: [.init(color: .black, location: 0.9), .init(color: .clear, location: 1)],
                             startPoint: .leading, endPoint: .trailing))
    }

    /// "now", "2m", "3h": the chip has room for the number and one letter.
    static func age(of item: RecentDictation, at now: Date) -> String {
        let minutes = Int(now.timeIntervalSince(item.createdAt) / 60)
        if minutes < 1 { return "now" }
        return minutes < 60 ? "\(minutes)m" : "\(minutes / 60)h"
    }
}

/// Over the letters, the bar holds the mark: one tap folds the letters back into the dictation face.
private struct MarkChip: View {
    let state: KeyboardState

    var body: some View {
        Button { state.show(.dictation) } label: {
            Image.yapStackMark.resizable().renderingMode(.template).scaledToFit()
                .frame(height: 17)
                .foregroundStyle(KeyboardPalette.glyph)
                .frame(width: 36, height: 36)
                .background(KeyboardPalette.letterKey, in: .circle)
                .shadow(color: KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
                .frame(width: 44, height: 44)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .padding(.leading, 6)
        .accessibilityLabel("Dictate")
    }
}

/// A raised white capsule, like a key: Undo, Open, Retry.
struct CapsuleAction: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(KeyboardPalette.glyph)
            .padding(.horizontal, 14)
            .frame(height: 32)
            .background(configuration.isPressed ? KeyboardPalette.pressedLetterKey : KeyboardPalette.letterKey, in: .capsule)
            .shadow(color: KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
            .frame(minHeight: 44)
            .contentShape(.capsule)
    }
}

/// A quiet text button: Cancel, Done.
struct TextAction: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(KeyboardPalette.secondaryGlyph)
            .opacity(configuration.isPressed ? 0.5 : 1)
            .padding(.horizontal, 8)
            .frame(minHeight: 44)
            .contentShape(.rect)
    }
}
#endif
