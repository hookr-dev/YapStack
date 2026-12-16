import Foundation
import Testing
@testable import YapCore

struct DictationSessionLengthTests {
    let now = Date(timeIntervalSince1970: 1_800_000_000)

    @Test func defaultsToFifteenMinutes() {
        #expect(DictationSessionLength(storedValue: nil) == .fifteenMinutes)
        #expect(DictationSessionLength(storedValue: "sometime") == .fifteenMinutes)
        #expect(DictationSessionLength(storedValue: "oneHour") == .oneHour)
    }

    @Test func countedLengthsPublishADeadline() {
        #expect(DictationSessionLength.fiveMinutes.deadline(from: now) == now.addingTimeInterval(300))
        #expect(DictationSessionLength.fifteenMinutes.deadline(from: now) == now.addingTimeInterval(900))
        #expect(DictationSessionLength.oneHour.deadline(from: now) == now.addingTimeInterval(3_600))
        #expect(DictationSessionLength.fifteenMinutes.timeout == 900)
    }

    @Test func untilEndedHasNoCountdownButStillEndsAtTheCeiling() {
        #expect(DictationSessionLength.untilEnded.deadline(from: now) == nil)
        #expect(DictationSessionLength.untilEnded.timeout == DictationSessionLength.openEndedCeiling)
        #expect(DictationSessionLength.openEndedCeiling == 8 * 3_600)
    }

    @Test func theAppsStoredLengthMovesToTheSharedDefaultsOnce() {
        let app = UserDefaults(suiteName: "length-app-\(UUID().uuidString)")!
        let shared = UserDefaults(suiteName: "length-shared-\(UUID().uuidString)")!
        app.set("oneHour", forKey: KeyboardPreference.sessionLength)
        KeyboardPreference.moveStoredValue(forKey: KeyboardPreference.sessionLength, from: app, to: shared)
        #expect(DictationSessionLength(in: shared) == .oneHour)
        #expect(app.string(forKey: KeyboardPreference.sessionLength) == nil)

        app.set("fiveMinutes", forKey: KeyboardPreference.sessionLength)
        KeyboardPreference.moveStoredValue(forKey: KeyboardPreference.sessionLength, from: app, to: shared)
        #expect(DictationSessionLength(in: shared) == .oneHour)
        #expect(app.string(forKey: KeyboardPreference.sessionLength) == nil)
    }

    @Test func aLengthTheKeyboardAlreadySharedWinsOverTheAppsOldOne() {
        let app = UserDefaults(suiteName: "length-app-\(UUID().uuidString)")!
        let shared = UserDefaults(suiteName: "length-shared-\(UUID().uuidString)")!
        app.set("oneHour", forKey: KeyboardPreference.sessionLength)
        shared.set("untilEnded", forKey: KeyboardPreference.sessionLength)
        KeyboardPreference.moveStoredValue(forKey: KeyboardPreference.sessionLength, from: app, to: shared)
        #expect(DictationSessionLength(in: shared) == .untilEnded)
        #expect(app.string(forKey: KeyboardPreference.sessionLength) == nil)
    }

    @Test func noSharedDefaultsReadsAsTheDefault() {
        #expect(DictationSessionLength(in: nil) == .fifteenMinutes)
    }

    @Test func openEndedReadyStateRoundTrips() throws {
        let exchange = DictationExchange(
            directory: FileManager.default.temporaryDirectory.appending(path: "exchange-\(UUID().uuidString)")
        )
        try exchange.session.write(.ready(until: nil))
        #expect(exchange.session.read() == .ready(until: nil))
    }
}

struct DictationAvailabilityTests {
    let now = Date(timeIntervalSince1970: 1_800_000_000)

    @Test func noSessionIsCold() {
        #expect(DictationAvailability(nil, now: now) == .cold)
        #expect(!DictationAvailability.cold.isReady)
    }

    @Test func aReadySessionIsReadyUntilItsDeadline() {
        let until = now.addingTimeInterval(540)
        #expect(DictationAvailability(.ready(until: until), now: now) == .ready(until: until))
        #expect(DictationAvailability(.ready(until: nil), now: now) == .ready(until: nil))
    }

