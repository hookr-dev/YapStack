#if canImport(UIKit)
import SwiftUI
import YapCore

/// The strip over either face, 40pt tall, or 32pt under the system's glass
/// (`KeyboardState.stripHeight`). Its slots are fixed and only their content changes
/// (`KeyboardStrip` decides it): the mark and the face key, the lane, recents or pause, the mic.
///
/// One system for every item: a touch frame 44pt wide and the strip's height tall (`touchHeight`)
/// around a 32pt face, all on the strip's centre line, glyphs at 17pt regular (the system toolbar
/// size). The outermost faces sit as far from the glass's side edges as every face sits below its
/// top edge in portrait (`cornerClearance`), with concentric corners there. Neighbouring faces,
/// and the lane's content, are 12pt apart.
struct KeyboardStripView: View {
    let state: KeyboardState
    /// The compact face carries its own large mic, so the strip leaves that slot out.
    var showsMic = true

    static let largestTypeSize = DynamicTypeSize.large
    /// The touch frame of every strip item.
    nonisolated static let hitSize: CGFloat = 44
    /// The visible face of every strip item: key faces, the mic, the lane's capsules and chips.
    static let faceSize: CGFloat = 32
    /// The keys' corner radius, shared by every strip face that isn't a capsule.
    static let faceRadius: CGFloat = 8.5
    static let glyphFont = Font.system(size: 17, weight: .regular)
    /// The mic's face is wider than tall, so it reads as the strip's one key.
    static let micFaceWidth: CGFloat = 44
    /// From the glass's side edges to the outermost faces: the same gap as from the glass's top
    /// edge to every face in portrait, so the corner faces sit evenly in the glass's corners.
    /// iOS 27 draws 17pt of its own glass above the keyboard's view, where nothing can be drawn,
    /// so the top gap can't be smaller and the sides match it.
    static let cornerClearance: CGFloat = KeyGrid.Metrics.systemBand
    /// The keyboard glass's top corners, measured on an iPhone 18 Pro on iOS 27.2: a continuous
    /// curve that fits a 27pt circle.
    static let glassCornerRadius: CGFloat = 27
    /// The outermost faces sit in the glass's top corners, so their corners are concentric with
    /// it: the glass's radius less the gap.
    static let cornerFaceRadius: CGFloat = glassCornerRadius - cornerClearance
    /// From the glass edge to the outermost touch frames: the key grid's side inset.
    static let edgeInset: CGFloat = cornerClearance - (hitSize - faceSize) / 2

    var body: some View {
        if state.fieldKeyboard.isDigitPad {
            // Only a decimal pad without the system's globe keeps a strip, to carry the globe.
            HStack(spacing: 0) {
                GlobeKey(state: state, width: Self.faceSize, height: Self.faceSize)
                    .frame(width: Self.hitSize, height: state.stripHeight)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, Self.edgeInset)
            .frame(height: state.stripHeight)
        } else {
            fullStrip
        }
    }

    private var fullStrip: some View {
        let strip = state.strip
        return HStack(spacing: 0) {
            StripKey(systemImage: nil, label: "YapStack menu", isActive: state.panel == .menu, faceRadius: Self.cornerFaceRadius) {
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
                    .frame(width: Self.hitSize, height: state.stripHeight)
            }
            StripLane(state: state, strip: strip)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            companion(strip.companion)
                .frame(width: Self.hitSize)
            if showsMic {
                MicKey(state: state, mic: strip.mic)
            }
        }
        .padding(.horizontal, Self.edgeInset)
        .frame(height: state.stripHeight)
        .environment(\.touchHeight, state.stripHeight)
        // A fixed bar, like the system keyboard's suggestion bar, which doesn't grow with
        // Dynamic Type either: past the default size its labels would no longer fit beside their
        // actions on the narrowest iPhone.
        .dynamicTypeSize(...Self.largestTypeSize)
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

extension EnvironmentValues {
    /// The height of a touch frame. In the strip it is the strip's own height: a taller frame
    /// would hang outside the keyboard's view, where it gets no touches and VoiceOver reports it
    /// in the view's coordinates instead of the screen's.
    @Entry var touchHeight: CGFloat = KeyboardStripView.hitSize
}

/// A 32pt key face in a 44pt touch frame. Plain glyph at rest; the face shows when pressed or
/// when its panel is open.
private struct StripKey<Glyph: View>: View {
    let systemImage: String?
    let label: String
    var isActive = false
    var faceRadius = KeyboardStripView.faceRadius
    let action: () -> Void
    @ViewBuilder var glyph: Glyph
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.touchHeight) private var touchHeight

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
                        in: RoundedRectangle(cornerRadius: faceRadius, style: .continuous))
            .frame(width: KeyboardStripView.hitSize, height: touchHeight)
            .contentShape(.rect)
        }
        .buttonStyle(StripPress(faceRadius: faceRadius))
        .accessibilityLabel(label)
    }
}

