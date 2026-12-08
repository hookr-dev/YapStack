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

    /// What holding each key offers on Apple's iOS 27 keyboard, from the capture harness's probe.
    @Test func theDomainKeysOfferApplesEndings() {
        let endings = [".com", ".net", ".org", ".edu", ".us"]
        #expect(KeyAlternates.alternates(for: ".com", in: .url) == endings)
        for keyboard in [FieldTraits.Keyboard.webSearch, .email] {
            #expect(KeyAlternates.alternates(for: ".", in: keyboard) == ["."] + endings)
        }
        #expect(KeyAlternates.alternates(for: ".", in: .url) == [".", "…"])
        #expect(KeyAlternates.alternates(for: "/", in: .url) == ["/", "\\"])
        #expect(KeyAlternates.alternates(for: "@", in: .email) == nil)
        #expect(KeyAlternates.alternates(for: ".") == [".", "…"])
    }
}

struct KeyGridTests {
    /// Apple's rows on the iOS 27.2 simulator, measured from screenshots: key height, row pitch and
    /// the first row's top, in the keyboard view's points, under the glass in portrait.
    @Test(arguments: [
        (CGFloat(375), KeyGrid.Orientation.portrait, CGFloat(42), CGFloat(54)),
        (402, .portrait, 43, 54),
        (440, .portrait, 45, 56),
        (667, .landscape, 32, 40),
        (724, .landscape, 32, 40),
        (722, .landscape, 32, 40),
    ])
    func rowsMatchApplesOnEveryPhone(width: CGFloat, orientation: KeyGrid.Orientation, keyHeight: CGFloat, pitch: CGFloat) {
        let grid = KeyGrid(width: width, layer: .letters, showsGlobe: false, orientation: orientation, systemGlassAbove: orientation == .portrait)
        let q = grid.slot(for: .character("q"))!.frame
        let a = grid.slot(for: .character("a"))!.frame
        #expect(q.height == keyHeight)
        #expect(a.minY - q.minY == pitch)
    }

    @Test func landscapeIsApplesHeight() {
        // Apple's landscape keyboard, suggestions included: 206pt on the SE, 204pt above the home
        // indicator on Face ID phones. The strip is 40pt of it.
        #expect(40 + KeyGrid(width: 667, layer: .letters, showsGlobe: true, orientation: .landscape).height == 206)
        for width: CGFloat in [724, 722] {
            #expect(40 + KeyGrid(width: width, layer: .letters, showsGlobe: false, orientation: .landscape).height == 204)
        }
    }

