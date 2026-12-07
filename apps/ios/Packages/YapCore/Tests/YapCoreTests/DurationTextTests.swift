import Foundation
import Testing
@testable import YapCore

struct DurationTextTests {
    @Test func clockShowsHoursOnlyFromAnHour() {
        #expect(TimeInterval(42.9).clockText == "0:42")
        #expect(TimeInterval(48 * 60 + 20).clockText == "48:20")
        #expect(TimeInterval(3_725).clockText == "1:02:05")
    }

    @Test func lengthCountsSecondsThenWholeMinutes() {
        #expect(TimeInterval(11).lengthText == "11 sec")
        #expect(TimeInterval(48 * 60 + 20).lengthText == "48 min")
        #expect(TimeInterval(3_600).lengthText == "1 hr")
        #expect(TimeInterval(4_380).lengthText == "1 hr 13 min")
    }

    @Test func impossibleDurationsReadAsZero() {
        for value in [TimeInterval.nan, .infinity, -.infinity, -5] {
            #expect(value.clockText == "0:00")
            #expect(value.lengthText == "0 sec")
        }
    }
}
