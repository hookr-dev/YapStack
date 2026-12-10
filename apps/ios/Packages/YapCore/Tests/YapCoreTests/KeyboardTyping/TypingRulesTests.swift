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
        #expect(!SuggestionPolicy(FieldTraits(keyboard: .numberPad)).allowsSuggestions)
        #expect(!SuggestionPolicy(FieldTraits(keyboard: .decimalPad)).allowsSuggestions)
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
    /// The iPhone mini's panel is 2.88 native pixels per point against a rendering scale of 3, and
    /// Apple's rows are taller there by that ratio.
    static let mini = KeyGrid.Phone(systemRowBelow: true, rowScale: 3 / 2.88)

    /// Apple's rows on the iOS 27.2 simulator: drawn key height from the screenshots, row pitch
    /// from the accessibility frames. Landscape widths are the keyboard view's, which the system
    /// narrows on Face ID phones.
    @Test(arguments: [
        (CGFloat(375), KeyGrid.Orientation.portrait, KeyGrid.Phone.homeButton, CGFloat(42), CGFloat(54)),
        (375, .portrait, mini, 45, 56.3),
        (390, .portrait, .faceID, 43, 54),
        (393, .portrait, .faceID, 43, 54),
        (402, .portrait, .faceID, 43, 54),
        (414, .portrait, .faceID, 45, 56),
        (420, .portrait, .faceID, 45, 56),
        (428, .portrait, .faceID, 45, 56),
        (430, .portrait, .faceID, 45, 56),
        (440, .portrait, .faceID, 45, 56),
        (667, .landscape, .homeButton, 32, 40),
        (662, .landscape, mini, 33.5, 41.7),
        (662, .landscape, .faceID, 32, 40),
        (678, .landscape, .faceID, 32, 40),
        (692, .landscape, .faceID, 32, 40),
        (694, .landscape, .faceID, 32, 40),
        (698, .landscape, .faceID, 32, 40),
        (702, .landscape, .faceID, 32, 40),
        (722, .landscape, .faceID, 32, 40),
        (724, .landscape, .faceID, 32, 40),
    ])
    func rowsMatchApplesOnEveryPhone(width: CGFloat, orientation: KeyGrid.Orientation, phone: KeyGrid.Phone, keyHeight: CGFloat, pitch: CGFloat) {
        let grid = KeyGrid(width: width, layer: .letters, showsGlobe: !phone.systemRowBelow, orientation: orientation, systemGlassAbove: orientation == .portrait, phone: phone)
        let q = grid.slot(for: .character("q"))!.frame
        let a = grid.slot(for: .character("a"))!.frame
        // The mini's drawn keys are read from a 2.88x panel, so they carry half a point of error.
        #expect(abs(q.height - keyHeight) <= (phone.rowScale == 1 ? 0 : 0.7), "\(width) \(orientation)")
        #expect(abs(a.minY - q.minY - pitch) <= 0.1, "\(width) \(orientation)")
    }

    /// Apple's landscape input container, which on Face ID phones reaches 20pt below the keyboard
    /// view, over the home indicator. The strip is 40pt of it.
    @Test(arguments: [
        (CGFloat(667), KeyGrid.Phone.homeButton, CGFloat(0), CGFloat(206)),
        (662, mini, 20, 231),
        (662, .faceID, 20, 224),
        (694, .faceID, 20, 224),
        (698, .faceID, 20, 224),
        (724, .faceID, 20, 224),
    ])
    func landscapeIsApplesHeight(width: CGFloat, phone: KeyGrid.Phone, belowView: CGFloat, apple: CGFloat) {
        let grid = KeyGrid(width: width, layer: .letters, showsGlobe: !phone.systemRowBelow, orientation: .landscape, phone: phone)
        #expect(abs(40 + grid.height + belowView - apple) <= 1)
    }

    /// Width never picks the class: a 375pt or 667pt keyboard is a Home button phone's only when
    /// the screen says so.
    @Test func theScreenPicksThePhoneClass() {
        let se = KeyGrid.Phone(screenSize: CGSize(width: 375, height: 667), scale: 2, nativeScale: 2)
        #expect(se == .homeButton)
        #expect(KeyGrid.Phone(screenSize: CGSize(width: 667, height: 375), scale: 2, nativeScale: 2) == .homeButton)
        let mini = KeyGrid.Phone(screenSize: CGSize(width: 375, height: 812), scale: 3, nativeScale: 2.88)
        #expect(mini.systemRowBelow)
        #expect(abs(mini.rowScale - 3 / 2.88) < 0.0001)
        // Display Zoom raises the native scale above the scale; the keys must not shrink.
        let zoomed = KeyGrid.Phone(screenSize: CGSize(width: 320, height: 693), scale: 3, nativeScale: 3.68)
        #expect(zoomed.systemRowBelow)
        #expect(zoomed.rowScale == 1)
        #expect(KeyGrid.Phone(screenSize: CGSize(width: 402, height: 874), scale: 3, nativeScale: 3) == .faceID)
        #expect(KeyGrid.Phone(screenSize: CGSize(width: 414, height: 896), scale: 2, nativeScale: 2) == .faceID)
        #expect(KeyGrid.Metrics.for(width: 375, orientation: .portrait, phone: .homeButton) != KeyGrid.Metrics.for(width: 375, orientation: .portrait, phone: .faceID))
        #expect(KeyGrid.Metrics.for(width: 694, orientation: .landscape, phone: .faceID).sideInset < 5)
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
        // The 13 mini, 17e, 16, 11, Air, 14 Plus and 16 Plus. The 18 Pro measures the same as the 17 Pro.
        (375, .portrait, false, .other, "123 6.7 40 | emoji 52.7 40 | space 98.8 178.2 | return 282.9 86.1"),
        (375, .portrait, false, .url, "123 6.7 40 | emoji 52.7 40 | . 98.8 55.4 | / 160.1 55.4 | .com 221.5 55.4 | return 282.9 86.1"),
        (375, .portrait, false, .webSearch, "123 6.7 40 | emoji 52.7 40 | space 98.8 168.8 | . 273.6 30.7 | return 310.3 58.7"),
        (375, .portrait, false, .email, "123 6.7 40 | emoji 52.7 40 | space 98.8 86.1 | @ 190.8 40 | . 236.9 40 | return 282.9 86.1"),
        (662, .landscape, false, .other, "123 4.3 59.3 | emoji 70.3 59.3 | space 136.3 389.3 | return 532.3 125.3"),
        (662, .landscape, false, .url, "123 4.3 59.3 | emoji 70.3 59.3 | . 136.3 125.3 | / 268.3 125.3 | .com 400.3 125.3 | return 532.3 125.3"),
        (662, .landscape, false, .webSearch, "123 4.3 59.3 | emoji 70.3 59.3 | space 136.3 376 | . 519 46.3 | return 572 85.7"),
        (662, .landscape, false, .email, "123 4.3 59.3 | emoji 70.3 59.3 | space 136.3 257.3 | @ 400.3 59.3 | . 466.3 59.3 | return 532.3 125.3"),
        (390, .portrait, false, .other, "123 6.7 41.7 | emoji 54.3 42 | space 102.3 185.3 | return 293.7 90"),
        (390, .portrait, false, .url, "123 6.7 41.7 | emoji 54.3 42 | . 102.3 57.7 | / 166 58 | .com 230 57.7 | return 293.7 90"),
        (390, .portrait, false, .webSearch, "123 6.7 41.7 | emoji 54.3 42 | space 102.3 176 | . 284.3 32 | return 322.3 61.3"),
        (390, .portrait, false, .email, "123 6.7 41.7 | emoji 54.3 42 | space 102.3 89.7 | @ 198 42 | . 246 41.7 | return 293.7 90"),
        (694, .landscape, false, .other, "123 4.3 62.7 | emoji 73.7 62.3 | space 142.7 408.7 | return 558 131.7"),
        (694, .landscape, false, .url, "123 4.3 62.7 | emoji 73.7 62.3 | . 142.7 131.7 | / 281 132 | .com 419.7 131.7 | return 558 131.7"),
        (694, .landscape, false, .webSearch, "123 4.3 62.7 | emoji 73.7 62.3 | space 142.7 394.7 | . 544 48.7 | return 599.3 90.3"),
        (694, .landscape, false, .email, "123 4.3 62.7 | emoji 73.7 62.3 | space 142.7 270.3 | @ 419.7 62.3 | . 488.7 62.7 | return 558 131.7"),
        (393, .portrait, false, .other, "123 6.7 42 | emoji 54.7 42.4 | space 103.1 187.2 | return 296.3 90.7"),
        (393, .portrait, false, .url, "123 6.7 42 | emoji 54.7 42.4 | . 103.1 58.4 | / 167.5 58.4 | .com 231.9 58.4 | return 296.3 90.7"),
        (393, .portrait, false, .webSearch, "123 6.7 42 | emoji 54.7 42.4 | space 103.1 177.5 | . 286.6 32.7 | return 325.3 61.7"),
        (393, .portrait, false, .email, "123 6.7 42 | emoji 54.7 42.4 | space 103.1 90.7 | @ 199.8 42 | . 247.9 42.4 | return 296.3 90.7"),
        (702, .landscape, false, .other, "123 4.3 63.3 | emoji 74.3 63.3 | space 144.3 413.3 | return 564.3 133.3"),
        (702, .landscape, false, .url, "123 4.3 63.3 | emoji 74.3 63.3 | . 144.3 133.3 | / 284.3 133.3 | .com 424.3 133.3 | return 564.3 133.3"),
        (702, .landscape, false, .webSearch, "123 4.3 63.3 | emoji 74.3 63.3 | space 144.3 399.3 | . 550.3 49.3 | return 606.3 91.3"),
        (702, .landscape, false, .email, "123 4.3 63.3 | emoji 74.3 63.3 | space 144.3 273.3 | @ 424.3 63.3 | . 494.3 63.3 | return 564.3 133.3"),
        (414, .portrait, false, .other, "123 6.5 45 | emoji 57.5 45 | space 108.5 197.5 | return 312 95.5"),
        (414, .portrait, false, .url, "123 6.5 45 | emoji 57.5 45 | . 108.5 61.5 | / 176 62 | .com 244 62 | return 312 95.5"),
        (414, .portrait, false, .webSearch, "123 6.5 45 | emoji 57.5 45 | space 108.5 187 | . 301.5 35 | return 342.5 65"),
        (414, .portrait, false, .email, "123 6.5 45 | emoji 57.5 45 | space 108.5 95.5 | @ 210 45 | . 261 45 | return 312 95.5"),
        (662, .landscape, false, .other, "123 4.5 59 | emoji 70.5 59 | space 136.5 389 | return 532.5 125"),
        (662, .landscape, false, .url, "123 4.5 59 | emoji 70.5 59 | . 136.5 125 | / 268.5 125 | .com 400.5 125 | return 532.5 125"),
        (662, .landscape, false, .webSearch, "123 4.5 59 | emoji 70.5 59 | space 136.5 376 | . 519.5 45.5 | return 572 85.5"),
        (662, .landscape, false, .email, "123 4.5 59 | emoji 70.5 59 | space 136.5 257 | @ 400.5 59 | . 466.5 59 | return 532.5 125"),
        (420, .portrait, false, .other, "123 6.7 45.3 | emoji 58 45.7 | space 109.7 200.7 | return 316.3 97.3"),
        (420, .portrait, false, .url, "123 6.7 45.3 | emoji 58 45.7 | . 109.7 63 | / 178.7 62.7 | .com 247.3 63 | return 316.3 97.3"),
        (420, .portrait, false, .webSearch, "123 6.7 45.3 | emoji 58 45.7 | space 109.7 190.3 | . 306 35.3 | return 347.3 66.3"),
        (420, .portrait, false, .email, "123 6.7 45.3 | emoji 58 45.7 | space 109.7 97.3 | @ 213 45.7 | . 264.7 45.7 | return 316.3 97.3"),
        (678, .landscape, false, .other, "123 4.3 61 | emoji 72 61 | space 139.7 398.7 | return 545 128.7"),
        (678, .landscape, false, .url, "123 4.3 61 | emoji 72 61 | . 139.7 128.3 | / 274.7 128.7 | .com 410 128.3 | return 545 128.7"),
        (678, .landscape, false, .webSearch, "123 4.3 61 | emoji 72 61 | space 139.7 385.3 | . 531.7 47.3 | return 585.7 88"),
        (678, .landscape, false, .email, "123 4.3 61 | emoji 72 61 | space 139.7 263.7 | @ 410 61 | . 477.7 60.7 | return 545 128.7"),
        (428, .portrait, false, .other, "123 6.7 46.3 | emoji 59 46.7 | space 111.7 204.7 | return 322.3 99.3"),
        (428, .portrait, false, .url, "123 6.7 46.3 | emoji 59 46.7 | . 111.7 64.3 | / 182 64 | .com 252 64.3 | return 322.3 99.3"),
        (428, .portrait, false, .webSearch, "123 6.7 46.3 | emoji 59 46.7 | space 111.7 194 | . 311.7 36 | return 353.7 68"),
        (428, .portrait, false, .email, "123 6.7 46.3 | emoji 59 46.7 | space 111.7 99.3 | @ 217 46.7 | . 269.7 46.7 | return 322.3 99.3"),
        (692, .landscape, false, .other, "123 4.3 62.3 | emoji 73.3 62.3 | space 142.3 407.3 | return 556.3 131.3"),
        (692, .landscape, false, .url, "123 4.3 62.3 | emoji 73.3 62.3 | . 142.3 131.3 | / 280.3 131.3 | .com 418.3 131.3 | return 556.3 131.3"),
        (692, .landscape, false, .webSearch, "123 4.3 62.3 | emoji 73.3 62.3 | space 142.3 393.7 | . 542.7 48.3 | return 597.7 90"),
        (692, .landscape, false, .email, "123 4.3 62.3 | emoji 73.3 62.3 | space 142.3 269.3 | @ 418.3 62.3 | . 487.3 62.3 | return 556.3 131.3"),
        (430, .portrait, false, .other, "123 6.7 46.7 | emoji 59.3 47 | space 112.3 205.3 | return 323.7 100"),
        (430, .portrait, false, .url, "123 6.7 46.7 | emoji 59.3 47 | . 112.3 64.3 | / 182.7 64.7 | .com 253.3 64.3 | return 323.7 100"),
        (430, .portrait, false, .webSearch, "123 6.7 46.7 | emoji 59.3 47 | space 112.3 195 | . 313.3 36 | return 355.3 68.3"),
        (430, .portrait, false, .email, "123 6.7 46.7 | emoji 59.3 47 | space 112.3 99.7 | @ 218 47 | . 271 46.7 | return 323.7 100"),
        (698, .landscape, false, .other, "123 4.3 63 | emoji 74 63 | space 143.7 410.7 | return 561 132.7"),
        (698, .landscape, false, .url, "123 4.3 63 | emoji 74 63 | . 143.7 132.3 | / 282.7 132.7 | .com 422 132.3 | return 561 132.7"),
        (698, .landscape, false, .webSearch, "123 4.3 63 | emoji 74 63 | space 143.7 397 | . 547.3 49 | return 603 90.7"),
        (698, .landscape, false, .email, "123 4.3 63 | emoji 74 63 | space 143.7 271.7 | @ 422 63 | . 491.7 62.7 | return 561 132.7"),
    ]

    /// Our bottom row is Apple's, key for key, within a point, emoji key included in text and web
    /// search fields, where beside the globe it takes the dictation key's place. Apple's dictation
    /// key elsewhere, and its emoji key in URL and email fields, have no
    /// counterpart: their room goes to the space bar, or to the URL row's three keys, which stay equal.
    @Test(arguments: appleBottomRows)
    func bottomRowsMatchApples(width: CGFloat, orientation: KeyGrid.Orientation, globe: Bool, keyboard: FieldTraits.Keyboard, apple: String) {
        let showsEmoji = keyboard == .other || keyboard == .webSearch
        let grid = KeyGrid(
            width: width, layer: .letters, showsGlobe: globe, orientation: orientation, keyboard: keyboard,
            systemGlassAbove: orientation == .portrait, phone: globe ? .homeButton : .faceID, showsEmoji: showsEmoji
        )
        let ours = bottomRow(grid).map { (label: Self.label($0.key), frame: $0.frame) }
        // Beside the globe our emoji key stands where Apple's dictation key does.
        let apple: [(label: String, x: CGFloat, width: CGFloat)] = apple.split(separator: "|").map { entry in
            let parts = entry.split(separator: " ").map(String.init)
            let label = showsEmoji && globe && parts[0] == "mic" ? "emoji" : parts[0]
            return (label, CGFloat(Double(parts[1])!), CGFloat(Double(parts[2])!))
        }
        let theirs = Dictionary(uniqueKeysWithValues: apple.map { ($0.label, $0) })
        let unmatched: Set<String> = showsEmoji ? ["mic"] : ["emoji", "mic"]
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
        case .emoji: "emoji"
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
                let grid = KeyGrid(width: width, layer: layer, showsGlobe: globe, orientation: orientation, keyboard: keyboard, phone: globe ? .homeButton : .faceID)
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

struct DigitPadTests {
    /// Apple's digit pad on the iOS 27.2 simulator, from screenshots (drawn key x and width) and
    /// accessibility frames (row pitch), in the keyboard view's points. Face ID landscape frames
    /// are shifted by the input view's left edge (75pt on the 17 Pro, 117pt on the 17 Pro Max).
    static let applePads: [(CGFloat, KeyGrid.Orientation, KeyGrid.Phone, [(x: CGFloat, width: CGFloat)], CGFloat, CGFloat)] = [
        (375, .portrait, .homeButton, [(4.5, 117.5), (128.0, 117.5), (251.5, 117.5)], 48, 54),
        (402, .portrait, .faceID, [(4.7, 126.3), (137.0, 126.7), (269.7, 126.3)], 48, 54),
        (440, .portrait, .faceID, [(4.7, 139.0), (149.7, 139.3), (295.0, 139.0)], 50, 56),
        (667, .landscape, .homeButton, [(0, 216.5), (222.5, 216.0), (444.5, 216.5)], 34, 40),
        (724, .landscape, .faceID, [(150, 137.3), (293.3, 137.3), (436.7, 137.3)], 34, 40),
        (722, .landscape, .faceID, [(150, 136.7), (292.7, 136.7), (435.3, 136.7)], 34, 40),
    ]

    @Test(arguments: applePads)
    func padKeysMatchApples(
        width: CGFloat, orientation: KeyGrid.Orientation, phone: KeyGrid.Phone,
        columns: [(x: CGFloat, width: CGFloat)], keyHeight: CGFloat, pitch: CGFloat
    ) {
        for keyboard in [FieldTraits.Keyboard.numberPad, .decimalPad] {
            let grid = KeyGrid(width: width, layer: .letters, showsGlobe: false, orientation: orientation, keyboard: keyboard, systemGlassAbove: orientation == .portrait, phone: phone)
            let rows = [["1", "2", "3"], ["4", "5", "6"], ["7", "8", "9"]]
            for (row, labels) in rows.enumerated() {
                for (column, label) in labels.enumerated() {
                    let frame = grid.slot(for: .character(label))!.frame
                    #expect(abs(frame.minX - columns[column].x) <= 0.5, "\(width) \(label) x \(frame.minX)")
                    #expect(abs(frame.width - columns[column].width) <= 0.5, "\(width) \(label) width \(frame.width)")
                    #expect(frame.height == keyHeight, "\(width) \(label)")
                    #expect(frame.minY == grid.slot(for: .character("1"))!.frame.minY + CGFloat(row) * pitch)
                }
            }
            #expect(abs(grid.slot(for: .character("0"))!.frame.minX - columns[1].x) <= 0.5)
            #expect(abs(grid.slot(for: .delete)!.frame.minX - columns[2].x) <= 0.5)
        }
    }

    @Test func theCornerHoldsTheSeparatorOrTheGlobe() {
        let decimal = KeyGrid(width: 402, layer: .letters, showsGlobe: true, keyboard: .decimalPad, decimalSeparator: ",")
        #expect(decimal.slots.map(\.key) == ["1", "2", "3", "4", "5", "6", "7", "8", "9", ",", "0"].map { .character($0) } + [.delete])
        let number = KeyGrid(width: 375, layer: .letters, showsGlobe: true, keyboard: .numberPad, phone: .homeButton)
        #expect(number.slot(for: .globe)!.frame.minX == number.slot(for: .character("7"))!.frame.minX)
        let faceID = KeyGrid(width: 402, layer: .letters, showsGlobe: false, keyboard: .numberPad)
        #expect(faceID.slots.count == 11)
        #expect(faceID.slot(for: .return) == nil && faceID.slot(for: .space) == nil)
    }

    /// Apple's blank corner on a number pad is a dead key; every other point is a key's.
    @Test(arguments: [(CGFloat(402), KeyGrid.Orientation.portrait, KeyGrid.Phone.faceID), (724, .landscape, .faceID), (667, .landscape, .homeButton)])
    func padHitFramesTileTheGridAndTheBlankCornerTypesNothing(width: CGFloat, orientation: KeyGrid.Orientation, phone: KeyGrid.Phone) {
        let grid = KeyGrid(width: width, layer: .letters, showsGlobe: false, orientation: orientation, keyboard: .numberPad, phone: phone)
        let zero = grid.slot(for: .character("0"))!
        let seven = grid.slot(for: .character("7"))!
        var y: CGFloat = 0.5
        while y < grid.height {
            var x: CGFloat = 0.5
            while x < grid.width {
                let point = CGPoint(x: x, y: y)
                let hits = grid.slots.filter { $0.hitFrame.contains(point) }
                let inCorner = x < zero.hitFrame.minX && y >= seven.hitFrame.maxY
                #expect(hits.count == (inCorner ? 0 : 1), "\(x),\(y)")
                if inCorner { #expect(grid.slot(at: point) == nil) }
                x += 3
            }
            y += 3
        }
        #expect(grid.slot(at: CGPoint(x: zero.frame.midX, y: grid.height + 5))?.key == .character("0"))
    }

    /// The pad's rows end where the letters' do. Under a strip it keeps their top inset too;
    /// without one its first row sits 25pt below the glass's top edge, as Apple's does.
    @Test(arguments: [(CGFloat(375), KeyGrid.Phone.homeButton), (402, .faceID), (440, .faceID)])
    func thePadKeepsTheLettersInsets(width: CGFloat, phone: KeyGrid.Phone) {
        let letters = KeyGrid.Metrics.for(width: width, orientation: .portrait, systemGlassAbove: true, phone: phone)
        let pad = KeyGrid.Metrics.for(width: width, orientation: .portrait, systemGlassAbove: true, phone: phone, keyboard: .numberPad)
        #expect(pad.topInset == letters.topInset && pad.bottomInset == letters.bottomInset && pad.rowPitch == letters.rowPitch)
        #expect(pad.height - letters.height == pad.keyHeight - letters.keyHeight)
        let alone = KeyGrid.Metrics.for(width: width, orientation: .portrait, systemGlassAbove: true, phone: phone, keyboard: .numberPad, stripAbove: false)
        // Apple's pad starts its first row 24.7pt below the glass's top edge on every phone measured.
        #expect(abs(KeyGrid.Metrics.systemBand + alone.topInset - 24.7) <= 0.5)
        #expect(alone.bottomInset == letters.bottomInset)
        let older = KeyGrid.Metrics.for(width: width, orientation: .portrait, phone: phone, keyboard: .numberPad, stripAbove: false)
        let olderLetters = KeyGrid.Metrics.for(width: width, orientation: .portrait, phone: phone)
        #expect(older.topInset == olderLetters.topInset, "Before iOS 27 the pad keeps the letters' top inset")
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
