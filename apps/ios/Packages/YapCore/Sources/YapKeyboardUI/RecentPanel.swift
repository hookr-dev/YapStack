#if canImport(UIKit)
import SwiftUI
import YapCore

/// The last day's dictations, newest first, in place of the keys while the strip stays. One tap
/// inserts again through the same single insert path as a fresh dictation.
struct RecentPanel: View {
    let state: KeyboardState

    var body: some View {
        VStack(spacing: 0) {
            PanelHeader(title: "Recent dictations", detail: "tap one to insert it") { state.panel = nil }
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(state.recent, id: \.self) { item in
                        Button {
                            state.panel = nil
                            state.onInsertRecent(item)
                        } label: {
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

/// The mark's menu, in place of the keys: the dictation session and a way into the app.
struct MenuPanel: View {
    let state: KeyboardState

    var body: some View {
        VStack(spacing: 0) {
            PanelHeader(title: "YapStack", detail: nil) { state.panel = nil }
            // Scrolls in landscape, where the key area is shorter than the three rows.
            ScrollView {
                VStack(spacing: 0) {
                    row {
                        switch state.availability {
                        case let .ready(until):
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Dictation session on").font(.body).foregroundStyle(KeyboardPalette.glyph)
                                Group {
                                    if let until {
                                        TimelineView(.explicit(MinuteCountdown.timeline(until: until, now: Date()))) { context in
                                            Text("The microphone stays ready for \(MinuteCountdown.text(until: until, now: context.date))")
                                        }
                                    } else {
                                        Text("The microphone stays ready until you end it")
                                    }
                                }
                                .font(.footnote)
                                .foregroundStyle(KeyboardPalette.secondaryGlyph)
                            }
                            Spacer(minLength: 8)
                            Button("End", action: state.onEndSession)
                                .buttonStyle(CapsuleAction())
                                .accessibilityLabel("End dictation session")
                                .accessibilityHint("Releases the microphone")
                        case .cold:
                            VStack(alignment: .leading, spacing: 2) {
                                Text(state.dictatesHere ? "Dictates on this iPhone" : "Dictation opens YapStack once")
                                    .font(.body).foregroundStyle(KeyboardPalette.glyph)
                                Text(state.dictatesHere ? "Apple speech recognition, in the keyboard" : "or start a session from Control Center")
                                    .font(.footnote).foregroundStyle(KeyboardPalette.secondaryGlyph)
                            }
                            Spacer(minLength: 0)
                        }
                    }
                    Rectangle().fill(KeyboardPalette.hairline).frame(height: 0.33).padding(.horizontal, 16)
                    row {
                        Text(state.face == .typing ? "Compact keyboard" : "Full keyboard")
                            .font(.body).foregroundStyle(KeyboardPalette.glyph)
                        Spacer(minLength: 8)
                        Button("Use") {
                            state.panel = nil
                            state.show(state.face == .typing ? .compact : .typing)
                        }
                        .buttonStyle(CapsuleAction())
                    }
                    Rectangle().fill(KeyboardPalette.hairline).frame(height: 0.33).padding(.horizontal, 16)
                    row {
                        Text("Open YapStack").font(.body).foregroundStyle(KeyboardPalette.glyph)
                        Spacer(minLength: 8)
                        Button("Open", action: state.onOpenApp)
                            .buttonStyle(CapsuleAction())
                    }
                }
            }
            .scrollBounceBehavior(.basedOnSize)
            .scrollEdgeEffectHidden(true, for: .all)
        }
    }

    private func row<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        HStack(spacing: 8, content: content)
            .padding(.horizontal, 16)
            .frame(minHeight: 52)
    }
}

/// The turned-on dictation slots, in place of the keys. One tap picks the slot the mic dictates
/// with and closes the panel. When the last insert lost its AI rewrite, the reason leads.
struct SlotPanel: View {
    let state: KeyboardState

    var body: some View {
        VStack(spacing: 0) {
            // Editing lives in the header, so the list's height never hides it.
            PanelHeader(title: "Dictate with", detail: state.knowsMicHold ? nil : "or hold the mic") {
                state.panel = nil
            } accessory: {
                Button("Edit", action: state.onOpenApp)
                    .buttonStyle(TextAction())
                    .accessibilityLabel("Edit slots in YapStack")
                    .accessibilityHint("Opens YapStack")
            }
            ScrollView {
                VStack(spacing: 0) {
                    if let notice = state.aiNotice {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Image(systemName: "exclamationmark.circle")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(KeyboardPalette.failure)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(notice.headline).font(.subheadline.weight(.semibold)).foregroundStyle(KeyboardPalette.glyph)
                                Text(notice.detail).font(.footnote).foregroundStyle(KeyboardPalette.secondaryGlyph)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .padding(.vertical, 10)
                        .accessibilityElement(children: .combine)
                        hairline
                    }
                    ForEach(state.slots) { option in
                        Button {
                            state.panel = nil
                            state.onSelectSlot(option.id)
                        } label: {
                            HStack(spacing: 8) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(option.name).font(.body).foregroundStyle(KeyboardPalette.glyph).lineLimit(1)
                                    Text(option.detail).font(.footnote).foregroundStyle(KeyboardPalette.secondaryGlyph).lineLimit(1)
                                }
                                Spacer(minLength: 8)
                                if option.id == state.slotID {
                                    Image(systemName: "checkmark")
                                        .font(.body.weight(.semibold))
                                        .foregroundStyle(KeyboardPalette.glyph)
                                }
                            }
                            .frame(minHeight: 52)
                            .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(option.id == state.slotID ? .isSelected : [])
                        .accessibilityHint(option.detail)
                        hairline
                    }
                }
                .padding(.horizontal, 16)
            }
            .scrollEdgeEffectHidden(true, for: .all)
        }
    }

    private var hairline: some View {
        Rectangle().fill(KeyboardPalette.hairline).frame(height: 0.33)
    }
}

/// The panel's title, any action of its own, and Done.
private struct PanelHeader<Accessory: View>: View {
    let title: String
    let detail: String?
    let done: () -> Void
    @ViewBuilder var accessory: Accessory

    var body: some View {
        HStack(spacing: 8) {
            Text("\(Text(title).fontWeight(.semibold))\(Text(detail.map { " · \($0)" } ?? "").foregroundStyle(KeyboardPalette.secondaryGlyph))")
                .font(.footnote)
                .foregroundStyle(KeyboardPalette.glyph)
                .lineLimit(1)
            Spacer(minLength: 0)
            accessory
            Button("Done", action: done)
                .buttonStyle(TextAction())
        }
        .padding(.leading, 16)
        .padding(.trailing, 8)
        .frame(height: 36)
    }
}

extension PanelHeader where Accessory == EmptyView {
    init(title: String, detail: String?, done: @escaping () -> Void) {
        self.init(title: title, detail: detail, done: done) { EmptyView() }
    }
}

/// The compact strip's next-keyboard key. Touches go to the controller's
/// `handleInputModeList(from:with:)`, so a tap switches keyboards and a long press shows the
/// system list.
struct GlobeKey: View {
    let state: KeyboardState
    let width: CGFloat
    let height: CGFloat

    var body: some View {
        // A plain glyph, like the strip keys beside it.
        Image(systemName: "globe")
            .font(KeyboardStripView.glyphFont)
            .foregroundStyle(KeyboardPalette.glyph)
            .frame(width: width, height: height)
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
