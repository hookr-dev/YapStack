#if canImport(UIKit)
import SwiftUI
import YapCore

/// The compact dictation face: a level band, the mark (which is the microphone) between two
/// side buttons, and a slim space/delete/return row. It is as tall as the letter rows, so the
/// host's layout never jumps when the face changes.
struct DictationFace: View {
    let state: KeyboardState
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    static let height: CGFloat = 216

    var body: some View {
        VStack(spacing: 0) {
            LevelBand(state: state)
                .frame(height: 56)
            HStack {
                leadingButton
                Spacer(minLength: 0)
                MarkButton(state: state)
                Spacer(minLength: 0)
                trailingButton
            }
            .padding(.horizontal, 20)
            .padding(.top, 8)
            Spacer(minLength: 0)
            BottomRow(state: state)
                .padding(.bottom, 8)
        }
        .frame(height: Self.height)
        .animation(reduceMotion ? .easeInOut(duration: 0.2) : .snappy(duration: 0.26), value: state.phase)
    }

    @ViewBuilder private var leadingButton: some View {
        switch state.phase {
        case .starting, .listening, .paused:
            SideButton(systemImage: "xmark", label: "Discard", action: discard)
        case .finishing:
            SideButton(systemImage: "xmark", label: "Discard", action: {}).disabled(true)
        default:
            SideButton(systemImage: "keyboard", label: "Letters") { state.show(.letters) }
        }
    }

    @ViewBuilder private var trailingButton: some View {
        switch state.phase {
        case let .listening(startedAt):
            TimelineView(.periodic(from: startedAt, by: 1)) { context in
                ElapsedText(seconds: context.date.timeIntervalSince(startedAt), isLive: true)
            }
        case let .paused(elapsed):
            ElapsedText(seconds: elapsed, isLive: false)
        case let .finishing(elapsed):
            ElapsedText(seconds: elapsed, isLive: false)
        case .starting:
            ElapsedText(seconds: 0, isLive: false)
        default:
            SideButton(systemImage: "clock", label: "Recent dictations") { state.phase = .recent }
                .disabled(state.recent.isEmpty || state.phase == .opening || state.phase == .starting)
        }
    }

    private func discard() {
        state.play(.discarded)
        state.onDiscard()
    }
}

private struct ElapsedText: View {
    let seconds: TimeInterval
    let isLive: Bool

    var body: some View {
        let whole = max(0, Int(seconds))
        Text(String(format: "%d:%02d", whole / 60, whole % 60))
            .font(.callout.monospacedDigit())
            .foregroundStyle(isLive ? KeyboardPalette.secondaryGlyph : KeyboardPalette.tertiaryGlyph)
            .frame(width: 44, height: 44)
    }
}

/// A 44pt circular function-key fill: Letters, Discard, Recent.
private struct SideButton: View {
    let systemImage: String
    let label: String
    let action: () -> Void
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 17, weight: .medium))
                .foregroundStyle(KeyboardPalette.glyph)
                .frame(width: 44, height: 44)
                .background(KeyboardPalette.functionKey, in: .circle)
                .shadow(color: KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
                .opacity(isEnabled ? 1 : 0.45)
        }
        .buttonStyle(PressScaleStyle())
        .accessibilityLabel(label)
    }
}

/// 76pt, the app's Stop size. At rest a raised key carrying the mark; while dictating an ink
/// circle with a rounded stop square inside the amber capture ring.
private struct MarkButton: View {
    let state: KeyboardState

    var body: some View {
        Button(action: primaryAction) {
            ZStack {
                if isCapturing {
                    Circle().fill(KeyboardPalette.ink)
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .fill(KeyboardPalette.onInk)
                        .frame(width: 24, height: 24)
                    Circle().strokeBorder(KeyboardPalette.capture, lineWidth: 3).padding(-6)
                } else {
                    Circle().fill(KeyboardPalette.letterKey)
                        .shadow(color: KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
                    Image.yapStackMark.resizable().renderingMode(.template).scaledToFit()
                        .frame(height: 32)
                        .offset(y: 1)
                        .foregroundStyle(isWaiting ? KeyboardPalette.tertiaryGlyph : KeyboardPalette.glyph)
                }
            }
            .frame(width: 76, height: 76)
            .contentShape(.circle)
        }
        .buttonStyle(PressScaleStyle())
        .disabled(isWaiting)
        .accessibilityLabel(isCapturing ? "Stop and insert" : "Dictate")
        .accessibilityHint(isCapturing || state.availability.isReady || state.dictatesHere ? "" : "Opens YapStack once to start the microphone")
    }

    private var isCapturing: Bool {
        switch state.phase {
        case .listening, .paused: true
        default: false
        }
    }

    private var isWaiting: Bool {
        switch state.phase {
        case .opening, .starting, .finishing: true
        default: false
        }
    }

    private func primaryAction() {
        if isCapturing { state.onStop() } else { state.onDictate() }
    }
}

private struct BottomRow: View {
    let state: KeyboardState

