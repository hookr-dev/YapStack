import Foundation
import Testing
import YapCore
@testable import YapKeyboardUI

/// What the keyboard's bar does once the app's session stops naming the request it waits on.
struct DictationPhaseSessionTests {
    static let pending = UUID()
    static let other = UUID()
    static let runningSessions: [DictationSessionState] = [
        .ready(until: nil), .ready(until: Date()), .dictating(requestID: other, startedAt: Date()),
    ]

    /// The app posts the result before it goes back to ready. Ready with no result means the
    /// result couldn't be written, and the bar must not wait for it.
    @Test(arguments: runningSessions)
    func finishingWithoutAResultFailsOnceTheSessionMovesOn(_ session: DictationSessionState) {
        let phase = DictationPhase.finishing(elapsed: 4).afterSessionLeftRequest(session, pending: Self.pending, undelivered: nil)
        #expect(phase == .failed(.resultNotReceived(audioSaved: false)))
    }

    @Test func theAudioIsSaidToBeSavedOnlyWhenTheAppSaidSoForThisRequest() {
        let saved = UndeliveredResult(requestID: Self.pending, audio: .saved)
        let phase = DictationPhase.finishing(elapsed: 4).afterSessionLeftRequest(.ready(until: nil), pending: Self.pending, undelivered: saved)
        #expect(phase == .failed(.resultNotReceived(audioSaved: true)))
    }

    /// No record (the app was killed, or an older app), one for another request (End, then a new
    /// Start), or one that kept nothing: the keyboard can't promise saved audio.
    @Test(arguments: [
        nil, UndeliveredResult(requestID: other, audio: .saved),
        UndeliveredResult(requestID: pending, audio: .nothingToSave), UndeliveredResult(requestID: pending, audio: .notSaved),
    ])
    func otherwiseItOffersRetryWithoutPromisingAudio(_ record: UndeliveredResult?) {
        let phase = DictationPhase.finishing(elapsed: 4).afterSessionLeftRequest(.ready(until: nil), pending: Self.pending, undelivered: record)
        #expect(phase == .failed(.resultNotReceived(audioSaved: false)))
    }

    /// Ending the session doesn't stop a dictation already being transcribed: its result still comes.
    @Test func finishingKeepsWaitingWhenTheSessionEnds() {
        #expect(DictationPhase.finishing(elapsed: 4).afterSessionLeftRequest(nil, pending: Self.pending, undelivered: nil) == nil)
    }

    static let livePhases: [DictationPhase] = [.starting, .listening(startedAt: Date()), .paused(elapsed: 2)]

    @Test(arguments: livePhases)
    func aLiveDictationGoesIdleWhenTheSessionEnds(_ phase: DictationPhase) {
        #expect(phase.afterSessionLeftRequest(nil, pending: Self.pending, undelivered: nil) == .idle)
    }

    /// A warm dictation starts before the app's session names it: the keyboard shows Starting while
    /// the session is still ready. It must not be dropped then.
    @Test(arguments: livePhases, runningSessions)
    func aLiveDictationKeepsGoingWhileTheSessionRuns(_ phase: DictationPhase, _ session: DictationSessionState) {
        #expect(phase.afterSessionLeftRequest(session, pending: Self.pending, undelivered: nil) == nil)
    }

    @Test(arguments: [DictationPhase.idle, .inserted(text: "Hi."), .failed(.appNotRunning)])
    func otherPhasesStayPut(_ phase: DictationPhase) {
        #expect(phase.afterSessionLeftRequest(nil, pending: Self.pending, undelivered: nil) == nil)
        #expect(phase.afterSessionLeftRequest(.ready(until: nil), pending: Self.pending, undelivered: nil) == nil)
    }
}
