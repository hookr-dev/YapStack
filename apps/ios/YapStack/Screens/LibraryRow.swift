import SwiftUI
import YapCore

/// One session, laid out like the desktop's session row: kind glyph, title and pin on the first
/// line, "2h ago · 48 min" under it. A recording without a transcript says why; a search match
/// shows the words around it.
struct LibraryRow: View {
    let item: LibraryEntry
    var snippet: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                // The desktop's glyphs: Mic for a recorded session, Pen for a typed note.
                Image(systemName: item.isTypedNote ? "pencil" : "mic")
                    .font(.subheadline)
                    .foregroundStyle(.inkSecondary)
                    .accessibilityHidden(true)
                Text(item.title)
                    .font(.body.weight(.medium))
                    .foregroundStyle(.ink)
                    .lineLimit(1)
                    .layoutPriority(1)
                if item.isPinned {
                    Image(systemName: "pin")
                        .font(.caption)
                        .foregroundStyle(.inkSecondary)
                        .accessibilityLabel("Pinned")
                }
                Spacer(minLength: 0)
            }
            TimelineView(.everyMinute) { timeline in
                Text(LibrarySections(now: timeline.date).detail(for: item))
                    .font(.subheadline.monospacedDigit())
                    .foregroundStyle(.inkSecondary)
                    .lineLimit(1)
            }
            if let snippet {
                Text(snippet)
                    .font(.subheadline)
                    .foregroundStyle(.inkSecondary)
                    .lineLimit(2)
            }
            if let recording = item.pendingRecording, !recording.hasTranscript {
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
}

private extension Recording {
    var hasTranscript: Bool {
        if case .transcribed = state { true } else { false }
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
