import ActivityKit
import SwiftUI
import WidgetKit
import YapCore
import YapKeyboardUI

/// The iPhone twin of the Mac notch: one true-black object, from the compact island to the Lock
/// Screen card. Amber means capture in progress and nothing else.
struct CaptureLiveActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: CaptureActivityAttributes.self) { context in
            LockScreenCard(presentation: context.presentation)
                .activityBackgroundTint(.black)
                .activitySystemActionForegroundColor(.white)
        } dynamicIsland: { context in
            let presentation = context.presentation
            // Nothing sits in the top corners, where the island's radius crowds content: the mark
            // hangs centred under the camera, and the title, clock and controls share the full-width
            // bottom region, so the subtitle never truncates beside the clock.
            return DynamicIsland {
                DynamicIslandExpandedRegion(.center) {
                    Mark(height: 14)
                        .opacity(0.5)
                }
                DynamicIslandExpandedRegion(.bottom) {
                    VStack(alignment: .leading, spacing: 12) {
                        HStack(alignment: .firstTextBaseline) {
                            ActivityTitle(presentation: presentation)
                                .layoutPriority(1)
                            Spacer(minLength: 8)
                            ActivityClock(presentation: presentation, size: 28, weight: .medium)
                        }
                        ActivityControls(presentation: presentation)
                    }
                    .padding(.horizontal, 8)
                }
            } compactLeading: {
                CompactLeading(presentation: presentation)
            } compactTrailing: {
                CompactTrailing(presentation: presentation)
            } minimal: {
                Minimal(presentation: presentation)
            }
            .keylineTint(.capture)
        }
    }
}

/// What every presentation reads: the kind, the phase and the coarse level bars.
struct ActivityPresentation {
    typealias Phase = CaptureActivityAttributes.Phase

    let kind: CaptureActivityAttributes.Kind
    let startedAt: Date
    let phase: Phase
    let bars: [UInt8]
    /// Past its stale date: the app wasn't there to end it, so it claims nothing.
    var isStale = false

    var isLive: Bool {
        if case .live = phase { true } else { false }
    }

    var title: String {
        switch (kind, phase) {
        case (_, let .saved(duration, _)): "Saved · \(duration.clockText)"
        case (.dictation, .ready) where isStale: "Keyboard dictation ended"
        case (.dictation, .ready): "Keyboard dictation"
        case (.dictation, _): "Dictating"
        case (.meeting, _): "Meeting"
        case (.voiceNote, _): "Voice note"
        }
    }
}

extension ActivityViewContext<CaptureActivityAttributes> {
    var presentation: ActivityPresentation {
        ActivityPresentation(
            kind: attributes.kind, startedAt: attributes.startedAt, phase: state.phase, bars: state.bars, isStale: isStale
        )
    }
}

// MARK: Shared pieces

private struct Mark: View {
    var height: CGFloat = 16
    var color: Color = .white

    var body: some View {
        Image.yapStackMark
            .resizable()
            .renderingMode(.template)
            .scaledToFit()
            .frame(height: height)
            .foregroundStyle(color)
            .accessibilityHidden(true)
    }
}

/// Elapsed time from `since`, frozen when paused or saved.
private struct ActivityClock: View {
    let presentation: ActivityPresentation
    let size: CGFloat
    let weight: Font.Weight

    var body: some View {
        Group {
            switch presentation.phase {
            case let .live(since):
                Text(timerInterval: since...Date.distantFuture, countsDown: false)
                    .foregroundStyle(.white)
            case let .paused(elapsed):
                Text(elapsed.clockText)
                    .foregroundStyle(.white.opacity(0.6))
            case .ready, .saved:
                EmptyView()
            }
        }
        .font(.system(size: size, weight: weight).monospacedDigit())
        .multilineTextAlignment(.trailing)
        .contentTransition(.numericText())
    }
}

