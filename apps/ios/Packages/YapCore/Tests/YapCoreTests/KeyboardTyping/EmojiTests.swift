import Foundation
import Testing
@testable import YapCore

private let shippedText: String = {
    let url = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("YapKeyboard/emoji-en.tsv")
    return try! String(contentsOf: url, encoding: .utf8)
}()

/// The shipped list as iOS 27.2 sees it.
private let shipped = EmojiCatalog(text: shippedText, supported: EmojiVersion(17))

private func iOS(_ major: Int, _ minor: Int) -> OperatingSystemVersion {
    OperatingSystemVersion(majorVersion: major, minorVersion: minor, patchVersion: 0)
}

struct EmojiKeywordTests {
    @Test func aWordNamingAnEmojiSuggestsIt() {
        #expect(shipped.suggestion(for: "pizza")?.glyph == "🍕")
        #expect(shipped.suggestion(for: "Pizza")?.glyph == "🍕")
    }

    @Test func onlyAWordNamingAnEmojiOutrightSuggestsIt() {
        #expect(shipped.suggestion(for: "dog")?.glyph == "🐕")
        #expect(shipped.suggestion(for: "cat")?.glyph == "🐈")
        // 🧀 is "cheese wedge"; 🍕 lists cheese and pepperoni as keywords.
        #expect(shipped.suggestion(for: "cheese") == nil)
        #expect(shipped.suggestion(for: "pepperoni") == nil)
    }

    /// Words a sentence is made of name no emoji outright, though thousands are keywords.
    @Test func everydayWordsSuggestNothing() {
        for word in ["you", "time", "love", "good", "like", "yes", "happy", "home"] {
            #expect(shipped.suggestion(for: word) == nil, "\(word)")
        }
    }

    @Test func shortWordsAndWordsNamingNothingSuggestNothing() {
        #expect(shipped.suggestion(for: "up") == nil)
        #expect(shipped.suggestion(for: "piz") == nil)
        #expect(shipped.suggestion(for: "the") == nil)
    }

    @Test func searchRanksTheNameBeforeKeywordsAndWholeWordsBeforePrefixes() {
        let results = shipped.search("cat")
        #expect(results.first?.glyph == "🐈")
        #expect(results.prefix(12).contains { $0.glyph == "🐱" })
        #expect(results.contains { $0.glyph == "😺" })
        #expect(shipped.search("red hea").first?.glyph == "❤️")
        #expect(shipped.search("japan").prefix(3).contains { $0.glyph == "🇯🇵" })
        #expect(shipped.search("   ").isEmpty)
        #expect(shipped.search("zzzqqq").isEmpty)
    }

    @Test func categoriesFollowApplesOrderAndLeaveOutComponents() {
        #expect(shipped.emoji(in: .smileysAndPeople).first?.glyph == "😀")
        #expect(shipped.emoji(in: .flags).contains { $0.glyph == "🇺🇸" })
        #expect(shipped.emoji(for: "🏻") == nil)
        #expect(EmojiCategory.allCases.allSatisfy { !shipped.emoji(in: $0).isEmpty })
    }

    @Test func aTonedGlyphFindsItsEmoji() {
        #expect(shipped.emoji(for: "👍🏽")?.glyph == "👍")
        #expect(shipped.emoji(for: "👍")?.tones.count == 5)
        #expect(shipped.emoji(for: "🍕")?.takesTones == false)
        // Hair styles take tones too: "man: light skin tone, red hair" is a tone of "man: red hair".
        #expect(shipped.emoji(for: "👨🏽‍🦰")?.glyph == "👨‍🦰")
    }
}

struct EmojiVersionTests {
    private let sample = """
    😀\t0\t1.0\tgrinning face\t\t\t
    🫩\t0\t16.0\tface with bags under eyes\t\t\t
    🫪\t0\t17.0\tdistorted face\t\t\t
    🫯\t0\t18.0\tfuture face\t\t\t
    🫱🏼‍🫲🏽\t0\t14.0\tnew hands\t\t🅰 🅱 🅲 🅳 🅴\t15.0
    """

    @Test func iOSReleasesMapToTheEmojiTheyDraw() {
        #expect(EmojiVersion.supported(byIOS: iOS(26, 0)) == EmojiVersion(16))
        #expect(EmojiVersion.supported(byIOS: iOS(26, 3)) == EmojiVersion(16))
        #expect(EmojiVersion.supported(byIOS: iOS(26, 4)) == EmojiVersion(17))
        #expect(EmojiVersion.supported(byIOS: iOS(27, 2)) == EmojiVersion(17))
    }

    @Test func emojiNewerThanTheSystemAreLeftOut() {
        let catalog = EmojiCatalog(text: sample, supported: EmojiVersion(16))
        #expect(catalog.emoji.map(\.name) == ["grinning face", "face with bags under eyes", "new hands"])
        #expect(EmojiCatalog(text: sample, supported: EmojiVersion(17)).emoji.count == 4)
    }

