import Foundation
import YapCore

/// A session's AI chat in the library: messages in `chat_messages` under the desktop's
/// `context_key`, and the chat's own model in `chat_context_settings.model_ref`.
extension LibraryStore: ChatStorage {
    public func chatMessages(contextKey: String) throws -> [StoredChatMessage] {
        try database.chatMessages(contextKey: contextKey).map {
            StoredChatMessage(
                id: $0.id, role: StoredChatMessage.Role(rawValue: $0.role), content: $0.content, action: $0.action,
                sendID: $0.sendId, sequence: Int($0.sequence ?? 0)
            )
        }
    }

    public func insertChatMessage(_ message: YapCore.NewChatMessage) throws {
        try database.insertChatMessage(message: ChatMessageWrite(
            id: message.id, contextKey: message.contextKey, sessionId: message.sessionID, role: message.role.rawValue,
            content: message.content, action: message.action, sendId: message.sendID, sequence: Int64(message.sequence)
        ))
    }

    public func clearChat(contextKey: String) throws {
        _ = try database.clearChat(contextKey: contextKey)
    }

    /// A stored reference this build can't read follows the defaults, as the desktop's
    /// `parseModelRef` does.
    public func chatModel(contextKey: String) throws -> ModelRef? {
        guard let json = try database.chatModelRef(contextKey: contextKey) else { return nil }
        return try? JSONDecoder().decode(ModelRef.self, from: Data(json.utf8))
    }

    public func setChatModel(_ ref: ModelRef?, contextKey: String) throws {
        let encoder = JSONEncoder()
        // `{"kind","label","model"}`, the key order the desktop's JSON.stringify writes.
        encoder.outputFormatting = .sortedKeys
        let json = try ref.map { String(decoding: try encoder.encode($0), as: UTF8.self) }
        try database.setChatModelRef(contextKey: contextKey, modelRef: json)
    }

    public func chatContext(sessionID: String, budget: Int) throws -> ChatSessionContext {
        let context = try database.chatContext(sessionId: sessionID, budgetChars: UInt32(clamping: budget))
        return ChatSessionContext(
            title: context.title, isPinned: context.pinned, transcript: context.transcript, notes: context.notes,
            notesTruncated: context.notesTruncated, segmentsLeftOut: Int(context.segmentsLeftOut),
            transcriptCutAt: context.transcriptCutAtSeconds,
            citations: Dictionary(context.cited.map { ($0.id, $0.offsetSeconds) }, uniquingKeysWith: { first, _ in first })
        )
    }
}
