/// What a feature asks the resolver. Chat and actions carry the chat bar's override (nil when
/// none is set). A dictation slot or an Insight carries its own choice.
public enum ModelRequest: Sendable {
    case chat(override: ModelRef?)
    case actions(override: ModelRef?)
    case dictation(SlotModelChoice)
    case insights(ModelChoice)
}

/// The precedence stage a choice came from. Raw values are the desktop's.
public enum ModelSource: String, Sendable {
    case override
    case item
    case usageDefault = "usage-default"
    case mainDefault = "main-default"
}

public enum ModelResolution: Equatable, Sendable {
    /// Only a dictation slot can be off: it never sends text to a model.
    case off
    case ready(source: ModelSource, provider: AIProvider, model: String)
    case unavailable(Unavailable)

    public struct Unavailable: Equatable, Sendable {
        public enum Reason: String, Sendable {
            case notSetUp = "not-set-up"
            case noProvider = "no-provider"
            case providerOff = "provider-off"
        }

        /// Nil only when nothing is set up.
        public let source: ModelSource?
        public let reason: Reason
        public let ref: ModelRef?
        public let message: String
    }
}

/// The one answer to "which provider and model does this feature use now", ported from the
/// desktop's `resolveModel` and checked against its JSON vectors.
///
/// Precedence: the chat-bar override, the item's choice, the usage default, the main default.
/// A stage hands over to the next only when it holds no choice (`inherit`). A reference with no
/// matching provider on this device, or whose provider is off, is unavailable, never a
/// fall-through to another model.
public enum ModelResolver {
    /// `device` names this device in messages ("iPhone"; the desktop's vectors say "computer").
    public static func resolve(_ config: AIConfig, _ request: ModelRequest, device: String = "iPhone") -> ModelResolution {
        let source: ModelSource, ref: ModelRef
        switch pick(config, request) {
        case .off:
            return .off
        case .nothing:
            return .unavailable(.init(source: nil, reason: .notSetUp, ref: nil, message: notSetUpMessage))
        case let .choice(picked, pickedRef):
            (source, ref) = (picked, pickedRef)
        }
        guard !ref.kind.isUnknown, let provider = config.providers.named(by: ref) else {
            return .unavailable(.init(
                source: source, reason: .noProvider, ref: ref, message: unavailableMessage(ref, device: device)
            ))
        }
        guard provider.enabled else {
            return .unavailable(.init(source: source, reason: .providerOff, ref: ref, message: providerOffMessage(ref)))
        }
        return .ready(source: source, provider: provider, model: ref.model)
    }

    public static let notSetUpMessage = "No AI model is set up. Open Settings → AI to choose a default model."

    /// Why a reference can't run on this device, in the words every surface shows.
    public static func unavailableMessage(_ ref: ModelRef, device: String = "iPhone") -> String {
        let model = ref.model.isEmpty ? "This choice" : ref.model
        let why = ref.label.isEmpty
            ? "its provider was removed"
            : "no \(ref.kind.name) provider named \"\(ref.label)\" is set up on this \(device)"
        return "\(model) is unavailable: \(why). Open Settings → AI to pick a model."
    }

    public static func providerOffMessage(_ ref: ModelRef) -> String {
        let model = ref.model.isEmpty ? "This choice" : ref.model
        return "\(model) is unavailable: \(ref.label) is turned off. Turn it on in Settings → AI, or pick another model."
    }

    private enum Picked {
        case off, nothing
        case choice(ModelSource, ModelRef)
    }

    private static func pick(_ config: AIConfig, _ request: ModelRequest) -> Picked {
        let usage: ModelUsage?
        switch request {
        case let .chat(override):
            if let override { return .choice(.override, override) }
            usage = nil
        case let .actions(override):
            if let override { return .choice(.override, override) }
            usage = .actions
        case let .dictation(choice):
            switch choice {
            case .off: return .off
            case let .model(ref): return .choice(.item, ref)
            case .inherit: usage = .dictation
            }
        case let .insights(choice):
            if case let .model(ref) = choice { return .choice(.item, ref) }
            usage = .insights
        }
        if let usage, case let .model(ref) = config.usageDefaults[usage] {
            return .choice(.usageDefault, ref)
        }
        return config.defaultModel.map { .choice(.mainDefault, $0) } ?? .nothing
    }
}
