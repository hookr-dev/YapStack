import Foundation

/// One `chat_messages` row as the library returns it, in the desktop's load order.
public struct StoredChatMessage: Equatable, Sendable {
    public enum Role: String, Sendable {
        case user, assistant, tool
    }

    public var id: String
    /// Nil for a role this build doesn't know; such rows are skipped.
    public var role: Role?
    public var content: String
    public var action: String?
    /// Nil only on desktop rows older than its v14 shape; each is its own send.
    public var sendID: String?
    public var sequence: Int

    public init(id: String, role: Role?, content: String, action: String? = nil, sendID: String?, sequence: Int) {
        self.id = id
        self.role = role
        self.content = content
        self.action = action
        self.sendID = sendID
        self.sequence = sequence
    }
}

/// A row this device writes, in the desktop's shape: a typed question is a `user` row with the
/// action `general`, an answer an `assistant` row, both under one send id.
public struct NewChatMessage: Equatable, Sendable {
    public var id: String
    public var contextKey: String
    public var sessionID: String?
    public var role: StoredChatMessage.Role
    public var content: String
    public var action: String?
    public var sendID: String
    public var sequence: Int

    public static func question(_ text: String, sessionID: String, sendID: String) -> NewChatMessage {
        NewChatMessage(
            id: UUID().uuidString.lowercased(), contextKey: ChatContextKey.session(sessionID), sessionID: sessionID,
            role: .user, content: text, action: "general", sendID: sendID, sequence: 0
        )
    }

    public static func answer(_ text: String, sessionID: String, sendID: String) -> NewChatMessage {
        NewChatMessage(
            id: UUID().uuidString.lowercased(), contextKey: ChatContextKey.session(sessionID), sessionID: sessionID,
            role: .assistant, content: text, action: nil, sendID: sendID, sequence: 1
        )
    }
}

/// The desktop's `chatContextKey`: a session's chat is keyed by the bare session id.
public enum ChatContextKey {
    public static func session(_ id: String) -> String { id }
}

/// One question and its answer, as a chat shows them: the desktop's `dbRowsToChatMessages`.
/// Rows group by send id; the answer is the send's last assistant row; tool rows aren't shown.
public struct ChatExchange: Identifiable, Equatable, Sendable {
    public var id: String
    public var question: String?
    public var answer: String?

    public init(id: String, question: String?, answer: String?) {
        self.id = id
        self.question = question
        self.answer = answer
    }

    public static func fold(_ rows: [StoredChatMessage]) -> [ChatExchange] {
        var order: [String] = []
        var groups: [String: [StoredChatMessage]] = [:]
        for row in rows {
            let key = row.sendID ?? row.id
            if groups[key] == nil { order.append(key) }
            groups[key, default: []].append(row)
        }
        return order.compactMap { key in
            let group = groups[key] ?? []
            let question = group.first { $0.role == .user }?.content
            let answer = group.last { $0.role == .assistant && !$0.content.isEmpty }?.content
            guard question != nil || answer != nil else { return nil }
            return ChatExchange(id: key, question: question, answer: answer.map(cleanToolBadges))
        }
    }

    /// Older desktop rows put `[tool:NAME] …` lines before the prose.
    static func cleanToolBadges(_ content: String) -> String {
        let kept = content.split(separator: "\n", omittingEmptySubsequences: false)
            .filter { $0.range(of: #"^\[tool:\w+\]"#, options: .regularExpression) == nil }
            .joined(separator: "\n")
        return String(kept.drop(while: \.isWhitespace))
    }
}

/// One message the model reads.
public struct ChatTurn: Equatable, Sendable {
    public enum Role: String, Sendable { case user, assistant }
    public var role: Role
    public var content: String

    public init(_ role: Role, _ content: String) {
        self.role = role
        self.content = content
    }

    /// The conversation as the model replays it. Without tools, a desktop send that used them
    /// replays as its question and its prose, which is how the desktop replays rows that carry
    /// no replayable tool calls.
    public static func replay(_ exchanges: [ChatExchange]) -> [ChatTurn] {
        exchanges.flatMap { exchange -> [ChatTurn] in
            var turns: [ChatTurn] = []
            if let question = exchange.question, !question.isEmpty { turns.append(ChatTurn(.user, question)) }
            if let answer = exchange.answer, !answer.isEmpty { turns.append(ChatTurn(.assistant, answer)) }
            return turns
        }
    }
}

/// How an answer's `[[seg:ID]]` citations read on iPhone: the segment's time in the recording,
/// as the desktop's citation chip shows it. A citation the context doesn't hold is dropped, as the
/// desktop drops one it can't resolve; while an answer streams, a citation still being written is
/// held back.
public enum ChatCitations {
    public static func display(_ text: String, citations: [String: Double], streaming: Bool) -> String {
        var text = text
        if streaming, let open = text.range(of: "[[", options: .backwards),
           text[open.upperBound...].range(of: "]]") == nil {
            text = String(text[..<open.lowerBound])
        }
        if streaming, text.hasSuffix("[") { text.removeLast() }
        let pattern = /\[\[seg:([^\]\s]+)\]\]/
        return text.replacing(pattern) { match in
            guard let offset = citations[String(match.1)] else { return "" }
            return "`\(ChatPrompt.clock(offset))`"
        }
    }
}