    @Test func aPassedDeadlineIsColdEvenBeforeTheFileIsCleared() {
        #expect(DictationAvailability(.ready(until: now), now: now) == .cold)
        #expect(DictationAvailability(.ready(until: now.addingTimeInterval(-1)), now: now) == .cold)
    }

    @Test func aSessionInUseIsReadyWithoutACountdown() {
        let id = UUID()
        #expect(DictationAvailability(.starting(requestID: id), now: now) == .ready(until: nil))
        #expect(DictationAvailability(.dictating(requestID: id, startedAt: now), now: now) == .ready(until: nil))
        #expect(DictationAvailability(.paused(requestID: id, elapsed: 3), now: now) == .ready(until: nil))
        #expect(DictationAvailability(.finishing(requestID: id), now: now) == .ready(until: nil))
    }
}

struct MinuteCountdownTests {
    let now = Date(timeIntervalSince1970: 1_800_000_000)

    @Test func roundsUpSoTheLastMinuteReadsOne() {
        #expect(MinuteCountdown.minutesLeft(until: now.addingTimeInterval(540), now: now) == 9)
        #expect(MinuteCountdown.minutesLeft(until: now.addingTimeInterval(541), now: now) == 10)
        #expect(MinuteCountdown.minutesLeft(until: now.addingTimeInterval(1), now: now) == 1)
        #expect(MinuteCountdown.minutesLeft(until: now, now: now) == 0)
        #expect(MinuteCountdown.minutesLeft(until: now.addingTimeInterval(-30), now: now) == 0)
    }

    @Test func textUsesMinutesThenHours() {
        #expect(MinuteCountdown.text(until: now.addingTimeInterval(540), now: now) == "9 min")
        #expect(MinuteCountdown.text(until: now.addingTimeInterval(3_600), now: now) == "1 hr")
        #expect(MinuteCountdown.text(until: now.addingTimeInterval(3_900), now: now) == "1 hr 5 min")
        #expect(MinuteCountdown.text(until: now.addingTimeInterval(-30), now: now) == "less than a minute")
    }

    @Test func changesFallOnMinuteBoundariesAlignedToTheDeadline() {
        let until = now.addingTimeInterval(150)
        #expect(MinuteCountdown.changes(until: until, now: now) == [
            until.addingTimeInterval(-120), until.addingTimeInterval(-60), until,
        ])
        #expect(MinuteCountdown.changes(until: now, now: now).isEmpty)
    }

    @Test func theTimelineStartsNowSoTheFirstFrameIsCurrent() {
        let until = now.addingTimeInterval(535)
        let timeline = MinuteCountdown.timeline(until: until, now: now)
        #expect(timeline.first == now)
        #expect(MinuteCountdown.minutesLeft(until: until, now: timeline[0]) == 9)
        #expect(timeline.count == 10)
    }

    @Test func eachChangeShowsOneMinuteLess() {
        let until = now.addingTimeInterval(150)
        let shown = MinuteCountdown.changes(until: until, now: now).map { MinuteCountdown.minutesLeft(until: until, now: $0) }
        #expect(shown == [2, 1, 0])
    }
}

struct ShowingCounterTests {
    let defaults: UserDefaults = {
        let name = "ShowingCounterTests-\(UUID().uuidString)"
        return UserDefaults(suiteName: name)!
    }()

    @Test func fullForTheFirstShowingsThenCompact() {
        let counter = ShowingCounter(key: "coach", fullShowings: 3, defaults: defaults)
        #expect(counter.count == 0)
        let details = (0..<5).map { _ in counter.recordShowing() }
        #expect(details == [.full, .full, .full, .compact, .compact])
        #expect(counter.count == 5)
    }

    @Test func countPersistsAcrossInstances() {
        _ = ShowingCounter(key: "coach", fullShowings: 1, defaults: defaults).recordShowing()
        let again = ShowingCounter(key: "coach", fullShowings: 1, defaults: defaults)
        #expect(again.count == 1)
        #expect(again.recordShowing() == .compact)
    }
}