private struct ActivityTitle: View {
    let presentation: ActivityPresentation

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(presentation.title)
                .font(.headline)
                .foregroundStyle(.white)
            subtitle
                .font(.footnote)
                .foregroundStyle(.white.opacity(0.6))
        }
        .lineLimit(1)
    }

    @ViewBuilder private var subtitle: some View {
        switch (presentation.kind, presentation.phase) {
        case (_, .ready) where presentation.isStale:
            Text("Microphone off")
        case let (_, .ready(until?)):
            Text("Ready · ends in \(Text(timerInterval: Date()...until, countsDown: true))")
        case (_, .ready(nil)):
            Text("Ready · until you end it")
        case (_, .saved(_, .transcribing)) where presentation.isStale:
            Text("Open YapStack to transcribe")
        case (_, .saved(_, .transcribing)):
            Text("Transcribing")
        case (_, .saved(_, .ready)):
            Text("Transcript ready")
        case (_, .saved(_, .failed)):
            Text("No transcript yet. Audio kept.")
        case (.dictation, .live):
            Text("Into the app you're using")
        case (_, .paused):
            Text("Paused · started \(presentation.startedAt, format: .dateTime.hour().minute())")
        default:
            Text("Started \(presentation.startedAt, format: .dateTime.hour().minute())")
        }
    }
}

/// The level strip plus the single interactive element: Pause/Resume while recording, End while
/// keyboard dictation is ready.
private struct ActivityControls: View {
    let presentation: ActivityPresentation

    var body: some View {
        HStack(spacing: 12) {
            switch presentation.phase {
            case .ready where presentation.isStale:
                Text("Tap the mic on the YapStack keyboard to start again.")
                    .font(.subheadline)
                    .foregroundStyle(.white.opacity(0.6))
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button(intent: EndDictationSessionIntent()) {
                    Label("Dismiss", systemImage: "xmark")
                }
                .buttonStyle(IslandCapsule())
            case .ready:
                Text("Dictate from the YapStack keyboard.")
                    .font(.subheadline)
                    .foregroundStyle(.white.opacity(0.6))
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button(intent: EndDictationSessionIntent()) {
                    Label("End", systemImage: "xmark")
                }
                .buttonStyle(IslandCapsule())
            case .live, .paused:
                ActivityLevelStrip(presentation: presentation)
                    .frame(height: 24)
                Button(intent: TogglePauseIntent()) {
                    if presentation.isLive {
                        Label("Pause", systemImage: "pause.fill")
                    } else {
                        Label("Resume", systemImage: "play.fill")
                    }
                }
                .buttonStyle(IslandCapsule())
            case .saved:
                EmptyView()
            }
        }
    }
}

private struct IslandCapsule: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(.white)
            .padding(.horizontal, 16)
            .frame(height: 44)
            .background(.white.opacity(configuration.isPressed ? 0.28 : 0.18), in: .capsule)
    }
}

/// One bar per coarse level, newest on the right in capture amber. Paused, saved, or on an
/// always-on display (where the system stops animating) it lies flat, so it never shows stale peaks.
private struct ActivityLevelStrip: View {
    let presentation: ActivityPresentation
    @Environment(\.isLuminanceReduced) private var isLuminanceReduced

    var body: some View {
        let isFlat = !presentation.isLive || isLuminanceReduced
        Canvas { context, size in
            let count = CoarseLevels.barCount
            let barWidth: CGFloat = 3
            let gap = (size.width - CGFloat(count) * barWidth) / CGFloat(count - 1)
            let bars = Array(repeating: UInt8(0), count: max(0, count - presentation.bars.count)) + presentation.bars.suffix(count)
            for (index, bar) in bars.enumerated() {
                let level = isFlat ? 0 : CGFloat(bar) / CGFloat(CoarseLevels.steps)
                let height = 2 + level * (size.height - 2)
                let rect = CGRect(x: CGFloat(index) * (barWidth + gap), y: (size.height - height) / 2, width: barWidth, height: height)
                let age = Double(count - 1 - index)
                let amber = isFlat ? 0 : max(0, 1 - age / 6)
                context.fill(
                    Path(roundedRect: rect, cornerRadius: barWidth / 2),
                    with: .color(Color.white.opacity(isFlat ? 0.4 : 0.35).mix(with: .capture, by: amber))
                )
            }
        }
        .accessibilityHidden(true)
    }
}

