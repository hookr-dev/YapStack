/// The AI providers YapStack connects to. The raw values are the desktop's `AIProviderKind`
/// (`PROVIDER_KINDS`), so a model reference means the same kind on both, plus one iPhone kind:
/// Apple's on-device model, which never sends text off this iPhone.
public enum AIProviderKind: String, Codable, CaseIterable, Identifiable, Sendable {
    case ollama, lmstudio, llamacpp, openai, openrouter, custom
    case foundationModels = "foundation-models"

    public var id: String { rawValue }

    /// The order the Providers list shows the kinds in: on this iPhone, then servers on your
    /// computer, then cloud, then custom. After the first, it is the desktop's order.
    public static let listOrder: [AIProviderKind] = [
        .foundationModels, .ollama, .lmstudio, .llamacpp, .openai, .openrouter, .custom,
    ]

    /// What the kind is called, and its first account's label.
    public var name: String {
        switch self {
        case .ollama: "Ollama"
        case .lmstudio: "LM Studio"
        case .llamacpp: "llama.cpp"
        case .openai: "OpenAI"
        case .openrouter: "OpenRouter"
        case .custom: "Custom server"
        case .foundationModels: "Apple Intelligence"
        }
    }

    /// Cloud kinds need a key; local servers and custom servers usually don't.
    public var needsKey: Bool {
        self == .openai || self == .openrouter
    }

    /// A server that runs on the user's computer and answers on the local network.
    public var isLocalServer: Bool {
        self == .ollama || self == .lmstudio || self == .llamacpp
    }

    /// Runs on this iPhone: no address, no key, and nothing leaves the device.
    public var isOnDevice: Bool { self == .foundationModels }

    /// Where Connect looks first. A local server has only a port: the iPhone reaches it at the
    /// computer's address, which the user types.
    public var defaultBaseURL: String {
        switch self {
        case .openai: "https://api.openai.com/v1"
        case .openrouter: "https://openrouter.ai/api/v1"
        case .ollama, .lmstudio, .llamacpp, .custom, .foundationModels: ""
        }
    }

    /// The port a local server listens on by default, as in the desktop's default addresses.
    public var defaultPort: Int? {
        switch self {
        case .ollama: 11434
        case .lmstudio: 1234
        case .llamacpp: 8080
        default: nil
        }
    }

    public var keyURL: String? {
        switch self {
        case .openai: "https://platform.openai.com/api-keys"
        case .openrouter: "https://openrouter.ai/settings/keys"
        default: nil
        }
    }

    /// The model the "Use it" step preselects when the catalogue lists it (the desktop's picks).
    public var recommendedModel: String? {
        switch self {
        case .openai: "gpt-5.4-mini"
        case .openrouter: "anthropic/claude-haiku-4.5"
        case .foundationModels: OnDeviceModel.modelID
        default: nil
        }
    }
}

public extension AIProviderKind {
    /// The base URL Connect uses for what the user typed. A local server takes a bare host
    /// ("192.168.1.20", "my-mac.local") or host and port, and gets the kind's port and `/v1`.
    /// Anything with a scheme is used as typed.
    func baseURL(fromAddress address: String) -> String {
        let typed = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty, isLocalServer, !typed.contains("://") else { return typed }
        let hasPort = typed.split(separator: ":").count == 2
        let host = hasPort || defaultPort == nil ? typed : "\(typed):\(defaultPort!)"
        return "http://\(host)/v1"
    }
}
