import Foundation
import Testing
@testable import YapCore

struct LibrarySectionsTests {
    let calendar: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.locale = Locale(identifier: "en_US")
        calendar.timeZone = TimeZone(identifier: "UTC")!
        return calendar
    }()
    /// Friday 4 December 2026, 15:00 UTC.
    let now = Date(timeIntervalSince1970: 1_796_396_400)

    var sections: LibrarySections { LibrarySections(now: now, calendar: calendar) }

    func recording(hoursAgo: Double, kind: RecordingKind = .meeting, text: String? = nil, pinned: Bool = false) -> LibraryEntry {
        LibraryEntry(pending: Recording(
            kind: kind,
            startedAt: now.addingTimeInterval(-hoursAgo * 3_600),
            duration: 60,
            state: text.map { .transcribed(text: $0) } ?? .transcribing,
            isPinned: pinned
        ))
    }

    func saved(hoursAgo: Double, pinned: Bool = false, duration: TimeInterval? = 60) -> LibraryEntry {
        LibraryEntry(
            id: UUID().uuidString.lowercased(), title: "Saved", startedAt: now.addingTimeInterval(-hoursAgo * 3_600),
            duration: duration, isPinned: pinned, isTypedNote: false, kind: .meeting, status: .saved
        )
    }

    @Test func groupsByDayNewestFirstWithTheDesktopsHeaders() {
        let today = saved(hoursAgo: 2)
        let earlierToday = saved(hoursAgo: 14)
        let yesterday = saved(hoursAgo: 20)
        let lastWeek = saved(hoursAgo: 24 * 6)

        let result = sections.sections(of: [lastWeek, earlierToday, yesterday, today])

        #expect(result.map(\.title) == ["Today", "Yesterday", "Saturday, Nov 28"])
        #expect(result.map { $0.items.map(\.id) } == [[today.id, earlierToday.id], [yesterday.id], [lastWeek.id]])
    }

    @Test func pinnedLeadInTheirOwnSectionAndArentRepeated() {
        let pinnedOld = saved(hoursAgo: 24 * 3, pinned: true)
        let pinnedNew = saved(hoursAgo: 1, pinned: true)
        let unpinned = saved(hoursAgo: 2)

        let result = sections.sections(of: [unpinned, pinnedOld, pinnedNew])

        #expect(result.map(\.id) == [.pinned, .day(calendar.startOfDay(for: now))])
        #expect(result.first?.title == "Pinned")
        #expect(result.first?.items.map(\.id) == [pinnedNew.id, pinnedOld.id])
        #expect(result.last?.items.map(\.id) == [unpinned.id])
    }

    @Test func recordingsWithoutATranscriptLeadAboveEverythingSaved() {
        let failed = recording(hoursAgo: 30, pinned: true)
        let transcribing = recording(hoursAgo: 1)
        let pinned = saved(hoursAgo: 3, pinned: true)
        let today = saved(hoursAgo: 0.5)

        let result = sections.sections(of: [today, failed, pinned, transcribing])

        #expect(result.map(\.id) == [.pending, .pinned, .day(calendar.startOfDay(for: now))])
        #expect(result.first?.title == "Not transcribed yet")
        #expect(result.first?.items.map(\.id) == [transcribing.id, failed.id])
        #expect(result[1].items.map(\.id) == [pinned.id])
    }

    @Test func pendingSearchMatchesTranscriptAndTitleIgnoringCaseAndAccents() {
        let note = recording(hoursAgo: 1, kind: .voiceNote, text: "Book the café for Friday")
        let meeting = recording(hoursAgo: 3, text: "Budget review")
        let untranscribed = recording(hoursAgo: 4)

        let elsewhere = saved(hoursAgo: 2)

        let all = [note, meeting, untranscribed, elsewhere]
        #expect(LibrarySections.pendingMatches(all, query: "CAFE") == [note])
        #expect(LibrarySections.pendingMatches(all, query: "meeting") == [meeting, untranscribed])
        #expect(LibrarySections.pendingMatches(all, query: "  ").isEmpty)
        #expect(LibrarySections.pendingMatches(all, query: "saved").isEmpty)
    }

    @Test func relativeTimeUsesTheDesktopsWording() {
        #expect(sections.relativeTime(now.addingTimeInterval(-30)) == "Just now")
        #expect(sections.relativeTime(now.addingTimeInterval(-5 * 60)) == "5m ago")
        #expect(sections.relativeTime(now.addingTimeInterval(-2 * 3_600)) == "2h ago")
        #expect(sections.relativeTime(now.addingTimeInterval(-3 * 86_400)) == "3d ago")
        #expect(sections.relativeTime(now.addingTimeInterval(-8 * 86_400)) == "Nov 26")
    }

    @Test func rowDetailReadsTimeThenLength() {
        var meeting = recording(hoursAgo: 2)
        meeting.duration = 48 * 60 + 20
        #expect(sections.detail(for: meeting) == "2h ago · 48 min")
        #expect(sections.detail(for: saved(hoursAgo: 2, duration: nil)) == "2h ago")
        #expect(LibrarySections.length(11) == "11 sec")
        #expect(LibrarySections.length(3_600) == "1 hr")
        #expect(LibrarySections.length(4_380) == "1 hr 13 min")
    }
}
