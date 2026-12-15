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

    @Test func quotesAreDroppedAndCurlyApostrophesStraightened() {
        #expect(PhraseContext(before: "he said “don’t ") == .words(["said", "don't"]))
        #expect(PhraseContext(before: "(see ") == .words(["see"]))
    }

    @Test func aNonWordBeforeTheLastWordLeavesOneWord() {
        #expect(PhraseContext(before: "at 5 then ") == .words(["then"]))
    }
}

struct TypedRunTests {
    /// Types `text` the way the keys would, returning what each space taught.
    private func type(_ text: String, into run: inout TypedRun, after start: String = "", field: FieldTraits = FieldTraits()) -> [PhraseExample] {
        run.observe(field)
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

    @Test func aRefusedFieldsWordsNeverBecomeContext() {
        var run = TypedRun()
        #expect(type("hunter two ", into: &run, field: FieldTraits(isSecureTextEntry: true)).isEmpty)
        // Back in an ordinary field, the run starts over: "two" isn't a context.
        #expect(type("you ", into: &run, after: "hunter two ") == [])
        #expect(type("soon ", into: &run, after: "hunter two you ") == [PhraseExample(word: "soon", context: .words(["you"]))])
    }

    @Test func fieldsThatTurnLearningOffLearnNothing() {
        for field in [
            FieldTraits(autocorrectionDisabled: true), FieldTraits(spellCheckingDisabled: true),
            FieldTraits(predictionDisabled: true), FieldTraits(keyboard: .email), FieldTraits(contentType: .oneTimeCode),
        ] {
            var run = TypedRun()
            #expect(type("I will see you ", into: &run, field: field).isEmpty)
        }
    }

    @Test func anotherFieldEndsTheRun() {
        var run = TypedRun()
        _ = type("see ", into: &run)
        run.observe(FieldTraits(keyboard: .webSearch))
        run.observe(FieldTraits())
        #expect(type("you ", into: &run, after: "see ") == [])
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

    @Test func mergingAddsCountsFromTheSameReset() {
        var memory = LearnedPhrases()
        memory.learn(PhraseExample(word: "later", context: .words(["you"])))
        var file = LearnedPhrases()
        file.learn(PhraseExample(word: "later", context: .words(["you"])))
        file.learn(PhraseExample(word: "soon", context: .words(["you"])))
        memory.merge(file)
        #expect(memory.next(after: "you").map(\.count) == [2, 1])
        #expect(memory.next(after: "you").map(\.word) == ["later", "soon"])

        var older = LearnedPhrases(resetToken: 0)
        older.learn(PhraseExample(word: "old", context: .words(["you"])))
        var current = LearnedPhrases(resetToken: 1)
        current.merge(older)
        #expect(current.isEmpty)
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

    @Test func aNamedSlotKeepsTheSentenceStartForItsChip() {
        let predictor = NextWordPredictor(common: common)
        #expect(predictor.predictions(before: "", capitalization: .sentences, atSentenceStart: false).isEmpty)
        #expect(predictor.predictions(before: "Done. ", capitalization: .sentences, atSentenceStart: false).isEmpty)
        #expect(predictor.predictions(before: "I see ", capitalization: .sentences, atSentenceStart: false) == ["you", "if", "the"])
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
        #expect(NextWordPredictor.insertion(of: "see", before: "(") == "see ")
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

    @Test func autocorrectOffStillSuggestsButFixesNoSpelling() {
        let evidence = WordEvidence(typed: "teh", isKnown: false, guesses: ["the"])
        let on = TypingPreferences(autocorrects: true)
        let off = TypingPreferences(autocorrects: false)
        let applied = autocorrector.slots(for: evidence, before: "teh", correctsSpelling: on.autocorrects)
        let offered = autocorrector.slots(for: evidence, before: "teh", correctsSpelling: off.autocorrects)
        #expect(applied.autocorrection == "the")
        #expect(offered.autocorrection == nil)
        #expect(offered.slots.map(\.text).contains("the"))
        let contraction = autocorrector.slots(for: WordEvidence(typed: "dont", isKnown: false), before: "dont", correctsSpelling: false)
        #expect(contraction.autocorrection == nil)
    }

    @Test func autocorrectOffStillAppliesTheUsersTextReplacements() {
        let evidence = WordEvidence(typed: "omw", isKnown: false, replacement: "On my way!")
        let offered = autocorrector.slots(for: evidence, before: "omw", correctsSpelling: false)
        #expect(offered.autocorrection == "On my way!")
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
        #expect(file.read(resetToken: 0).isEmpty)
        var learned = LearnedPhrases()
        learned.learn(PhraseExample(word: "soon", context: .words(["see", "you"])))
        try file.write(learned)
        #expect(file.read(resetToken: 0) == learned)
        file.clear()
        #expect(file.read(resetToken: 0).isEmpty)
    }

    @Test func aCorruptFileReadsAsNothingLearned() throws {
        let file = LearnedPhrasesFile(url: FileManager.default.temporaryDirectory
            .appending(path: "phrases-\(UUID().uuidString)/learned-phrases.json"))
        try FileManager.default.createDirectory(at: file.url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("{\"followers\": [1, 2".utf8).write(to: file.url)
        #expect(file.read(resetToken: 0) == LearnedPhrases())
        #expect(file.read(resetToken: 3) == LearnedPhrases(resetToken: 3))
    }

    /// Two keyboard processes and the app: a reset reaches both, and the one that wasn't on screen
    /// can't write its old words back.
    @Test func aResetReachesEveryProcessAndOldWritesAreIgnored() throws {
        let file = LearnedPhrasesFile(url: FileManager.default.temporaryDirectory
            .appending(path: "phrases-\(UUID().uuidString)/learned-phrases.json"))
        var resetA = LearnedPhrasesReset(), resetB = LearnedPhrasesReset()
        var a = file.read(resetToken: 0), b = file.read(resetToken: 0)
        resetA.apply(token: 0, to: &a)
        resetB.apply(token: 0, to: &b)
        a.learn(PhraseExample(word: "secret", context: .words(["my"])))
        b.learn(PhraseExample(word: "plan", context: .words(["my"])))
        try file.write(a)

        // The app raises the token and removes the file.
        let token = 1
        file.clear()

        // Process A appears first and drops its words.
        #expect(resetA.apply(token: token, to: &a))
        #expect(a.isEmpty)
        #expect(!resetA.apply(token: token, to: &a))

        // Process B, still holding its old words, goes away and saves them.
        try file.write(b)
        #expect(file.read(resetToken: token).isEmpty)

        // When B next appears it drops them too.
        #expect(resetB.apply(token: token, to: &b))
        #expect(b.isEmpty)

        // Words learned after the reset are kept.
        a.learn(PhraseExample(word: "new", context: .words(["my"])))
        try file.write(a)
        #expect(file.read(resetToken: token).next(after: "my").map(\.word) == ["new"])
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

struct LearnedWordsResetRequestTests {
    @Test func aResetHandsKeptWordsToTheKeyboardAndRaisesTheToken() {
        let defaults = UserDefaults(suiteName: "reset-\(UUID().uuidString)")!
        defaults.set(["Yapstack", "omw"], forKey: KeyboardPreference.learnedWords)
        defaults.set(true, forKey: KeyboardPreference.forgetLearnedWords)
        KeyboardPreference.raiseLearnedWordsReset(in: defaults)
        #expect(defaults.integer(forKey: KeyboardPreference.learnedWordsReset) == 1)
        #expect(defaults.stringArray(forKey: KeyboardPreference.wordsToUnlearn) == ["Yapstack", "omw"])
        #expect(defaults.stringArray(forKey: KeyboardPreference.learnedWords) == nil)
        #expect(!defaults.bool(forKey: KeyboardPreference.forgetLearnedWords))

        defaults.set(["later"], forKey: KeyboardPreference.learnedWords)
        KeyboardPreference.raiseLearnedWordsReset(in: defaults)
        #expect(defaults.integer(forKey: KeyboardPreference.learnedWordsReset) == 2)
        #expect(defaults.stringArray(forKey: KeyboardPreference.wordsToUnlearn) == ["Yapstack", "later", "omw"])
    }
}
