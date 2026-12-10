/// Where a kind's requests go, which is how Connect groups the kinds: this iPhone, a cloud
/// account, a server on the user's computer, or any address the user types. The desktop's
/// `ProviderGroup`, plus the iPhone's own group.
public enum ProviderGroup: CaseIterable, Sendable {
    case onDevice, cloud, local, custom
}

/// The AI providers YapStack connects to. The raw values are the desktop's `AIProviderKind`
/// (`PROVIDER_KINDS`), so a model reference means the same kind on both, plus one iPhone kind:
/// Apple's on-device model, which never sends text off this iPhone.
public enum AIProviderKind: Hashable, Codable, CaseIterable, RawRepresentable, Identifiable, Sendable {
    case foundationModels
    case openai, anthropic, gemini, openrouter
    case ollama, lmstudio, llamacpp
    case custom
    /// A kind this build doesn't know: another device's, or a later build's. Choices sync, so
    /// it is kept and written back as read, and resolves Unavailable. Connect never offers it.
    case unknown(String)

    /// The known kinds, in the order Connect offers them.
    public static let allCases: [AIProviderKind] = [
        .foundationModels, .openai, .anthropic, .gemini, .openrouter, .ollama, .lmstudio, .llamacpp, .custom,
    ]

    public init(rawValue: String) {
        self = Self.allCases.first { $0.rawValue == rawValue } ?? .unknown(rawValue)
    }

    public var rawValue: String {
        switch self {
        case .foundationModels: "foundation-models"
        case .openai: "openai"
        case .anthropic: "anthropic"
        case .gemini: "gemini"
        case .openrouter: "openrouter"
        case .ollama: "ollama"
        case .lmstudio: "lmstudio"
        case .llamacpp: "llamacpp"
        case .custom: "custom"
        case let .unknown(raw): raw
        }
    }

    public var id: String { rawValue }

    public var isUnknown: Bool {
        if case .unknown = self { true } else { false }
    }

    /// One row of the kinds table. The values equal the desktop's `PROVIDER_KINDS`, except
    /// that local servers have only a port here: the iPhone reaches them at the computer's
    /// address, which the user types.
    struct Info {
        /// What the kind is called, and its first account's label.
        let name: String
        let group: ProviderGroup
        /// The line under the name in the Connect gallery.
        let tagline: String
        /// Where Connect looks first. Empty when the user types the address.
        var defaultBaseURL = ""
        var keyURL: String?
        /// How the kind's API keys start: the key field's placeholder, and how Connect spots a
        /// key pasted under the wrong provider.
        var keyPrefix: String?
        /// The port a local server listens on by default.
        var defaultPort: Int?
    }

    var info: Info {
        switch self {
        case .foundationModels:
            Info(name: "Apple Intelligence", group: .onDevice, tagline: "Nothing you dictate leaves this iPhone")
        case .openai:
            Info(
                name: "OpenAI", group: .cloud, tagline: "GPT models",
                defaultBaseURL: "https://api.openai.com/v1",
                keyURL: "https://platform.openai.com/api-keys", keyPrefix: "sk-"
            )
        case .anthropic:
            Info(
                name: "Anthropic", group: .cloud, tagline: "Claude models",
                defaultBaseURL: "https://api.anthropic.com/v1",
                keyURL: "https://platform.claude.com/settings/keys", keyPrefix: "sk-ant-"
            )
        case .gemini:
            Info(
                name: "Google Gemini", group: .cloud, tagline: "Gemini models",
                defaultBaseURL: "https://generativelanguage.googleapis.com/v1beta/openai",
                keyURL: "https://aistudio.google.com/apikey", keyPrefix: "AIza"
            )
        case .openrouter:
            Info(
                name: "OpenRouter", group: .cloud, tagline: "Many models, one key",
                defaultBaseURL: "https://openrouter.ai/api/v1",
                keyURL: "https://openrouter.ai/settings/keys", keyPrefix: "sk-or-"
            )
        case .ollama:
            Info(name: "Ollama", group: .local, tagline: "Runs models on your computer", defaultPort: 11434)
        case .lmstudio:
            Info(name: "LM Studio", group: .local, tagline: "Runs models on your computer", defaultPort: 1234)
        case .llamacpp:
            Info(name: "llama.cpp", group: .local, tagline: "Runs models on your computer", defaultPort: 8080)
        case .custom:
            Info(
                name: "Custom server", group: .custom,
                tagline: "Any address that speaks the OpenAI API, such as Groq, Mistral or vLLM"
            )
        case let .unknown(raw):
            Info(name: raw, group: .custom, tagline: "")
        }
    }

    public var name: String { info.name }
    public var group: ProviderGroup { info.group }
    public var tagline: String { info.tagline }
    public var defaultBaseURL: String { info.defaultBaseURL }
    public var keyURL: String? { info.keyURL }
    public var keyPrefix: String? { info.keyPrefix }
    public var defaultPort: Int? { info.defaultPort }

    /// Cloud kinds need a key; local servers and custom servers usually don't.
    public var needsKey: Bool { group == .cloud }

    /// A server that runs on the user's computer and answers on the local network.
    public var isLocalServer: Bool { group == .local }

    /// Runs on this iPhone: no address, no key, and nothing leaves the device.
    public var isOnDevice: Bool { group == .onDevice }

    /// The kinds in `group`, in Connect's order.
    public static func kinds(in group: ProviderGroup) -> [AIProviderKind] {
        allCases.filter { $0.group == group }
    }

    /// The kind a pasted key belongs to, by its prefix, or nil. The longest matching prefix
    /// wins, so an Anthropic key ("sk-ant-…") never reads as an OpenAI one ("sk-…").
    public static func kind(forKey key: String) -> AIProviderKind? {
        let trimmed = key.trimmingCharacters(in: .whitespacesAndNewlines)
        return allCases
            .filter { $0.keyPrefix.map(trimmed.hasPrefix) ?? false }
            .max { $0.keyPrefix!.count < $1.keyPrefix!.count }
    }

    /// The cloud kind a key belongs to when its prefix says more than `kind`'s does, or nil. A
    /// bare "sk-" key is the shape of many providers' keys, so under Anthropic, Gemini or
    /// OpenRouter it says nothing; an "sk-ant-" key under OpenAI does.
    public static func kind(forKey key: String, moreSpecificThan kind: AIProviderKind) -> AIProviderKind? {
        guard kind.group == .cloud, let keyKind = Self.kind(forKey: key), keyKind != kind, keyKind.group == .cloud,
              (keyKind.keyPrefix?.count ?? 0) > (kind.keyPrefix?.count ?? 0)
        else { return nil }
        return keyKind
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
