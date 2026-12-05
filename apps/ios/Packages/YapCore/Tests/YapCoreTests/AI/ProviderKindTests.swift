import Testing
@testable import YapCore

struct ProviderKindTests {
    @Test func connectOffersTheKindsGroupedInTheDesktopsOrder() {
        #expect(AIProviderKind.kinds(in: .onDevice) == [.foundationModels])
        #expect(AIProviderKind.kinds(in: .cloud) == [.openai, .anthropic, .gemini, .openrouter])
        #expect(AIProviderKind.kinds(in: .local) == [.ollama, .lmstudio, .llamacpp])
        #expect(AIProviderKind.kinds(in: .custom) == [.custom])
    }

    @Test func rawValuesMatchTheDesktopsKinds() {
        #expect(AIProviderKind.allCases.map(\.rawValue) == [
            "foundation-models", "openai", "anthropic", "gemini", "openrouter",
            "ollama", "lmstudio", "llamacpp", "custom",
        ])
    }

    @Test func anthropicAndGeminiAreCloudKindsWithTheDesktopsAddresses() {
        #expect(AIProviderKind.anthropic.name == "Anthropic")
        #expect(AIProviderKind.anthropic.defaultBaseURL == "https://api.anthropic.com/v1")
        #expect(AIProviderKind.anthropic.keyURL == "https://platform.claude.com/settings/keys")
        #expect(AIProviderKind.gemini.name == "Google Gemini")
        #expect(AIProviderKind.gemini.defaultBaseURL == "https://generativelanguage.googleapis.com/v1beta/openai")
        #expect(AIProviderKind.gemini.keyURL == "https://aistudio.google.com/apikey")
        #expect(AIProviderKind.anthropic.needsKey && AIProviderKind.gemini.needsKey)
        #expect(!AIProviderKind.custom.needsKey && !AIProviderKind.ollama.needsKey)
    }

    @Test(arguments: [
        ("sk-proj-abc", AIProviderKind?.some(.openai)),
        ("sk-ant-api03-abc", .anthropic),
        ("sk-or-v1-abc", .openrouter),
        ("  AIzaSyAbc ", .gemini),
        ("gsk_abc", nil),
        ("", nil),
    ])
    func aKeyNamesItsKindByTheLongestPrefix(key: String, kind: AIProviderKind?) {
        #expect(AIProviderKind.kind(forKey: key) == kind)
    }

    @Test(arguments: [
        (AIProviderKind.openai, "sk-ant-api03-abc", AIProviderKind?.some(.anthropic)),
        (.anthropic, "sk-proj-abc", nil),
        (.gemini, "sk-abc", nil),
        (.gemini, "sk-or-v1-abc", .openrouter),
        (.openrouter, "sk-or-v1-abc", nil),
    ])
    func connectSuggestsAnotherKindOnlyForAMoreSpecificKey(sheet: AIProviderKind, key: String, suggested: AIProviderKind?) {
        #expect(AIProviderKind.kind(forKey: key, moreSpecificThan: sheet) == suggested)
    }
}
