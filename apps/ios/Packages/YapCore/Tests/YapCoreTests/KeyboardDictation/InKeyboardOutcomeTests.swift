import Foundation
import Testing
@testable import YapCore

struct InKeyboardOutcomeTests {
    @Test func finalTextIsKeptAndItsAudioDropped() {
        let outcome = InKeyboardOutcome.finished(text: "Hi there", peak: 0, duration: 2.5)
        #expect(outcome == .text("Hi there", duration: 2.5))
        #expect(!outcome.keepsAudio)
    }

    @Test func silenceIsNoSpeechAndSoundWithoutTextKeepsItsAudio() {
        let silent = InKeyboardOutcome.finished(text: "", peak: InKeyboardOutcome.voicedPeak / 2, duration: 1)
        #expect(silent == .noSpeech)
        #expect(!silent.keepsAudio)
        let unheard = InKeyboardOutcome.finished(text: "", peak: InKeyboardOutcome.voicedPeak, duration: 1)
        #expect(unheard == .noWords)
        #expect(unheard.keepsAudio)
    }

    @Test func aMicrophoneFailureKeepsOnlyAudioItCaptured() {
        #expect(InKeyboardOutcome.microphoneFailed(framesCaptured: 0) == .failed(.microphone))
        #expect(!InKeyboardOutcome.microphoneFailed(framesCaptured: 0).keepsAudio)
        #expect(InKeyboardOutcome.microphoneFailed(framesCaptured: 480) == .failed(.stoppedEarly))
        #expect(InKeyboardOutcome.microphoneFailed(framesCaptured: 480).keepsAudio)
        #expect(!InKeyboardOutcome.discarded.keepsAudio)
    }

    @Test func onlyTheKeyboardsOwnFaultsCountTowardTheHoldOffAndTextClearsIt() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        var holdOff = FailureHoldOff()
        holdOff.record(.failed(.recognition), at: now)
        holdOff.record(.noSpeech, at: now)
        holdOff.record(.discarded, at: now)
        #expect(!holdOff.isHeldOff(now: now))
        holdOff.record(.failed(.microphone), at: now.addingTimeInterval(60))
        #expect(holdOff.isHeldOff(now: now.addingTimeInterval(60)))
        holdOff.record(.text("ok", duration: 1), at: now.addingTimeInterval(120))
        #expect(!holdOff.isHeldOff(now: now.addingTimeInterval(120)))
    }

    @Test func aTakeStoppedByACallOrWithNoWordsIsNotAFailure() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        var holdOff = FailureHoldOff()
        for minute in 0..<4 {
            holdOff.record(minute.isMultiple(of: 2) ? .failed(.stoppedEarly) : .noWords, at: now.addingTimeInterval(Double(minute) * 60))
        }
        #expect(!holdOff.isHeldOff(now: now.addingTimeInterval(240)))
    }
}
