import CoreGraphics
import Foundation
import Testing
@testable import YapCore

struct ShiftLatchTests {
    let start = Date(timeIntervalSinceReferenceDate: 0)

    @Test func aTapShiftsOneLetter() {
        var shift = ShiftLatch()
        shift.tap(at: start)
        #expect(shift.state == .once)
        shift.typedCharacter()
        #expect(shift.state == .off)
    }

    @Test func aDoubleTapLocksCapsUntilTapped() {
        var shift = ShiftLatch()
        shift.tap(at: start)
        shift.tap(at: start.addingTimeInterval(0.2))
        #expect(shift.state == .locked)
        shift.typedCharacter()
        shift.typedCharacter()
        #expect(shift.state == .locked)
        shift.tap(at: start.addingTimeInterval(5))
        #expect(shift.state == .off)
    }

    @Test func twoSlowTapsToggleTwice() {
        var shift = ShiftLatch()
        shift.tap(at: start)
        shift.tap(at: start.addingTimeInterval(1))
        #expect(shift.state == .off)
    }

    @Test func aDoubleTapFromAnAutoCapitalLocks() {
        var shift = ShiftLatch()
        shift.autoCapitalize(true)
        shift.tap(at: start)
        #expect(shift.state == .off)
        shift.tap(at: start.addingTimeInterval(0.2))
        #expect(shift.state == .locked)
    }

    @Test func autoCapitalsNeverBreakCapsLock() {
        var shift = ShiftLatch(.locked)
        shift.autoCapitalize(false)
        #expect(shift.state == .locked)
        var plain = ShiftLatch()
        plain.autoCapitalize(true)
        #expect(plain.state == .once)
        plain.autoCapitalize(false)
        #expect(plain.state == .off)
    }
}

