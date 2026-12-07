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
