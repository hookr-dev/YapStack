import Foundation

/// One configured AI backend on this iPhone: a cloud account, a server on the user's computer,
/// a custom server or the on-device model. Records are device-local and never sync. The key is
/// not in the record: it lives in the Keychain under the record's `id` (`ProviderKeychain`).
/// The coding keys are the desktop's `Provider` fields.
public struct AIProvider: Codable, Identifiable, Equatable, Sendable {
    /// Device-local opaque id, and the Keychain account that holds the key.
    public var id: String
    public var kind: AIProviderKind
    /// Account label, unique among this iPhone's providers of the same kind.
    public var label: String
    public var baseURL: String
    /// Off keeps the key and catalogue; choices that name it read Unavailable.
    public var enabled: Bool
    public var availableModels: [String]?
    public var checkedAt: Date?
    /// The last check's failure, in the words the status line shows.
    public var checkFailure: String?
    /// Model ids the user added by hand. Always offered, listed or not.
    public var customModels: [String]?
    /// Model ids the user hid from every picker.
    public var hiddenModels: [String]?

    public init(
        id: String = UUID().uuidString,
        kind: AIProviderKind,
        label: String,
        baseURL: String,
        enabled: Bool = true,
        availableModels: [String]? = nil,
        checkedAt: Date? = nil,
        checkFailure: String? = nil,
        customModels: [String]? = nil,
        hiddenModels: [String]? = nil
    ) {
        self.id = id
        self.kind = kind
        self.label = label
        self.baseURL = baseURL
        self.enabled = enabled
        self.availableModels = availableModels
        self.checkedAt = checkedAt
        self.checkFailure = checkFailure
        self.customModels = customModels
        self.hiddenModels = hiddenModels
    }

    enum CodingKeys: String, CodingKey {
        case id, kind, label, enabled, availableModels, customModels, hiddenModels
        case baseURL = "baseUrl"
        case checkedAt = "fetchedAt"
        case checkFailure = "fetchError"
    }

    /// Where this provider's requests go, in the words every picker shows. Derived, never stored.
    public var locality: String {
        kind.isOnDevice ? "On this iPhone" : "Sent to \(label)"
    }
}

public extension [AIProvider] {
    /// The provider on this iPhone that a reference names, by kind and label.
    func named(by ref: ModelRef) -> AIProvider? {
        first { ref.names($0) }
    }

    /// `desired` when no other provider of `kind` uses it, otherwise the first free
    /// `desired (2)`, `desired (3)` and so on. `exceptID` skips the provider being renamed.
    func uniqueLabel(kind: AIProviderKind, desired: String, exceptID: String? = nil) -> String {
        let taken = Set(filter { $0.kind == kind && $0.id != exceptID }.map(\.label))
        guard taken.contains(desired) else { return desired }
        var n = 2
        while taken.contains("\(desired) (\(n))") { n += 1 }
        return "\(desired) (\(n))"
    }
}

/// The usages with their own default. Chat uses the main default directly.
public enum ModelUsage: String, Codable, CaseIterable, Sendable {
    case actions, dictation, insights
}

/// Each usage's default. Encoded as the desktop's `usageDefaults` object.
public struct UsageDefaults: Codable, Equatable, Sendable {
    public var actions: ModelChoice
    public var dictation: ModelChoice
    public var insights: ModelChoice

    public init(actions: ModelChoice = .inherit, dictation: ModelChoice = .inherit, insights: ModelChoice = .inherit) {
        self.actions = actions
        self.dictation = dictation
        self.insights = insights
    }

    public subscript(usage: ModelUsage) -> ModelChoice {
        get {
            switch usage {
            case .actions: actions
            case .dictation: dictation
            case .insights: insights
            }
        }
        set {
            switch usage {
            case .actions: actions = newValue
            case .dictation: dictation = newValue
            case .insights: insights = newValue
            }
        }
    }
}

/// The AI settings that hold no secrets: the providers, the main default and the usage
/// defaults. The desktop's `AIConfig` shape, with keys moved to the Keychain.
public struct AIConfig: Codable, Equatable, Sendable {
    public var providers: [AIProvider]
    /// The main default. Nil means AI isn't set up.
    public var defaultModel: ModelRef?
    public var usageDefaults: UsageDefaults
    /// Starred models, the picker's first section. Portable references, so a favorite whose
    /// provider is gone stays listed as Unavailable. Absent in config saved before favorites.
    public var favorites: [ModelRef]?
    /// Models picked on this iPhone, newest first. Absent until one is picked.
    public var recents: [ModelRef]?

    public init(
        providers: [AIProvider] = [],
        defaultModel: ModelRef? = nil,
        usageDefaults: UsageDefaults = UsageDefaults(),
        favorites: [ModelRef]? = nil,
        recents: [ModelRef]? = nil
    ) {
        self.providers = providers
        self.defaultModel = defaultModel
        self.usageDefaults = usageDefaults
        self.favorites = favorites
        self.recents = recents
    }

    public static let empty = AIConfig()

    public func provider(id: String) -> AIProvider? {
        providers.first { $0.id == id }
    }
}
