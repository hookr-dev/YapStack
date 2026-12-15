import Foundation

/// Why listing a provider's models failed, as Connect and the status line tell it. The desktop's
/// `ModelListFailure` classes.
public struct ModelListError: Error, Equatable, Sendable {
    public enum Failure: String, Sendable {
        case keyRejected = "key-rejected"
        case unreachable
        case notCompatible = "not-compatible"
        case timedOut = "timed-out"
        case other
    }

    public let failure: Failure
    /// The raw reason, shown under Details only for failures we can't name.
    public let detail: String

    public init(_ failure: Failure, _ detail: String) {
        self.failure = failure
        self.detail = detail
    }

    /// The plain-words summary for the status line and the Connect step.
    public func summary(kind: AIProviderKind, baseURL: String) -> String {
        let host = displayAddress(baseURL)
        switch failure {
        case .keyRejected:
            return "Key rejected. Check the key and try again."
        case .unreachable:
            return kind.isLocalServer
                ? "Can't reach \(host). Is \(kind.name) running, and is this iPhone on the same Wi-Fi?"
                : "Can't reach \(host). Check the address and your connection."
        case .notCompatible:
            return "\(host) didn't answer like an OpenAI-compatible server."
        case .timedOut:
            return "\(host) took too long to answer."
        case .other:
            return "Couldn't list models from \(host)."
        }
    }
}

/// Why one AI request failed. Shown as is; nothing is ever retried through another provider.
public enum AIRequestFailure: Error, Equatable, Sendable {
    case keyRejected
    case unreachable
    case modelNotFound
    case timedOut
    /// Any other status, with the server's own explanation when it sent one.
    case server(status: Int, message: String? = nil)
    case emptyResponse
    case onDeviceUnavailable(String)
    case other(String)

    public var message: String {
        switch self {
        case .keyRejected: "The API key was rejected."
        case .unreachable: "Couldn't reach the AI server."
        case .modelNotFound: "The model wasn't found."
        case .timedOut: "The request timed out."
        case let .server(status, message?): "The AI server returned an error (\(status)): \(message)"
        case let .server(status, nil): "The AI server returned an error (\(status))."
        case .emptyResponse: "The model returned no text."
        case let .onDeviceUnavailable(reason): reason
        case let .other(reason): reason
        }
    }
}

/// `host:port` for copy, or the raw address when it doesn't parse.
public func displayAddress(_ baseURL: String) -> String {
    guard let url = URL(string: baseURL), let host = url.host() else { return baseURL }
    return url.port.map { "\(host):\($0)" } ?? host
}

/// One client for every OpenAI-compatible server: OpenAI, Anthropic, Google Gemini and
/// OpenRouter, Ollama, LM Studio and llama.cpp on the computer, and custom servers. It makes exactly the request it's asked for,
/// to the one address it's given.
public struct OpenAICompatibleClient: Sendable {
    public static let listTimeout: TimeInterval = 10
    public static let completionTimeout: TimeInterval = 60

    let session: URLSession

    public init(session: URLSession = .shared) {
        self.session = session
    }

    /// Lists the models a server offers. This is how Connect validates a provider and how
    /// Refresh checks it. The key goes in `Authorization: Bearer` when there is one, except for
    /// Anthropic.
    public func listModels(kind: AIProviderKind, baseURL: String, key: String?) async throws(ModelListError) -> [String] {
        // Anthropic pages its list at 20 models.
        guard let url = endpoint(baseURL, kind == .anthropic ? "models?limit=1000" : "models") else {
            throw ModelListError(.notCompatible, "The address isn't a URL")
        }
        var request = URLRequest(url: url, timeoutInterval: Self.listTimeout)
        if kind == .anthropic {
            // Anthropic's model list is its own API, which takes the key in x-api-key. Chat goes
            // through its OpenAI-compatible endpoint, which takes Bearer.
            if let key = trimmed(key) {
                request.setValue(key, forHTTPHeaderField: "x-api-key")
                request.setValue("2023-06-01", forHTTPHeaderField: "anthropic-version")
            }
        } else {
            authorize(&request, key: key)
        }
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch let error as URLError {
            throw ModelListError(error.code == .timedOut ? .timedOut : .unreachable, error.localizedDescription)
        } catch {
            throw ModelListError(.unreachable, error.localizedDescription)
        }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        if status == 401 || status == 403 { throw ModelListError(.keyRejected, "HTTP \(status)") }
        if Self.isGeminiKeyRejection(status: status, kind: kind, body: data) {
            throw ModelListError(.keyRejected, "HTTP 400")
        }
        if status == 404 { throw ModelListError(.notCompatible, "HTTP 404") }
        guard (200..<300).contains(status) else { throw ModelListError(.other, "HTTP \(status)") }
        struct List: Decodable {
            struct Model: Decodable { let id: String? }
            let data: [Model]?
        }
        guard let list = try? JSONDecoder().decode(List.self, from: data) else {
            throw ModelListError(.notCompatible, "The response isn't JSON")
        }
        guard let models = list.data else {
            throw ModelListError(.notCompatible, "The response has no model list")
        }
        // Gemini lists "models/gemini-…"; chat takes the bare id.
        let bare = { (id: String) in
            kind == .gemini && id.hasPrefix("models/") ? String(id.dropFirst("models/".count)) : id
        }
        return models.compactMap(\.id).map(bare).filter { !$0.isEmpty }
    }

