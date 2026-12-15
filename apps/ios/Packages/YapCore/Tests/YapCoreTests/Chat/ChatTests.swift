import Foundation
import Testing
@testable import YapCore

/// A chat's storage in memory, recording every write and the budget each context read asked for.
final class MemoryChatStorage: ChatStorage, @unchecked Sendable {
    private let lock = NSLock()
    private var rows: [NewChatMessage] = []
    private var models: [String: ModelRef] = [:]
    private var budgets: [Int] = []
    var context = ChatSessionContext(
        title: "Planning", transcript: "[seg:s1 0:03] (You) We ship on Friday.", notes: "- Book the room",
        citations: ["s1": 3]
    )
    var failInserts = false

    var written: [NewChatMessage] { lock.withLock { rows } }
    var contextBudgets: [Int] { lock.withLock { budgets } }

    func chatMessages(contextKey: String) throws -> [StoredChatMessage] {
        lock.withLock {
            rows.filter { $0.contextKey == contextKey }.map {
                StoredChatMessage(id: $0.id, role: $0.role, content: $0.content, action: $0.action, sendID: $0.sendID, sequence: $0.sequence)
            }
        }
    }

    func insertChatMessage(_ message: NewChatMessage) throws {
        if failInserts { throw CocoaError(.fileWriteNoPermission) }
        lock.withLock { rows.append(message) }
    }

    func clearChat(contextKey: String) throws {
        lock.withLock { rows.removeAll { $0.contextKey == contextKey } }
    }

    func chatModel(contextKey: String) throws -> ModelRef? {
        lock.withLock { models[contextKey] }
    }

    func setChatModel(_ ref: ModelRef?, contextKey: String) throws {
        lock.withLock { models[contextKey] = ref }
    }

    func chatContext(sessionID: String, budget: Int) throws -> ChatSessionContext {
        lock.withLock { budgets.append(budget) }
        return context
    }
}

@Suite struct ChatPromptTests {
    @Test func theSystemPromptCarriesTheDesktopSectionsWithoutTools() {
        let prompt = ChatPrompt.system(ChatSessionContext(
            title: "Planning", isPinned: true, transcript: "[seg:s1 0:03] (You) We ship on Friday.", notes: "- Book the room"
        ))
        #expect(prompt.hasPrefix(ChatPrompt.directive))
        #expect(prompt.contains("[[seg:ID]]"))
        #expect(prompt.contains("`(You)` — the human running this app."))
        #expect(prompt.contains("**Content scale:** ~7 words across 1 segments. This is a very short session"))
        #expect(prompt.contains("## Session Transcript\n[seg:s1 0:03] (You) We ship on Friday.\n\n"))
        #expect(prompt.contains("## Notes\n- Book the room\n\n"))
        #expect(prompt.hasSuffix("Session metadata:\n- Current title: \"Planning\"\n- Pinned: yes\n- Has existing notes: yes\n"))
        #expect(!prompt.contains("save_to_notes"))
        #expect(!prompt.contains("stops at"))
    }

    @Test func aNoteOnlySessionHasNoTranscriptRules() {
        let prompt = ChatPrompt.system(ChatSessionContext(title: "", transcript: "", notes: "Idea"))
        #expect(!prompt.contains("[[seg:ID]]"))
        #expect(!prompt.contains("## Session Transcript"))
        #expect(prompt.contains("- Current title: \"Untitled\""))
    }

    @Test func aCutTranscriptSaysWhereItStops() {
        let prompt = ChatPrompt.system(ChatSessionContext(
            title: "Long", transcript: "[seg:s1 0:03] (You) Hi.", notes: "", segmentsLeftOut: 40, transcriptCutAt: 3_725
        ))
        #expect(prompt.contains("(The transcript above stops at 1:02:05."))
    }

    @Test func aTranscriptCutInsideItsOnlySegmentStillSaysWhereItStops() {
        let context = ChatSessionContext(
            title: "Long", transcript: "[seg:s1 0:00] (You) We went over the plan.", notes: "", segmentsLeftOut: 0, transcriptCutAt: 368
        )
        #expect(context.isCut)
        #expect(ChatPrompt.system(context).contains("(The transcript above stops at 6:08."))
    }

