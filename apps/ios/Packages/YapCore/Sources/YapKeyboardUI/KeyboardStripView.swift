#if canImport(UIKit)
import SwiftUI
import YapCore

/// The 40pt strip over either face. Its slots are fixed and only their content changes
/// (`KeyboardStrip` decides it): the mark and the face key, the lane, recents or pause, the mic.
/// 12pt clearance at both ends keeps the keys off the system glass's rounded corners.
struct KeyboardStripView: View {
    let state: KeyboardState
    /// The compact face carries its own large mic, so the strip leaves that slot out.
    var showsMic = true

    static let cornerClearance: CGFloat = 12

    var body: some View {
        let strip = state.strip
        HStack(spacing: 0) {
            StripKey(systemImage: nil, label: "YapStack menu", isActive: state.panel == .menu) {
                state.panel = state.panel == .menu ? nil : .menu
            } glyph: {
                Image.yapStackMark.resizable().renderingMode(.template).scaledToFit().frame(height: 18)
            }
            StripKey(
                systemImage: state.face == .typing ? "keyboard.chevron.compact.down" : "keyboard",
                label: state.face == .typing ? "Compact keyboard" : "Full keyboard"
            ) {
                state.panel = nil
                state.show(state.face == .typing ? .compact : .typing)
            }
            if !showsMic, state.showsGlobeKey {
                GlobeKey(state: state, width: 36, height: 36)
                    .frame(width: 44, height: 44)
            }
            StripLane(state: state, lane: strip.lane)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            companion(strip.companion)
                .frame(width: 44)
            if showsMic {
                MicKey(state: state, mic: strip.mic)
            }
        }
        // The mark's 44pt touch frame holds a 36pt face, so 8pt of padding puts it 12pt in; the
        // mic's face fills its frame's width, so it takes the full 12pt.
        .padding(.leading, Self.cornerClearance - 4)
        .padding(.trailing, showsMic ? Self.cornerClearance : Self.cornerClearance - 4)
        .frame(height: KeyboardState.stripHeight)
    }

    @ViewBuilder private func companion(_ companion: KeyboardStrip.Companion) -> some View {
        switch companion {
        case .recents:
            StripKey(systemImage: "clock.arrow.circlepath", label: "Recent dictations", isActive: state.panel == .recents) {
                state.panel = state.panel == .recents ? nil : .recents
            }
            .disabled(state.recent.isEmpty && state.panel != .recents)
        case .pause:
            StripKey(systemImage: "pause.fill", label: "Pause", action: state.onPause)
        case .resume:
            StripKey(systemImage: "play.fill", label: "Resume", action: state.onPause)
        case .none:
            Color.clear
        }
    }
}

/// A 36pt key face in a 44pt touch frame. Plain glyph at rest; the face shows when pressed or
/// when its panel is open.
private struct StripKey<Glyph: View>: View {
    let systemImage: String?
    let label: String
    var isActive = false
    let action: () -> Void
    @ViewBuilder var glyph: Glyph
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        Button(action: action) {
            Group {
                if let systemImage {
                    Image(systemName: systemImage).font(.system(size: 17, weight: .regular))
                } else {
                    glyph
                }
            }
            .foregroundStyle(isEnabled ? KeyboardPalette.glyph : KeyboardPalette.tertiaryGlyph)
            .frame(width: 36, height: 36)
            .background(isActive ? KeyboardPalette.functionKey : .clear, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .frame(width: 44, height: 44)
            .contentShape(.rect)
        }
        .buttonStyle(StripPress())
        .accessibilityLabel(label)
    }
}

private extension StripKey where Glyph == EmptyView {
    init(systemImage: String, label: String, isActive: Bool = false, action: @escaping () -> Void) {
        self.init(systemImage: systemImage, label: label, isActive: isActive, action: action) { EmptyView() }
    }
}

private struct StripPress: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(configuration.isPressed ? KeyboardPalette.functionKey : .clear)
                    .frame(width: 36, height: 36)
            )
    }
}

/// The one filled key: ink with the glyph knocked out, in both appearances. It never moves: the
/// microphone becomes Stop, then a ring while YapStack opens or the phone transcribes.
struct MicKey: View {
    let state: KeyboardState
    let mic: KeyboardStrip.MicKey
    var size = CGSize(width: 44, height: 36)
    var cornerRadius: CGFloat = 8

    var body: some View {
        Button(action: action) {
            ZStack {
                RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                    .fill(KeyboardPalette.ink)
                switch mic {
                case .microphone:
                    Image(systemName: "mic.fill")
                        .font(.system(size: size.height * 0.45, weight: .medium))
                        .foregroundStyle(KeyboardPalette.onInk)
                case .stop:
                    RoundedRectangle(cornerRadius: 3, style: .continuous)
                        .fill(KeyboardPalette.onInk)
                        .frame(width: size.height * 0.36, height: size.height * 0.36)
                    LevelRing(level: state.levels.last ?? 0, cornerRadius: cornerRadius)
                case .processing:
                    ProcessingRing(size: size.height * 0.5)
                }
            }
            .frame(width: size.width, height: size.height)
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(.rect)
        }
        .buttonStyle(PressScaleStyle())
        .disabled(mic == .processing)
        .accessibilityLabel(mic == .stop ? "Stop and insert" : mic == .processing ? "Working" : "Dictate")
        .accessibilityHint(hint)
    }

