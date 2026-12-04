import Foundation

/// One run of the library list: the pinned recordings, or one day's recordings.
public struct LibrarySection: Identifiable, Equatable, Sendable {
    public enum ID: Hashable, Sendable {
        case pinned
        case day(Date)
    }

    public let id: ID
    public let title: String
    public let recordings: [Recording]
}

/// Groups and labels recordings the way the desktop's session list does: newest first, day
/// headers of Today, Yesterday, then "Friday, Nov 28", and the desktop's "2h ago" times.
public struct LibrarySections: Sendable {
    public let now: Date
    public let calendar: Calendar

    public init(now: Date = Date(), calendar: Calendar = .current) {
        self.now = now
        self.calendar = calendar
    }

    /// Pinned recordings lead in their own section and aren't repeated under their day.
    /// A non-empty query keeps recordings whose title or transcript contains it.
    public func sections(of recordings: [Recording], matching query: String = "") -> [LibrarySection] {
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let matching = recordings
            .filter { query.isEmpty || Self.recording($0, matches: query) }
            .sorted { $0.startedAt > $1.startedAt }

        var sections: [LibrarySection] = []
        let pinned = matching.filter(\.isPinned)
        if !pinned.isEmpty {
            sections.append(LibrarySection(id: .pinned, title: "Pinned", recordings: pinned))
        }
        var days: [(day: Date, recordings: [Recording])] = []
        for recording in matching where !recording.isPinned {
            let day = calendar.startOfDay(for: recording.startedAt)
            if days.last?.day == day {
                days[days.count - 1].recordings.append(recording)
            } else {
                days.append((day, [recording]))
            }
        }
        sections += days.map { LibrarySection(id: .day($0.day), title: dayTitle($0.day), recordings: $0.recordings) }
        return sections
    }

    public func dayTitle(_ date: Date) -> String {
        if calendar.isDate(date, inSameDayAs: now) { return "Today" }
        if let yesterday = calendar.date(byAdding: .day, value: -1, to: now), calendar.isDate(date, inSameDayAs: yesterday) {
            return "Yesterday"
        }
        return date.formatted(format.weekday(.wide).month(.abbreviated).day())
    }

    /// The desktop's wording: "Just now", "5m ago", "2h ago", "3d ago", then "Nov 28".
    public func relativeTime(_ date: Date) -> String {
        let seconds = Int(now.timeIntervalSince(date))
        if seconds < 60 { return "Just now" }
        let minutes = seconds / 60
        if minutes < 60 { return "\(minutes)m ago" }
        let hours = minutes / 60
        if hours < 24 { return "\(hours)h ago" }
        let days = hours / 24
        if days < 7 { return "\(days)d ago" }
        return date.formatted(format.month(.abbreviated).day())
    }

    /// A row's second line: "2h ago · 48 min".
    public func detail(for recording: Recording) -> String {
        "\(relativeTime(recording.startedAt)) · \(Self.length(recording.duration))"
    }

    public static func length(_ duration: TimeInterval) -> String {
        let seconds = Int(duration.rounded())
        if seconds < 60 { return "\(seconds) sec" }
        let minutes = seconds / 60
        if minutes < 60 { return "\(minutes) min" }
        let remainder = minutes % 60
        return remainder == 0 ? "\(minutes / 60) hr" : "\(minutes / 60) hr \(remainder) min"
    }

    private var format: Date.FormatStyle {
        Date.FormatStyle(locale: calendar.locale ?? .current, calendar: calendar, timeZone: calendar.timeZone)
    }

    private static func recording(_ recording: Recording, matches query: String) -> Bool {
        if recording.title.localizedStandardContains(query) { return true }
        if case .transcribed(let text) = recording.state { return text.localizedStandardContains(query) }
        return false
    }
}