    @Test func aTranscriptLeftOutEntirelyIsNamedInThePrompt() {
        let context = ChatSessionContext(title: "Long", transcript: "", notes: "Long notes", segmentsLeftOut: 1, transcriptCutAt: 0)
        let prompt = ChatPrompt.system(context)
        #expect(!prompt.contains("stops at"))
        #expect(prompt.contains("(The recording's transcript was left out to fit;"))
    }

    @Test func contentScaleMatchesTheDesktopRatios() {
        let words = { (n: Int) in Array(repeating: "word", count: n).joined(separator: " ") }
        #expect(ChatPrompt.contentScaleGuidance(words(400)).contains("at most 160 words"))
        #expect(ChatPrompt.contentScaleGuidance(words(1_000)).contains("at most 300 words"))
        #expect(ChatPrompt.contentScaleGuidance(words(5_000)).contains("at most 1000 words"))
    }

    @Test func theOnDevicePromptKeepsTheNewestEarlierTurnsWithinItsBudget() {
        let turns = [ChatTurn(.user, "first"), ChatTurn(.assistant, String(repeating: "x", count: 50)), ChatTurn(.user, "second?")]
        #expect(ChatPrompt.onDevicePrompt([ChatTurn(.user, "only")]) == "only")
        let tight = ChatPrompt.onDevicePrompt(turns, budget: 70)
        #expect(tight == "Earlier in this chat:\n\nAssistant: \(String(repeating: "x", count: 50))\n\nNow answer this:\nsecond?")
        #expect(ChatPrompt.onDevicePrompt(turns, budget: 10) == "second?")
    }
}

@Suite struct ChatHistoryTests {
    @Test func rowsFoldIntoExchangesAsTheDesktopRendersThem() {
        let rows = [
            StoredChatMessage(id: "u1", role: .user, content: "Summarize", action: "summarize", sendID: "s1", sequence: 0),
            StoredChatMessage(id: "a1", role: .assistant, content: "", sendID: "s1", sequence: 1),
            StoredChatMessage(id: "t1", role: .tool, content: "Notes saved", sendID: "s1", sequence: 2),
            StoredChatMessage(id: "a2", role: .assistant, content: "[tool:save_to_notes] saved\nDone.", sendID: "s1", sequence: 3),
            StoredChatMessage(id: "legacy", role: .user, content: "Old question", sendID: nil, sequence: 0),
            StoredChatMessage(id: "u3", role: .user, content: "Unanswered", sendID: "s3", sequence: 0),
        ]
        #expect(ChatExchange.fold(rows) == [
            ChatExchange(id: "s1", question: "Summarize", answer: "Done."),
            ChatExchange(id: "legacy", question: "Old question", answer: nil),
            ChatExchange(id: "s3", question: "Unanswered", answer: nil),
        ])
        #expect(ChatTurn.replay(ChatExchange.fold(rows)) == [
            ChatTurn(.user, "Summarize"), ChatTurn(.assistant, "Done."),
            ChatTurn(.user, "Old question"), ChatTurn(.user, "Unanswered"),
        ])
    }

}

@Suite(.serialized)
struct ChatStreamingTests {
    static func delta(_ text: String) -> String {
        let data = try! JSONSerialization.data(withJSONObject: ["choices": [["delta": ["content": text]]]])
        return String(decoding: data, as: UTF8.self)
    }

    static let client = OpenAICompatibleClient(session: URLSession(configuration: .ephemeral))

    @Test func chunksParse() {
        #expect(OpenAICompatibleClient.parseChunk(Self.delta("Hi")) == .text("Hi"))
        #expect(OpenAICompatibleClient.parseChunk(#"{"choices":[{"delta":{"role":"assistant"}}]}"#) == .nothing)
        #expect(OpenAICompatibleClient.parseChunk(#"{"error":{"message":"Rate limited"}}"#) == .error("Rate limited"))
        #expect(OpenAICompatibleClient.parseChunk(": keep-alive") == .nothing)
    }

    @Test func theAnswerArrivesBeforeTheStreamEnds() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.holdsAfterFirstEvent = true
        server.route("/v1/chat/completions", .eventStream([Self.delta("We ship"), Self.delta(" on Friday."), "[DONE]"]))
        let provider = AIProvider(kind: .custom, label: "Server", baseURL: server.baseURL)