    private var hint: String {
        guard mic == .microphone else { return "" }
        if state.availability.isReady { return "Dictates with YapStack's session" }
        return state.dictatesHere ? "Dictates on this iPhone" : "Opens YapStack once to start the microphone"
    }

    private func action() {
        if mic == .stop { state.onStop() } else { state.onDictate() }
    }
}

/// The recording signal that isn't colour alone: a ring around Stop whose weight follows the level.
private struct LevelRing: View {
    let level: Double
    let cornerRadius: CGFloat

    var body: some View {
        RoundedRectangle(cornerRadius: cornerRadius + 3, style: .continuous)
            .strokeBorder(KeyboardPalette.capture, lineWidth: 1.5 + 2 * level)
            .padding(-3)
            .animation(.linear(duration: 0.08), value: level)
    }
}

private struct ProcessingRing: View {
    let size: CGFloat
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        TimelineView(.animation(paused: reduceMotion)) { context in
            let turn = context.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1) * 360
            Circle()
                .trim(from: 0, to: 0.7)
                .stroke(KeyboardPalette.onInk, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                .rotationEffect(.degrees(reduceMotion ? 0 : turn))
                .frame(width: size, height: size)
        }
    }
}

// MARK: Lane

private struct StripLane: View {
    let state: KeyboardState
    let lane: KeyboardStrip.Lane

    var body: some View {
        Group {
            switch lane {
            case .dictation: DictationStatusLine(state: state)
            case .rescued: RescuedChip(state: state)
            case .warning: WarningLine(state: state)
            case .suggestions: SuggestionRow(state: state)
            case .empty: Color.clear
            }
        }
        .padding(.horizontal, 4)
    }
}

/// Status while dictating, and the receipt after: cancel, time, level; or words and Undo.
private struct DictationStatusLine: View {
    let state: KeyboardState

    var body: some View {
        HStack(spacing: 6) {
            switch state.phase {
            case .opening:
                label("Opening YapStack…")
                Spacer(minLength: 0)
                Button("Cancel", action: state.onCancel).buttonStyle(TextAction())
            case .starting:
                CancelButton(state: state)
                label("Starting…")
                Spacer(minLength: 0)
            case let .listening(startedAt):
                CancelButton(state: state)
                if state.discardConfirmation.armedAt == nil {
                    TimelineView(.periodic(from: startedAt, by: 1)) { context in
                        Elapsed(seconds: context.date.timeIntervalSince(startedAt))
                    }
                    LevelBars(levels: state.levels, isLive: true, height: 20, capacity: 18)
                }
                Spacer(minLength: 0)
            case let .paused(elapsed):
                CancelButton(state: state)
                if state.discardConfirmation.armedAt == nil {
                    Elapsed(seconds: elapsed)
                    label("Paused", secondary: true)
                }
                Spacer(minLength: 0)
            case .finishing:
                label("Transcribing…")
                Spacer(minLength: 0)
            case let .inserted(text):
                let words = text.split(whereSeparator: \.isWhitespace).count
                label("\(words) \(words == 1 ? "word" : "words")")
                Spacer(minLength: 0)
                Button("Undo", action: state.onUndo)
                    .buttonStyle(CapsuleAction())
                    .accessibilityLabel("Undo dictation")
            case .undone:
                label("Removed", secondary: true)
                Spacer(minLength: 0)
                Button("Redo", action: state.onRedo)
                    .buttonStyle(CapsuleAction())
                    .accessibilityLabel("Redo dictation")
            case .kept:
                label("Edited, so kept.", secondary: true)
                Spacer(minLength: 0)
            case .idle, .failed:
                EmptyView()
            }
        }
    }

    private func label(_ text: String, secondary: Bool = false) -> some View {
        Text(text)
            .font(.subheadline.weight(secondary ? .regular : .semibold))
            .foregroundStyle(secondary ? KeyboardPalette.secondaryGlyph : KeyboardPalette.glyph)
            .lineLimit(1)
            .minimumScaleFactor(0.85)
    }
}

/// Cancel takes two taps: the first turns it into "Discard?" for three seconds. VoiceOver users
/// get one action that discards at once.
private struct CancelButton: View {
    let state: KeyboardState

