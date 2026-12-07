import Foundation
import Testing
@testable import YapCore

struct InKeyboardOutcomeTests {
    @Test func finalTextIsKeptAndItsAudioDropped() {
        let outcome = InKeyboardOutcome.finished(text: "Hi there", peak: 0)
        #expect(outcome == .text("Hi there"))
        #expect(!outcome.keepsAudio)
    }

    @Test func silenceIsNoSpeechAndSoundWithoutTextKeepsItsAudio() {
        let silent = InKeyboardOutcome.finished(text: "", peak: InKeyboardOutcome.voicedPeak / 2)
        #expect(silent == .noSpeech)
        #expect(!silent.keepsAudio)
        let unheard = InKeyboardOutcome.finished(text: "", peak: InKeyboardOutcome.voicedPeak)
        #expect(unheard == .failed(.recognition))
        #expect(unheard.keepsAudio)
    }

    @Test func aMicrophoneFailureKeepsOnlyAudioItCaptured() {
        #expect(InKeyboardOutcome.microphoneFailed(framesWritten: 0) == .failed(.microphone))
        #expect(!InKeyboardOutcome.microphoneFailed(framesWritten: 0).keepsAudio)
        #expect(InKeyboardOutcome.microphoneFailed(framesWritten: 480) == .failed(.stoppedEarly))
        #expect(InKeyboardOutcome.microphoneFailed(framesWritten: 480).keepsAudio)
        #expect(InKeyboardOutcome.setAside.keepsAudio)
        #expect(!InKeyboardOutcome.discarded.keepsAudio)
    }

    @Test func onlyFailuresCountTowardTheHoldOffAndTextClearsIt() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        var holdOff = FailureHoldOff()
        holdOff.record(.failed(.recognition), at: now)
        holdOff.record(.noSpeech, at: now)
        holdOff.record(.discarded, at: now)
        #expect(!holdOff.isHeldOff(now: now))
        holdOff.record(.failed(.stoppedEarly), at: now.addingTimeInterval(60))
        #expect(holdOff.isHeldOff(now: now.addingTimeInterval(60)))
        holdOff.record(.text("ok"), at: now.addingTimeInterval(120))
        #expect(!holdOff.isHeldOff(now: now.addingTimeInterval(120)))
    }
}