        var iterator = Self.client.streamChat(
            provider: provider, key: "sk-test", model: "m", system: "System.", turns: [ChatTurn(.user, "When?")]
        ).makeAsyncIterator()
        // The server holds everything after its first event, so this text can only have streamed in.
        #expect(try await iterator.next() == "We ship")
        server.release()
        var rest = ""
        while let delta = try await iterator.next() { rest += delta }
        #expect(rest == " on Friday.")

        let request = try #require(server.requests.first)
        #expect(request.headers["authorization"] == "Bearer sk-test")
        let body = try #require(JSONSerialization.jsonObject(with: request.body) as? [String: Any])
        #expect(body["stream"] as? Bool == true)
        let messages = try #require(body["messages"] as? [[String: String]])
        #expect(messages == [["role": "system", "content": "System."], ["role": "user", "content": "When?"]])
    }

    @Test func aRevokedGeminiKeyIsRejectedWhileStreaming() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/chat/completions", .json(
            #"[{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","status":"INVALID_ARGUMENT"}}]"#,
            status: 400
        ))
        let provider = AIProvider(kind: .gemini, label: "Gemini", baseURL: server.baseURL)
        do {
            for try await _ in Self.client.streamChat(provider: provider, key: "k", model: "m", system: "", turns: []) {}
            Issue.record("Expected a failure")
        } catch let failure as AIRequestFailure {
            #expect(failure == .keyRejected)
        }
    }

    @Test(arguments: [(401, AIRequestFailure.keyRejected), (404, .modelNotFound), (500, .server(status: 500, message: "no"))])
    func failuresAreClassified(status: Int, expected: AIRequestFailure) async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/chat/completions", .json(#"{"error":"no"}"#, status: status))
        let provider = AIProvider(kind: .custom, label: "Server", baseURL: server.baseURL)
        do {
            for try await _ in Self.client.streamChat(provider: provider, key: nil, model: "m", system: "", turns: []) {}
            Issue.record("Expected a failure")
        } catch let failure as AIRequestFailure {
            #expect(failure == expected)
        }
    }

    @Test func aStreamWithNoTextIsAnEmptyResponse() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/chat/completions", .eventStream(["[DONE]"]))
        let provider = AIProvider(kind: .custom, label: "Server", baseURL: server.baseURL)
        await #expect(throws: AIRequestFailure.emptyResponse) {
            for try await _ in Self.client.streamChat(provider: provider, key: nil, model: "m", system: "", turns: []) {}
        }
    }
}

/// "Surface AI errors, never auto-route": a failed answer says why, offers Retry, and never sends
/// anything to another provider.
@Suite(.serialized) @MainActor
struct ChatConversationTests {
    struct TwoProviders {
        let a: StubHTTPServer
        let b: StubHTTPServer
        var config: AIConfig
        let responder: ChatResponder

