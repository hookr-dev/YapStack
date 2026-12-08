#if canImport(UIKit)
import SwiftUI
import YapCore

/// The mark's menu, in place of the keys, as stacked sections: Keyboard dictation, the slot the
/// mic dictates with, the latest dictations, then the keyboard's switch and a way into the app.
/// It scrolls, since the key area is shorter than the sections in portrait and in landscape.
struct MenuPanel: View {
    let state: KeyboardState

    static let rowHeight: CGFloat = 44
    static let recentCount = 3

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                dictation
                if !state.slots.isEmpty { slots }
                if !state.recent.isEmpty { recent }
                Color.clear.frame(height: 8)
                if let dictatesHere = state.dictatesInKeyboardSetting {
                    MenuRow {
                        Toggle("Dictate in the keyboard", isOn: Binding(
                            get: { dictatesHere },
                            set: { state.onSetDictatesInKeyboard($0) }
                        ))
                        .font(.body)
                        .foregroundStyle(KeyboardPalette.glyph)
                    }
                    MenuHairline()
                }
                Button(action: state.onOpenApp) {
                    MenuRow {
                        Text("Open YapStack").font(.body).foregroundStyle(KeyboardPalette.glyph)
                        Spacer(minLength: 8)
                        Image(systemName: "arrow.up.forward.app")
                            .font(.body)
                            .foregroundStyle(KeyboardPalette.secondaryGlyph)
                            .accessibilityHidden(true)
                    }
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                Color.clear.frame(height: 8)
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .scrollEdgeEffectHidden(true, for: .all)
        // Rows scrolled past the top would otherwise draw over the strip.
        .clipped()
    }

    // MARK: Keyboard dictation

    @ViewBuilder private var dictation: some View {
        let isReady = state.availability.isReady
        MenuRow(minHeight: 56) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Keyboard dictation").font(.body).foregroundStyle(KeyboardPalette.glyph)
                status.font(.footnote).foregroundStyle(KeyboardPalette.secondaryGlyph)
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: 8)
            if isReady {
                Button("End", action: state.onEndSession)
                    .buttonStyle(CapsuleAction())
                    .accessibilityLabel("End keyboard dictation")
                    .accessibilityHint("Turns off the microphone")
            } else if state.sessionStart == .start {
                Button("Start", action: state.onStartSession)
                    .buttonStyle(CapsuleAction())
                    .accessibilityLabel("Start keyboard dictation")
                    .accessibilityHint("Opens YapStack once to turn on the microphone")
            } else {
                Button("Settings", action: state.onOpenSettings)
                    .buttonStyle(CapsuleAction())
                    .accessibilityHint("Opens YapStack's settings")
            }
        }
        if !isReady, state.sessionStart == .start, let length = state.sessionLength {
            ChipRow {
                Text("Stay ready for")
                    .font(.footnote)
                    .foregroundStyle(KeyboardPalette.secondaryGlyph)
                    .fixedSize()
                    .accessibilityHidden(true)
                ForEach(DictationSessionLength.allCases, id: \.self) { option in
                    MenuChip(title: option.shortTitle, isSelected: option == length) {
                        state.onSetSessionLength(option)
                    }
                }
            }
            // The chips are read as a group named once, so "Stay ready for" isn't read twice.
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Stay ready for")
        }
    }

    @ViewBuilder private var status: some View {
        switch (state.availability, state.sessionStart) {
        case let (.ready(until?), _):
            TimelineView(.explicit(MinuteCountdown.timeline(until: until, now: Date()))) { context in
                Text("Ready · \(MinuteCountdown.text(until: until, now: context.date)) left")
            }
        case (.ready(nil), _):
            Text("Ready · until you end it")
        case (.cold, .start):
            Text("Off · Start opens YapStack once")
        case (.cold, .allowFullAccess):
            Text("Allow Full Access to use Keyboard dictation")
        case (.cold, .allowMicrophone):
            Text("Allow the microphone for YapStack")
        }
    }

    // MARK: Dictate with

    private var slots: some View {
        VStack(alignment: .leading, spacing: 0) {
            MenuSectionHeader(title: "Dictate with", detail: state.slot?.detail) {
                Button("Edit", action: state.onOpenApp)
                    .buttonStyle(TextAction())
                    .accessibilityLabel("Edit slots in YapStack")
            }
            ChipRow {
                ForEach(state.slots) { option in
                    MenuChip(title: option.name, isSelected: option.id == state.slotID) {
                        state.onSelectSlot(option.id)
                    }
                    .accessibilityHint(option.detail)
                }
            }
        }
    }

    // MARK: Recent

    private var recent: some View {
        VStack(alignment: .leading, spacing: 0) {
            MenuSectionHeader(title: "Recent", detail: nil) {
                Button { state.panel = .recents(fromMenu: true) } label: {
                    HStack(spacing: 2) {
                        Text("See all")
                        Image(systemName: "chevron.right").font(.caption.weight(.semibold))
                    }
                }
                .buttonStyle(TextAction())
                .accessibilityLabel("See all recent dictations")
            }
            ForEach(Array(state.recent.prefix(Self.recentCount).enumerated()), id: \.element) { index, item in
                if index > 0 { MenuHairline() }
                Button {
                    state.panel = nil
                    state.onInsertRecent(item)
                } label: {
                    MenuRow {
                        Text(item.text)
                            .font(.body)
                            .foregroundStyle(KeyboardPalette.glyph)
                            .lineLimit(1)
                        Spacer(minLength: 8)
                        Text(item.createdAt, format: .relative(presentation: .numeric, unitsStyle: .narrow))
                            .font(.footnote)
                            .foregroundStyle(KeyboardPalette.secondaryGlyph)
                            .fixedSize()
                    }
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityHint("Inserts it again")
            }
        }
    }
}