struct AutoCapitalizationTests {
    @Test func sentencesCapitalizeAtTheStartAndAfterEndPunctuation() {
        let yes = ["", "Hello. ", "Really? ", "Wow! ", "Line\n", "He said \"hi.\" ", "  ", "Done.\n  "]
        let no = ["Hello", "Hello ", "Hello, ", "e.g", "3.5", "Hi.there"]
        for text in yes { #expect(AutoCapitalization.shouldCapitalize(mode: .sentences, before: text), "\(text)") }
        for text in no { #expect(!AutoCapitalization.shouldCapitalize(mode: .sentences, before: text), "\(text)") }
    }

    @Test func otherModes() {
        #expect(!AutoCapitalization.shouldCapitalize(mode: .none, before: ""))
        #expect(AutoCapitalization.shouldCapitalize(mode: .allCharacters, before: "ABC"))
        #expect(AutoCapitalization.shouldCapitalize(mode: .words, before: "New "))
        #expect(!AutoCapitalization.shouldCapitalize(mode: .words, before: "New"))
    }
}

struct TypingRulesTests {
    @Test func aQuickDoubleSpaceAfterAWordTypesAPeriod() {
        #expect(TypingRules.doubleSpaceMakesPeriod(before: "Hello ", sinceLastSpace: 0.2))
        #expect(TypingRules.doubleSpaceMakesPeriod(before: "it's 42 ", sinceLastSpace: 0.2))
        #expect(TypingRules.doubleSpaceMakesPeriod(before: "(see this) ", sinceLastSpace: 0.2))
    }

    @Test func noPeriodWhenSlowOrAfterPunctuationOrSpace() {
        #expect(!TypingRules.doubleSpaceMakesPeriod(before: "Hello ", sinceLastSpace: 1))
        #expect(!TypingRules.doubleSpaceMakesPeriod(before: "Hello ", sinceLastSpace: nil))
        #expect(!TypingRules.doubleSpaceMakesPeriod(before: "Hello. ", sinceLastSpace: 0.2))
        #expect(!TypingRules.doubleSpaceMakesPeriod(before: "Hello  ", sinceLastSpace: 0.2))
        #expect(!TypingRules.doubleSpaceMakesPeriod(before: " ", sinceLastSpace: 0.2))
        #expect(!TypingRules.doubleSpaceMakesPeriod(before: "Hello", sinceLastSpace: 0.2))
    }

    @Test func numberLayersReturnToLettersAfterSpace() {
        #expect(TypingRules.layer(after: " ", on: .numbers) == .letters)
        #expect(TypingRules.layer(after: " ", on: .symbols) == .letters)
        #expect(TypingRules.layer(after: "'", on: .numbers) == .letters)
        #expect(TypingRules.layer(after: "4", on: .numbers) == .numbers)
        #expect(TypingRules.layer(after: "#", on: .symbols) == .symbols)
        #expect(TypingRules.layer(after: "a", on: .letters) == .letters)
    }

    @Test func wordDeletionTakesTheWordAndTheSpaceAfterIt() {
        #expect(TypingRules.wordDeletionLength(before: "hello world") == 5)
        #expect(TypingRules.wordDeletionLength(before: "hello world ") == 6)
        #expect(TypingRules.wordDeletionLength(before: "it's") == 4)
        #expect(TypingRules.wordDeletionLength(before: "wait...") == 3)
        #expect(TypingRules.wordDeletionLength(before: "line\n") == 1)
        #expect(TypingRules.wordDeletionLength(before: "") == 0)
    }

    @Test func deleteRepeatWaitsThenRepeatsCharactersThenWords() {
        #expect(DeleteRepeat.step(0) == .init(delay: 0, unit: .character))
        #expect(DeleteRepeat.step(1) == .init(delay: 0.5, unit: .character))
        #expect(DeleteRepeat.step(2) == .init(delay: 0.1, unit: .character))
        #expect(DeleteRepeat.step(DeleteRepeat.characterRepeats) == .init(delay: 0.1, unit: .character))
        #expect(DeleteRepeat.step(DeleteRepeat.characterRepeats + 1).unit == .word)
        #expect(DeleteRepeat.step(100) == .init(delay: DeleteRepeat.wordInterval, unit: .word))
    }
}

struct SuggestionTests {
    @Test func theCurrentWordIsTheRunBeforeTheCursor() {
        #expect(SuggestionSlots.currentWord(before: "Sure, tha") == "tha")
        #expect(SuggestionSlots.currentWord(before: "Sure, ") == "")
        #expect(SuggestionSlots.currentWord(before: "don't") == "don't")
        #expect(SuggestionSlots.currentWord(before: "") == "")
    }

    @Test func theAutocorrectionTakesTheMarkedMiddle() {
        let slots = SuggestionSlots.arrange(typed: "teh", corrections: ["tech", "the"], completions: [], autocorrection: "the")
        #expect(slots.slots.map(\.text) == ["teh", "the", "tech"])
        #expect(slots.slots[0].isTyped)
        #expect(slots.middleIsCorrection)
    }

    @Test func withoutAnAutocorrectionTheMiddleIsUnmarked() {
        let slots = SuggestionSlots.arrange(typed: "hel", corrections: [], completions: ["hello", "help", "held"])
        #expect(slots.slots.map(\.text) == ["hel", "hello", "help"])
        #expect(!slots.middleIsCorrection)
    }

    @Test func suggestionsFollowTheTypedCase() {
        let capital = SuggestionSlots.arrange(typed: "Teh", corrections: ["the"], completions: [], autocorrection: "the")
        #expect(capital.slots[1].text == "The")
        #expect(capital.autocorrection == "The")
        let shouting = SuggestionSlots.arrange(typed: "TEH", corrections: ["the"], completions: [])
        #expect(shouting.slots[1].text == "THE")
    }

    @Test func duplicatesAndTheTypedWordAreDropped() {
        let slots = SuggestionSlots.arrange(typed: "the", corrections: [], completions: ["the", "then", "then", "there"])
        #expect(slots.slots.map(\.text) == ["the", "then", "there"])
    }

    @Test func nothingTypedShowsNothing() {
        #expect(SuggestionSlots.arrange(typed: "", corrections: [], completions: ["a"]).isEmpty)
    }

    @Test func aWordIsReplacedWhileTheCursorEndsIt() {
        let edit = WordReplacement.plan(replacing: "teh", with: "the ", in: .init(before: "I saw teh", after: " cat"))
        #expect(edit == WordEdit(deleteCount: 3, insert: "the "))
    }

    @Test func nothingIsReplacedOnceTheCursorHasMovedToAnotherWord() {
        // The trackpad moved the cursor to just after "hello" before the stale suggestion was used.
        #expect(WordReplacement.plan(replacing: "teh", with: "the ", in: .init(before: "hello", after: " teh")) == nil)
        #expect(WordReplacement.plan(replacing: "teh", with: "the ", in: .init(before: "hello ", after: "teh")) == nil)
    }

    @Test func nothingIsReplacedWithTheCursorInsideTheWord() {
        #expect(WordReplacement.plan(replacing: "teh", with: "the ", in: .init(before: "teh", after: "h")) == nil)
        #expect(WordReplacement.plan(replacing: "te", with: "the ", in: .init(before: "te", after: "h")) == nil)
        #expect(WordReplacement.plan(replacing: "don", with: "done ", in: .init(before: "don", after: "'t")) == nil)
    }

    @Test func nothingIsReplacedOverASelection() {
        let context = DocumentContext(before: "teh", after: "", selectedText: "quick brown")
        #expect(WordReplacement.plan(replacing: "teh", with: "the ", in: context) == nil)
    }

    @Test func privateFieldsGetNoSuggestions() {
        #expect(SuggestionPolicy().allowsSuggestions)
        #expect(!SuggestionPolicy(isSecure: true).allowsSuggestions)
        #expect(!SuggestionPolicy(isURLOrEmail: true).allowsSuggestions)
        #expect(!SuggestionPolicy(isOneTimeCode: true).allowsSuggestions)
        #expect(!SuggestionPolicy(autocorrectionDisabled: true).allowsSuggestions)
    }

    @Test func alternatesStartWithTheKeyAndFollowItsCase() {
        #expect(KeyAlternates.alternates(for: "e")?.first == "e")
        #expect(KeyAlternates.alternates(for: "E")?.contains("É") == true)
        #expect(KeyAlternates.alternates(for: "q") == nil)
        #expect(KeyAlternates.alternates(for: "$")?.contains("€") == true)
    }

    @Test func theDotComKeyOffersTheOtherEndings() {
        #expect(KeyAlternates.alternates(for: ".com") == [".com", ".org", ".net", ".edu"])
    }
}

struct KeyGridTests {
    @Test func appleMetricsOnARegularPhone() {
        let grid = KeyGrid(width: 402, layer: .letters, showsGlobe: false)
        #expect(grid.metrics == .regular)
        #expect(grid.height == 212)
        let q = grid.slot(for: .character("q"))!
        #expect(q.frame.height == 43)
        #expect(abs(q.frame.width - 33.6) < 0.1)
        let a = grid.slot(for: .character("a"))!
        #expect(a.frame.minY - q.frame.minY == 54)
    }

    @Test func landscapeMatchesApplesHeightOnEveryPhone() {
        for width: CGFloat in [667, 874, 956] {
            let grid = KeyGrid(width: width, layer: .letters, showsGlobe: true, orientation: .landscape)
            #expect(grid.metrics == .landscape)
            // Apple's landscape keyboard is 206pt; the strip is 40pt of it.
            #expect(40 + grid.height == 206)
        }
    }

    @Test func portraitKeepsItsMetrics() {
        #expect(KeyGrid.Metrics.for(width: 375, orientation: .portrait) == .narrow)
        #expect(KeyGrid.Metrics.for(width: 402, orientation: .portrait) == .regular)
        #expect(KeyGrid.Metrics.for(width: 440, orientation: .portrait) == .regular)
    }

    @Test func urlFieldsPutDotSlashAndDotComBesideASpaceBar() {
        let plain = KeyGrid(width: 402, layer: .letters, showsGlobe: true)
        let url = KeyGrid(width: 402, layer: .letters, showsGlobe: true, keyboard: .url)
        #expect(bottomRow(url) == [.layer(.numbers), .globe, .space, .character("."), .character("/"), .character(".com"), .return])
        #expect(url.slot(for: .space)!.frame.width < plain.slot(for: .space)!.frame.width)
        #expect(url.slot(for: .space)!.frame.width >= 40)
        #expect(bottomRow(KeyGrid(width: 402, layer: .letters, showsGlobe: false, keyboard: .webSearch)) == [.layer(.numbers), .space, .character("."), .character("/"), .character(".com"), .return])
    }

    @Test func emailFieldsPutAtAndDotBesideSpace() {
        let email = KeyGrid(width: 375, layer: .letters, showsGlobe: true, keyboard: .email)
        #expect(bottomRow(email) == [.layer(.numbers), .globe, .space, .character("@"), .character("."), .return])
    }

    @Test func theSpaceBarStaysUsableOnTheNarrowestEmailRow() {
        let email = KeyGrid(width: 375, layer: .letters, showsGlobe: true, keyboard: .email)
        #expect(email.slot(for: .space)!.frame.width >= 80)
        let url = KeyGrid(width: 375, layer: .letters, showsGlobe: true, keyboard: .url)
        #expect(url.slot(for: .space)!.frame.width >= 40)
    }

    @Test func onlyTheLettersGetTheFieldsKeys() {
        let numbers = KeyGrid(width: 402, layer: .numbers, showsGlobe: false, keyboard: .url)
        #expect(bottomRow(numbers) == [.layer(.letters), .space, .return])
        #expect(bottomRow(KeyGrid(width: 402, layer: .letters, showsGlobe: false)) == [.layer(.numbers), .space, .return])
    }

    private func bottomRow(_ grid: KeyGrid) -> [KeyGrid.Key] {
        let bottom = grid.slots.map(\.frame.minY).max()!
        return grid.slots.filter { $0.frame.minY == bottom }.map(\.key)
    }

    @Test func narrowHostsGetSmallerKeys() {
        let grid = KeyGrid(width: 375, layer: .letters, showsGlobe: false)
        #expect(grid.metrics == .narrow)
        #expect(grid.slot(for: .space)!.frame.height == 38)
    }

    @Test(arguments: [
        (CGFloat(402), KeyGrid.Orientation.portrait, FieldTraits.Keyboard.other),
        (375, .portrait, .url),
        (402, .portrait, .email),
        (874, .landscape, .url),
    ])
    func hitFramesTileTheGridWithNoDeadGaps(width: CGFloat, orientation: KeyGrid.Orientation, keyboard: FieldTraits.Keyboard) {
        for layer in [TypingRules.Layer.letters, .numbers, .symbols] {
            for globe in [false, true] {
                let grid = KeyGrid(width: width, layer: layer, showsGlobe: globe, orientation: orientation, keyboard: keyboard)
                var y: CGFloat = 0.5
                while y < grid.height {
                    var x: CGFloat = 0.5
                    while x < grid.width {
                        let hits = grid.slots.filter { $0.hitFrame.contains(CGPoint(x: x, y: y)) }
                        #expect(hits.count == 1, "\(layer) \(x),\(y)")
                        x += 3
                    }
                    y += 3
                }
            }
        }
    }

    @Test func aTouchInAGapGoesToTheNearerKey() {
        let grid = KeyGrid(width: 402, layer: .letters, showsGlobe: false)
        let q = grid.slot(for: .character("q"))!.frame
        let w = grid.slot(for: .character("w"))!.frame
        #expect(grid.slot(at: CGPoint(x: q.maxX + 1, y: q.midY))?.key == .character("q"))
        #expect(grid.slot(at: CGPoint(x: w.minX - 1, y: q.midY))?.key == .character("w"))
        // Off the grid entirely: the nearest key still types.
        #expect(grid.slot(at: CGPoint(x: -10, y: -10))?.key == .character("q"))
    }

    @Test func theBottomRowMatchesTheLayerAndGlobe() {
        let letters = KeyGrid(width: 402, layer: .letters, showsGlobe: true)
        #expect(letters.slot(for: .layer(.numbers)) != nil)
        #expect(letters.slot(for: .globe) != nil)
        #expect(letters.slot(for: .shift) != nil)
        let numbers = KeyGrid(width: 402, layer: .numbers, showsGlobe: false)
        #expect(numbers.slot(for: .layer(.letters)) != nil)
        #expect(numbers.slot(for: .layer(.symbols)) != nil)
        #expect(numbers.slot(for: .globe) == nil)
        #expect(numbers.slot(for: .shift) == nil)
    }
}

struct AlternatesLayoutTests {
    static let endings = [".com", ".org", ".net", ".edu"]

    @Test(arguments: [CGFloat(375), 402])
    func dotComOpensLeftwardWithItsOwnEndingUnderTheFinger(width: CGFloat) {
        let grid = KeyGrid(width: width, layer: .letters, showsGlobe: true, keyboard: .url)
        let key = grid.slot(for: .character(".com"))!.frame
        let layout = AlternatesLayout(options: Self.endings, key: key, width: width)
        #expect(layout.opensLeftward)
        #expect(layout.frame.minX >= 2 && layout.frame.maxX <= width - 2)
        #expect(layout.option(atX: key.midX) == 0)
        #expect(layout.drawOrder == [3, 2, 1, 0])
    }

    @Test(arguments: [CGFloat(375), 402])
    func jitterKeepsTheKeysOwnOptionAndACellOfTravelMovesOne(width: CGFloat) {
        let grid = KeyGrid(width: width, layer: .letters, showsGlobe: true, keyboard: .url)
        let key = grid.slot(for: .character(".com"))!.frame
        let layout = AlternatesLayout(options: Self.endings, key: key, width: width)
        let start = key.midX + 9
        #expect(layout.option(atX: start + 3, anchoredAt: start) == 0)
        #expect(layout.option(atX: start - 3, anchoredAt: start) == 0)
        #expect(layout.option(atX: start - layout.cellWidth, anchoredAt: start) == 1)
        #expect(layout.option(atX: start - 10 * layout.cellWidth, anchoredAt: start) == 3)
        #expect(layout.option(atX: start + 10 * layout.cellWidth, anchoredAt: start) == 0)
    }

    @Test(arguments: [CGFloat(375), 402])
    func aLeftKeyOpensRightwardOverItself(width: CGFloat) {
        let grid = KeyGrid(width: width, layer: .letters, showsGlobe: false)
        let key = grid.slot(for: .character("e"))!.frame
        let options = KeyAlternates.alternates(for: "e")!
        let layout = AlternatesLayout(options: options, key: key, width: width)
        #expect(!layout.opensLeftward)
        #expect(layout.cellWidth == 34)
        #expect(layout.option(atX: key.midX) == 0)
        #expect(layout.option(atX: key.midX + 34, anchoredAt: key.midX) == 1)
    }

    @Test(arguments: [CGFloat(375), 402])
    func aRowWiderThanTheRoomStillStartsOnTheKeysOwnOption(width: CGFloat) {
        let grid = KeyGrid(width: width, layer: .letters, showsGlobe: false)
        let key = grid.slot(for: .character("o"))!.frame
        let options = KeyAlternates.alternates(for: "o")!
        let layout = AlternatesLayout(options: options, key: key, width: width)
        #expect(layout.option(atX: key.midX, anchoredAt: key.midX) == 0)
        #expect(layout.option(atX: key.midX - 2, anchoredAt: key.midX) == 0)
    }
}
