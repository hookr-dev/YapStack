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

    func recording(hoursAgo: Double, kind: RecordingKind = .meeting, text: String? = nil, pinned: Bool = false) -> Recording {
        Recording(
            kind: kind,
            startedAt: now.addingTimeInterval(-hoursAgo * 3_600),
            duration: 60,
            state: text.map { .transcribed(text: $0) } ?? .transcribing,
            isPinned: pinned
        )
    }

    @Test func groupsByDayNewestFirstWithTheDesktopsHeaders() {
        let today = recording(hoursAgo: 2)
        let earlierToday = recording(hoursAgo: 14)
        let yesterday = recording(hoursAgo: 20)
        let lastWeek = recording(hoursAgo: 24 * 6)

        let result = sections.sections(of: [lastWeek, earlierToday, yesterday, today])

        #expect(result.map(\.title) == ["Today", "Yesterday", "Saturday, Nov 28"])
        #expect(result.map { $0.recordings.map(\.id) } == [[today.id, earlierToday.id], [yesterday.id], [lastWeek.id]])
    }

    @Test func pinnedLeadInTheirOwnSectionAndArentRepeated() {
        let pinnedOld = recording(hoursAgo: 24 * 3, pinned: true)
        let pinnedNew = recording(hoursAgo: 1, pinned: true)
        let unpinned = recording(hoursAgo: 2)

        let result = sections.sections(of: [unpinned, pinnedOld, pinnedNew])

        #expect(result.map(\.id) == [.pinned, .day(calendar.startOfDay(for: now))])
        #expect(result.first?.title == "Pinned")
        #expect(result.first?.recordings.map(\.id) == [pinnedNew.id, pinnedOld.id])
        #expect(result.last?.recordings.map(\.id) == [unpinned.id])
    }

    @Test func searchMatchesTranscriptAndTitleIgnoringCaseAndAccents() {
        let note = recording(hoursAgo: 1, kind: .voiceNote, text: "Book the café for Friday")
        let meeting = recording(hoursAgo: 3, text: "Budget review")
        let untranscribed = recording(hoursAgo: 4)

        #expect(sections.sections(of: [note, meeting, untranscribed], matching: "CAFE").flatMap(\.recordings) == [note])
        #expect(sections.sections(of: [note, meeting, untranscribed], matching: "meeting").flatMap(\.recordings) == [meeting, untranscribed])
        #expect(sections.sections(of: [note, meeting], matching: "  ").flatMap(\.recordings) == [note, meeting])
        #expect(sections.sections(of: [note, meeting], matching: "zebra").isEmpty)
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
        #expect(LibrarySections.length(11) == "11 sec")
        #expect(LibrarySections.length(3_600) == "1 hr")
        #expect(LibrarySections.length(4_380) == "1 hr 13 min")
    }
}
