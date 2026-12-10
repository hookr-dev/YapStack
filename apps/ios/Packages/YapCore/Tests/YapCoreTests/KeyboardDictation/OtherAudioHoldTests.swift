import Foundation
import Testing
@testable import YapCore

struct OtherAudioHoldTests {
    let first = UUID()
    let second = UUID()

    @Test func holdsOnlyWhenSomethingCanBePaused() {
        var hold = OtherAudioHold()
        let activates = hold.begin(first, interruptibleAudioPlaying: false)
        let releases = hold.end(first)
        #expect(!activates)
        #expect(!releases)
    }

    @Test func releasesExactlyOnceWhateverEndsIt() {
        var hold = OtherAudioHold()
        let activates = hold.begin(first, interruptibleAudioPlaying: true)
        // Stop, then the keyboard hiding, then the watchdog.
        let releases = [hold.end(first), hold.endAny(), hold.endAny()]
        #expect(activates)
        #expect(releases == [true, false, false])
    }

    @Test func aSecondBeginDoesNotTakeItAgain() {
        var hold = OtherAudioHold()
        let begins = [hold.begin(first, interruptibleAudioPlaying: true), hold.begin(second, interruptibleAudioPlaying: true)]
        #expect(begins == [true, false])
        #expect(hold.owner == first)
    }

    @Test func aStaleReleaseKeepsTheCurrentHold() {
        var hold = OtherAudioHold()
        _ = hold.begin(first, interruptibleAudioPlaying: true)
        _ = hold.end(first)
        _ = hold.begin(second, interruptibleAudioPlaying: true)
        // The first dictation's late result or Stop fallback.
        let stale = hold.end(first)
        #expect(!stale)
        #expect(hold.owner == second)
    }

    @Test func aStaleActivationFailureKeepsTheCurrentHold() {
        var hold = OtherAudioHold()
        _ = hold.begin(first, interruptibleAudioPlaying: true)
        _ = hold.end(first)
        _ = hold.begin(second, interruptibleAudioPlaying: true)
        hold.activationFailed(first)
        #expect(hold.owner == second)
    }

    @Test func aFailedActivationLeavesNothingToRelease() {
        var hold = OtherAudioHold()
        _ = hold.begin(first, interruptibleAudioPlaying: true)
        hold.activationFailed(first)
        let releases = hold.end(first)
        let again = hold.begin(second, interruptibleAudioPlaying: true)
        #expect(!releases)
        #expect(again)
    }
}
