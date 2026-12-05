/// The AI providers YapStack connects to, as the desktop lists them (`PROVIDER_KINDS`).
/// `allCases` is the desktop's order: servers on your computer, then cloud, then custom.
public enum AIProviderKind: String, CaseIterable, Identifiable, Sendable {
    case ollama, lmstudio, llamacpp, openai, openrouter, custom

    public var id: String { rawValue }

    public var name: String {
        switch self {
        case .ollama: "Ollama"
        case .lmstudio: "LM Studio"
        case .llamacpp: "llama.cpp"
        case .openai: "OpenAI"
        case .openrouter: "OpenRouter"
        case .custom: "Custom server"
        }
    }

    /// Cloud kinds need a key; local servers and custom servers usually don't.
    public var needsKey: Bool {
        self == .openai || self == .openrouter
    }

    public var isLocalServer: Bool {
        self == .ollama || self == .lmstudio || self == .llamacpp
    }
}
