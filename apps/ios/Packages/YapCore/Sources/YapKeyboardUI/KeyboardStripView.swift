#if canImport(UIKit)
import SwiftUI
import YapCore

/// The 40pt strip over either face. Its slots are fixed and only their content changes
/// (`KeyboardStrip` decides it): the mark and the face key, the lane, recents or pause, the mic.
///
/// One system for every item: a 44pt touch frame around a 32pt face, all on the strip's centre
/// line, glyphs at 17pt regular (the system toolbar size). Touch frames start at the key grid's
/// 6pt side inset, so every face sits a key gap further in: 12pt from the glass edge, which clears
/// its rounded top corners. Neighbouring faces, and the lane's content, are 12pt apart.
struct KeyboardStripView: View {
    let state: KeyboardState
    /// The compact face carries its own large mic, so the strip leaves that slot out.
    var showsMic = true

    /// The touch frame of every strip item.
    static let hitSize: CGFloat = 44
    /// The visible face of every strip item: key faces, the mic, the lane's capsules and chips.
    static let faceSize: CGFloat = 32
    /// The keys' corner radius, shared by every strip face that isn't a capsule.
    static let faceRadius: CGFloat = 8.5
    static let glyphFont = Font.system(size: 17, weight: .regular)
    /// The mic's face is wider than tall, so it reads as the strip's one key.
    static let micFaceWidth: CGFloat = 44
    /// From the glass edge to the outermost faces.
    static let cornerClearance: CGFloat = 12
    /// From the glass edge to the outermost touch frames: the key grid's side inset.
    static let edgeInset: CGFloat = cornerClearance - (hitSize - faceSize) / 2

    var body: some View {
        let strip = state.strip
        HStack(spacing: 0) {
            StripKey(systemImage: nil, label: "YapStack menu", isActive: state.panel == .menu) {
                state.panel = state.panel == .menu ? nil : .menu
            } glyph: {
                // The artwork has margins: a 22pt frame draws the mark 17pt tall, a symbol's height.
                Image.yapStackMark.resizable().renderingMode(.template).scaledToFit().frame(height: 22)
            }
            // "Make the keyboard shorter", not the system's dismiss-keyboard glyph.
            StripKey(
                systemImage: state.face == .typing ? "rectangle.compress.vertical" : "keyboard",
                label: state.face == .typing ? "Compact keyboard" : "Full keyboard"
            ) {
                state.panel = nil
                state.show(state.face == .typing ? .compact : .typing)
            }
            if !showsMic, state.showsGlobeKey {
                GlobeKey(state: state, width: Self.faceSize, height: Self.faceSize)
                    .frame(width: Self.hitSize, height: Self.hitSize)
            }
            StripLane(state: state, lane: strip.lane)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            companion(strip.companion)
                .frame(width: Self.hitSize)
            if showsMic {
                MicKey(state: state, mic: strip.mic)
            }
        }
        .padding(.horizontal, Self.edgeInset)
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

/// A 32pt key face in a 44pt touch frame. Plain glyph at rest; the face shows when pressed or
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
                    Image(systemName: systemImage).font(KeyboardStripView.glyphFont)
                } else {
                    glyph
                }
            }
            .foregroundStyle(isEnabled ? KeyboardPalette.glyph : KeyboardPalette.tertiaryGlyph)
            .frame(width: KeyboardStripView.faceSize, height: KeyboardStripView.faceSize)
            .background(isActive ? KeyboardPalette.functionKey : .clear,
                        in: RoundedRectangle(cornerRadius: KeyboardStripView.faceRadius, style: .continuous))
            .frame(width: KeyboardStripView.hitSize, height: KeyboardStripView.hitSize)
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
                RoundedRectangle(cornerRadius: KeyboardStripView.faceRadius, style: .continuous)
                    .fill(configuration.isPressed ? KeyboardPalette.functionKey : .clear)
                    .frame(width: KeyboardStripView.faceSize, height: KeyboardStripView.faceSize)
            )
    }
}

