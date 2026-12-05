import Foundation
import Testing
@testable import YapCore

/// The list the keyboard ships, so these cases rank against the real frequencies.
private let shipped: WordFrequencies = {
    let url = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("YapKeyboard/word-frequencies-en.txt")
    return WordFrequencies(contentsOf: url)!
}()

private let autocorrector = Autocorrector(frequencies: shipped)

/// What space does after `before`, as the keyboard asks: the word is unknown to the system checker
/// unless `known`, with the checker's `guesses`.
private func spaceAfter(_ before: String, known: Bool = false, guesses: [String] = [], replacement: String? = nil,
                        rejected: Set<String> = [], english: Bool = true) -> String? {
    let typed = SuggestionSlots.currentWord(before: before)
    let evidence = WordEvidence(typed: typed, isKnown: known, guesses: guesses, replacement: replacement)
    return autocorrector.slots(for: evidence, before: before, rejected: rejected, autoApplies: english).autocorrection
}

struct WordFrequenciesTests {
    @Test func looksUpEveryWordInTheShippedList() {
        #expect(shipped.count > 80_000)
        #expect(shipped.contains("the"))
        #expect(shipped.contains("a"))
        #expect(shipped.contains("don't"))
        #expect(!shipped.contains("teh"))
        #expect(!shipped.contains(""))
        #expect(shipped.log10Count("the")! > shipped.log10Count("ten")!)
    }

    @Test func findsListedWordsOneEditAway() {
        let words = Set(shipped.wordsOneEditAway(from: "teh"))
        #expect(words.isSuperset(of: ["the", "ten", "tea"]))
        #expect(!words.contains("teh"))
    }

    @Test func searchesAnyByteOrderedList() {
        let list = WordFrequencies(data: Data("a 5\nab 3\nb 9\n".utf8))
        #expect(list.contains("a") && list.contains("ab") && list.contains("b"))
        #expect(!list.contains("aa") && !list.contains("c"))
        #expect(list.log10Count("b") == log10(9))
    }
}

struct TypoCostTests {
    @Test func neighbouringKeysSwapsAndDoublingsAreCheapSlips() {
        let neighbour = TypoCost.between(typed: "thw", intended: "the")
        let farKey = TypoCost.between(typed: "thp", intended: "the")
        #expect(neighbour < farKey)
        #expect(TypoCost.between(typed: "teh", intended: "the") < 1)
        #expect(TypoCost.between(typed: "occured", intended: "occurred") < 1)
        #expect(TypoCost.between(typed: "dont", intended: "don't") < 1)
        #expect(TypoCost.between(typed: "the", intended: "the") == 0)
    }
}

struct AutocorrectTests {
    @Test func spaceFixesCommonTypos() {
        #expect(spaceAfter("teh") == "the")
        #expect(spaceAfter("I saw hte") == "the")
        #expect(spaceAfter("thw") == "the")
        #expect(spaceAfter("becuase") == "because")
        #expect(spaceAfter("recieve", guesses: ["receive", "relieve"]) == "receive")
        #expect(spaceAfter("it occured") == "occurred")
        #expect(spaceAfter("Teh") == "The")
    }

    @Test func frequencyAndKeyDistanceOutrankTheSystemOrder() {
        // The checker's order puts "ten" first; "the" is far commoner and one swap away.
        #expect(spaceAfter("teh", guesses: ["ten", "tech", "the"]) == "the")
    }

    @Test func missingApostrophesComeBack() {
        #expect(spaceAfter("dont") == "don't")
        #expect(spaceAfter("so im") == "I'm")
        #expect(spaceAfter("you cant", known: true) == "can't")
        #expect(spaceAfter("and i") == "I")
        #expect(spaceAfter("I'll be ill", known: true) == nil)
    }

    @Test func textReplacementsApplyOnSpace() {
        #expect(spaceAfter("omw", replacement: "On my way!") == "On my way!")
    }

    @Test func spelledWordsAndUnsureGuessesStay() {
        #expect(spaceAfter("the", known: true) == nil)
        #expect(spaceAfter("hello") == nil, "a listed word is known even if the checker isn't sure")
        #expect(spaceAfter("xqzvbnw") == nil, "nothing within reach")
    }

    @Test func wordsTheUserOwnsAreNeverCorrected() {
        #expect(spaceAfter("Yap", known: true) == nil, "a contact name or a learned word")
        #expect(spaceAfter("teh", rejected: ["teh"]) == nil, "kept as typed earlier this session")
    }

