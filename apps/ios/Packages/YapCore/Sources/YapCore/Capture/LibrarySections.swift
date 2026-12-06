import Foundation

/// One run of the library list: recordings still waiting for a transcript, the pinned sessions,
/// one day's sessions, or a search's matches.
public struct LibrarySection: Identifiable, Equatable, Sendable {
    public enum ID: Hashable, Sendable {
        case pending
        case pinned
        case day(Date)
        case results
    }

    public let id: ID
    public let title: String
    public let items: [LibraryEntry]

    public init(id: ID, title: String, items: [LibraryEntry]) {
        self.id = id
        self.title = title
        self.items = items
    }
}

/// Groups and labels the library the way the desktop's session list does: newest first, day
/// headers of Today, Yesterday, then "Friday, Nov 28", and the desktop's "2h ago" times.
public struct LibrarySections: Sendable {
    public let now: Date
    public let calendar: Calendar

    public init(now: Date = Date(), calendar: Calendar = .current) {
        self.now = now
        self.calendar = calendar
    }

    /// Recordings without a transcript yet lead, above everything saved. Pinned sessions follow
    /// in their own section and aren't repeated under their day.
    public func sections(of items: [LibraryEntry]) -> [LibrarySection] {
        let newestFirst = items.sorted { $0.startedAt > $1.startedAt }
        var sections: [LibrarySection] = []
        let pending = newestFirst.filter { $0.pendingRecording != nil }
        if !pending.isEmpty {
            sections.append(LibrarySection(id: .pending, title: "Not transcribed yet", items: pending))
        }
        let saved = newestFirst.filter { $0.pendingRecording == nil }
        let pinned = saved.filter(\.isPinned)
        if !pinned.isEmpty {
            sections.append(LibrarySection(id: .pinned, title: "Pinned", items: pinned))
        }
        var days: [(day: Date, items: [LibraryEntry])] = []
        for item in saved where !item.isPinned {
            let day = calendar.startOfDay(for: item.startedAt)
            if days.last?.day == day {
                days[days.count - 1].items.append(item)
            } else {
                days.append((day, [item]))
            }
        }
        sections += days.map { LibrarySection(id: .day($0.day), title: dayTitle($0.day), items: $0.items) }
        return sections
    }

    /// Search over recordings not yet in the library database, which full-text search can't reach:
    /// those whose title or transcript contains the query, newest first.
    public static func pendingMatches(_ items: [LibraryEntry], query: String) -> [LibraryEntry] {
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return [] }
        return items
            .filter { item in
                guard let recording = item.pendingRecording else { return false }
                if item.title.localizedStandardContains(query) { return true }
                if case .transcribed(let text) = recording.state { return text.localizedStandardContains(query) }
                return false
            }
            .sorted { $0.startedAt > $1.startedAt }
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

    /// A row's second line: "2h ago · 48 min", or the time alone for a session without a length.
    public func detail(for item: LibraryEntry) -> String {
        guard let duration = item.duration else { return relativeTime(item.startedAt) }
        return "\(relativeTime(item.startedAt)) · \(Self.length(duration))"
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
}