    var body: some View {
        HStack(spacing: 6) {
            if state.showsGlobeKey {
                GlobeKey(state: state, width: 44, height: 44)
            }
            CharacterKey(title: "space", width: nil, height: 44, fontSize: 16) { state.onText(" ") }
            DeleteKey(width: 92, height: 44, action: state.onDeleteBackward)
            FunctionKey(label: state.returnKeyTitle ?? "return", width: 92, height: 44, action: { state.onText("\n") }) {
                Text(state.returnKeyTitle ?? "return").font(.system(size: 16))
            }
        }
        .padding(.horizontal, 3)
    }
}

/// The band above the mark: a hint at rest, the app's live level while dictating, and a
/// sweeping line while the phone transcribes.
private struct LevelBand: View {
    let state: KeyboardState

    var body: some View {
        switch state.phase {
        case .idle:
            switch state.availability {
            case .cold:
                ColdHint(dictatesHere: state.dictatesHere)
            case let .ready(until):
                ReadyLine(until: until, end: state.onEndSession)
            }
        case .opening:
            waiting("Waiting for YapStack…")
        case .starting:
            waiting("Starting the microphone…")
        case .listening:
            if state.liveText.isEmpty {
                LevelBars(levels: state.levels, isLive: true)
            } else {
                VStack(spacing: 4) {
                    LiveTextLine(text: state.liveText)
                    LevelBars(levels: state.levels, isLive: true, height: 22)
                }
            }
        case .paused:
            LevelBars(levels: [], isLive: false)
        case .finishing:
            if state.liveText.isEmpty {
                SweepLine()
            } else {
                VStack(spacing: 4) {
                    LiveTextLine(text: state.liveText)
                    SweepLine(height: 22)
                }
            }
        case .recent, .inserted, .kept, .failed:
            Color.clear
        }
    }

    private func waiting(_ text: String) -> some View {
        ZStack {
            LevelBars(levels: Self.placeholder, isLive: false)
                .opacity(0.5)
            Text(text)
                .font(.subheadline)
                .foregroundStyle(KeyboardPalette.secondaryGlyph)
        }
    }

    /// A quiet voice silhouette behind the waiting line, so the band doesn't jump when the
    /// level arrives.
    private static let placeholder: [Double] = (0..<LevelBars.capacity).map { index in
        let position = Double(index) / Double(LevelBars.capacity - 1)
        return 0.25 + 0.45 * sin(position * .pi) * (0.6 + 0.4 * sin(position * 19))
    }
}

/// At rest with no session: what the first tap will do, in one line, and the way around it or
/// who does the listening.
private struct ColdHint: View {
    let dictatesHere: Bool

    var body: some View {
        VStack(spacing: 3) {
            Text(dictatesHere ? "Tap to dictate right here" : "Tap to start · YapStack opens once")
                .font(.subheadline)
                .foregroundStyle(KeyboardPalette.secondaryGlyph)
            Text(dictatesHere ? "Apple speech recognition, on this iPhone" : "or start it from Control Center")
                .font(.footnote)
                .foregroundStyle(KeyboardPalette.tertiaryGlyph)
        }
        .lineLimit(1)
        .minimumScaleFactor(0.85)
        .accessibilityElement(children: .combine)
    }
}

/// At rest with a session: the keyboard dictates in place, for how long, and a way to end it.
/// The countdown redraws once a minute, on the minute boundaries before the deadline.
private struct ReadyLine: View {
    let until: Date?
    let end: () -> Void

    var body: some View {
        HStack(spacing: 4) {
            Spacer(minLength: 0)
            Group {
                if let until {
                    TimelineView(.explicit(MinuteCountdown.timeline(until: until, now: Date()))) { context in
                        line(detail: "dictate here for \(MinuteCountdown.text(until: until, now: context.date))")
                    }
                } else {
                    line(detail: "dictate here until you end it")
                }
            }
            Button("End", action: end)
                .buttonStyle(TextAction())
                .accessibilityLabel("End dictation session")
                .accessibilityHint("Releases the microphone")
            Spacer(minLength: 0)
        }
        .padding(.leading, 8)
    }