        init(aStatus: Int?) async throws {
            a = try StubHTTPServer()
            b = try StubHTTPServer()
            try await a.start()
            try await b.start()
            if let aStatus {
                a.route("/v1/chat/completions", .json(#"{"error":"nope"}"#, status: aStatus))
            } else {
                a.route("/v1/chat/completions", .eventStream([ChatStreamingTests.delta("From A."), "[DONE]"]))
            }
            b.route("/v1/chat/completions", .eventStream([ChatStreamingTests.delta("From B."), "[DONE]"]))
            config = AIConfig(
                providers: [
                    AIProvider(id: "a", kind: .custom, label: "Server A", baseURL: a.baseURL),
                    AIProvider(id: "b", kind: .custom, label: "Server B", baseURL: b.baseURL),
                ],
                // A is the default; B is right there, so a fall-through would land on it.
                defaultModel: ModelRef(kind: .custom, label: "Server A", model: "a-model"),
                usageDefaults: UsageDefaults(actions: .model(ModelRef(kind: .custom, label: "Server B", model: "b-model")))
            )
            responder = ChatResponder(
                keys: InMemoryKeyStore(["a": "key-a", "b": "key-b"]),
                client: OpenAICompatibleClient(session: URLSession(configuration: .ephemeral)),
                onDevice: { _, _ in AsyncThrowingStream { $0.finish(throwing: AIRequestFailure.other("on-device must not be called")) } }
            )
        }

        @MainActor func conversation(_ storage: MemoryChatStorage) -> ChatConversation {
            let config = self.config
            return ChatConversation(sessionID: "session-1", storage: storage, responder: responder) { config }
        }

        func stop() {
            a.stop()
            b.stop()
        }
    }

    @Test func anAnswerStreamsInAndBothRowsAreSaved() async throws {
        let servers = try await TwoProviders(aStatus: nil)
        defer { servers.stop() }
        let storage = MemoryChatStorage()
        let chat = servers.conversation(storage)

        #expect(chat.send("When do we ship?"))
        await chat.settle()

        #expect(chat.failure == nil)
        #expect(chat.exchanges.map(\.answer) == ["From A."])
        #expect(storage.written.map(\.role) == [.user, .assistant])
        #expect(Set(storage.written.map(\.sendID)).count == 1)
        #expect(storage.contextBudgets == [ChatContextBudget.desktop])
        #expect(servers.b.requests.isEmpty)
        let body = try #require(JSONSerialization.jsonObject(with: servers.a.requests[0].body) as? [String: Any])
        #expect(body["model"] as? String == "a-model")
        let system = try #require((body["messages"] as? [[String: String]])?.first?["content"])
        #expect(system.contains("## Session Transcript\n[seg:s1 0:03] (You) We ship on Friday."))
    }

    @Test(arguments: [401, 404, 500, 503])
    func providerBGetsNoRequestWhenProviderAFails(status: Int) async throws {
        let servers = try await TwoProviders(aStatus: status)
        defer { servers.stop() }
        let storage = MemoryChatStorage()
        let chat = servers.conversation(storage)

        chat.send("When do we ship?")
        await chat.settle()
        chat.setOverride(ModelRef(kind: .custom, label: "Server A", model: "a-model"))
        chat.send("Still there?")
        await chat.settle()

        let failure = try #require(chat.failure)
        #expect(failure.provider?.id == "a")
        #expect(failure.message.hasPrefix("Server A: "))
        #expect(servers.a.requests.count == 2)
        #expect(servers.b.requests.isEmpty)
        // The questions are kept; no answer row is written for a failure.
        #expect(storage.written.map(\.role) == [.user, .user])
        #expect(chat.exchanges.allSatisfy { $0.answer == nil })
    }

    @Test func providerBGetsNoRequestWhenProviderAIsUnreachable() async throws {
        let servers = try await TwoProviders(aStatus: nil)
        defer { servers.stop() }
        servers.a.stop()
        try await Task.sleep(for: .milliseconds(100))
        let chat = servers.conversation(MemoryChatStorage())

        chat.send("Hello?")
        await chat.settle()

        #expect(chat.failure?.message == "Server A: Couldn't reach the AI server.")
        #expect(servers.b.requests.isEmpty)
    }

    @Test func retryAsksAgainAndSavesTheAnswerUnderTheSameSend() async throws {
        let servers = try await TwoProviders(aStatus: 500)
        defer { servers.stop() }
        let storage = MemoryChatStorage()
        let chat = servers.conversation(storage)
        chat.send("When do we ship?")
        await chat.settle()
        let sendID = try #require(chat.failure?.sendID)

        servers.a.route("/v1/chat/completions", .eventStream([ChatStreamingTests.delta("Friday."), "[DONE]"]))
        chat.retry(sendID)
        await chat.settle()

        #expect(chat.failure == nil)
        #expect(chat.exchanges == [ChatExchange(id: sendID, question: "When do we ship?", answer: "Friday.")])
        #expect(storage.written.map(\.role) == [.user, .assistant])
        #expect(storage.written.map(\.sendID) == [sendID, sendID])
        #expect(storage.written.map(\.sequence) == [0, 1])
        #expect(servers.b.requests.isEmpty)
    }

    @Test func anUnavailableChoiceSendsNothingAnywhere() async throws {
        var servers = try await TwoProviders(aStatus: nil)
        defer { servers.stop() }
        servers.config.providers[0].enabled = false
        let chat = servers.conversation(MemoryChatStorage())

        chat.send("Hello?")
        await chat.settle()

        #expect(chat.failure?.provider == nil)
        #expect(chat.failure?.message == ModelResolver.providerOffMessage(ModelRef(kind: .custom, label: "Server A", model: "a-model")))
        #expect(servers.a.requests.isEmpty)
        #expect(servers.b.requests.isEmpty)
    }

    @Test func theChatsOwnModelIsUsedAndRemembered() async throws {
        let servers = try await TwoProviders(aStatus: nil)
        defer { servers.stop() }
        let storage = MemoryChatStorage()
        let chat = servers.conversation(storage)
        let refB = ModelRef(kind: .custom, label: "Server B", model: "b-model")

        chat.setOverride(refB)
        chat.send("Hi")
        await chat.settle()
        #expect(chat.exchanges.last?.answer == "From B.")
        #expect(servers.a.requests.isEmpty)

        let reopened = servers.conversation(storage)
        reopened.load()
        #expect(reopened.override == refB)
        #expect(reopened.exchanges.map(\.answer) == ["From B."])
    }

    @Test func aQuestionThatCannotBeSavedIsNotSent() async throws {
        let servers = try await TwoProviders(aStatus: nil)
        defer { servers.stop() }
        let storage = MemoryChatStorage()
        storage.failInserts = true
        let chat = servers.conversation(storage)

        #expect(!chat.send("Hello?"))
        #expect(chat.storageProblem != nil)
        #expect(chat.exchanges.isEmpty)
        #expect(servers.a.requests.isEmpty)
    }

    @Test func stoppingKeepsWhatArrived() async throws {
        let servers = try await TwoProviders(aStatus: nil)
        defer { servers.stop() }
        servers.a.holdsAfterFirstEvent = true
        servers.a.route("/v1/chat/completions", .eventStream([ChatStreamingTests.delta("Partial"), ChatStreamingTests.delta(" rest"), "[DONE]"]))
        let storage = MemoryChatStorage()
        let chat = servers.conversation(storage)

        chat.send("Go")
        while chat.streaming?.text.isEmpty ?? true { await Task.yield() }
        chat.stop()
        await chat.settle()
        servers.a.release()

        #expect(chat.failure == nil)
        #expect(chat.exchanges.last?.answer == "Partial")
        #expect(storage.written.last?.content == "Partial")
    }

    @Test func onDeviceAnswersGetTheSmallBudget() async throws {
        let storage = MemoryChatStorage()
        let config = AIConfig(
            providers: [AIProvider(id: "d", kind: .foundationModels, label: "Apple Intelligence", baseURL: "")],
            defaultModel: ModelRef(kind: .foundationModels, label: "Apple Intelligence", model: OnDeviceModel.modelID)
        )
        let responder = ChatResponder(keys: InMemoryKeyStore([:]), onDevice: { _, prompt in
            AsyncThrowingStream { $0.yield("Seen: \(prompt)"); $0.finish() }
        })
        let chat = ChatConversation(sessionID: "s", storage: storage, responder: responder) { config }

        chat.send("Hi")
        await chat.settle()

        #expect(storage.contextBudgets == [ChatContextBudget.onDevice])
        #expect(chat.exchanges.last?.answer == "Seen: Hi")
    }
}

@Suite struct ChatCitationTests {
    @Test func citationsReadAsTimes() {
        let citations = ["abc": 75.0, "late": 3_725]
        #expect(ChatCitations.display("Ship it [[seg:abc]].", citations: citations, streaming: false) == "Ship it `1:15`.")
        #expect(ChatCitations.display("See [[seg:late]]", citations: citations, streaming: false) == "See `1:02:05`")
        #expect(ChatCitations.display("Gone [[seg:nope]].", citations: citations, streaming: false) == "Gone .")
    }

    @Test func aCitationStillBeingWrittenIsHeldBack() {
        #expect(ChatCitations.display("Ship it [[seg:ab", citations: [:], streaming: true) == "Ship it ")
        #expect(ChatCitations.display("Ship it [", citations: [:], streaming: true) == "Ship it ")
        #expect(ChatCitations.display("Ship it [[seg:ab", citations: [:], streaming: false) == "Ship it [[seg:ab")
    }
}
