import Testing
@testable import YapCore

struct SettingsSearchTests {
    private func ids(_ query: String) -> [String] {
        SettingsIndex.search(query).map(\.id)
    }

    @Test(arguments: [
        ("parakeet", ["speech-recognition"]),
        ("whisper", ["speech-recognition"]),
        ("neural engine", ["speech-recognition"]),
        ("profile", ["dictation-slots", "providers"]),
        ("connection", ["providers", "sync"]),
        ("verbatim", ["dictation-slots"]),
        ("ollama", ["providers"]),
    ])
    func findsWhereADesktopWordLives(query: String, expected: [String]) {
        #expect(ids(query) == expected)
    }

    @Test func ranksATitleMatchAboveAKeywordMatch() {
        // "Microphone" starts with "mic", "Keep microphone ready" contains it, and nothing else
        // has it in the title.
        #expect(ids("mic") == ["microphone", "keep-microphone-ready"])
        #expect(ids("sync").first == "sync")
    }

    @Test func ranksAPrefixAboveASubstring() {
        let entries = [
            SettingEntry(id: "contains", page: .general, title: "Big model", keywords: []),
            SettingEntry(id: "prefix", page: .general, title: "Model", keywords: []),
            SettingEntry(id: "keyword-prefix", page: .general, title: "Other", keywords: ["model files"]),
            SettingEntry(id: "keyword-contains", page: .general, title: "Else", keywords: ["a model"]),
        ]
        #expect(SettingsIndex.search("model", in: entries).map(\.id) == ["prefix", "contains", "keyword-prefix", "keyword-contains"])
    }

    @Test func keepsIndexOrderWithinARank() {
        #expect(ids("model") == ["speech-recognition", "dictation-slots"])
    }

    @Test func ignoresCaseAndAccents() {
        #expect(ids("HÁPTICS") == ["haptics"])
        #expect(ids("  Sync ") == ["sync"])
    }

    @Test func returnsNothingForAnEmptyQuery() {
        #expect(ids("   ").isEmpty)
        #expect(ids("zzzz").isEmpty)
    }

    @Test func givesEveryRowAUniqueIdAndAPageThatExists() {
        let all = SettingsIndex.entries.map(\.id)
        #expect(Set(all).count == all.count)
        #expect(Set(SettingsIndex.entries.map(\.page)).isSubset(of: Set(SettingsPage.allCases)))
    }
}
