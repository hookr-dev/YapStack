import Foundation
import Testing
@testable import YapCore

struct PhraseContextTests {
    @Test func aSpaceAfterWordsGivesTheLastTwo() {
        #expect(PhraseContext(before: "I will see ") == .words(["will", "see"]))
        #expect(PhraseContext(before: "Thanks ") == .words(["thanks"]))
        #expect(PhraseContext(before: "Sure, thanks ") == .words(["sure", "thanks"]))
    }

    @Test func sentenceEndsAndEmptyFieldsStartASentence() {
        #expect(PhraseContext(before: "") == .sentenceStart)
        #expect(PhraseContext(before: "Done. ") == .sentenceStart)
        #expect(PhraseContext(before: "Done.") == .sentenceStart)
        #expect(PhraseContext(before: "Really?\" ") == .sentenceStart)
        #expect(PhraseContext(before: "Hi\n") == .sentenceStart)
    }

    @Test func noContextMidWordOrAfterACommaOrAnAddress() {
        #expect(PhraseContext(before: "Hel") == nil)
        #expect(PhraseContext(before: "Sure,") == nil)
        #expect(PhraseContext(before: "mail me@example.com ") == nil)
        #expect(PhraseContext(before: "room 42 ") == nil)
    }

    @Test func aNonWordBeforeTheLastWordLeavesOneWord() {
        #expect(PhraseContext(before: "at 5 then ") == .words(["then"]))
    }
}

struct TypedRunTests {
    /// Types `text` the way the keys would, returning what each space taught.
    private func type(_ text: String, into run: inout TypedRun, after start: String = "") -> [PhraseExample] {
        var before = start
        var learned: [PhraseExample] = []
        for character in text {
            if character == " " {
                let token = String(before.split(separator: " ", omittingEmptySubsequences: false).last ?? "")
                if let example = run.ended(token) { learned.append(example) }
            } else {
                run.typed(String(character), before: before)
            }
            before.append(character)
        }
        return learned
    }

    @Test func learnsEachTypedWordAfterTheOnesTypedBeforeIt() {
        var run = TypedRun()
        let learned = type("I will see you ", into: &run)
        #expect(learned == [
            PhraseExample(word: "I", context: .sentenceStart),
            PhraseExample(word: "will", context: .words(["i"])),
            PhraseExample(word: "see", context: .words(["i", "will"])),
            PhraseExample(word: "you", context: .words(["will", "see"])),
        ])
    }

    @Test func neverLearnsTheDocumentsOwnWords() {
        var run = TypedRun()
        // The run starts mid-sentence after text already in the field: its first word has no
        // context, and the field's words never become one.
        let learned = type("see you ", into: &run, after: "Sure, I will ")
        #expect(learned == [PhraseExample(word: "you", context: .words(["see"]))])
    }

    @Test func aWordThatBeganInTheDocumentIsNotLearned() {
        var run = TypedRun()
        let learned = type("ld peace ", into: &run, after: "hello wor")
        #expect(learned == [])
    }

    @Test func aSentenceEndStartsTheNextWordsContextAfresh() {
        var run = TypedRun()
        let learned = type("Done. Thanks ", into: &run)
        #expect(learned.last == PhraseExample(word: "Thanks", context: .sentenceStart))
    }

    @Test func breakingTheRunForgetsTheContext() {
        var run = TypedRun()
        _ = type("see you ", into: &run)
        run.breakRun()
        #expect(type("soon ", into: &run, after: "see you ") == [])
    }

    @Test func deletingPastTheTokenBreaksTheRun() {
        var run = TypedRun()
        _ = type("see ", into: &run)
        run.deletedBackward()
        #expect(type("you ", into: &run, after: "se") == [])
    }

    @Test func aTokenWithDigitsIsNotLearned() {
        var run = TypedRun()
        #expect(type("at 5pm today ", into: &run, after: "Meet ").isEmpty)
    }
}

struct LearnedPhrasesTests {
    @Test func countsAndRecencyRankFollowers() {
        var learned = LearnedPhrases()
        learned.learn(PhraseExample(word: "soon", context: .words(["see", "you"])))
        learned.learn(PhraseExample(word: "later", context: .words(["see", "you"])))
        learned.learn(PhraseExample(word: "later", context: .words(["see", "you"])))
        learned.learn(PhraseExample(word: "there", context: .words(["see", "you"])))
        #expect(learned.next(after: "see you").map(\.word) == ["later", "there", "soon"])
        #expect(learned.next(after: "you").map(\.word) == ["later", "there", "soon"])
    }

    @Test func eachContextKeepsAtMostSixFollowers() {
        var learned = LearnedPhrases()
        for word in ["a", "b", "c", "d", "e", "f", "g", "h"] {
            learned.learn(PhraseExample(word: word, context: .words(["x"])))
        }
        #expect(learned.next(after: "x").count == LearnedPhrases.maxFollowers)
        #expect(learned.next(after: "x").first?.word == "h")
    }