    @Test func namesNumbersAndAddressesAreNeverCorrected() {
        #expect(spaceAfter("I met Jhon") == nil)
        #expect(spaceAfter("Teh") == "The", "a capital at the start of a sentence is the auto-capital")
        #expect(spaceAfter("see you. Teh") == "The")
        #expect(spaceAfter("teh2") == nil)
        #expect(spaceAfter("go to www.teh") == nil)
        #expect(spaceAfter("mail me@teh") == nil)
        #expect(spaceAfter("http://teh") == nil)
        #expect(spaceAfter("#teh") == nil)
        #expect(spaceAfter("x") == nil)
    }

    @Test func theStripShowsTypedCorrectionAndAnAlternative() {
        let evidence = WordEvidence(typed: "teh", isKnown: false, guesses: ["ten", "the"])
        let slots = autocorrector.slots(for: evidence, before: "teh")
        #expect(slots.slots.count == 3)
        #expect(slots.slots[0] == .init(text: "teh", kind: .typed))
        #expect(slots.slots[1].text == "the")
        #expect(slots.middleIsCorrection)
    }

    @Test func anUnsureGuessIsOfferedButNotMarked() {
        let evidence = WordEvidence(typed: "xqzvbnw", isKnown: false, guesses: ["xylophone"])
        let slots = autocorrector.slots(for: evidence, before: "xqzvbnw")
        #expect(slots.slots.map(\.text) == ["xqzvbnw", "xylophone"])
        #expect(!slots.middleIsCorrection)
    }
}

struct OtherLanguagesAndSlangTests {
    @Test func accentedAndNonEnglishWordsAreNeverReplacedBySpace() {
        #expect(spaceAfter("café") == nil)
        #expect(spaceAfter("olá") == nil)
        #expect(spaceAfter("Straße") == nil)
        #expect(spaceAfter("привет") == nil)
        #expect(spaceAfter("bien") == nil)
        #expect(spaceAfter("hola") == nil)
    }

    @Test func shortSlangNeedsMoreThanOneSlipSoItStays() {
        #expect(spaceAfter("rn") == nil)
        #expect(spaceAfter("ngl") == nil)
        #expect(spaceAfter("teh") == "the", "a swap is still one slip")
    }

    @Test func aLetterTypedThreeTimesIsIntentional() {
        #expect(spaceAfter("sooo") == nil)
        #expect(spaceAfter("nooooo") == nil)
    }

    @Test func outsideEnglishDocumentsSpaceAppliesNothing() {
        #expect(spaceAfter("teh", english: false) == nil)
        #expect(spaceAfter("dont", english: false) == nil)
    }

    @Test func suggestionsStayWhenSpaceWontApplyThem() {
        let evidence = WordEvidence(typed: "olá", isKnown: false, guesses: ["old", "ola"])
        let slots = autocorrector.slots(for: evidence, before: "olá")
        #expect(slots.slots.map(\.text).contains("old"))
        #expect(!slots.middleIsCorrection)
    }

    @Test func nothingIsAppliedUntilTheListIsLoaded() {
        let unloaded = Autocorrector(frequencies: nil)
        let evidence = WordEvidence(typed: "teh", isKnown: false, guesses: ["the"])
        #expect(unloaded.slots(for: evidence, before: "teh").autocorrection == nil)
        #expect(unloaded.slots(for: WordEvidence(typed: "dont", isKnown: false), before: "dont").autocorrection == "don't")
    }
}

struct AutocorrectSessionTests {
    let correction = AutocorrectSession.Correction(typed: "teh", corrected: "the", separator: " ")
    let afterCorrection = DocumentContext(before: "I saw the ", after: "")
    let afterBackspace = DocumentContext(before: "I saw the", after: "")

    func corrected() -> AutocorrectSession {
        var session = AutocorrectSession()
        session.corrected(correction, now: afterCorrection)
        return session
    }

    @Test func backspaceAfterACorrectionDeletesTheSeparatorAndOffersTheOriginal() {
        var session = corrected()
        session.backspaced(from: afterCorrection, to: afterBackspace)
        #expect(session.original(at: afterBackspace) == correction)
        let evidence = WordEvidence(typed: "the", isKnown: true, completions: ["then", "there"])
        let slots = autocorrector.slots(for: evidence, before: afterBackspace.before, original: "teh")
        #expect(slots.slots.first == .init(text: "teh", kind: .original))
        #expect(slots.autocorrection == nil)
    }

