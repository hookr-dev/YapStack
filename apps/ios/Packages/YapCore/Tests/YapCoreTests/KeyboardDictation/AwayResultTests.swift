import Foundation
import Testing
@testable import YapCore

/// The keyboard's own dictation ends while the keyboard is off screen, as when the screen locks.
struct AwayResultTests {
    static let origin = DictationOrigin(requestID: UUID(), startedInPrivateField: false)
    static let privateOrigin = DictationOrigin(requestID: UUID(), startedInPrivateField: true)

    @Test func wordsTheAppGroupTakesLeaveNothingToShow() {
        var handedOff: String?
        let away = AwayResult.of(.text("Hi there."), from: Self.origin) { handedOff = $0; return true }
        #expect(away == nil)
        #expect(handedOff == "Hi there.")
    }

    /// The App Group couldn't take the words. The recording didn't stop early, and the words
    /// must still reach the next appearance.
    @Test(arguments: [origin, privateOrigin])
    func wordsTheAppGroupRefusesAreKeptForTheNextAppearance(_ origin: DictationOrigin) {
        let away = AwayResult.of(.text("Hi there."), from: origin) { _ in false }
        #expect(away == .words("Hi there.", origin: origin))
    }

    @Test func recordingThatStoppedEarlySaysSo() {
        #expect(AwayResult.of(.failed(.stoppedEarly), from: Self.origin) { _ in true } == .failure(.inKeyboard(.stoppedEarly, audioSaved: true)))
        #expect(AwayResult.of(.failed(.recognition), from: Self.privateOrigin) { _ in true } == .failure(.inKeyboard(.recognition, audioSaved: false)))
    }

    @Test func soundWithoutWordsKeepsItsAudioUnlessPrivate() {
        #expect(AwayResult.of(.noWords, from: Self.origin) { _ in true } == .failure(.dictation(.transcription(.noSpeech, audio: .saved))))
        #expect(AwayResult.of(.noWords, from: Self.privateOrigin) { _ in true } == .failure(.dictation(.transcription(.noSpeech, audio: .nothingToSave))))
    }

    @Test(arguments: [InKeyboardOutcome.noSpeech, .discarded])
    func silenceAndDiscardShowNothing(_ outcome: InKeyboardOutcome) {
        var asked = false
        #expect(AwayResult.of(outcome, from: Self.origin) { _ in asked = true; return true } == nil)
        #expect(!asked)
    }

    /// The record left on disk while the words are only in memory names the request, never the words.
    @Test func heldWordsLeaveARecordWithoutTheirText() throws {
        let held = try #require(AwayResult.of(.text("Hi there."), from: Self.origin) { _ in false })
        #expect(held.record == UndeliveredResult(requestID: Self.origin.requestID, audio: .saved))
        let data = try JSONEncoder().encode(held.record)
        #expect(!String(decoding: data, as: UTF8.self).contains("Hi there"))
        let privateHeld = try #require(AwayResult.of(.text("Hi."), from: Self.privateOrigin) { _ in false })
        #expect(privateHeld.record?.audio == .nothingToSave)
        #expect(AwayResult.failure(.inKeyboard(.stoppedEarly, audioSaved: true)).record == nil)
    }

    /// The process holding the words ended before the keyboard came back. The next one says the
    /// words didn't arrive, not that the recording stopped early, and promises audio only when kept.
    @Test func wordsLostWithTheirProcessSayWhatWasKept() {
        let saved = AwayResult.lost(UndeliveredResult(requestID: Self.origin.requestID, audio: .saved))
        #expect(saved == .failure(.resultNotReceived(audioSaved: true)))
        if case let .failure(failure) = saved {
            #expect(failure.sentence == "Couldn't get the words. The audio is saved in YapStack.")
            #expect(failure.action == .openApp)
        }
        let unsaved = AwayResult.lost(UndeliveredResult(requestID: Self.privateOrigin.requestID, audio: .nothingToSave))
        #expect(unsaved == .failure(.resultNotReceived(audioSaved: false)))
    }
}
