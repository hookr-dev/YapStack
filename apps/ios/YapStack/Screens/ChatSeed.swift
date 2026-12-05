#if DEBUG
import Foundation
import YapCore
import YapLibrary

/// Launch arguments for chat screenshots, with `-seedLibrary YES -seedAI YES -openRecording <index>`:
/// - `-openChat YES` opens the chat sheet;
/// - `-seedChat YES` writes a short conversation into an empty chat;
/// - `-chatAsk <text>` sends a question when the sheet opens;
/// - `-chatStub reply|streaming|error` answers without a provider: a canned reply, an answer that
///   keeps streaming, or a rejected key.
/// With `-chatAsk` and no `-seedChat`, the chat starts empty each launch.
@MainActor
enum ChatSeed {
    static var defaults: UserDefaults { .standard }

    static func responder(keys: any ProviderKeyStore) -> ChatResponder? {
        guard let stub = defaults.string(forKey: "chatStub") else { return nil }
        return ChatResponder(keys: keys) { _, _, _, _, _ in
            AsyncThrowingStream { continuation in
                let task = Task {
                    switch stub {
                    case "error":
                        continuation.finish(throwing: AIRequestFailure.keyRejected)
                    case "streaming":
                        for word in "Sam books the east hall, and the prints are ready to".split(separator: " ") {
                            continuation.yield(word + " ")
                            try? await Task.sleep(for: .milliseconds(120))
                        }
                        try? await Task.sleep(for: .seconds(3_600))
                        continuation.finish()
                    default:
                        continuation.yield("The launch moves to **March**, and hiring stays flat.")
                        continuation.finish()
                    }
                }
                continuation.onTermination = { _ in task.cancel() }
            }
        }
    }

    /// `ready` says whether the AI settings are seeded yet; `-seedAI` runs alongside.
    static func apply(to chat: ChatConversation, library: LibraryStore, ready: () -> Bool) async {
        if defaults.string(forKey: "chatAsk") != nil, !defaults.bool(forKey: "seedChat") { chat.clear() }
        if defaults.bool(forKey: "seedChat"), chat.exchanges.isEmpty {
            let id = chat.sessionID
            let turns = [
                ("What did we decide about the download step?",
                 "Explain why the model is large: transcription happens on the phone and nothing is uploaded. Recording can start before the download finishes; the transcript catches up."),
                ("Any follow-ups for me?",
                 "- Rewrite the download copy around privacy\n- Let people record during the download"),
            ]
            for (question, answer) in turns {
                let send = UUID().uuidString.lowercased()
                try? library.insertChatMessage(.question(question, sessionID: id, sendID: send))
                try? library.insertChatMessage(.answer(answer, sessionID: id, sendID: send))
            }
            chat.load()
        }
        if let question = defaults.string(forKey: "chatAsk") {
            while !ready() { try? await Task.sleep(for: .milliseconds(100)) }
            chat.send(question)
        }
    }
}
#endif
