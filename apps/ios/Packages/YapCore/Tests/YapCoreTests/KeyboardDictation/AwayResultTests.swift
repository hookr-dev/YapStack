import Foundation
import Testing
@testable import YapCore

/// The keyboard's own dictation ends while the keyboard is off screen, as when the screen locks.
struct AwayResultTests {
    static let origin = DictationOrigin(requestID: UUID(), startedInPrivateField: false)
    static let privateOrigin = DictationOrigin(requestID: UUID(), startedInPrivateField: true)

    @Test func wordsTheAppGroupTakesLeaveNothingToShow() {
        var handedOff: (String, TimeInterval)?
        let away = AwayResult.of(.text("Hi there.", duration: 2.5), from: Self.origin) { handedOff = ($0, $1); return true }
        #expect(away == nil)
        #expect(handedOff?.0 == "Hi there." && handedOff?.1 == 2.5)
    }

    /// The App Group couldn't take the words. The recording didn't stop early, and the words
    /// must still reach the next appearance.
    @Test(arguments: [origin, privateOrigin])
    func wordsTheAppGroupRefusesAreKeptForTheNextAppearance(_ origin: DictationOrigin) {
        let away = AwayResult.of(.text("Hi there.", duration: 2.5), from: origin) { _, _ in false }
        #expect(away == .words("Hi there.", duration: 2.5, origin: origin))
    }

    @Test func recordingThatStoppedEarlySaysSo() {
        #expect(AwayResult.of(.failed(.stoppedEarly), from: Self.origin) { _, _ in true } == .failure(.inKeyboard(.stoppedEarly, audioSaved: true)))
        #expect(AwayResult.of(.failed(.recognition), from: Self.privateOrigin) { _, _ in true } == .failure(.inKeyboard(.recognition, audioSaved: false)))
    }

    @Test func soundWithoutWordsKeepsItsAudioUnlessPrivate() {
        #expect(AwayResult.of(.noWords, from: Self.origin) { _, _ in true } == .failure(.dictation(.transcription(.noSpeech, audio: .saved))))
        #expect(AwayResult.of(.noWords, from: Self.privateOrigin) { _, _ in true } == .failure(.dictation(.transcription(.noSpeech, audio: .nothingToSave))))
    }

    @Test(arguments: [InKeyboardOutcome.noSpeech, .discarded])
    func silenceAndDiscardShowNothing(_ outcome: InKeyboardOutcome) {
        var asked = false
        #expect(AwayResult.of(outcome, from: Self.origin) { _, _ in asked = true; return true } == nil)
        #expect(!asked)
    }

    /// The record left on disk while the words are only in memory names the request, never the words.
    @Test func heldWordsLeaveARecordWithoutTheirText() throws {
        let now = Date()
        let held = try #require(AwayResult.of(.text("Hi there.", duration: 2.5), from: Self.origin) { _, _ in false })
        let record = try #require(held.record(heldAt: now))
        #expect(record == HeldWordsRecord(result: UndeliveredResult(requestID: Self.origin.requestID, audio: .saved), heldAt: now))
        let data = try JSONEncoder().encode(record)
        #expect(!String(decoding: data, as: UTF8.self).contains("Hi there"))
        let privateHeld = try #require(AwayResult.of(.text("Hi.", duration: 1), from: Self.privateOrigin) { _, _ in false })
        #expect(privateHeld.record()?.result.audio == .nothingToSave)
        #expect(AwayResult.failure(.inKeyboard(.stoppedEarly, audioSaved: true)).record() == nil)
    }

    /// The process holding the words ended before the keyboard came back. The next one says the
    /// words didn't arrive, not that the recording stopped early, and promises audio only when kept.
    @Test func wordsLostWithTheirProcessSayWhatWasKept() throws {
        let now = Date()
        let savedRecord = HeldWordsRecord(result: UndeliveredResult(requestID: Self.origin.requestID, audio: .saved), heldAt: now - 60)
        let saved = AwayResult.lost(savedRecord, now: now)
        #expect(saved == .failure(.resultNotReceived(audioSaved: true)))
        if case let .failure(failure) = try #require(saved) {
            #expect(failure.sentence == "Couldn't get the words. The audio is saved in YapStack.")
            #expect(failure.action == .openApp)
        }
        let unsavedRecord = HeldWordsRecord(result: UndeliveredResult(requestID: Self.privateOrigin.requestID, audio: .nothingToSave), heldAt: now - 60)
        #expect(AwayResult.lost(unsavedRecord, now: now) == .failure(.resultNotReceived(audioSaved: false)))
    }

    /// Words lost as long ago as Recents keeps a dictation say nothing: it would only surprise.
    @Test func wordsLostLongAgoShowNothing() {
        let now = Date()
        let result = UndeliveredResult(requestID: Self.origin.requestID, audio: .saved)
        #expect(AwayResult.lost(HeldWordsRecord(result: result, heldAt: now - RecentDictation.lifetime + 60), now: now) != nil)
        #expect(AwayResult.lost(HeldWordsRecord(result: result, heldAt: now - RecentDictation.lifetime), now: now) == nil)
        #expect(AwayResult.lost(HeldWordsRecord(result: result, heldAt: now - 3 * RecentDictation.lifetime), now: now) == nil)
    }
}
