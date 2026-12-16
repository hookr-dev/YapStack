import Foundation
import Observation

/// Where a chat keeps its messages and its own model choice: the library's `chat_messages` and
/// `chat_context_settings` rows (`LibraryStore`), or memory in tests.
public protocol ChatStorage: Sendable {
    func chatMessages(contextKey: String) throws -> [StoredChatMessage]
    func insertChatMessage(_ message: NewChatMessage) throws
    func clearChat(contextKey: String) throws
    func chatModel(contextKey: String) throws -> ModelRef?
    func setChatModel(_ ref: ModelRef?, contextKey: String) throws
    /// The session's context within `budget` characters.
    func chatContext(sessionID: String, budget: Int) throws -> ChatSessionContext
}

/// Why an answer didn't come. Shown with Retry; nothing else is tried.
public struct ChatFailure: Equatable, Sendable {
    /// The send it belongs to.
    public var sendID: String
    public var message: String
    /// The provider the request went to, or nil when nothing was sent.
    public var provider: AIProvider?
}

/// One chat over one session: its exchanges, the answer streaming in, and the failure of the last
/// send. A question is saved before its request goes out and an answer once it has arrived, in the
/// desktop's rows, so the conversation reads the same there after sync.
@Observable @MainActor
public final class ChatConversation {
    public let sessionID: String
    public var contextKey: String { ChatContextKey.session(sessionID) }

    public private(set) var exchanges: [ChatExchange] = []
    /// The send whose answer is arriving, and the text so far.
    public private(set) var streaming: (sendID: String, text: String)?
    public private(set) var failure: ChatFailure?
    /// The chat's own model; nil follows the default model.
    public private(set) var override: ModelRef?
    /// Reading or saving the conversation failed.
    public private(set) var storageProblem: String?
    /// What the last request read, for the "reads the first …" note and citations.
    public private(set) var lastContext: ChatSessionContext?

    @ObservationIgnored private let storage: any ChatStorage
    @ObservationIgnored private let responder: ChatResponder
    @ObservationIgnored private let config: @MainActor () -> AIConfig
    @ObservationIgnored private var task: Task<Void, Never>?

    public init(
        sessionID: String,
        storage: any ChatStorage,
        responder: ChatResponder,
        config: @escaping @MainActor () -> AIConfig
    ) {
        self.sessionID = sessionID
        self.storage = storage
        self.responder = responder
        self.config = config
    }

    public var isStreaming: Bool { streaming != nil }

    /// What the chat's choice resolves to now.
    public var resolution: ModelResolution {
        ChatResponder.resolve(config(), override: override)
    }

    public func load() {
        do {
            exchanges = ChatExchange.fold(try storage.chatMessages(contextKey: contextKey))
            override = try storage.chatModel(contextKey: contextKey)
            storageProblem = nil
        } catch {
            storageProblem = "Couldn't read this chat: \(error.localizedDescription)"
        }
    }

    /// Saves the question, then asks. False when the question couldn't be saved, so the caller
    /// keeps the draft.
    @discardableResult
    public func send(_ text: String) -> Bool {
        let question = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !question.isEmpty, !isStreaming else { return false }
        let sendID = UUID().uuidString.lowercased()
        do {
            try storage.insertChatMessage(.question(question, sessionID: sessionID, sendID: sendID))
        } catch {
            storageProblem = "Couldn't save your message: \(error.localizedDescription)"
            return false
        }
        storageProblem = nil
        exchanges.append(ChatExchange(id: sendID, question: question, answer: nil))
        ask(sendID)
        return true
    }

    /// Asks again for an unanswered question, on the model the chat resolves to now.
    public func retry(_ sendID: String) {
        guard !isStreaming, exchanges.contains(where: { $0.id == sendID && $0.answer == nil }) else { return }
        ask(sendID)
    }

    /// Stops the answer. What arrived so far is kept as the answer.
    public func stop() {
        task?.cancel()
    }

    public func clear() {
        guard !isStreaming else { return }
        do {
            try storage.clearChat(contextKey: contextKey)
            exchanges = []
            failure = nil
        } catch {
            storageProblem = "Couldn't clear this chat: \(error.localizedDescription)"
        }
    }

    public func setOverride(_ ref: ModelRef?) {
        do {
            try storage.setChatModel(ref, contextKey: contextKey)
            override = ref
        } catch {
            storageProblem = "Couldn't save the model choice: \(error.localizedDescription)"
        }
    }

    /// Waits for the answer in flight, for tests.
    public func settle() async {
        await task?.value
    }

    private func ask(_ sendID: String) {
        failure = nil
        guard let index = exchanges.firstIndex(where: { $0.id == sendID }) else { return }
        let resolution = self.resolution
        guard case let .ready(_, provider, model) = resolution else {
            if case let .unavailable(unavailable) = resolution {
                failure = ChatFailure(sendID: sendID, message: unavailable.message, provider: nil)
            }
            return
        }
        let turns = ChatTurn.replay(Array(exchanges[...index]))
        streaming = (sendID, "")
        let storage = self.storage
        let sessionID = self.sessionID
        task = Task { [weak self] in
            let context: ChatSessionContext
            do {
                context = try await Task.detached {
                    try storage.chatContext(sessionID: sessionID, budget: ChatContextBudget.chars(for: provider))
                }.value
            } catch {
                self?.finish(sendID, failure: "Couldn't read this session: \(error.localizedDescription)", provider: nil)
                return
            }
            self?.lastContext = context
            guard let stream = self?.responder.stream(
                provider: provider, model: model, system: ChatPrompt.system(context), turns: turns
            ) else { return }
            do {
                for try await delta in stream {
                    self?.streaming?.text += delta
                }
                self?.finish(sendID, failure: nil, provider: provider)
            } catch let failure as AIRequestFailure where !Task.isCancelled {
                self?.finish(sendID, failure: "\(provider.label): \(failure.message)", provider: provider)
            } catch {
                if Task.isCancelled {
                    self?.finish(sendID, failure: nil, provider: provider)
                } else {
                    self?.finish(sendID, failure: "\(provider.label): \(error.localizedDescription)", provider: provider)
                }
            }
        }
    }

    private func finish(_ sendID: String, failure message: String?, provider: AIProvider?) {
        let text = (streaming?.sendID == sendID ? streaming?.text : nil)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        streaming = nil
        task = nil
        if let message {
            failure = ChatFailure(sendID: sendID, message: message, provider: provider)
            return
        }
        // Stopped before any text: the question stays unanswered, with Retry.
        guard !text.isEmpty, let index = exchanges.firstIndex(where: { $0.id == sendID }) else { return }
        do {
            try storage.insertChatMessage(.answer(text, sessionID: sessionID, sendID: sendID))
        } catch {
            failure = ChatFailure(sendID: sendID, message: "Couldn't save the answer: \(error.localizedDescription)", provider: nil)
            return
        }
        exchanges[index].answer = text
    }
}
