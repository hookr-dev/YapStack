import Foundation
import Testing
@testable import YapCore

/// "Surface AI errors, never auto-route": a failure keeps the text, says why, and never sends
/// anything to another provider.
@Suite(.serialized)
struct TextRewriterTests {
    static let completion = #"{"choices":[{"message":{"content":"Rewritten by B."}}]}"#

    static func slot(_ prompt: String, _ model: SlotModelChoice) -> DictationSlot {
        var slot = DictationSlot.defaults[0]
        slot.prompt = prompt
        slot.model = model
        return slot
    }

    /// Provider A answers every completion with `status`; provider B would answer fine.
    struct TwoProviders {
        let a: StubHTTPServer
        let b: StubHTTPServer
        let config: AIConfig
        let rewriter: TextRewriter

        init(aStatus: Int, defaultOnB: Bool = true) async throws {
            a = try StubHTTPServer()
            b = try StubHTTPServer()
            try await a.start()
            try await b.start()
            a.route("/v1/chat/completions", .json(#"{"error":"nope"}"#, status: aStatus))
            b.route("/v1/chat/completions", .json(TextRewriterTests.completion))
            b.route("/v1/models", .json(#"{"data":[{"id":"b-model"}]}"#))
            let providerA = AIProvider(id: "a", kind: .custom, label: "Server A", baseURL: a.baseURL)
            let providerB = AIProvider(id: "b", kind: .custom, label: "Server B", baseURL: b.baseURL)
            config = AIConfig(
                providers: [providerA, providerB],
                // B is the main default, so a fall-through would land there.
                defaultModel: defaultOnB ? ModelRef(kind: .custom, label: "Server B", model: "b-model") : nil,
                usageDefaults: UsageDefaults(dictation: .model(ModelRef(kind: .custom, label: "Server A", model: "a-model")))
            )
            rewriter = TextRewriter(
                keys: InMemoryKeyStore(["a": "key-a", "b": "key-b"]),
                client: OpenAICompatibleClient(session: URLSession(configuration: .ephemeral)),
                onDevice: { _, _ throws(AIRequestFailure) in throw .other("on-device must not be called") }
            )
        }

        func stop() {
            a.stop()
            b.stop()
        }
    }

    @Test(arguments: [401, 404, 500, 503])
    func providerBGetsNoRequestWhenProviderAFails(status: Int) async throws {
        let servers = try await TwoProviders(aStatus: status)
        defer { servers.stop() }

        for choice: SlotModelChoice in [.inherit, .model(ModelRef(kind: .custom, label: "Server A", model: "a-model"))] {
            let outcome = await servers.rewriter.rewrite(
                "um the polished text", with: Self.slot("Clean it.", choice), config: servers.config
            )
            guard case let .failed(failure) = outcome else {
                Issue.record("Expected a failure, got \(outcome)")
                continue
            }
            #expect(failure.provider?.id == "a")
            #expect(failure.message.hasPrefix("Server A: "))
        }

        #expect(servers.a.requests.count == 2)
        #expect(servers.b.requests.isEmpty)
    }

    @Test func providerBGetsNoRequestWhenProviderAIsUnreachable() async throws {
        let servers = try await TwoProviders(aStatus: 200)
        defer { servers.stop() }
        servers.a.stop()
        try await Task.sleep(for: .milliseconds(100))

        let outcome = await servers.rewriter.rewrite("text", with: Self.slot("Clean it.", .inherit), config: servers.config)

        #expect(outcome == .failed(RewriteFailure(
            message: "Server A: Couldn't reach the AI server.", provider: servers.config.providers[0]
        )))
        #expect(servers.b.requests.isEmpty)
    }

    @Test func anUnavailableChoiceSendsNothingAnywhere() async throws {
        let servers = try await TwoProviders(aStatus: 200)
        defer { servers.stop() }
        var config = servers.config
        config.providers[0].enabled = false

        let outcome = await servers.rewriter.rewrite("text", with: Self.slot("Clean it.", .inherit), config: config)

        guard case let .failed(failure) = outcome else { Issue.record("Expected a failure"); return }
        #expect(failure.provider == nil)
        #expect(failure.message.contains("Server A is turned off"))
        #expect(servers.a.requests.isEmpty)
        #expect(servers.b.requests.isEmpty)
    }

    @Test func offOrNoInstructionsSendsNothing() async throws {
        let servers = try await TwoProviders(aStatus: 200)
        defer { servers.stop() }

        #expect(await servers.rewriter.rewrite("t", with: Self.slot("Clean it.", .off), config: servers.config) == .skipped)
        #expect(await servers.rewriter.rewrite("t", with: Self.slot("  \n", .inherit), config: servers.config) == .skipped)
        #expect(servers.a.requests.isEmpty)
        #expect(servers.b.requests.isEmpty)
    }

    @Test func aWorkingChoiceRewritesThroughItsOwnProvider() async throws {
        let servers = try await TwoProviders(aStatus: 200)
        defer { servers.stop() }
        let choice = SlotModelChoice.model(ModelRef(kind: .custom, label: "Server B", model: "b-model"))

        let outcome = await servers.rewriter.rewrite("text", with: Self.slot("Clean it.", choice), config: servers.config)

        #expect(outcome == .rewritten("Rewritten by B.", provider: servers.config.providers[1], model: "b-model"))
        #expect(servers.b.requests.first?.headers["authorization"] == "Bearer key-b")
        #expect(servers.a.requests.isEmpty)
    }
}