    /// One chat completion: the instructions as the system message, the text as the user's.
    public func complete(
        provider: AIProvider,
        key: String?,
        model: String,
        instructions: String,
        text: String
    ) async throws(AIRequestFailure) -> String {
        let request = try chatRequest(provider: provider, key: key, model: model, messages: [
            ChatMessage(role: "system", content: instructions),
            ChatMessage(role: "user", content: text),
        ], stream: false)
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw Self.failure(error)
        }
        try Self.check(status: (response as? HTTPURLResponse)?.statusCode ?? 0, kind: provider.kind, body: data)
        struct Completion: Decodable {
            struct Message: Decodable { let content: String? }
            struct Choice: Decodable { let message: Message? }
            let choices: [Choice]?
        }
        let content = (try? JSONDecoder().decode(Completion.self, from: data))?.choices?.first?.message?.content
        guard let content, !content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw .emptyResponse
        }
        return content.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    struct ChatMessage: Encodable { let role: String; let content: String }

    /// The chat-completions request every call makes: the endpoint, JSON, the key, and
    /// OpenRouter's attribution headers.
    func chatRequest(
        provider: AIProvider, key: String?, model: String, messages: [ChatMessage], stream: Bool
    ) throws(AIRequestFailure) -> URLRequest {
        guard let url = endpoint(provider.baseURL, "chat/completions") else {
            throw .other("The provider's address isn't a URL.")
        }
        var request = URLRequest(url: url, timeoutInterval: Self.completionTimeout)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        if stream { request.setValue("text/event-stream", forHTTPHeaderField: "Accept") }
        authorize(&request, key: key)
        if provider.kind == .openrouter {
            request.setValue("https://yapstack.app", forHTTPHeaderField: "HTTP-Referer")
            request.setValue("YapStack", forHTTPHeaderField: "X-Title")
        }
        struct Body: Encodable { let model: String; let messages: [ChatMessage]; let stream: Bool? }
        request.httpBody = try? JSONEncoder().encode(Body(model: model, messages: messages, stream: stream ? true : nil))
        return request
    }

    /// A chat response's HTTP status and body, as the failure it means.
    static func check(status: Int, kind: AIProviderKind, body: Data) throws(AIRequestFailure) {
        if status == 401 || status == 403 { throw .keyRejected }
        if isGeminiKeyRejection(status: status, kind: kind, body: body) { throw .keyRejected }
        if status == 404 { throw .modelNotFound }
        guard (200..<300).contains(status) else { throw .server(status: status, message: serverMessage(body)) }
    }

    /// Gemini answers a bad or revoked key with 400 INVALID_ARGUMENT, not 401.
    static func isGeminiKeyRejection(status: Int, kind: AIProviderKind, body: Data) -> Bool {
        status == 400 && kind == .gemini
            && String(decoding: body, as: UTF8.self).range(of: "api key", options: .caseInsensitive) != nil
    }

    /// The explanation in an error body: OpenAI's `{"error":{"message":…}}`, Gemini's list of
    /// those, or a bare `{"error":"…"}`. Cut short, since it's shown as is.
    static func serverMessage(_ body: Data) -> String? {
        var object = try? JSONSerialization.jsonObject(with: body)
        if let list = object as? [Any] { object = list.first }
        let error = (object as? [String: Any])?["error"]
        let text = ((error as? [String: Any])?["message"] as? String) ?? (error as? String)
        guard let message = text?.trimmingCharacters(in: .whitespacesAndNewlines), !message.isEmpty else { return nil }
        return message.count > 300 ? String(message.prefix(300)) + "…" : message
    }

    /// A transport error, as the failure it means.
    static func failure(_ error: any Error) -> AIRequestFailure {
        if let error = error as? URLError {
            return error.code == .timedOut ? .timedOut : .unreachable
        }
        return .other(error.localizedDescription)
    }

    private func endpoint(_ baseURL: String, _ path: String) -> URL? {
        var base = baseURL.trimmingCharacters(in: .whitespacesAndNewlines)
        while base.hasSuffix("/") { base.removeLast() }
        guard let url = URL(string: "\(base)/\(path)"), url.scheme == "http" || url.scheme == "https", url.host() != nil
        else { return nil }
        return url
    }

    private func trimmed(_ key: String?) -> String? {
        guard let key = key?.trimmingCharacters(in: .whitespacesAndNewlines), !key.isEmpty else { return nil }
        return key
    }

    private func authorize(_ request: inout URLRequest, key: String?) {
        guard let key = trimmed(key) else { return }
        request.setValue("Bearer \(key)", forHTTPHeaderField: "Authorization")
    }
}