    @Test func tappingTheOriginalPutsItBack() {
        var session = corrected()
        session.backspaced(from: afterCorrection, to: afterBackspace)
        let edit = session.revert(at: afterBackspace)
        #expect(edit == WordEdit(deleteCount: 3, insert: "teh "))
        #expect(session.original(at: afterBackspace) == nil)
    }

    @Test func aCorrectionOfSeveralWordsCanBeUndone() {
        var session = AutocorrectSession()
        let twoWords = AutocorrectSession.Correction(typed: "alot", corrected: "a lot", separator: " ")
        let corrected = DocumentContext(before: "thanks a lot ", after: "")
        let backspaced = DocumentContext(before: "thanks a lot", after: "")
        session.corrected(twoWords, now: corrected)
        session.backspaced(from: corrected, to: backspaced)
        let edit = session.revert(at: backspaced)
        #expect(edit == WordEdit(deleteCount: 5, insert: "alot "))
    }

    @Test func originalIsNotOfferedAtAnotherContext() {
        var session = corrected()
        session.backspaced(from: afterCorrection, to: afterBackspace)
        let elsewhere = DocumentContext(before: "We saw the", after: "")
        #expect(session.original(at: afterBackspace) == correction)
        #expect(session.original(at: elsewhere) == nil)
    }

    @Test func revertingAloneDoesNotRejectTheWord() {
        var session = corrected()
        session.backspaced(from: afterCorrection, to: afterBackspace)
        _ = session.revert(at: afterBackspace)
        #expect(session.rejected.isEmpty)
    }

    @Test func holdingDeleteNeverReverts() {
        var session = corrected()
        session.backspaced(from: afterCorrection, to: afterBackspace)
        let next = DocumentContext(before: "I saw th", after: "")
        session.backspaced(from: afterBackspace, to: next)
        let edit = session.revert(at: next)
        #expect(session.original(at: next) == nil)
        #expect(edit == nil)
    }

    @Test func aDeleteOfMoreThanTheSeparatorOffersNothing() {
        var session = corrected()
        let wordDeleted = DocumentContext(before: "I saw ", after: "")
        session.backspaced(from: afterCorrection, to: wordDeleted)
        #expect(session.original(at: wordDeleted) == nil)
    }

    @Test func aStaleSnapshotNeverRevertsAnotherThe() {
        // The cursor moved to another "the " elsewhere; the text before it looks the same.
        var session = corrected()
        let elsewhere = DocumentContext(before: "I saw the ", after: "cat")
        session.backspaced(from: elsewhere, to: DocumentContext(before: "I saw the", after: "cat"))
        #expect(session.original(at: DocumentContext(before: "I saw the", after: "cat")) == nil)
    }

    @Test func theDocumentChangingUnderUsDropsTheCorrection() {
        var session = corrected()
        session.backspaced(from: afterCorrection, to: afterBackspace)
        session.observe(DocumentContext(before: "I saw the", after: " dog"))
        #expect(session.original(at: afterBackspace) == nil)
        let edit = session.revert(at: afterBackspace)
        #expect(edit == nil)
    }

    @Test func anyOtherKeyKeepsTheCorrection() {
        var session = corrected()
        session.settle()
        session.backspaced(from: afterCorrection, to: afterBackspace)
        #expect(session.original(at: afterBackspace) == nil)
    }

    @Test func keepingTheTypedWordStopsItsCorrection() {
        var session = AutocorrectSession()
        _ = session.keep("Gonna", isKnown: false)
        #expect(spaceAfter("gonna", rejected: session.rejected) == nil)
    }

    @Test func onlyWordsTheCheckerDoesNotKnowAreLearned() {
        var session = AutocorrectSession()
        let learnsUnknown = session.keep("gonna", isKnown: false)
        let learnsKnown = session.keep("hello", isKnown: true)
        #expect(learnsUnknown)
        #expect(!learnsKnown)
    }

    @Test func spaceReturnAndPunctuationEndAWord() {
        for text in [" ", "\n", ".", ",", "!", "?", ";", ":", ")", "\""] {
            #expect(AutocorrectSession.endsWord(text), "\(text.debugDescription)")
        }
        for text in ["a", "'", "-", "@", "/", "1"] {
            #expect(!AutocorrectSession.endsWord(text), "\(text.debugDescription)")
        }
    }
}
