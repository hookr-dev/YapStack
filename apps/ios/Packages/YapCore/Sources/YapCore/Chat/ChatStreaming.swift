import Foundation
#if canImport(FoundationModels)
import FoundationModels
#endif

extension OpenAICompatibleClient {
    /// A streamed chat completion: the system message, then the conversation. Yields the text as
    /// it arrives and finishes with an `AIRequestFailure` when the request fails. It goes to the
    /// one provider it's given and nowhere else.
    public func streamChat(
        provider: AIProvider,
        key: String?,
        model: String,
        system: String,
        turns: [ChatTurn]
    ) -> AsyncThrowingStream<String, any Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do throws(AIRequestFailure) {
                    try await streamChat(
                        provider: provider, key: key, model: model, system: system, turns: turns
                    ) { continuation.yield($0) }
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: Task.isCancelled ? CancellationError() : error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private func streamChat(
        provider: AIProvider,
        key: String?,
        model: String,
        system: String,
        turns: [ChatTurn],
        yield: (String) -> Void
    ) async throws(AIRequestFailure) {
        guard let url = endpoint(provider.baseURL, "chat/completions") else {
            throw .other("The provider's address isn't a URL.")
        }
        var request = URLRequest(url: url, timeoutInterval: Self.completionTimeout)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("text/event-stream", forHTTPHeaderField: "Accept")
        authorize(&request, key: key)
        if provider.kind == .openrouter {
            request.setValue("https://yapstack.app", forHTTPHeaderField: "HTTP-Referer")
            request.setValue("YapStack", forHTTPHeaderField: "X-Title")
        }
        struct Message: Encodable { let role: String; let content: String }
        struct Body: Encodable { let model: String; let messages: [Message]; let stream: Bool }
        let messages = [Message(role: "system", content: system)]
            + turns.map { Message(role: $0.role.rawValue, content: $0.content) }
        request.httpBody = try? JSONEncoder().encode(Body(model: model, messages: messages, stream: true))

        let bytes: URLSession.AsyncBytes
        let response: URLResponse
        do {
            (bytes, response) = try await session.bytes(for: request)
        } catch {
            throw Self.failure(error)
        }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        if status == 401 || status == 403 { throw .keyRejected }
        if status == 404 { throw .modelNotFound }
        guard (200..<300).contains(status) else { throw .server(status: status) }

        var received = false
        do {
            for try await line in bytes.lines {
                guard line.hasPrefix("data:") else { continue }
                let payload = line.dropFirst(5).trimmingCharacters(in: .whitespaces)
                if payload == "[DONE]" { break }
                switch Self.parseChunk(payload) {
                case let .text(text):
                    received = true
                    yield(text)
                case let .error(message):
                    throw AIRequestFailure.other(message)
                case .nothing:
                    continue
                }
            }
        } catch let failure as AIRequestFailure {
            throw failure
        } catch {
            throw Self.failure(error)
        }
        if Task.isCancelled { throw .other("Stopped.") }
        guard received else { throw .emptyResponse }
    }

    enum Chunk: Equatable { case text(String), error(String), nothing }

    /// One `data:` payload of an OpenAI-compatible stream.
    static func parseChunk(_ payload: String) -> Chunk {
        struct Event: Decodable {
            struct Choice: Decodable {
                struct Delta: Decodable { let content: String? }
                let delta: Delta?
            }
            struct Failure: Decodable { let message: String? }
            let choices: [Choice]?
            let error: Failure?
        }
        guard let event = try? JSONDecoder().decode(Event.self, from: Data(payload.utf8)) else { return .nothing }
        if let error = event.error { return .error(error.message ?? "The AI server reported an error.") }
        guard let text = event.choices?.first?.delta?.content, !text.isEmpty else { return .nothing }
        return .text(text)
    }

    private static func failure(_ error: any Error) -> AIRequestFailure {
        if let error = error as? URLError {
            return error.code == .timedOut ? .timedOut : .unreachable
        }
        return .other(error.localizedDescription)
    }
}

extension OnDeviceModel {
    /// The on-device model's answer as it is written. Yields only the new text each time.
    public static func stream(instructions: String, prompt: String) -> AsyncThrowingStream<String, any Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                if let reason = unavailableReason() {
                    continuation.finish(throwing: AIRequestFailure.onDeviceUnavailable(reason))
                    return
                }
                #if canImport(FoundationModels)
                if #available(iOS 26, macOS 26, *) {
                    var sent = ""
                    do {
                        let session = LanguageModelSession(instructions: instructions)
                        for try await snapshot in session.streamResponse(to: prompt) {
                            let text = snapshot.content
                            if text.hasPrefix(sent) {
                                continuation.yield(String(text.dropFirst(sent.count)))
                            }
                            sent = text
                        }
                    } catch {
                        continuation.finish(throwing: Task.isCancelled ? CancellationError() : AIRequestFailure.other(error.localizedDescription))
                        return
                    }
                    continuation.finish(throwing: sent.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? AIRequestFailure.emptyResponse : nil)
                    return
                }
                #endif
                continuation.finish(throwing: AIRequestFailure.onDeviceUnavailable("This iPhone can't run Apple Intelligence."))
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
}

/// Answers a chat on the one model the chat's choice resolves to. It resolves once, sends one
/// request, and on failure says why. It never tries another model or provider.
public struct ChatResponder: Sendable {
    public typealias OnDevice = @Sendable (_ instructions: String, _ prompt: String) -> AsyncThrowingStream<String, any Error>
    public typealias Remote = @Sendable (
        _ provider: AIProvider, _ key: String?, _ model: String, _ system: String, _ turns: [ChatTurn]
    ) -> AsyncThrowingStream<String, any Error>

    private let keys: any ProviderKeyStore
    private let remote: Remote
    private let onDevice: OnDevice

    public init(
        keys: any ProviderKeyStore,
        client: OpenAICompatibleClient = OpenAICompatibleClient(),
        onDevice: @escaping OnDevice = { OnDeviceModel.stream(instructions: $0, prompt: $1) }
    ) {
        self.keys = keys
        self.onDevice = onDevice
        remote = { client.streamChat(provider: $0, key: $1, model: $2, system: $3, turns: $4) }
    }

    /// For screenshots and tests: answers with whatever `remote` streams, whatever the provider.
    public init(keys: any ProviderKeyStore, remote: @escaping Remote) {
        self.keys = keys
        self.remote = remote
        onDevice = { _, _ in AsyncThrowingStream { $0.finish(throwing: AIRequestFailure.other("on-device")) } }
    }

    /// Typed messages in a chat: the chat's own model, else the main default, as on the desktop.
    public static func resolve(_ config: AIConfig, override: ModelRef?) -> ModelResolution {
        ModelResolver.resolve(config, .chat(override: override))
    }

    public func stream(provider: AIProvider, model: String, system: String, turns: [ChatTurn]) -> AsyncThrowingStream<String, any Error> {
        if provider.kind.isOnDevice {
            return onDevice(system, ChatPrompt.onDevicePrompt(turns))
        }
        let key: String?
        do {
            key = try keys.key(for: provider.id)
        } catch {
            let failure = AIRequestFailure.other("Couldn't read \(provider.label)'s key from the Keychain (\(error.status)).")
            return AsyncThrowingStream { $0.finish(throwing: failure) }
        }
        return remote(provider, key, model, system, turns)
    }
}
