import Foundation
import Testing
import YapCore
@testable import YapKeyboardUI

/// What the keyboard's bar does once the app's session stops naming the request it waits on.
struct DictationPhaseSessionTests {
    static let other = UUID()

    /// The app posts the result before it goes back to ready. Ready with no result means the
    /// result couldn't be written, and the bar must not wait for it.
    @Test(arguments: [DictationSessionState.ready(until: nil), .ready(until: Date()), .dictating(requestID: other, startedAt: Date())])
    func finishingWithoutAResultFailsOnceTheSessionMovesOn(_ session: DictationSessionState) {
        let phase = DictationPhase.finishing(elapsed: 4).afterSessionLeftRequest(session, startedPrivate: false)
        #expect(phase == .failed(.resultNotReceived(audioSaved: true)))
    }

    @Test func aPrivateFieldsDictationPromisesNoSavedAudio() {
        let phase = DictationPhase.finishing(elapsed: 4).afterSessionLeftRequest(.ready(until: nil), startedPrivate: true)
        #expect(phase == .failed(.resultNotReceived(audioSaved: false)))
    }

    /// Ending the session doesn't stop a dictation already being transcribed: its result still comes.
    @Test func finishingKeepsWaitingWhenTheSessionEnds() {
        #expect(DictationPhase.finishing(elapsed: 4).afterSessionLeftRequest(nil, startedPrivate: false) == nil)
    }

    @Test(arguments: [DictationPhase.starting, .listening(startedAt: Date()), .paused(elapsed: 2)])
    func aLiveDictationGoesIdleWhenTheSessionEnds(_ phase: DictationPhase) {
        #expect(phase.afterSessionLeftRequest(nil, startedPrivate: false) == .idle)
    }

    @Test(arguments: [DictationPhase.idle, .inserted(text: "Hi."), .failed(.appNotRunning)])
    func otherPhasesStayPut(_ phase: DictationPhase) {
        #expect(phase.afterSessionLeftRequest(nil, startedPrivate: false) == nil)
        #expect(phase.afterSessionLeftRequest(.ready(until: nil), startedPrivate: false) == nil)
    }
}
