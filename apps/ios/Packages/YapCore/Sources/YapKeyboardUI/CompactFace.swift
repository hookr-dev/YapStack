#if canImport(UIKit)
import SwiftUI
import YapCore

/// The compact face, an opt-in for people who mostly dictate: the strip over an 84pt area with a
/// 56pt mic (Stop while recording) on the left, the voice line in the middle, and delete above
/// return on the right. In landscape it keeps a phone's portrait width, centred, so the mic and
/// the keys stay within a thumb's reach of each other.
struct CompactFace: View {
    /// The widest phone in portrait, so the cap only ever applies in landscape.
    static let maxWidth: CGFloat = 440

    let state: KeyboardState
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        HStack(spacing: 12) {
            MicKey(state: state, mic: state.strip.mic, size: CGSize(width: 56, height: 56), cornerRadius: 28,
                   glyphFont: .system(size: 25, weight: .medium), touchMargin: 0)
            VoiceLine(state: state)
                .frame(maxWidth: .infinity)
            VStack(spacing: 6) {
                CompactDeleteKey(state: state)
                Button { state.onKey(.return, nil) } label: {
                    Image(systemName: state.returnKey.symbol).font(.system(size: 17))
                    .foregroundStyle(returnGlyph)
                    .frame(width: 76, height: 34)
                }
                .buttonStyle(returnFace)
                .disabled(!state.returnKeyEnabled)
                .frame(width: 76, height: 34)
                .accessibilityLabel(state.returnKey.label)
            }
        }
        .padding(.horizontal, KeyboardStripView.cornerClearance)
        .frame(maxWidth: Self.maxWidth)
        .frame(maxWidth: .infinity)
        .frame(height: KeyboardState.compactHeight)
        .animation(reduceMotion ? .easeInOut(duration: 0.2) : .snappy(duration: 0.26), value: state.phase)
    }

    private var returnGlyph: Color {
        if !state.returnKeyEnabled { return KeyboardPalette.tertiaryGlyph }
        return state.returnKey.isAction ? KeyboardPalette.onActionKey : KeyboardPalette.glyph
    }

    private var returnFace: KeyFace {
        if !state.returnKeyEnabled { return KeyFace(fill: KeyboardPalette.disabledKey, pressedFill: KeyboardPalette.disabledKey) }
        return state.returnKey.isAction
            ? KeyFace(fill: KeyboardPalette.actionKey, pressedFill: KeyboardPalette.pressedActionKey)
            : KeyFace(fill: KeyboardPalette.letterKey, pressedFill: KeyboardPalette.pressedLetterKey)
    }
}

/// Delete with Apple's repeat: characters after half a second, then whole words.
private struct CompactDeleteKey: View {
    let state: KeyboardState
    @State private var repeatTask: Task<Void, Never>?

    var body: some View {
        Image(systemName: "delete.left")
            .font(.system(size: 17))
            .foregroundStyle(KeyboardPalette.glyph)
            .frame(width: 76, height: 34)
            .background(repeatTask == nil ? KeyboardPalette.letterKey : KeyboardPalette.pressedLetterKey,
                        in: RoundedRectangle(cornerRadius: 8.5, style: .continuous))
            .contentShape(Rectangle())
            .onLongPressGesture(minimumDuration: .infinity, perform: {}, onPressingChanged: { pressing in
                repeatTask?.cancel()
                repeatTask = nil
                guard pressing else { return }
                UIDevice.current.playInputClick()
                repeatTask = Task { @MainActor in
                    var index = 0
                    while !Task.isCancelled {
                        let step = DeleteRepeat.step(index)
                        if step.delay > 0 { try? await Task.sleep(for: .seconds(step.delay)) }
                        guard !Task.isCancelled else { return }
                        state.onDelete(step.unit)
                        index += 1
                    }
                }
            })
            .accessibilityLabel("Delete")
            .accessibilityAddTraits([.isButton, .isKeyboardKey])
            .accessibilityAction { state.onDelete(.character) }
    }
}

/// The middle of the compact face: what a tap will do at rest, the live level and words while
/// dictating, a sweeping line while the phone transcribes.
private struct VoiceLine: View {
    let state: KeyboardState