    private func line(detail: String) -> some View {
        Text("\(Text("Ready").fontWeight(.semibold).foregroundStyle(KeyboardPalette.glyph)) \(Text("· \(detail)").foregroundStyle(KeyboardPalette.secondaryGlyph))")
            .font(.subheadline)
            .lineLimit(1)
            .minimumScaleFactor(0.85)
            .contentTransition(.numericText(countsDown: true))
    }
}

/// One bar per level sample, newest on the right and in capture amber, older ones fading to grey.
/// Without levels the bars lie flat.
struct LevelBars: View {
    let levels: [Double]
    let isLive: Bool
    var height: CGFloat = 48
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    static let capacity = 47
    private static let barWidth: CGFloat = 3
    private static let gap: CGFloat = 2.5
    private static let flat: CGFloat = 2
    /// 1.2 s of samples at the shared 15 Hz UI rate.
    private static let amberSamples = 18.0

    var body: some View {
        let bars = displayed
        Canvas { context, size in
            for index in 0..<Self.capacity {
                let level = index < Self.capacity - bars.count ? 0 : bars[index - (Self.capacity - bars.count)]
                let height = Self.flat + level * (size.height - Self.flat)
                let rect = CGRect(
                    x: CGFloat(index) * (Self.barWidth + Self.gap),
                    y: (size.height - height) / 2,
                    width: Self.barWidth,
                    height: height
                )
                let age = Double(Self.capacity - 1 - index)
                let amber = isLive ? max(0, 1 - age / Self.amberSamples) : 0
                context.fill(
                    Path(roundedRect: rect, cornerRadius: Self.barWidth / 2, style: .continuous),
                    with: .color(KeyboardPalette.tertiaryGlyph.mix(with: KeyboardPalette.capture, by: amber))
                )
            }
        }
        .frame(width: CGFloat(Self.capacity) * (Self.barWidth + Self.gap) - Self.gap, height: height)
        .accessibilityHidden(true)
    }

    /// Under Reduce Motion the bars hold still and only their height follows the current level.
    private var displayed: [Double] {
        guard isLive, reduceMotion else { return Array(levels.suffix(Self.capacity)) }
        let current = levels.last ?? 0
        return (0..<Self.capacity).map { index in
            current * (0.55 + 0.45 * sin(Double(index) / Double(Self.capacity - 1) * .pi))
        }
    }
}

/// The processing state: a 2pt line with a brighter stretch sweeping across it.
private struct SweepLine: View {
    var height: CGFloat = 48
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        TimelineView(.animation(paused: reduceMotion)) { context in
            Canvas { canvas, size in
                let y = size.height / 2 - 1
                canvas.fill(Path(CGRect(x: 0, y: y, width: size.width, height: 2)),
                            with: .color(KeyboardPalette.tertiaryGlyph))
                let progress = reduceMotion ? 0.5 : context.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.4) / 1.4
                let sweep: CGFloat = 70
                let x = -sweep + (size.width + sweep) * progress
                canvas.fill(Path(CGRect(x: x, y: y, width: sweep, height: 2)),
                            with: .color(KeyboardPalette.secondaryGlyph))
            }
        }
        .frame(height: height)
        .padding(.horizontal, 16)
        .accessibilityLabel("Transcribing")
    }
}

/// The keyboard's own recognizer as it hears: settled words in the label colour, the guess still
/// changing in grey. One line, truncated at the head so the newest words stay in view.
private struct LiveTextLine: View {
    let text: LiveText

    var body: some View {
        let settled = text.settled.trimmingCharacters(in: .whitespaces)
        let volatile = text.volatile.trimmingCharacters(in: .whitespaces)
        let gap = settled.isEmpty || volatile.isEmpty ? "" : " "
        Text("\(Text(settled).foregroundStyle(KeyboardPalette.glyph))\(gap)\(Text(volatile).foregroundStyle(KeyboardPalette.secondaryGlyph))")
            .font(.subheadline)
            .lineLimit(1)
            .truncationMode(.head)
            .padding(.horizontal, 20)
            .frame(maxWidth: .infinity)
            .accessibilityLabel(settled + gap + volatile)
    }
}

struct PressScaleStyle: ButtonStyle {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed && !reduceMotion ? 0.96 : 1)
            .opacity(configuration.isPressed && reduceMotion ? 0.7 : 1)
            .animation(reduceMotion ? .easeInOut(duration: 0.2) : .spring(duration: 0.18, bounce: 0), value: configuration.isPressed)
    }
}
#endif
