import CoreGraphics
import Testing
import YapCore
@testable import YapKeyboardUI

@MainActor
struct KeyboardStateEmojiTests {
    @Test func theEmojiKeyShowsOnlyWhereAnEmojiCanGo() {
        let state = KeyboardState()
        for (field, shows) in [(FieldTraits.Keyboard.other, true), (.webSearch, true), (.url, false), (.email, false), (.numberPad, false)] {
            state.fieldKeyboard = field
            #expect((state.grid.slot(for: .emoji) != nil) == shows, "\(field)")
        }
    }

    @Test func anASCIIOnlyFieldGetsNoEmojiKey() {
        let state = KeyboardState()
        state.fieldIsASCIICapable = true
        #expect(state.grid.slot(for: .emoji) == nil)
    }

    @Test func endingSearchOrClosingThePanelGivesTypingBack() {
        let state = KeyboardState()
        var resumed = 0
        state.onTypingResumed = { resumed += 1 }
        state.openEmoji()
        state.emojiSearch = "cat"
        state.emojiSearch = nil
        #expect(resumed == 1)
        state.emojiSearch = "dog"
        state.panel = nil
        #expect(resumed >= 2)
    }

    @Test func theEmojiKeyOpensThePanelLoadingItFirst() {
        let state = KeyboardState()
        var loaded = false
        state.onOpenEmoji = { loaded = true }
        state.openEmoji()
        #expect(loaded)
        #expect(state.panel == .emoji)
        #expect(state.emojiSection == .category(.smileysAndPeople))
    }

    @Test func frequentlyUsedLeadsOnceThereIsAny() {
        let state = KeyboardState()
        state.onOpenEmoji = { state.emojiRecents = ["🍕"] }
        state.openEmoji()
        #expect(state.emojiSection == .recents)
    }

    @Test func whileSearchingTheKeysTypeTheQuery() {
        let state = KeyboardState()
        state.openEmoji()
        state.emojiSearch = ""
        for key in [KeyGrid.Key.character("c"), .character("a"), .character("t"), .space, .character("x"), .delete] {
            #expect(state.typeIntoEmojiSearch(key, alternate: nil))
        }
        #expect(state.emojiSearch == "cat ")
        // Shift and the layer keys act as usual; return ends the search.
        #expect(!state.typeIntoEmojiSearch(.shift, alternate: nil))
        #expect(!state.typeIntoEmojiSearch(.layer(.numbers), alternate: nil))
        #expect(state.typeIntoEmojiSearch(.return, alternate: nil))
        #expect(state.emojiSearch == nil)
        #expect(state.panel == .emoji)
    }

    @Test func outsideSearchTheKeysTypeIntoTheDocument() {
        let state = KeyboardState()
        #expect(!state.typeIntoEmojiSearch(.character("a"), alternate: nil))
        state.openEmoji()
        #expect(!state.typeIntoEmojiSearch(.character("a"), alternate: nil))
    }

    @Test func searchAddsItsBandAboveTheKeysAndClosingThePanelEndsIt() {
        let state = KeyboardState()
        let typing = state.height
        state.openEmoji()
        #expect(state.height == typing)
        state.emojiSearch = ""
        #expect(state.height == typing + KeyboardState.emojiSearchHeight)
        #expect(state.grid.slot(for: .emoji) == nil)
        state.emojiTonePicker = EmojiTonePicker(section: .recents, glyph: "👍")
        state.panel = nil
        #expect(state.emojiSearch == nil)
        #expect(state.emojiTonePicker == nil)
        #expect(state.height == typing)
    }
}
