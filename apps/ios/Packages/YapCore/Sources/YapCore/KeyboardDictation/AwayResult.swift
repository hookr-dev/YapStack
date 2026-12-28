import Foundation

/// What the keyboard shows on its next appearance for its own dictation that ended while it was
/// off screen. iOS builds a new controller for each appearance, so the one that started the
/// dictation can be gone when it ends.
public enum AwayResult: Equatable, Sendable {
    /// Words the App Group couldn't take. The keyboard keeps them in memory and places them itself.
    case words(String, duration: TimeInterval, origin: DictationOrigin)
    case failure(KeyboardFailure)

    /// Nil when there is nothing to show: the words went through `handOff`, or there were none.
    /// `handOff` returns whether the App Group took the words.
    public static func of(_ outcome: InKeyboardOutcome, from origin: DictationOrigin, handOff: (String, TimeInterval) -> Bool) -> AwayResult? {
        let audioSaved = !origin.startedInPrivateField
        switch outcome {
        case let .text(text, duration):
            return handOff(text, duration) ? nil : .words(text, duration: duration, origin: origin)
        case let .failed(failure):
            return .failure(.inKeyboard(failure, audioSaved: audioSaved))
        case .noWords:
            return .failure(.dictation(.transcription(.noSpeech, audio: audioSaved ? .saved : .nothingToSave)))
        case .noSpeech, .discarded:
            return nil
        }
    }

    /// Kept on disk while words are held only in memory, so a keyboard process that starts after
    /// this one ended can say they were lost. It holds no text. A dictation outside a private
    /// field keeps its audio sealed for the app until its words are placed.
    public func record(heldAt now: Date = Date()) -> HeldWordsRecord? {
        guard case let .words(_, _, origin) = self else { return nil }
        let result = UndeliveredResult(requestID: origin.requestID, audio: origin.startedInPrivateField ? .nothingToSave : .saved)
        return HeldWordsRecord(result: result, heldAt: now)
    }

    /// What a later keyboard process shows for `record`: the words are gone with the process that
    /// held them, and the audio is said to be saved only when it was. Nil once the record is as old
    /// as Recents keeps a dictation (`RecentDictation.lifetime`): a dictation lost that long ago
    /// would only surprise.
    public static func lost(_ record: HeldWordsRecord, now: Date = Date()) -> AwayResult? {
        guard now.timeIntervalSince(record.heldAt) < RecentDictation.lifetime else { return nil }
        return .failure(.resultNotReceived(audioSaved: record.result.audio == .saved))
    }
}

/// Words a keyboard process held only in memory, and when it began holding them. No text.
public struct HeldWordsRecord: Codable, Equatable, Sendable {
    public let result: UndeliveredResult
    public let heldAt: Date

    public init(result: UndeliveredResult, heldAt: Date) {
        self.result = result
        self.heldAt = heldAt
    }
}