private extension StripKey where Glyph == EmptyView {
    init(systemImage: String, label: String, isActive: Bool = false, action: @escaping () -> Void) {
        self.init(systemImage: systemImage, label: label, isActive: isActive, action: action) { EmptyView() }
    }
}

private struct StripPress: ButtonStyle {
    let faceRadius: CGFloat

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(
                RoundedRectangle(cornerRadius: faceRadius, style: .continuous)
                    .fill(configuration.isPressed ? KeyboardPalette.functionKey : .clear)
                    .frame(width: KeyboardStripView.faceSize, height: KeyboardStripView.faceSize)
            )
    }
}

/// The one filled key: amber, the capture colour, with a black glyph, as on the action return key.
/// It never moves: the microphone becomes a Stop square, then a ring while YapStack opens or the
/// phone transcribes, so recording reads by shape and not by colour alone. In the strip it is a
/// 44×32pt face in the glass's top corner, its corners concentric with the glass's, inside a touch
/// frame 6pt bigger on every side.
struct MicKey: View {
    let state: KeyboardState
    let mic: KeyboardStrip.MicKey
    var size = CGSize(width: KeyboardStripView.micFaceWidth, height: KeyboardStripView.faceSize)
    var cornerRadius: CGFloat = KeyboardStripView.cornerFaceRadius
    var glyphFont = KeyboardStripView.glyphFont
    /// Touch area beyond the face on each side.
    var touchMargin: CGFloat = (KeyboardStripView.hitSize - KeyboardStripView.faceSize) / 2
    /// Set when a long press opened the slot list, so the release that ends it doesn't dictate.
    @State private var longPressed = false
    @Environment(\.touchHeight) private var touchHeight

    var body: some View {
        Button(action: action) {
            ZStack {
                switch mic {
                case .microphone:
                    Image(systemName: "mic.fill")
                        .font(glyphFont)
                        .foregroundStyle(KeyboardPalette.onActionKey)
                case .stop:
                    RoundedRectangle(cornerRadius: 3, style: .continuous)
                        .fill(KeyboardPalette.onActionKey)
                        .frame(width: size.height * 0.36, height: size.height * 0.36)
                    LevelRing(level: state.levels.last ?? 0, cornerRadius: cornerRadius)
                case .processing:
                    ProcessingRing(size: size.height * 0.5)
                }
            }
            .frame(width: size.width, height: size.height)
            .background { MicFace(size: size, cornerRadius: cornerRadius) }
            .padding(.horizontal, touchMargin)
            .padding(.vertical, min(touchMargin, max(0, (touchHeight - size.height) / 2)))
            .frame(minWidth: KeyboardStripView.hitSize, minHeight: touchHeight)
            .contentShape(.rect)
        }
        .buttonStyle(MicPress())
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

/// The amber face, darkened in light and lightened in dark while pressed, as the return key's is.
private struct MicFace: View {
    let size: CGSize
    let cornerRadius: CGFloat
    @Environment(\.micPressed) private var pressed

    var body: some View {
        RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
            .fill(pressed ? KeyboardPalette.pressedActionKey : KeyboardPalette.actionKey)
            .frame(width: size.width, height: size.height)
    }
}

private struct MicPress: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.environment(\.micPressed, configuration.isPressed)
    }
}

private extension EnvironmentValues {
    @Entry var micPressed = false
}

/// The level while recording: a concentric ring around the face, apart from it by a hairline gap
/// so it doesn't merge into the amber, its weight following the level.
private struct LevelRing: View {
    let level: Double
    let cornerRadius: CGFloat

    var body: some View {
        RoundedRectangle(cornerRadius: cornerRadius + 4, style: .continuous)
            .strokeBorder(KeyboardPalette.capture, lineWidth: 1.5 + 1.5 * level)
            .padding(-4)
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
                .stroke(KeyboardPalette.onActionKey, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                .rotationEffect(.degrees(reduceMotion ? 0 : turn))
                .frame(width: size, height: size)
        }
    }
}

// MARK: Lane

private struct StripLane: View {
    let state: KeyboardState
    let strip: KeyboardStrip

    var body: some View {
        Group {
            switch strip.lane {
            case .dictation: DictationStatusLine(state: state, showsProgress: strip.showsProgress)
            case .rescued: RescuedChip(state: state)
            case .warning: WarningLine(state: state)
            case .suggestions: SuggestionRow(state: state)
            case .slot: SlotChip(state: state)
            case .empty: Color.clear
            }
        }
        // With the neighbours' 6pt touch margins, 12pt from the nearest face: the strip's one gap.
        .padding(.horizontal, 6)
        // Nothing in the lane draws over the keys, whatever the text size.
        .frame(maxHeight: state.stripHeight)
        .clipped()
    }
}

