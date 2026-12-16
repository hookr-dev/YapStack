import Foundation
import Testing
@testable import YapCore

struct DictationExchangeTests {
    let exchange = DictationExchange(
        directory: FileManager.default.temporaryDirectory.appending(path: "exchange-\(UUID().uuidString)")
    )
    let now = Date(timeIntervalSince1970: 1_800_000_000)

    @Test func noSessionFileReadsAsNoSession() {
        #expect(exchange.session.read() == nil)
    }

    @Test func noUndeliveredRecordReadsAsUnknown() throws {
        #expect(exchange.undelivered.read() == nil)
        let record = UndeliveredResult(requestID: UUID(), audio: .saved)
        try exchange.undelivered.write(record)
        #expect(exchange.undelivered.read() == record)
    }

    @Test func sessionRoundTripsAndClears() throws {
        let state = DictationSessionState.dictating(requestID: UUID(), startedAt: now)
        try exchange.session.write(state)
        #expect(exchange.session.read() == state)
        exchange.session.clear()
        #expect(exchange.session.read() == nil)
    }

    @Test func rememberKeepsTheNewestTenFromTheLastDay() throws {
        for minute in 0..<12 {
            try exchange.remember("note \(minute)", now: now.addingTimeInterval(Double(minute) * 60))
        }
        let later = now.addingTimeInterval(11 * 60)
        let recent = RecentDictation.pruned(exchange.recent.read() ?? [], now: later)
        #expect(recent.map(\.text) == (2..<12).reversed().map { "note \($0)" })

        let nextDay = now.addingTimeInterval(RecentDictation.lifetime + 5 * 60)
        #expect(RecentDictation.pruned(recent, now: nextDay).map(\.text) == (6..<12).reversed().map { "note \($0)" })
    }

    @Test func theKeyboardsEntryAndTheAppsImportStayOneRecent() throws {
        let createdAt = now.addingTimeInterval(0.4)
        try exchange.rememberOrReplace("See you soon.", createdAt: createdAt)
        #expect(exchange.recent.read()?.map(\.text) == ["See you soon."])
        // The app saves the same dictation later, as rewritten.
        try exchange.rememberOrReplace("See you soon!", createdAt: createdAt)
        #expect(exchange.recent.read()?.map(\.text) == ["See you soon!"])
        try exchange.rememberOrReplace("Another one.", createdAt: createdAt.addingTimeInterval(60))
        #expect(exchange.recent.read()?.count == 2)
    }
}

struct DarwinNotifyStateTests {
    @Test func sharesAFractionBetweenHandles() throws {
        let name = "dev.yapstack.tests.\(UUID().uuidString)"
        let writer = try #require(DarwinNotifyState(name: name))
        let reader = try #require(DarwinNotifyState(name: name))
        writer.unitValue = 0.4567
        #expect(reader.unitValue == 0.457)
        writer.unitValue = 3
        #expect(reader.unitValue == 1)
    }
}

struct CoarseLevelsTests {
    let start = Date(timeIntervalSince1970: 0)

    @Test func emitsTheWindowPeakOncePerWindow() {
        var levels = CoarseLevels(window: 2)
        #expect(levels.feed(0.2, at: start) == nil)
        #expect(levels.feed(0.9, at: start.addingTimeInterval(0.5)) == nil)
        #expect(levels.feed(0.1, at: start.addingTimeInterval(1.9)) == nil)
        let bars = levels.feed(0.1, at: start.addingTimeInterval(2))
        #expect(bars?.count == CoarseLevels.barCount)
        #expect(bars?.last == 5)
    }

    @Test func repeatedSilenceNeedsNoUpdate() {
        var levels = CoarseLevels(window: 1)
        for second in 0...30 {
            #expect(levels.feed(0, at: start.addingTimeInterval(Double(second))) == nil)
        }
    }
}
