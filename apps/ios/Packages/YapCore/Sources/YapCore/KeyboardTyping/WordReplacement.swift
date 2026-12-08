import Foundation

/// The host document around the cursor, as the keyboard last read it.
public struct DocumentContext: Equatable, Sendable {
    public var before: String
    public var after: String
    public var selectedText: String

    public init(before: String = "", after: String = "", selectedText: String = "") {
        self.before = before
        self.after = after
        self.selectedText = selectedText
    }
}

/// An edit through the text proxy: delete backward this many characters, then insert.
public struct WordEdit: Equatable, Sendable {
    public let deleteCount: Int
    public let insert: String

    public init(deleteCount: Int, insert: String) {
        self.deleteCount = deleteCount
        self.insert = insert
    }
}

/// The keyboard can only delete backward from the cursor, so replacing a word is safe only while the
/// cursor still sits at the end of that word. A cursor moved by the trackpad, a cursor inside a
/// word, or a selection would make the deletes land on other text.
public enum WordReplacement: Sendable {
    /// Replaces `word`, the word the suggestions were made for, with `text`; nil when the live
    /// document no longer has `word` whole before an unselected cursor.
    public static func plan(replacing word: String, with text: String, in context: DocumentContext) -> WordEdit? {
        guard !word.isEmpty, context.selectedText.isEmpty,
              SuggestionSlots.currentWord(before: context.before) == word,
              !(context.after.first.map(SuggestionSlots.isWordCharacter) ?? false)
        else { return nil }
        return WordEdit(deleteCount: word.count, insert: text)
    }
}