    @Test func theOldestContextsGoPastTheCap() {
        var learned = LearnedPhrases()
        for index in 0...LearnedPhrases.maxContexts {
            learned.learn(PhraseExample(word: "next", context: .words(["w\(index)"])))
        }
        #expect(learned.contextCount <= LearnedPhrases.maxContexts)
        #expect(learned.next(after: "w\(LearnedPhrases.maxContexts)").map(\.word) == ["next"])
        #expect(learned.next(after: "w0").isEmpty)
    }

    @Test func aSentenceStartIsStoredInLowerCaseButIAndNamesKeepCapitals() {
        #expect(LearnedPhrases.stored("Thanks", startsSentence: true) == "thanks")
        #expect(LearnedPhrases.stored("I'm", startsSentence: true) == "I'm")
        #expect(LearnedPhrases.stored("i", startsSentence: false) == "I")
        #expect(LearnedPhrases.stored("Sam", startsSentence: false) == "Sam")
        #expect(LearnedPhrases.stored("NASA", startsSentence: true) == "NASA")
    }

    @Test func removeAllForgetsEverything() throws {
        var learned = LearnedPhrases()
        learned.learn(PhraseExample(word: "soon", context: .words(["see"])))
        learned.removeAll()
        #expect(learned.isEmpty)
        let decoded = try JSONDecoder().decode(LearnedPhrases.self, from: JSONEncoder().encode(learned))
        #expect(decoded.isEmpty)
    }

    @Test func survivesAnEncodeAndDecode() throws {
        var learned = LearnedPhrases()
        learned.learn(PhraseExample(word: "soon", context: .words(["see", "you"])))
        let decoded = try JSONDecoder().decode(LearnedPhrases.self, from: JSONEncoder().encode(learned))
        #expect(decoded == learned)
    }
}

struct NextWordPredictorTests {
    let common = CommonPhrases(text: "# comment\n^\tI\tthanks\tthe\nyou\tare\tcan\tknow\nsee\tyou\tif\tthe\n")

    @Test func theCommonTableFillsInBeforeAnythingIsLearned() {
        let predictor = NextWordPredictor(common: common)
        #expect(predictor.words(after: .words(["see"])) == ["you", "if", "the"])
        #expect(predictor.words(after: .words(["nothing"])) == [])
    }

    @Test func aPairTheUserTypedComesFirstThenTrustedWordsThenTheTable() {
        var learned = LearnedPhrases()
        learned.learn(PhraseExample(word: "soon", context: .words(["see", "you"])))
        learned.learn(PhraseExample(word: "guys", context: .words(["thank", "you"])))
        learned.learn(PhraseExample(word: "guys", context: .words(["thank", "you"])))
        let predictor = NextWordPredictor(learned: learned, common: common)
        #expect(predictor.words(after: .words(["see", "you"])) == ["soon", "guys", "are"])
    }

    @Test func aWordTypedOnceFollowsTheTable() {
        var learned = LearnedPhrases()
        learned.learn(PhraseExample(word: "later", context: .words(["you"])))
        let predictor = NextWordPredictor(learned: learned, common: CommonPhrases(text: "you\tare\n"))
        #expect(predictor.words(after: .words(["you"])) == ["are", "later"])
    }

    @Test func predictionsAreCasedByTheFieldsAutoCapitalization() {
        let predictor = NextWordPredictor(common: common)
        #expect(predictor.predictions(before: "", capitalization: .sentences) == ["I", "Thanks", "The"])
        #expect(predictor.predictions(before: "Hi. ", capitalization: .sentences) == ["I", "Thanks", "The"])
        #expect(predictor.predictions(before: "Hi.", capitalization: .sentences) == ["I", "Thanks", "The"])
        #expect(predictor.predictions(before: "I see ", capitalization: .sentences) == ["you", "if", "the"])
        #expect(predictor.predictions(before: "I see ", capitalization: .words) == ["You", "If", "The"])
        #expect(predictor.predictions(before: "I SEE ", capitalization: .allCharacters) == ["YOU", "IF", "THE"])
        #expect(predictor.predictions(before: "", capitalization: .none) == ["I", "thanks", "the"])
    }

    @Test func noPredictionsMidWord() {
        #expect(NextWordPredictor(common: common).predictions(before: "I se", capitalization: .sentences).isEmpty)
    }

    @Test func tappingInsertsTheWordAndASpace() {
        #expect(NextWordPredictor.insertion(of: "you", before: "see ") == "you ")
        #expect(NextWordPredictor.insertion(of: "Thanks", before: "Hi.") == " Thanks ")
        #expect(NextWordPredictor.insertion(of: "I", before: "") == "I ")
    }

