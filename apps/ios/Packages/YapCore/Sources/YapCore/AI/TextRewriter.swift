import Foundation

public enum RewriteOutcome: Equatable, Sendable {
    /// The choice is off or there are no instructions, so nothing was sent anywhere.
    case skipped
    case rewritten(String, provider: AIProvider, model: String)
    /// The text stays as it was. Nothing else was tried.
    case failed(RewriteFailure)
}

public struct RewriteFailure: Equatable, Sendable {
    public let message: String
    /// The provider the request went to, or nil when nothing was sent (unavailable, not set up).
    public let provider: AIProvider?

    public init(message: String, provider: AIProvider?) {
        self.message = message
        self.provider = provider
    }
}

/// Runs an AI rewrite: the instructions as the system message, the text as the user's, on the
/// one model the choice resolves to. It runs if and only if the choice isn't off and the
/// instructions aren't empty. On any failure it reports the failure and stops: it never tries
/// another model or provider, and the caller keeps the text it had.
public struct TextRewriter: Sendable {
    public typealias OnDevice = @Sendable (_ instructions: String, _ text: String) async throws(AIRequestFailure) -> String

    private let keys: any ProviderKeyStore
    private let client: OpenAICompatibleClient
    private let onDevice: OnDevice

    public init(
        keys: any ProviderKeyStore,
        client: OpenAICompatibleClient = OpenAICompatibleClient(),
        onDevice: @escaping OnDevice = { instructions, text throws(AIRequestFailure) in
            try await OnDeviceModel.complete(instructions: instructions, text: text)
        }
    ) {
        self.keys = keys
        self.client = client
        self.onDevice = onDevice
    }

    public func rewrite(
        _ text: String,
        instructions: String,
        choice: SlotModelChoice,
        config: AIConfig
    ) async -> RewriteOutcome {
        guard choice != .off, !instructions.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return .skipped
        }
        switch ModelResolver.resolve(config, .dictation(choice)) {
        case .off:
            return .skipped
        case let .unavailable(unavailable):
            return .failed(RewriteFailure(message: unavailable.message, provider: nil))
        case let .ready(_, provider, model):
            do throws(AIRequestFailure) {
                let output: String
                if provider.kind.isOnDevice {
                    output = try await onDevice(instructions, text)
                } else {
                    let key: String?
                    do {
                        key = try keys.key(for: provider.id)
                    } catch {
                        throw .other("Couldn't read \(provider.label)'s key from the Keychain (\(error.status)).")
                    }
                    output = try await client.complete(
                        provider: provider, key: key, model: model, instructions: instructions, text: text
                    )
                }
                return .rewritten(output, provider: provider, model: model)
            } catch {
                return .failed(RewriteFailure(message: "\(provider.label): \(error.message)", provider: provider))
            }
        }
    }
}