/// Status while dictating, and the receipt after: cancel, time, level; or words and Undo. On the
/// compact face (`showsProgress` false) the face under the strip draws the status and the level.
private struct DictationStatusLine: View {
    let state: KeyboardState
    let showsProgress: Bool

    var body: some View {
        HStack(spacing: 6) {
            switch state.phase {
            case .opening:
                if showsProgress {
                    FittingLabel(["Opening YapStack…", "Opening…"]).accessibilityLabel("Opening YapStack")
                }
                Spacer(minLength: 0)
                Button("Cancel", action: state.onDiscard).buttonStyle(TextAction())
            case .starting:
                CancelButton(state: state)
                if showsProgress { label("Starting…") }
                Spacer(minLength: 0)
            case let .listening(startedAt):
                CancelButton(state: state)
                if state.discardConfirmation.armedAt == nil {
                    TimelineView(.periodic(from: startedAt, by: 1)) { context in
                        Elapsed(seconds: context.date.timeIntervalSince(startedAt))
                    }
                    .layoutPriority(1)
                    if showsProgress {
                        LevelBars(levels: state.levels, isLive: true, height: 20, capacity: 18, yieldsWidth: true)
                    }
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
                if showsProgress {
                    FittingLabel(["Rewriting · \(provider)", "Rewriting…"])
                        .accessibilityLabel("Rewriting with \(provider)")
                }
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
    @Environment(\.touchHeight) private var touchHeight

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
            .frame(minHeight: touchHeight)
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
    @Environment(\.touchHeight) private var touchHeight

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
                    .frame(minHeight: touchHeight)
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
    @Environment(\.touchHeight) private var touchHeight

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
            .frame(minHeight: touchHeight)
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

/// The recording time, which never shrinks or truncates: the level bars beside it give way first.
private struct Elapsed: View {
    let seconds: TimeInterval

    var body: some View {
        let whole = max(0, Int(seconds))
        Text(String(format: "%d:%02d", whole / 60, whole % 60))
            .font(.subheadline.monospacedDigit().weight(.semibold))
            .foregroundStyle(KeyboardPalette.glyph)
            .fixedSize()
    }
}

/// One line of status in the first of its wordings that fits the lane, longest first, so a
/// narrow strip gets a shorter phrase rather than a truncated one.
private struct FittingLabel: View {
    let candidates: [String]

    init(_ candidates: [String]) {
        self.candidates = candidates
    }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            ForEach(candidates, id: \.self) { text in
                Text(text)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(KeyboardPalette.glyph)
                    .lineLimit(1)
                    .minimumScaleFactor(0.85)
            }
        }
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
                    .accessibilityHidden(true)
                // At larger text sizes it shrinks rather than break a word or outgrow the strip.
                Text(failure.stripLabel)
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(KeyboardPalette.glyph)
                    .lineLimit(2)
                    .minimumScaleFactor(0.85)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityLabel(failure.sentence)
                Button(failure.action.title) { state.onFailureAction(failure.action) }
                    .buttonStyle(CapsuleAction())
                    .accessibilityLabel(failure.action.accessibilityLabel)
                    .accessibilityHint(failure.detail)
            }
        }
    }
}

/// One line and its action: dictation needs something the keyboard can't fix by itself.
private struct WarningLine: View {
    let state: KeyboardState

    var body: some View {
        HStack(spacing: 6) {
            if let warning = state.warning {
                // The sentence where it fits in the strip's two lines; otherwise a shorter one.
                ViewThatFits(in: .vertical) {
                    Text(warning.message).fixedSize(horizontal: false, vertical: true)
                    Text(warning.shortMessage).lineLimit(2).minimumScaleFactor(0.85)
                }
                .font(.footnote)
                .foregroundStyle(KeyboardPalette.secondaryGlyph)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(warning.message)
            }
            Button("Settings", action: state.onOpenSettings)
                .buttonStyle(CapsuleAction())
                .accessibilityLabel("Open Settings")
                .accessibilityHint(state.warning?.detail ?? "")
        }
    }
}

extension KeyboardStrip.Warning {
    var message: String {
        switch self {
        case .fullAccess: "Allow Full Access to dictate"
        }
    }

    var shortMessage: String {
        switch self {
        case .fullAccess: "Full Access off"
        }
    }

