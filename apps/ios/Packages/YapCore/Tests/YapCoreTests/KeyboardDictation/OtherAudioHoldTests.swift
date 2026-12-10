import Testing
@testable import YapCore

struct OtherAudioHoldTests {
    @Test func holdsOnlyWhenSomethingIsPlaying() {
        var hold = OtherAudioHold()
        let activates = hold.begin(otherAudioPlaying: false)
        let releases = hold.end()
        #expect(!activates)
        #expect(!releases)
    }

    @Test func releasesExactlyOnceWhateverEndsIt() {
        var hold = OtherAudioHold()
        let activates = hold.begin(otherAudioPlaying: true)
        // Stop, then the keyboard hiding, then the watchdog.
        let releases = [hold.end(), hold.end(), hold.end()]
        #expect(activates)
        #expect(releases == [true, false, false])
    }

    @Test func aSecondBeginDoesNotTakeItAgain() {
        var hold = OtherAudioHold()
        let begins = [hold.begin(otherAudioPlaying: true), hold.begin(otherAudioPlaying: true)]
        let releases = hold.end()
        #expect(begins == [true, false])
        #expect(releases)
    }

    @Test func aFailedActivationLeavesNothingToRelease() {
        var hold = OtherAudioHold()
        let first = hold.begin(otherAudioPlaying: true)
        hold.activationFailed()
        let releases = hold.end()
        let again = hold.begin(otherAudioPlaying: true)
        #expect(first)
        #expect(!releases)
        #expect(again)
    }
}
