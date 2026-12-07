import SwiftUI
import YapCore

/// One recording, laid out like the desktop's session row: kind glyph, title and pin on the
/// first line, "2h ago · 48 min" under it. A recording without a transcript says why.
struct LibraryRow: View {
    let recording: Recording

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                // The desktop's Mic marks a recorded session; every iPhone recording is one.
                Image(systemName: "mic")
                    .font(.subheadline)
                    .foregroundStyle(.inkSecondary)
                    .accessibilityHidden(true)
                Text(recording.title)
                    .font(.body.weight(.medium))
                    .foregroundStyle(.ink)
                    .lineLimit(1)
                    .layoutPriority(1)
                if recording.isPinned {
                    Image(systemName: "pin")
                        .font(.caption)
                        .foregroundStyle(.inkSecondary)
                        .accessibilityLabel("Pinned")
                }
                Spacer(minLength: 0)
            }
            TimelineView(.everyMinute) { timeline in
                Text(LibrarySections(now: timeline.date).detail(for: recording))
                    .font(.subheadline.monospacedDigit())
                    .foregroundStyle(.inkSecondary)
                    .lineLimit(1)
            }
            if !hasTranscript {
                Text(recording.state.statusLine)
                    .font(.subheadline)
                    .foregroundStyle(.inkSecondary)
                    .lineLimit(2)
                if recording.state == .transcribing {
                    IndeterminateLine()
                        .frame(width: 120)
                        .padding(.top, 4)
                }
            }
        }
        .accessibilityElement(children: .combine)
    }

    private var hasTranscript: Bool {
        if case .transcribed = recording.state { true } else { false }
    }
}

/// A 2pt line with a sweeping segment, for work whose progress isn't known.
struct IndeterminateLine: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        TimelineView(.animation(paused: reduceMotion)) { timeline in
            let phase = timeline.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.6) / 1.6
            GeometryReader { geometry in
                Capsule()
                    .fill(.ink)
                    .frame(width: geometry.size.width * 0.3)
                    .offset(x: reduceMotion ? 0 : geometry.size.width * (phase * 1.3 - 0.3))
            }
        }
        .frame(height: 2)
        .background(.controlFill, in: .capsule)
        .clipShape(.capsule)
        .accessibilityHidden(true)
    }
}