/// The one filled key: ink with the glyph knocked out, in both appearances. It never moves: the
/// microphone becomes Stop, then a ring while YapStack opens or the phone transcribes. In the strip
/// it is a key-shaped 44×32pt face (the keys' corner radius, not a capsule, so it reads as a key
/// rather than as one of the lane's actions) inside a touch frame 6pt bigger on every side.
struct MicKey: View {
    let state: KeyboardState
    let mic: KeyboardStrip.MicKey
    var size = CGSize(width: KeyboardStripView.micFaceWidth, height: KeyboardStripView.faceSize)
    var cornerRadius: CGFloat = KeyboardStripView.faceRadius
    var glyphFont = KeyboardStripView.glyphFont
    /// Touch area beyond the face on each side.
    var touchMargin: CGFloat = (KeyboardStripView.hitSize - KeyboardStripView.faceSize) / 2
    /// Set when a long press opened the slot list, so the release that ends it doesn't dictate.
    @State private var longPressed = false

    var body: some View {
        Button(action: action) {
            ZStack {
                RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                    .fill(KeyboardPalette.ink)
                switch mic {
                case .microphone:
                    Image(systemName: "mic.fill")
                        .font(glyphFont)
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
            .padding(touchMargin)
            .frame(minWidth: KeyboardStripView.hitSize, minHeight: KeyboardStripView.hitSize)
            .contentShape(.rect)
        }
        .buttonStyle(PressScaleStyle())
        .simultaneousGesture(LongPressGesture(minimumDuration: 0.45).onEnded { _ in
            guard mic == .microphone, !state.slots.isEmpty else { return }
            longPressed = true
            if !state.knowsMicHold {
                state.knowsMicHold = true
                state.onLearnedMicHold()
            }
            state.play(.faceChanged)
            state.panel = .slots
        })
        // A long press may end without a tap; the flag must not swallow the next one.
        .onChange(of: state.panel) { _, panel in if panel == nil { longPressed = false } }
        .disabled(mic == .processing)
        .accessibilityLabel(mic == .stop ? "Stop and insert" : mic == .processing ? "Working" : "Dictate")
        .accessibilityHint(hint)
        .accessibilityAction(named: "Choose dictation slot") {
            if !state.slots.isEmpty { state.panel = .slots }
        }
    }

    private var hint: String {
        guard mic == .microphone else { return "" }
        let slot = state.slot.map { " with \($0.name)" } ?? ""
        if state.availability.isReady { return "Dictates\(slot) through YapStack's session" }
        return state.dictatesHere ? "Dictates\(slot) on this iPhone" : "Opens YapStack once to start the microphone"
    }

    private func action() {
        if longPressed {
            longPressed = false
            return
        }
        if mic == .stop { state.onStop() } else { state.onDictate() }
    }
}

/// The recording signal that isn't colour alone: a ring around Stop whose weight follows the level.
private struct LevelRing: View {
    let level: Double
    let cornerRadius: CGFloat

    var body: some View {
        // 2.5pt outside the face: the ring stays inside the strip and off the glass corner.
        RoundedRectangle(cornerRadius: cornerRadius + 2.5, style: .continuous)
            .strokeBorder(KeyboardPalette.capture, lineWidth: 1.5 + 2 * level)
            .padding(-2.5)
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
            case .slot: SlotChip(state: state)
            case .empty: Color.clear
            }
        }
        // With the neighbours' 6pt touch margins, 12pt from the nearest face: the strip's one gap.
        .padding(.horizontal, 6)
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
                Button("Cancel", action: state.onDiscard).buttonStyle(TextAction())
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
            case let .rewriting(provider):
                label("Rewriting · \(provider)")
                Spacer(minLength: 0)
                Button("Skip", action: state.onSkipRewrite)
                    .buttonStyle(CapsuleAction())
                    .accessibilityLabel("Skip the AI rewrite")
                    .accessibilityHint("Inserts the text without it")
            case let .inserted(text):
                if let notice = state.aiNotice {
                    AINoticeButton(state: state, notice: notice)
                } else {
                    let words = text.split(whereSeparator: \.isWhitespace).count
                    label("\(words) \(words == 1 ? "word" : "words")")
                }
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

/// The receipt's note when the insert is the polished text because the AI rewrite didn't run.
/// It opens the slot list, which gives the whole reason.
private struct AINoticeButton: View {
    let state: KeyboardState
    let notice: AINotice

    var body: some View {
        Button { state.panel = .slots } label: {
            HStack(spacing: 4) {
                Image(systemName: "exclamationmark.circle")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(KeyboardPalette.failure)
                Text(notice.headline)
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(KeyboardPalette.glyph)
                    .lineLimit(2)
                    .minimumScaleFactor(0.85)
                    .multilineTextAlignment(.leading)
            }
            .frame(minHeight: KeyboardStripView.hitSize)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityHint(notice.detail)
    }
}

/// The slot the mic dictates with, beside the mic, when the lane has nothing else to say. A tap
/// opens the slot list.
private struct SlotChip: View {
    let state: KeyboardState

    var body: some View {
        if let slot = state.slot {
            HStack {
                Spacer(minLength: 0)
                Button { state.panel = .slots } label: {
                    HStack(spacing: 4) {
                        Text(slot.name)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(KeyboardPalette.glyph)
                            .lineLimit(1)
                            .minimumScaleFactor(0.85)
                        Image(systemName: "chevron.up.chevron.down")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(KeyboardPalette.secondaryGlyph)
                    }
                    .padding(.horizontal, 10)
                    .frame(height: KeyboardStripView.faceSize)
                    .frame(minHeight: KeyboardStripView.hitSize)
                    .contentShape(.rect)
                }
                .buttonStyle(ChipPress())
                .accessibilityLabel("Dictation slot, \(slot.name)")
                .accessibilityValue(slot.detail)
                .accessibilityHint("Shows your slots. You can also hold the microphone.")
            }
        }
    }
}

private struct ChipPress: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(
                Capsule()
                    .fill(configuration.isPressed ? KeyboardPalette.functionKey : .clear)
                    .frame(height: KeyboardStripView.faceSize)
            )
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
            .frame(minWidth: KeyboardStripView.faceSize, minHeight: KeyboardStripView.faceSize)
            .background(armed ? KeyboardPalette.ink : KeyboardPalette.functionKey, in: .capsule)
            .frame(minHeight: KeyboardStripView.hitSize)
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
                if let notice = rescued.notice {
                    Image(systemName: "exclamationmark.circle")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(KeyboardPalette.failure)
                        .accessibilityLabel(notice.headline)
                }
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

/// Three equal slots split by 24pt hairlines, as Apple's bar is. Text is 16pt, a point under
/// Apple's, because these slots are half as wide (the lane sits between fixed keys); it shrinks to
/// 70% before it truncates. The typed word sits in quotes on the left; a correction in the middle
/// gets a key face, the mark that it is the one Apple would apply, and the hairlines beside that
/// face step aside. Suggestions swap instantly, with no crossfade.
private struct SuggestionRow: View {
    let state: KeyboardState

    var body: some View {
        let suggestions = state.suggestions
        HStack(spacing: 0) {
            ForEach(Array(suggestions.slots.enumerated()), id: \.offset) { index, slot in
                if index > 0 {
                    Rectangle()
                        .fill(suggestions.middleIsCorrection ? .clear : KeyboardPalette.hairline)
                        .frame(width: 0.5, height: 24)
                }
                let marked = index == 1 && suggestions.middleIsCorrection
                Button { state.onSuggestion(slot) } label: {
                    Text(slot.isTyped ? "“\(slot.text)”" : slot.text)
                        .font(.system(size: 16, weight: marked ? .semibold : .regular))
                        .foregroundStyle(KeyboardPalette.glyph)
                        .lineLimit(1)
                        .minimumScaleFactor(0.7)
                        .allowsTightening(true)
                        .padding(.horizontal, 4)
                        // minWidth 0 makes the three slots equal, whatever their words.
                        .frame(minWidth: 0, maxWidth: .infinity, minHeight: KeyboardStripView.faceSize)
                        .background(marked ? KeyboardPalette.letterKey : .clear,
                                    in: RoundedRectangle(cornerRadius: KeyboardStripView.faceRadius, style: .continuous))
                        .frame(minHeight: KeyboardStripView.hitSize)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Self.accessibilityLabel(for: slot))
            }
        }
        .transaction { $0.animation = nil }
    }

    private static func accessibilityLabel(for slot: SuggestionSlots.Slot) -> String {
        switch slot.kind {
        case .typed: "Keep \(slot.text)"
        case .original: "Undo correction, \(slot.text)"
        case .candidate: slot.text
        }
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
            .frame(height: KeyboardStripView.faceSize)
            .background(configuration.isPressed ? KeyboardPalette.pressedLetterKey : KeyboardPalette.letterKey, in: .capsule)
            .shadow(color: KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
            .frame(minHeight: KeyboardStripView.hitSize)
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
            .frame(minHeight: KeyboardStripView.hitSize)
            .contentShape(.rect)
    }
}
#endif