/// One 44pt row, inset 16pt like the hairlines between rows.
private struct MenuRow<Content: View>: View {
    var minHeight: CGFloat = MenuPanel.rowHeight
    @ViewBuilder var content: Content

    var body: some View {
        HStack(spacing: 8) { content }
            .padding(.horizontal, 16)
            .frame(maxWidth: .infinity, minHeight: minHeight, alignment: .leading)
    }
}

private struct MenuHairline: View {
    var body: some View {
        Rectangle().fill(KeyboardPalette.hairline).frame(height: 0.33).padding(.leading, 16)
    }
}

/// A section's name, what it holds now, and its one action.
private struct MenuSectionHeader<Accessory: View>: View {
    let title: String
    let detail: String?
    @ViewBuilder var accessory: Accessory

    var body: some View {
        HStack(spacing: 8) {
            Text("\(Text(title).fontWeight(.semibold))\(Text(detail.map { " · \($0)" } ?? ""))")
                .font(.footnote)
                .foregroundStyle(KeyboardPalette.secondaryGlyph)
                .lineLimit(1)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            accessory
        }
        .padding(.leading, 16)
        .padding(.trailing, 8)
        // The header is shorter than its action's 44pt touch frame, which overhangs it.
        .frame(height: 32)
        .padding(.top, 8)
    }
}

/// Chips in one line that scrolls sideways when they don't fit.
private struct ChipRow<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) { content }
                .padding(.horizontal, 16)
        }
        .scrollIndicators(.hidden)
        .scrollBounceBehavior(.basedOnSize)
        .frame(minHeight: MenuPanel.rowHeight)
    }
}

/// A choice among a few: raised like the strip's capsules, filled with ink when chosen.
private struct MenuChip: View {
    let title: String
    let isSelected: Bool
    let action: () -> Void

    var body: some View {
        Button(title, action: action)
            .buttonStyle(MenuChipStyle(isSelected: isSelected))
            .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

private struct MenuChipStyle: ButtonStyle {
    let isSelected: Bool

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(isSelected ? .semibold : .regular))
            .foregroundStyle(isSelected ? KeyboardPalette.onInk : KeyboardPalette.glyph)
            .lineLimit(1)
            .fixedSize()
            .padding(.horizontal, 12)
            .frame(height: KeyboardStripView.faceSize)
            .background(fill(pressed: configuration.isPressed), in: .capsule)
            .shadow(color: isSelected ? .clear : KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
            .frame(minHeight: MenuPanel.rowHeight)
            .contentShape(.capsule)
    }

    private func fill(pressed: Bool) -> Color {
        if isSelected { return KeyboardPalette.ink }
        return pressed ? KeyboardPalette.pressedRaisedControl : KeyboardPalette.raisedControl
    }
}
#endif