    /// Where to fix it, under the strip on the compact face.
    var detail: String {
        switch self {
        case .fullAccess: "Tap Settings, then Keyboards › Allow Full Access."
        }
    }
}

/// Three equal slots split by 24pt hairlines, as Apple's bar is. Text is 16pt, a point under
/// Apple's, because these slots are half as wide (the lane sits between fixed keys). When a word
/// doesn't fit, all three shrink together, to 70% at most, so the row keeps one size; past that
/// the long word truncates. The typed word sits in quotes on the left; a correction in the middle
/// gets a key face, the mark that it is the one Apple would apply, and the hairlines beside that
/// face step aside. Suggestions swap instantly, with no crossfade.
private struct SuggestionRow: View {
    let state: KeyboardState
    @State private var width: CGFloat = 0
    @Environment(\.touchHeight) private var touchHeight

    private static let fontSize: CGFloat = 16
    private static let minimumScale: CGFloat = 0.7
    private static let textInset: CGFloat = 4

    var body: some View {
        let suggestions = state.suggestions
        let scale = Self.scale(for: suggestions, width: width)
        HStack(spacing: 0) {
            ForEach(Array(suggestions.slots.enumerated()), id: \.offset) { index, slot in
                if index > 0 {
                    Rectangle()
                        .fill(suggestions.middleIsCorrection ? .clear : KeyboardPalette.hairline)
                        .frame(width: 0.5, height: 24)
                }
                let marked = index == 1 && suggestions.middleIsCorrection
                Button { state.onSuggestion(slot) } label: {
                    Text(Self.displayed(slot))
                        .font(.system(size: Self.fontSize * scale, weight: marked ? .semibold : .regular))
                        .foregroundStyle(KeyboardPalette.glyph)
                        .lineLimit(1)
                        .allowsTightening(true)
                        .padding(.horizontal, Self.textInset)
                        // minWidth 0 makes the three slots equal, whatever their words.
                        .frame(minWidth: 0, maxWidth: .infinity, minHeight: KeyboardStripView.faceSize)
                        .background(marked ? KeyboardPalette.raisedControl : .clear,
                                    in: RoundedRectangle(cornerRadius: KeyboardStripView.faceRadius, style: .continuous))
                        .frame(minHeight: touchHeight)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Self.accessibilityLabel(for: slot))
            }
        }
        .transaction { $0.animation = nil }
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
    }

    private static func displayed(_ slot: SuggestionSlots.Slot) -> String {
        slot.isTyped ? "“\(slot.text)”" : slot.text
    }

    /// The largest size, in half points, at which every word fits its slot. Each size is measured
    /// on its own: San Francisco tracks wider as it gets smaller, so widths don't scale linearly.
    private static func scale(for suggestions: SuggestionSlots, width: CGFloat) -> CGFloat {
        let slots = suggestions.slots
        guard width > 0, !slots.isEmpty else { return 1 }
        let room = (width - CGFloat(slots.count - 1) * 0.5) / CGFloat(slots.count) - 2 * textInset
        func fits(_ size: CGFloat) -> Bool {
            slots.enumerated().allSatisfy { index, slot in
                let weight: UIFont.Weight = index == 1 && suggestions.middleIsCorrection ? .semibold : .regular
                let font = UIFont.systemFont(ofSize: size, weight: weight)
                return (displayed(slot) as NSString).size(withAttributes: [.font: font]).width <= room
            }
        }
        var size = fontSize
        while size > fontSize * minimumScale, !fits(size) { size -= 0.5 }
        return max(minimumScale, size / fontSize)
    }

    private static func accessibilityLabel(for slot: SuggestionSlots.Slot) -> String {
        switch slot.kind {
        case .typed: "Keep \(slot.text)"
        case .original: "Undo correction, \(slot.text)"
        case .candidate: slot.text
        }
    }
}

/// A raised capsule, like a key: Undo, Insert, Settings.
struct CapsuleAction: ButtonStyle {
    @Environment(\.touchHeight) private var touchHeight

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(KeyboardPalette.glyph)
            .lineLimit(1)
            .fixedSize()
            .padding(.horizontal, 12)
            .frame(height: KeyboardStripView.faceSize)
            .background(configuration.isPressed ? KeyboardPalette.pressedRaisedControl : KeyboardPalette.raisedControl, in: .capsule)
            .shadow(color: KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
            .frame(minHeight: touchHeight)
            .contentShape(.capsule)
    }
}

/// A quiet text button: Cancel, Done.
struct TextAction: ButtonStyle {
    @Environment(\.touchHeight) private var touchHeight

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(KeyboardPalette.secondaryGlyph)
            .opacity(configuration.isPressed ? 0.5 : 1)
            .padding(.horizontal, 8)
            .frame(minHeight: touchHeight)
            .contentShape(.rect)
    }
}
#endif
