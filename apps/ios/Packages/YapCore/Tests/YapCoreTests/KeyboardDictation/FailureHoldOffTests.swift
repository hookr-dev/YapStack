import Foundation
import Testing
@testable import YapCore

struct FailureHoldOffTests {
    let t0 = Date(timeIntervalSince1970: 1_800_000_000)

    @Test func oneFailureDoesNotHold() {
        var holdOff = FailureHoldOff()
        holdOff.recordFailure(at: t0)
        #expect(!holdOff.isHeldOff(now: t0))
    }

    @Test func twoFailuresWithinAnHourHoldForAnHourFromTheSecond() {
        var holdOff = FailureHoldOff()
        holdOff.recordFailure(at: t0)
        holdOff.recordFailure(at: t0 + 1_800)
        #expect(holdOff.heldUntil(now: t0 + 1_800) == t0 + 5_400)
        #expect(holdOff.isHeldOff(now: t0 + 5_399))
        #expect(!holdOff.isHeldOff(now: t0 + 5_400))
    }

    @Test func twoFailuresMoreThanAnHourApartDoNotHold() {
        var holdOff = FailureHoldOff()
        holdOff.recordFailure(at: t0)
        holdOff.recordFailure(at: t0 + 3_600)
        #expect(!holdOff.isHeldOff(now: t0 + 3_600))
    }

    @Test func aSuccessForgetsTheFailures() {
        var holdOff = FailureHoldOff()
        holdOff.recordFailure(at: t0)
        holdOff.recordSuccess()
        holdOff.recordFailure(at: t0 + 60)
        #expect(!holdOff.isHeldOff(now: t0 + 60))
    }

    @Test func oneFailureAfterAHoldEndsDoesNotHoldAgain() {
        var holdOff = FailureHoldOff()
        holdOff.recordFailure(at: t0)
        holdOff.recordFailure(at: t0 + 10)
        holdOff.recordFailure(at: t0 + 3_700)
        #expect(!holdOff.isHeldOff(now: t0 + 3_700))
    }

    @Test func survivesARoundTripThroughDefaults() throws {
        let defaults = try #require(UserDefaults(suiteName: "holdoff-\(UUID().uuidString)"))
        var holdOff = FailureHoldOff()
        holdOff.recordFailure(at: t0)
        holdOff.recordFailure(at: t0 + 1)
        holdOff.save(to: defaults, key: "k")
        #expect(FailureHoldOff.load(from: defaults, key: "k") == holdOff)
        #expect(FailureHoldOff.load(from: defaults, key: "missing") == FailureHoldOff())
    }
}