    var body: some View {
        let armed = state.discardConfirmation.armedAt != nil
        Button(action: tap) {
            HStack(spacing: 4) {
                Image(systemName: "xmark").font(.system(size: 13, weight: .semibold))
                if armed { Text("Discard?").font(.subheadline.weight(.semibold)) }
            }
            .foregroundStyle(armed ? KeyboardPalette.onInk : KeyboardPalette.glyph)
            .padding(.horizontal, armed ? 10 : 0)
            .frame(minWidth: 30, minHeight: 30)
            .background(armed ? KeyboardPalette.ink : KeyboardPalette.functionKey, in: .capsule)
            .frame(minHeight: 44)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Discard dictation")
        .accessibilityAction(named: "Discard now") { discard() }
        .task(id: state.discardConfirmation.armedAt) {
            // The armed label lapses back to × after the window.
            guard armed else { return }
            try? await Task.sleep(for: .seconds(DiscardConfirmation.window))
            guard !Task.isCancelled else { return }
            state.discardConfirmation.reset()
        }
    }

    private func tap() {
        if state.discardConfirmation.tap(at: Date()) { discard() }
    }

    private func discard() {
        state.discardConfirmation.reset()
        state.play(.discarded)
        state.onDiscard()
    }
}

private struct Elapsed: View {
    let seconds: TimeInterval

    var body: some View {
        let whole = max(0, Int(seconds))
        Text(String(format: "%d:%02d", whole / 60, whole % 60))
            .font(.subheadline.monospacedDigit().weight(.semibold))
            .foregroundStyle(KeyboardPalette.glyph)
    }
}

/// A dictation that finished while the keyboard was away, or one that failed: one line and its
/// action. Typing dismisses it; a rescued dictation stays in Recents.
private struct RescuedChip: View {
    let state: KeyboardState

    var body: some View {
        HStack(spacing: 6) {
            if let rescued = state.rescued {
                Text(rescued.text)
                    .font(.subheadline)
                    .foregroundStyle(KeyboardPalette.glyph)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button("Insert", action: state.onInsertRescued)
                    .buttonStyle(CapsuleAction())
                    .accessibilityLabel("Insert dictation: \(rescued.text)")
            } else if let failure = state.failure {
                Image(systemName: "exclamationmark.circle")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(KeyboardPalette.failure)
                Text(failure.headline)
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(KeyboardPalette.glyph)
                    .lineLimit(2)
                    .minimumScaleFactor(0.85)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityHint(failure.detail)
                Button(failure.actionTitle) { state.onFailureAction(failure.action) }
                    .buttonStyle(CapsuleAction())
            }
        }
    }
}

/// One line and its action: dictation needs something the keyboard can't fix by itself.
private struct WarningLine: View {
    let state: KeyboardState

    var body: some View {
        HStack(spacing: 6) {
            Text(state.warning?.message ?? "")
                .font(.footnote)
                .foregroundStyle(KeyboardPalette.secondaryGlyph)
                .lineLimit(2)
                .minimumScaleFactor(0.85)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button("Settings", action: state.onOpenSettings)
                .buttonStyle(CapsuleAction())
        }
    }
}

extension KeyboardStrip.Warning {
    var message: String {
        switch self {
        case .fullAccess: "Allow Full Access to dictate"
        }
    }
}

/// Three slots split by hairlines, as Apple's bar is. The typed word sits in quotes on the left;
/// a correction in the middle gets a key face, the mark that it is the one Apple would apply.
/// Suggestions swap instantly, with no crossfade.
private struct SuggestionRow: View {
    let state: KeyboardState

    var body: some View {
        let suggestions = state.suggestions
        HStack(spacing: 0) {
            ForEach(Array(suggestions.slots.enumerated()), id: \.offset) { index, slot in
                if index > 0 {
                    Rectangle().fill(KeyboardPalette.hairline).frame(width: 0.5, height: 22)
                }
                let marked = index == 1 && suggestions.middleIsCorrection
                Button { state.onSuggestion(slot) } label: {
                    Text(slot.isTyped ? "“\(slot.text)”" : slot.text)
                        .font(.system(size: 16, weight: marked ? .semibold : .regular))
                        .foregroundStyle(KeyboardPalette.glyph)
                        .lineLimit(1)
                        .minimumScaleFactor(0.7)
                        .padding(.horizontal, 4)
                        .frame(maxWidth: .infinity, minHeight: 32)
                        .background(marked ? KeyboardPalette.letterKey : .clear, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .frame(minHeight: 44)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(slot.isTyped ? "Keep \(slot.text)" : slot.text)
            }
        }
        .transaction { $0.animation = nil }
    }
}

extension KeyboardFailure {
    var actionTitle: String {
        switch action {
        case .dictateInApp, .openApp: "Open"
        case .retry: "Retry"
        }
    }
}

/// A raised capsule, like a key: Undo, Insert, Settings.
struct CapsuleAction: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(KeyboardPalette.glyph)
            .lineLimit(1)
            .fixedSize()
            .padding(.horizontal, 12)
            .frame(height: 30)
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
