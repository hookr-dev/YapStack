import Foundation
import Testing
@testable import YapCore

/// The client against a real HTTP server on 127.0.0.1.
@Suite(.serialized)
struct OpenAIClientTests {
    let client = OpenAICompatibleClient(session: URLSession(configuration: .ephemeral))

    @Test func listsModelsAndSendsTheKey() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json(#"{"object":"list","data":[{"id":"gpt-5.4-mini"},{"id":"gpt-5.4"}]}"#))

        let models = try await client.listModels(kind: .openai, baseURL: server.baseURL + "/", key: " sk-test ")

        #expect(models == ["gpt-5.4-mini", "gpt-5.4"])
        #expect(server.requests.map(\.path) == ["/v1/models"])
        #expect(server.requests.first?.headers["authorization"] == "Bearer sk-test")
    }

    @Test func aServerWithoutAKeyGetsNoAuthorization() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json(#"{"data":[{"id":"llama3.2"}]}"#))

        _ = try await client.listModels(kind: .openai, baseURL: server.baseURL, key: "")

        #expect(server.requests.first?.headers["authorization"] == nil)
    }

    @Test func anthropicListsModelsWithItsOwnKeyHeaders() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models?limit=1000", .json(#"{"data":[{"id":"claude-haiku-5-5"}]}"#))

        let models = try await client.listModels(kind: .anthropic, baseURL: server.baseURL, key: " sk-ant-test ")