    @Test func theBundledTableIsWellFormedAndSmall() throws {
        let url = URL(filePath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "YapKeyboard/next-words-en.txt")
        let text = try String(contentsOf: url, encoding: .utf8)
        let table = try #require(CommonPhrases(contentsOf: url))
        #expect(table.contextCount > 200)
        #expect(text.utf8.count < 16_384)
        #expect(!table.next(after: LearnedPhrases.sentenceStartKey).isEmpty)
        for line in text.split(separator: "\n") where !line.hasPrefix("#") {
            let fields = line.split(separator: "\t")
            #expect((2...NextWordPredictor.count + 1).contains(fields.count), "\(line)")
            #expect(fields.first.map { $0 == $0.lowercased() } == true, "\(line)")
        }
    }
}

struct TypingPreferencesTests {
    let autocorrector = Autocorrector(frequencies: WordFrequencies(data: Data("the 1000\nten 50\n".utf8)))

    private func defaults(_ values: [String: Bool]) -> UserDefaults {
        let defaults = UserDefaults(suiteName: "typing-\(UUID().uuidString)")!
        for (key, value) in values { defaults.set(value, forKey: key) }
        return defaults
    }

    @Test func bothSwitchesAreOnUntilTurnedOff() {
        #expect(TypingPreferences(in: nil) == TypingPreferences(autocorrects: true, playsHaptics: true))
        #expect(TypingPreferences(in: defaults([:])) == TypingPreferences(autocorrects: true, playsHaptics: true))
        let off = TypingPreferences(in: defaults([KeyboardPreference.autocorrects: false, KeyboardPreference.haptics: false]))
        #expect(off == TypingPreferences(autocorrects: false, playsHaptics: false))
    }

    @Test func autocorrectOffStillSuggestsButNeverReplaces() {
        let evidence = WordEvidence(typed: "teh", isKnown: false, guesses: ["the"])
        let on = TypingPreferences(autocorrects: true)
        let off = TypingPreferences(autocorrects: false)
        let applied = autocorrector.slots(for: evidence, before: "teh", autoApplies: on.appliesCorrections(documentIsEnglish: true))
        let offered = autocorrector.slots(for: evidence, before: "teh", autoApplies: off.appliesCorrections(documentIsEnglish: true))
        #expect(applied.autocorrection == "the")
        #expect(offered.autocorrection == nil)
        #expect(offered.slots.map(\.text).contains("the"))
        #expect(!on.appliesCorrections(documentIsEnglish: false))
    }
}

struct PredictionPolicyTests {
    @Test func secureAndPrivateFieldsNeitherPredictNorLearn() {
        let secure = SuggestionPolicy(FieldTraits(isSecureTextEntry: true))
        #expect(!secure.allowsPredictions)
        #expect(!secure.allowsLearning)
        let email = SuggestionPolicy(FieldTraits(keyboard: .email))
        #expect(!email.allowsLearning)
        let code = SuggestionPolicy(FieldTraits(contentType: .oneTimeCode))
        #expect(!code.allowsLearning)
    }

    @Test func fieldsThatTurnCheckingOffAreNotLearnedFrom() {
        #expect(!SuggestionPolicy(FieldTraits(autocorrectionDisabled: true)).allowsLearning)
        #expect(!SuggestionPolicy(FieldTraits(spellCheckingDisabled: true)).allowsLearning)
        let noPredictions = SuggestionPolicy(FieldTraits(predictionDisabled: true))
        #expect(!noPredictions.allowsLearning)
        #expect(!noPredictions.allowsPredictions)
        #expect(noPredictions.allowsSuggestions)
    }

    @Test func anOrdinaryFieldPredictsAndLearns() {
        let plain = SuggestionPolicy(FieldTraits())
        #expect(plain.allowsPredictions && plain.allowsLearning)
    }
}

struct LearnedPhrasesFileTests {
    @Test func writesReadsAndClears() throws {
        let file = LearnedPhrasesFile(url: FileManager.default.temporaryDirectory
            .appending(path: "phrases-\(UUID().uuidString)/learned-phrases.json"))
        #expect(file.read().isEmpty)
        var learned = LearnedPhrases()
        learned.learn(PhraseExample(word: "soon", context: .words(["see", "you"])))
        try file.write(learned)
        #expect(file.read() == learned)
        file.clear()
        #expect(file.read().isEmpty)
    }

    @Test func aFullModelStaysSmallOnDisk() throws {
        var learned = LearnedPhrases()
        for context in 0..<LearnedPhrases.maxContexts {
            for follower in 0..<LearnedPhrases.maxFollowers {
                learned.learn(PhraseExample(word: "follower\(follower)", context: .words(["context\(context)"])))
            }
        }
        let bytes = try JSONEncoder().encode(learned).count
        #expect(bytes < 1_048_576, "\(bytes) bytes")
    }
}