    @Test func tonesNewerThanTheSystemAreLeftOutButTheEmojiStays() {
        let old = EmojiCatalog(text: sample, supported: EmojiVersion(14))
        #expect(old.emoji.last?.name == "new hands")
        #expect(old.emoji.last?.takesTones == false)
        #expect(EmojiCatalog(text: sample, supported: EmojiVersion(15)).emoji.last?.takesTones == true)
    }

    @Test func theShippedListHasEmojiNewerThanIOS27Draws() {
        let everything = EmojiCatalog(text: shippedText, supported: EmojiVersion(99))
        #expect(everything.emoji.count > shipped.emoji.count)
    }
}

struct EmojiRecentsTests {
    @Test func theMostUsedComesFirst() {
        var recents = EmojiRecents()
        recents.use("🍕")
        recents.use("👍")
        recents.use("🍕")
        #expect(recents.glyphs == ["🍕", "👍"])
    }

    @Test func aNewUseOutranksAnOldSingleUse() {
        var recents = EmojiRecents()
        recents.use("🍕")
        recents.use("👍")
        #expect(recents.glyphs == ["👍", "🍕"])
    }

    @Test func theListStaysAtItsCapDroppingTheLeastUsed() {
        var recents = EmojiRecents()
        for _ in 0..<3 { recents.use("❤️") }
        for scalar in 0x1F400..<(0x1F400 + EmojiRecents.capacity + 5) {
            recents.use(String(UnicodeScalar(scalar)!))
        }
        #expect(recents.entries.count == EmojiRecents.capacity)
        #expect(!recents.glyphs.contains(String(UnicodeScalar(0x1F400)!)))
        #expect(recents.glyphs.first == String(UnicodeScalar(0x1F400 + EmojiRecents.capacity + 4)!))
    }

    @Test func recentsAndTonesSurviveTheStore() throws {
        let suite = "EmojiUsageStoreTests.\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = EmojiUsageStore(defaults: [defaults])
        var recents = store.recents
        recents.use("🍕")
        store.recents = recents
        let thumbs = try #require(shipped.emoji(for: "👍"))
        var tones = store.tones
        tones.choose("👍🏾", of: thumbs)
        store.tones = tones
        let reread = EmojiUsageStore(defaults: [defaults])
        #expect(reread.recents.glyphs == ["🍕"])
        #expect(reread.tones.glyph(for: thumbs) == "👍🏾")
    }
}

struct EmojiSkinToneTests {
    @Test func aChosenToneIsRememberedPerEmoji() throws {
        let thumbs = try #require(shipped.emoji(for: "👍"))
        let wave = try #require(shipped.emoji(for: "👋"))
        var tones = EmojiSkinTones()
        #expect(tones.glyph(for: thumbs) == "👍")
        tones.choose("👍🏿", of: thumbs)
        #expect(tones.glyph(for: thumbs) == "👍🏿")
        #expect(tones.glyph(for: wave) == "👋")
    }

    @Test func choosingTheDefaultForgetsTheTone() throws {
        let thumbs = try #require(shipped.emoji(for: "👍"))
        var tones = EmojiSkinTones()
        tones.choose("👍🏻", of: thumbs)
        tones.choose("👍", of: thumbs)
        #expect(tones.chosen.isEmpty)
        #expect(tones.glyph(for: thumbs) == "👍")
    }
}

struct EmojiSuggestionSlotTests {
    private let pizza = Emoji(glyph: "🍕", name: "pizza", keywords: [], category: .foodAndDrink, tones: [])

    @Test func theEmojiTakesTheLastSlot() {
        let slots = SuggestionSlots.arrange(typed: "pizza", corrections: [], completions: ["pizzas", "pizzeria"])
            .offering(emoji: pizza)
        #expect(slots.slots.map(\.text) == ["pizza", "pizzas", "🍕"])
        #expect(slots.slots.last?.kind == .emoji(name: "pizza"))
    }

    @Test func aConfidentCorrectionKeepsTheMiddle() {
        let slots = SuggestionSlots.arrange(typed: "piza", corrections: ["pizza", "pita"], completions: [], autocorrection: "pizza")
            .offering(emoji: pizza)
        #expect(slots.slots.map(\.text) == ["piza", "pizza", "🍕"])
        #expect(slots.autocorrection == "pizza")
        #expect(slots.middleIsCorrection)
    }

    @Test func withOnlyTheTypedWordTheEmojiFollowsIt() {
        let slots = SuggestionSlots.arrange(typed: "pizza", corrections: [], completions: []).offering(emoji: pizza)
        #expect(slots.slots.map(\.text) == ["pizza", "🍕"])
        #expect(!slots.middleIsCorrection)
    }

    @Test func nextWordsAndNoEmojiStayAsTheyAre() {
        let predicted = SuggestionSlots.predicted(["you", "the"])
        #expect(predicted.offering(emoji: pizza) == predicted)
        let typed = SuggestionSlots.arrange(typed: "pizza", corrections: [], completions: ["pizzas"])
        #expect(typed.offering(emoji: nil) == typed)
    }
}
