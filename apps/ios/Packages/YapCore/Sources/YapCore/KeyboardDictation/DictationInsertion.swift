import Foundation

/// What a dictation puts into the field: its text, with a space first when the cursor follows a
/// word or punctuation. Every route trims its text, so without the space a second dictation would
/// run into the first ("soon.See you").
public struct DictationInsertion: Equatable, Sendable {
    /// The dictation's own text, which the receipt counts and Redo puts back.
    public let text: String
    /// What goes into the field, and what Undo takes out.
    public let inserted: String

    /// `separatesWords` is false in URL, email and username fields, where a space would break
    /// what was dictated ("john@" then "gmail.com").
    public init(_ text: String, before: String, separatesWords: Bool = true) {
        self.text = text
        let startsApart = text.first.map {
            $0.isWhitespace || Self.attachesToPrevious($0) || NextWordPredictor.writesWithoutSpaces($0)
        } ?? true
        let joinsPrevious = before.last.map { "@#/".contains($0) } ?? false
        let spaced = separatesWords && !startsApart && !joinsPrevious
        inserted = (spaced ? NextWordPredictor.spaceNeeded(before: before) : "") + text
    }

    /// Closing punctuation belongs against the word before it.
    private static func attachesToPrevious(_ character: Character) -> Bool {
        ".,;:!?)]}\u{201D}\u{2019}".contains(character)
    }
}

/// A dictation this keyboard inserted, so Undo can tell its own text from the user's.
public struct InsertedDictation: Equatable, Sendable {
    public let insertion: DictationInsertion
    /// The field it went into.
    public let document: UUID?
    /// The keyboard's count of the user's edits when it went in.
    public let edits: Int

    public init(_ insertion: DictationInsertion, document: UUID?, edits: Int) {
        self.insertion = insertion
        self.document = document
        self.edits = edits
    }

    /// True while nothing has been typed, picked or moved with these keys, the field is the same,
    /// and the text before the cursor still ends with the insertion. A host may hand over only the
    /// last part of its text, so a context that is itself the tail of the insertion counts too.
    public func mayUndo(before: String?, document: UUID?, edits: Int) -> Bool {
        guard edits == self.edits, document == self.document, let before, !before.isEmpty else { return false }
        return before.hasSuffix(insertion.inserted) || insertion.inserted.hasSuffix(before)
    }
}
