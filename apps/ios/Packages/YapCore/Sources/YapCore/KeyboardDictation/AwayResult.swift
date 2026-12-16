import Foundation

/// What the keyboard shows on its next appearance for its own dictation that ended while it was
/// off screen. iOS builds a new controller for each appearance, so the one that started the
/// dictation can be gone when it ends.
public enum AwayResult: Equatable, Sendable {
    /// Words the App Group couldn't take. The keyboard keeps them in memory and places them itself.
    case words(String, origin: DictationOrigin)
    case failure(KeyboardFailure)

    /// Nil when there is nothing to show: the words went through `handOff`, or there were none.
    /// `handOff` returns whether the App Group took the words.
    public static func of(_ outcome: InKeyboardOutcome, from origin: DictationOrigin, handOff: (String) -> Bool) -> AwayResult? {
        let audioSaved = !origin.startedInPrivateField
        switch outcome {
        case let .text(text):
            return handOff(text) ? nil : .words(text, origin: origin)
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
    public var record: UndeliveredResult? {
        guard case let .words(_, origin) = self else { return nil }
        return UndeliveredResult(requestID: origin.requestID, audio: origin.startedInPrivateField ? .nothingToSave : .saved)
    }

    /// What a later keyboard process shows for `record`: the words are gone with the process that
    /// held them, and the audio is said to be saved only when it was.
    public static func lost(_ record: UndeliveredResult) -> AwayResult {
        .failure(.resultNotReceived(audioSaved: record.audio == .saved))
    }
}