        #expect(models == ["claude-haiku-5-5"])
        #expect(server.requests.map(\.path) == ["/v1/models?limit=1000"])
        let headers = try #require(server.requests.first).headers
        #expect(headers["x-api-key"] == "sk-ant-test")
        #expect(headers["anthropic-version"] == "2023-06-01")
        #expect(headers["authorization"] == nil)
    }

    @Test func anthropicChatStillSendsTheKeyAsBearer() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/chat/completions", .json(#"{"choices":[{"message":{"content":"Done."}}]}"#))
        let provider = AIProvider(kind: .anthropic, label: "Anthropic", baseURL: server.baseURL)

        _ = try await client.complete(provider: provider, key: "sk-ant-test", model: "m", instructions: "i", text: "t")

        let headers = try #require(server.requests.first).headers
        #expect(headers["authorization"] == "Bearer sk-ant-test")
        #expect(headers["x-api-key"] == nil)
    }

    @Test(arguments: [
        (AIProviderKind.gemini, ["gemini-4-neon", "gemini-4-carbon"]),
        (.openai, ["models/gemini-4-neon", "gemini-4-carbon"]),
    ])
    func onlyGeminiModelIdsLoseTheirModelsPrefix(kind: AIProviderKind, expected: [String]) async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json(#"{"data":[{"id":"models/gemini-4-neon"},{"id":"gemini-4-carbon"}]}"#))

        let models = try await client.listModels(kind: kind, baseURL: server.baseURL, key: "AIzaTest")

        #expect(models == expected)
        #expect(server.requests.first?.headers["authorization"] == "Bearer AIzaTest")
    }

    @Test(arguments: [
        (401, ModelListError.Failure.keyRejected),
        (403, .keyRejected),
        (404, .notCompatible),
        (500, .other),
    ])
    func classifiesModelListFailures(status: Int, failure: ModelListError.Failure) async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json("{}", status: status))

        await #expect(throws: ModelListError(failure, "HTTP \(status)")) {
            try await client.listModels(kind: .openai, baseURL: server.baseURL, key: nil)
        }
    }

    static let geminiBadKey =
        #"{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","status":"INVALID_ARGUMENT"}}"#

    @Test(arguments: [
        (AIProviderKind.gemini, geminiBadKey, ModelListError.Failure.keyRejected),
        (.gemini, #"{"error":{"code":400,"message":"Bad request","status":"INVALID_ARGUMENT"}}"#, .other),
        (.openai, geminiBadKey, .other),
    ])
    func onlyGeminisBadKey400IsAKeyRejection(kind: AIProviderKind, body: String, failure: ModelListError.Failure) async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json(body, status: 400))

        await #expect(throws: ModelListError(failure, "HTTP 400")) {
            try await client.listModels(kind: kind, baseURL: server.baseURL, key: "AIzaBad")
        }
    }

    @Test func aResponseWithoutAModelListIsNotCompatible() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json(#"{"hello":"world"}"#))

        do {
            _ = try await client.listModels(kind: .openai, baseURL: server.baseURL, key: nil)
            Issue.record("Expected a failure")
        } catch {
            #expect(error.failure == .notCompatible)
        }
    }

    @Test func aClosedPortIsUnreachable() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        let address = server.baseURL
        server.stop()
        try await Task.sleep(for: .milliseconds(100))

        do {
            _ = try await client.listModels(kind: .openai, baseURL: address, key: nil)
            Issue.record("Expected a failure")
        } catch {
            #expect(error.failure == .unreachable)
            #expect(error.summary(kind: .ollama, baseURL: address).hasPrefix("Can't reach 127.0.0.1:"))
        }
    }

    @Test func completesWithTheInstructionsAsTheSystemMessage() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/chat/completions", .json(#"{"choices":[{"message":{"role":"assistant","content":"  Clean text.\n"}}]}"#))
        let provider = AIProvider(kind: .openrouter, label: "OpenRouter", baseURL: server.baseURL)

        let text = try await client.complete(
            provider: provider, key: "sk-or", model: "m1", instructions: "Clean it.", text: "um so clean text"
        )

        #expect(text == "Clean text.")
        let request = try #require(server.requests.first)
        #expect(request.method == "POST")
        #expect(request.headers["authorization"] == "Bearer sk-or")
        #expect(request.headers["x-title"] == "YapStack")
        let body = try JSONSerialization.jsonObject(with: request.body) as! [String: Any]
        #expect(body["model"] as? String == "m1")
        let messages = body["messages"] as! [[String: String]]
        #expect(messages == [
            ["role": "system", "content": "Clean it."],
            ["role": "user", "content": "um so clean text"],
        ])
    }

    @Test(arguments: [
        (401, AIRequestFailure.keyRejected),
        (404, .modelNotFound),
        (429, .server(status: 429)),
    ])
    func classifiesCompletionFailures(status: Int, failure: AIRequestFailure) async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/chat/completions", .json("{}", status: status))
        let provider = AIProvider(kind: .openai, label: "OpenAI", baseURL: server.baseURL)

        await #expect(throws: failure) {
            try await client.complete(provider: provider, key: "k", model: "m", instructions: "i", text: "t")
        }
    }

    /// Gemini answers a revoked key with 400, as it does when listing models.
    @Test func aRevokedGeminiKeyIsRejectedNotAServerError() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/chat/completions", .json(
            #"[{"error":{"code":400,"message":"API key expired. Please renew the API key.","status":"INVALID_ARGUMENT"}}]"#, status: 400
        ))
        let provider = AIProvider(kind: .gemini, label: "Gemini", baseURL: server.baseURL)

        await #expect(throws: AIRequestFailure.keyRejected) {
            try await client.complete(provider: provider, key: "k", model: "m", instructions: "i", text: "t")
        }
    }

    @Test func aServerErrorCarriesTheServersExplanation() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/chat/completions", .json(#"{"error":{"message":"Context length exceeded","type":"invalid_request_error"}}"#, status: 400))
        let provider = AIProvider(kind: .openai, label: "OpenAI", baseURL: server.baseURL)

        await #expect(throws: AIRequestFailure.server(status: 400, message: "Context length exceeded")) {
            try await client.complete(provider: provider, key: "k", model: "m", instructions: "i", text: "t")
        }
        #expect(AIRequestFailure.server(status: 400, message: "Context length exceeded").message
            == "The AI server returned an error (400): Context length exceeded")
    }

    @Test func anEmptyAnswerIsAFailure() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/chat/completions", .json(#"{"choices":[{"message":{"content":"   "}}]}"#))
        let provider = AIProvider(kind: .openai, label: "OpenAI", baseURL: server.baseURL)

        await #expect(throws: AIRequestFailure.emptyResponse) {
            try await client.complete(provider: provider, key: nil, model: "m", instructions: "i", text: "t")
        }
    }
}
