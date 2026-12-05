import Testing
@testable import YapCore

/// The desktop's `providerMarks.test.ts` case: one mark per kind, never two providers alike.
struct ProviderGlyphTests {
    @Test func noTwoProvidersLookTheSame() {
        let providers = [
            AIProvider(id: "a", kind: .openai, label: "OpenAI", baseURL: ""),
            AIProvider(id: "b", kind: .openai, label: "OpenAI (work)", baseURL: ""),
            AIProvider(id: "c", kind: .ollama, label: "Ollama", baseURL: ""),
            AIProvider(id: "d", kind: .llamacpp, label: "llama.cpp", baseURL: ""),
            AIProvider(id: "e", kind: .custom, label: "Mac mini", baseURL: ""),
            AIProvider(id: "f", kind: .custom, label: "Media server", baseURL: ""),
            AIProvider(id: "g", kind: .lmstudio, label: "LM Studio", baseURL: ""),
            AIProvider(id: "h", kind: .openrouter, label: "OpenRouter", baseURL: ""),
        ]
        let glyphs = ProviderGlyphs.glyphs(for: providers)
        #expect(glyphs == [
            "a": .mark(.openai), "b": .monogram("W"), "c": .mark(.ollama), "d": .monogram("L"),
            "e": .monogram("M"), "f": .monogram("M2"), "g": .mark(.lmstudio), "h": .mark(.openrouter),
        ])
        #expect(Set(glyphs.values).count == glyphs.count)
    }
}