    /// Apple's bottom rows, as `label x width` per key, measured from iOS 27.2 screenshots in the
    /// keyboard view's points. `emoji` and `mic` are Apple's keys with no counterpart in ours.
    static let appleBottomRows: [(CGFloat, KeyGrid.Orientation, Bool, FieldTraits.Keyboard, String)] = [
        (375, .portrait, true, .other, "123 6.5 40 | globe 52.5 40 | mic 98.5 31 | space 135.5 141 | return 282.5 86"),
        (375, .portrait, true, .url, "123 6.5 40 | globe 52.5 40 | . 98.5 55.5 | / 160 55 | .com 221 55.5 | return 282.5 86"),
        (375, .portrait, true, .webSearch, "123 6.5 40 | globe 52.5 40 | mic 98.5 31 | space 135.5 132 | . 273.5 30.5 | return 310 58.5"),
        (375, .portrait, true, .email, "123 6.5 40 | globe 52.5 40 | space 98.5 86 | @ 190.5 40 | . 236.5 40 | return 282.5 86"),
        (402, .portrait, false, .other, "123 6.7 43.3 | emoji 56 43.3 | space 105.3 191.3 | return 302.7 93"),
        (402, .portrait, false, .url, "123 6.7 43.3 | emoji 56 43.3 | . 105.3 59.7 | / 171 60 | .com 237 59.7 | return 302.7 93"),
        (402, .portrait, false, .webSearch, "123 6.7 43.3 | emoji 56 43.3 | space 105.3 181.7 | . 293 33.3 | return 332.3 63.3"),
        (402, .portrait, false, .email, "123 6.7 43.3 | emoji 56 43.3 | space 105.3 92.7 | @ 204 43.3 | . 253.3 43.3 | return 302.7 93"),
        (440, .portrait, false, .other, "123 6.7 48 | emoji 60.7 48 | space 114.7 210.7 | return 331.3 102.3"),
        (440, .portrait, false, .url, "123 6.7 48 | emoji 60.7 48 | . 114.7 66.3 | / 187 66 | .com 259 66.3 | return 331.3 102.3"),
        (440, .portrait, false, .webSearch, "123 6.7 48 | emoji 60.7 48 | space 114.7 199.7 | . 320.3 37.3 | return 363.7 70"),
        (440, .portrait, false, .email, "123 6.7 48 | emoji 60.7 48 | space 114.7 102.3 | @ 223 48 | . 277 48.3 | return 331.3 102.3"),
        (667, .landscape, true, .other, "123 72.5 46 | globe 125.5 46 | mic 178.5 35 | space 220.5 268 | return 495.5 99"),
        (667, .landscape, true, .url, "123 72.5 46 | globe 125.5 46 | . 178.5 98.5 | / 284 99 | .com 390 98.5 | return 495.5 99"),
        (667, .landscape, true, .webSearch, "123 72.5 46 | globe 125.5 46 | mic 178.5 35 | space 220.5 257.5 | . 485 35.5 | return 527.5 67"),
        (667, .landscape, true, .email, "123 72.5 46 | globe 125.5 46 | space 178.5 204.5 | @ 390 46 | . 443 45.5 | return 495.5 99"),
        // Face ID phones in landscape: the screen's x less the view's offset (75pt and 117pt).
        (724, .landscape, false, .other, "123 4.3 65.7 | emoji 76.7 65.3 | space 148.7 426.7 | return 582 137.7"),
        (724, .landscape, false, .url, "123 4.3 65.7 | emoji 76.7 65.3 | . 148.7 137.7 | / 293 138 | .com 437.7 137.7 | return 582 137.7"),
        (724, .landscape, false, .webSearch, "123 4.3 65.7 | emoji 76.7 65.3 | space 148.7 412 | . 567.3 51.3 | return 625.3 94.3"),
        (724, .landscape, false, .email, "123 4.3 65.7 | emoji 76.7 65.3 | space 148.7 282.3 | @ 437.7 65.3 | . 509.7 65.7 | return 582 137.7"),
        (722, .landscape, false, .other, "123 4.3 65.3 | emoji 76.3 65.3 | space 148.3 425.3 | return 580.3 137.3"),
        (722, .landscape, false, .url, "123 4.3 65.3 | emoji 76.3 65.3 | . 148.3 137.3 | / 292.3 137.3 | .com 436.3 137.3 | return 580.3 137.3"),
        (722, .landscape, false, .webSearch, "123 4.3 65.3 | emoji 76.3 65.3 | space 148.3 411 | . 566 51 | return 623.7 94"),
        (722, .landscape, false, .email, "123 4.3 65.3 | emoji 76.3 65.3 | space 148.3 281.3 | @ 436.3 65.3 | . 508.3 65.3 | return 580.3 137.3"),
    ]