/// Three bars from the newest levels: the island's live glyph.
private struct LevelGlyph: View {
    let bars: [UInt8]

    var body: some View {
        HStack(spacing: 2) {
            ForEach(Array(bars.suffix(3).enumerated()), id: \.offset) { _, bar in
                Capsule()
                    .fill(.capture)
                    .frame(width: 2.5, height: 4 + 8 * CGFloat(bar) / CGFloat(CoarseLevels.steps))
            }
        }
        .frame(height: 12)
        .accessibilityHidden(true)
    }
}

// MARK: Island

private struct CompactLeading: View {
    let presentation: ActivityPresentation

    var body: some View {
        HStack(spacing: 5) {
            switch (presentation.kind, presentation.phase) {
            case (.dictation, .ready):
                Mark()
            case (.dictation, .live):
                Circle().fill(.capture).frame(width: 7, height: 7)
                Mark()
            case (_, .live):
                Circle().fill(.capture).frame(width: 7, height: 7)
                LevelGlyph(bars: presentation.bars)
            case (_, .paused):
                Circle().strokeBorder(.white.opacity(0.6), lineWidth: 1.5).frame(width: 7, height: 7)
                Image(systemName: "pause.fill").font(.system(size: 11, weight: .bold)).foregroundStyle(.white)
            case (_, .saved(_, .transcribing)) where presentation.isStale:
                Image(systemName: "waveform").foregroundStyle(.white.opacity(0.6))
            case (_, .saved(_, .transcribing)):
                Image(systemName: "waveform").foregroundStyle(.white).symbolEffect(.variableColor.iterative)
            case (_, .saved), (_, .ready):
                Image(systemName: "checkmark").foregroundStyle(.white)
            }
        }
        .padding(.leading, 4)
    }
}

private struct CompactTrailing: View {
    let presentation: ActivityPresentation

    var body: some View {
        switch presentation.phase {
        case .ready:
            Text("Ready")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(.white.opacity(0.6))
        case .live, .paused:
            ActivityClock(presentation: presentation, size: 15, weight: .semibold)
                .frame(maxWidth: 52)
        case let .saved(duration, _):
            Text(duration.clockText)
                .font(.system(size: 15, weight: .semibold).monospacedDigit())
                .foregroundStyle(.white.opacity(0.6))
        }
    }
}

private struct Minimal: View {
    let presentation: ActivityPresentation

    var body: some View {
        switch presentation.phase {
        case .live:
            LevelGlyph(bars: presentation.bars)
        case .paused:
            Image(systemName: "pause.fill").font(.system(size: 11, weight: .bold)).foregroundStyle(.white)
        case .ready:
            Mark(height: 14)
        case .saved(_, .transcribing) where presentation.isStale:
            Image(systemName: "waveform").foregroundStyle(.white.opacity(0.6))
        case .saved(_, .transcribing):
            Image(systemName: "waveform").foregroundStyle(.white).symbolEffect(.variableColor.iterative)
        case .saved:
            Image(systemName: "checkmark").foregroundStyle(.white)
        }
    }
}

// MARK: Lock Screen

/// The island poured onto the Lock Screen: a black card with 16pt margins. Never transcript text.
/// The mark leads the level strip as the live indicator (amber while capturing, dimmed when
/// paused) instead of sitting in the top corner, where the card's radius crowds it.
struct LockScreenCard: View {
    let presentation: ActivityPresentation

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top) {
                ActivityTitle(presentation: presentation)
                    .layoutPriority(1)
                Spacer(minLength: 8)
                ActivityClock(presentation: presentation, size: 34, weight: .light)
            }
            switch presentation.phase {
            case .live, .paused:
                HStack(spacing: 10) {
                    Mark(height: 18, color: presentation.isLive ? .capture : .white.opacity(0.6))
                    ActivityControls(presentation: presentation)
                }
            case .ready:
                ActivityControls(presentation: presentation)
            case .saved:
                EmptyView()
            }
        }
        .padding(16)
    }
}
