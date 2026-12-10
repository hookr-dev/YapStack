import Foundation
import Testing
@testable import YapCore

struct OtherAudioHoldTests {
    let first = UUID()
    let second = UUID()

    @Test func holdsOnlyWhenSomethingCanBePaused() {
        var hold = OtherAudioHold()
        let activates = hold.begin(first, interruptibleAudioPlaying: false)
        let release = hold.end(first)
        #expect(!activates)
        #expect(release == nil)
    }

    @Test func releasesExactlyOnceWhateverEndsIt() {
        var hold = OtherAudioHold()
        let activates = hold.begin(first, interruptibleAudioPlaying: true)
        // Stop, then the keyboard hiding, then the watchdog.
        let releases = [hold.end(first), hold.endAny(), hold.endAny()]
        #expect(activates)
        #expect(releases == [.deactivate, nil, nil])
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
        #expect(stale == nil)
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
        let release = hold.end(first)
        let again = hold.begin(second, interruptibleAudioPlaying: true)
        #expect(release == nil)
        #expect(again)
    }

    @Test func anInterruptionReleasesAHoldForTheAppsRecorder() {
        var hold = OtherAudioHold()
        _ = hold.begin(first, interruptibleAudioPlaying: true)
        let releaseNow = hold.interruptionBegan()
        #expect(releaseNow)
        #expect(hold.endAny() == .deactivate)
    }

    @Test func theKeyboardsOwnCaptureInterruptingTheHoldKeepsIt() {
        var hold = OtherAudioHold()
        _ = hold.begin(first, interruptibleAudioPlaying: true, keepsThroughInterruption: true)
        let releaseNow = hold.interruptionBegan()
        #expect(!releaseNow)
        #expect(hold.owner == first)
        #expect(hold.isInterrupted)
        // Only the capture's real ending releases, and it must reactivate to be heard.
        #expect(hold.end(first) == .reactivateThenDeactivate)
        #expect(hold.end(first) == nil)
    }

    @Test func aNewHoldStartsUninterrupted() {
        var hold = OtherAudioHold()
        _ = hold.begin(first, interruptibleAudioPlaying: true, keepsThroughInterruption: true)
        _ = hold.interruptionBegan()
        _ = hold.end(first)
        _ = hold.begin(second, interruptibleAudioPlaying: true)
        #expect(!hold.isInterrupted)
        #expect(hold.end(second) == .deactivate)
    }

    @Test func anInterruptionWithNothingHeldDoesNothing() {
        var hold = OtherAudioHold()
        let releaseNow = hold.interruptionBegan()
        #expect(!releaseNow)
        #expect(hold.endAny() == nil)
    }

    @Test func aStaleReleaseKeepsAnInterruptedHold() {
        var hold = OtherAudioHold()
        _ = hold.begin(first, interruptibleAudioPlaying: true, keepsThroughInterruption: true)
        _ = hold.interruptionBegan()
        let stale = hold.end(second)
        #expect(stale == nil)
        #expect(hold.owner == first)
        #expect(hold.isInterrupted)
    }

    @Test func aFailedReactivationIsRetriedOnce() {
        var hold = OtherAudioHold()
        _ = hold.begin(first, interruptibleAudioPlaying: true, keepsThroughInterruption: true)
        _ = hold.interruptionBegan()
        _ = hold.end(first)
        hold.reactivationFailed()
        let retries = [hold.retryResume(), hold.retryResume()]
        #expect(retries == [true, false])
    }

    @Test func aNewHoldDropsAnOwedResume() {
        var hold = OtherAudioHold()
        _ = hold.begin(first, interruptibleAudioPlaying: true, keepsThroughInterruption: true)
        _ = hold.interruptionBegan()
        _ = hold.end(first)
        hold.reactivationFailed()
        _ = hold.begin(second, interruptibleAudioPlaying: true)
        let retry = hold.retryResume()
        #expect(!retry)
    }
}