    /// Our bottom row is Apple's, key for key, within a point. Apple's emoji and dictation keys
    /// have no counterpart: their room goes to the space bar, or to the URL row's three keys,
    /// which stay equal.
    @Test(arguments: appleBottomRows)
    func bottomRowsMatchApples(width: CGFloat, orientation: KeyGrid.Orientation, globe: Bool, keyboard: FieldTraits.Keyboard, apple: String) {
        let grid = KeyGrid(width: width, layer: .letters, showsGlobe: globe, orientation: orientation, keyboard: keyboard, systemGlassAbove: orientation == .portrait)
        let ours = bottomRow(grid).map { (label: Self.label($0.key), frame: $0.frame) }
        let apple: [(label: String, x: CGFloat, width: CGFloat)] = apple.split(separator: "|").map { entry in
            let parts = entry.split(separator: " ").map(String.init)
            return (parts[0], CGFloat(Double(parts[1])!), CGFloat(Double(parts[2])!))
        }
        let theirs = Dictionary(uniqueKeysWithValues: apple.map { ($0.label, $0) })
        let unmatched: Set<String> = ["emoji", "mic"]
        #expect(ours.map(\.label) == apple.map(\.label).filter { !unmatched.contains($0) }, "\(width) \(keyboard)")
        let flexible: Set<String> = keyboard == .url ? [".", "/", ".com"] : ["space"]
        for key in ours where !flexible.contains(key.label) {
            let expected = theirs[key.label]!
            #expect(abs(key.frame.minX - expected.x) <= 1 && abs(key.frame.width - expected.width) <= 1, "\(width) \(keyboard) \(key.label): \(key.frame) against \(expected)")
        }
        // The flexible keys fill from where Apple's first unmatched or flexible key starts to
        // where Apple's last flexible key ends.
        let firstFree = apple.first { unmatched.contains($0.label) || flexible.contains($0.label) }!
        let lastFlexible = apple.last { flexible.contains($0.label) }!
        let ourFlexible = ours.filter { flexible.contains($0.label) }.map(\.frame)
        #expect(abs(ourFlexible.first!.minX - firstFree.x) <= 1, "\(width) \(keyboard)")
        #expect(abs(ourFlexible.last!.maxX - (lastFlexible.x + lastFlexible.width)) <= 1, "\(width) \(keyboard)")
        #expect(ourFlexible.allSatisfy { abs($0.width - ourFlexible[0].width) < 0.01 })
    }

    private static func label(_ key: KeyGrid.Key) -> String {
        switch key {
        case let .character(character): character
        case .layer: "123"
        case .globe: "globe"
        case .space: "space"
        case .return: "return"
        case .shift: "shift"
        case .delete: "delete"
        }
    }

    @Test func onlyTheLettersGetTheFieldsKeys() {
        let numbers = KeyGrid(width: 402, layer: .numbers, showsGlobe: false, keyboard: .url)
        #expect(bottomRow(numbers).map(\.key) == [.layer(.letters), .space, .return])
        #expect(bottomRow(KeyGrid(width: 402, layer: .letters, showsGlobe: false)).map(\.key) == [.layer(.numbers), .space, .return])
    }

    private func bottomRow(_ grid: KeyGrid) -> [KeyGrid.Slot] {
        let bottom = grid.slots.map(\.frame.minY).max()!
        return grid.slots.filter { $0.frame.minY == bottom }
    }

    @Test(arguments: [
        (CGFloat(402), KeyGrid.Orientation.portrait, FieldTraits.Keyboard.other),
        (375, .portrait, .url),
        (402, .portrait, .email),
        (724, .landscape, .url),
        (667, .landscape, .webSearch),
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
    static let endings = [".com", ".net", ".org", ".edu", ".us"]

    @Test(arguments: [CGFloat(375), 402])
    func theDotComKeyOpensLeftwardWithItselfUnderTheFinger(width: CGFloat) {
        let grid = KeyGrid(width: width, layer: .letters, showsGlobe: true, keyboard: .url)
        let key = grid.slot(for: .character(".com"))!.frame
        let layout = AlternatesLayout(options: Self.endings, key: key, width: width)
        #expect(layout.opensLeftward)
        #expect(layout.frame.minX >= 2 && layout.frame.maxX <= width - 2)
        #expect(layout.option(atX: key.midX) == 0)
        #expect(layout.drawOrder == [4, 3, 2, 1, 0])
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
        #expect(layout.option(atX: start - 10 * layout.cellWidth, anchoredAt: start) == 4)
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
