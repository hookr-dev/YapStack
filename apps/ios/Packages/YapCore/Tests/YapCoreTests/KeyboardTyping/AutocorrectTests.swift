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
                        rejected: Set<String> = []) -> String? {
    let typed = SuggestionSlots.currentWord(before: before)
    let evidence = WordEvidence(typed: typed, isKnown: known, guesses: guesses, replacement: replacement)
    return autocorrector.slots(for: evidence, before: before, rejected: rejected).autocorrection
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
        #expect(spaceAfter("teh", rejected: ["teh"]) == nil, "reverted earlier this session")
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
        #expect(slots.slots[0] == .init(text: "teh", isTyped: true))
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

struct AutocorrectSessionTests {
    @Test func backspaceRightAfterACorrectionRestoresTheTypedWord() {
        var session = AutocorrectSession()
        let applied = session.apply(typed: "teh", corrected: "the", separator: " ")
        #expect(applied.deleteCount == 3 && applied.insert == "the")
        let revert = session.revert(before: "I saw the ")
        #expect(revert?.deleteCount == 4)
        #expect(revert?.insert == "teh ")
        #expect(session.rejected.contains("teh"))
        #expect(spaceAfter("teh", rejected: session.rejected) == nil)
    }

    @Test func aSecondBackspaceIsAnOrdinaryDelete() {
        var session = AutocorrectSession()
        _ = session.apply(typed: "teh", corrected: "the", separator: " ")
        _ = session.revert(before: "the ")
        #expect(session.revert(before: "teh ") == nil)
    }

    @Test func anyOtherKeyKeepsTheCorrection() {
        var session = AutocorrectSession()
        _ = session.apply(typed: "teh", corrected: "the", separator: " ")
        session.settle()
        #expect(session.revert(before: "the ") == nil)
        #expect(session.rejected.isEmpty)
    }

    @Test func noRevertWhenTheTextNoLongerEndsWithTheCorrection() {
        var session = AutocorrectSession()
        _ = session.apply(typed: "teh", corrected: "the", separator: ",")
        #expect(session.revert(before: "the ") == nil)
        #expect(session.rejected.isEmpty)
    }

    @Test func keepingTheTypedWordStopsItsCorrection() {
        var session = AutocorrectSession()
        session.keep("Gonna")
        #expect(spaceAfter("gonna", rejected: session.rejected) == nil)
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