    var body: some View {
        switch state.phase {
        case .listening:
            if state.liveText.isEmpty {
                LevelBars(levels: state.levels, isLive: true, height: 36, capacity: 30)
            } else {
                VStack(spacing: 4) {
                    LiveTextLine(text: state.liveText)
                    LevelBars(levels: state.levels, isLive: true, height: 18, capacity: 30)
                }
            }
        case .paused:
            LevelBars(levels: [], isLive: false, height: 36, capacity: 30)
        case .finishing:
            if state.liveText.isEmpty {
                SweepLine(height: 36)
            } else {
                VStack(spacing: 4) {
                    LiveTextLine(text: state.liveText)
                    SweepLine(height: 18)
                }
            }
        case let .rewriting(provider):
            VStack(spacing: 4) {
                hint("Rewriting with \(provider)…")
                SweepLine(height: 18)
            }
        case .opening:
            hint("Waiting for YapStack…")
        case .starting:
            hint("Starting the microphone…")
        default:
            // A rescued dictation outranks a failure, as in the strip's chip.
            if state.rescued == nil, let failure = state.failure {
                Explanation(headline: failure.headline, detail: failure.detail)
            } else if state.strip.lane == .warning, let warning = state.warning {
                Explanation(headline: warning.message, detail: warning.detail)
            } else {
                switch state.availability {
                case .cold: ColdHint(dictatesHere: state.dictatesHere)
                case let .ready(until): ReadyLine(until: until, end: state.onEndSession)
                }
            }
        }
    }

    private func hint(_ text: String) -> some View {
        Text(text)
            .font(.subheadline)
            .foregroundStyle(KeyboardPalette.secondaryGlyph)
            .lineLimit(1)
            .minimumScaleFactor(0.85)
    }
}

/// A key face for the compact face's delete and return.
struct KeyFace: ButtonStyle {
    let fill: Color
    let pressedFill: Color

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? pressedFill : fill, in: RoundedRectangle(cornerRadius: 8.5, style: .continuous))
            .contentShape(Rectangle())
    }
}

/// The whole sentence behind the strip's short error or warning, in place of the hint about the
/// next tap: that tap would only meet the same problem.
private struct Explanation: View {
    let headline: String
    let detail: String

    var body: some View {
        VStack(spacing: 3) {
            Text(headline)
                .font(.subheadline)
                .foregroundStyle(KeyboardPalette.glyph)
            Text(detail)
                .font(.footnote)
                .foregroundStyle(KeyboardPalette.secondaryGlyph)
        }
        .multilineTextAlignment(.center)
        .lineLimit(2)
        .minimumScaleFactor(0.85)
        .accessibilityHidden(true)
    }
}

/// At rest with no session: what the first tap will do, in one line, and the way around it or
/// who does the listening.
private struct ColdHint: View {
    let dictatesHere: Bool

    var body: some View {
        VStack(spacing: 3) {
            Text(dictatesHere ? "Tap to dictate here" : "Tap to start · YapStack opens once")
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
    var capacity = 47
    /// Narrower than its full width when the space is short, dropping the oldest bars.
    var yieldsWidth = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private static let barWidth: CGFloat = 3
    private static let gap: CGFloat = 2.5
    private static let flat: CGFloat = 2
    /// 1.2 s of samples at the shared 15 Hz UI rate.
    private static let amberSamples = 18.0

    var body: some View {
        let bars = displayed
        Canvas { context, size in
            for index in 0..<capacity {
                let level = index < capacity - bars.count ? 0 : bars[index - (capacity - bars.count)]
                let height = Self.flat + level * (size.height - Self.flat)
                // Laid out from the right, so a narrower frame clips the oldest bars.
                let rect = CGRect(
                    x: size.width - CGFloat(capacity - index) * (Self.barWidth + Self.gap) + Self.gap,
                    y: (size.height - height) / 2,
                    width: Self.barWidth,
                    height: height
                )
                let age = Double(capacity - 1 - index)
                let amber = isLive ? max(0, 1 - age / Self.amberSamples) : 0
                context.fill(
                    Path(roundedRect: rect, cornerRadius: Self.barWidth / 2, style: .continuous),
                    with: .color(KeyboardPalette.tertiaryGlyph.mix(with: KeyboardPalette.capture, by: amber))
                )
            }
        }
        .frame(minWidth: yieldsWidth ? 0 : width, maxWidth: width)
        .frame(height: height)
        .clipped()
        .accessibilityHidden(true)
    }

    private var width: CGFloat { CGFloat(capacity) * (Self.barWidth + Self.gap) - Self.gap }

    /// Under Reduce Motion the bars hold still and only their height follows the current level.
    private var displayed: [Double] {
        guard isLive, reduceMotion else { return Array(levels.suffix(capacity)) }
        let current = levels.last ?? 0
        return (0..<capacity).map { index in
            current * (0.55 + 0.45 * sin(Double(index) / Double(capacity - 1) * .pi))
        }
    }
}

/// The processing state: a 2pt line with a brighter stretch sweeping across it.
struct SweepLine: View {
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
struct LiveTextLine: View {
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
