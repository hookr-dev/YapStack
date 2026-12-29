import Foundation
import Testing
@testable import YapLibrary
import YapCore

/// A session's chat through the `full` FFI build, on the simulator: the rows a conversation writes
/// read back as the same exchanges after a relaunch, in the desktop's `chat_messages` shape.
struct ChatStorageTests {
    let directory = FileManager.default.temporaryDirectory.appending(path: "chat-\(UUID().uuidString)")

    func launch() throws -> LibraryStore {
        try LibraryStore(
            databaseURL: directory.appending(path: "Library/yapstack.db"),
            recordings: RecordingStore(directory: directory.appending(path: "Recordings")), phoneID: nil
        )
    }

    func savedSession(_ library: LibraryStore) throws -> String {
        let recording = Recording(
            kind: .meeting, startedAt: Date(timeIntervalSince1970: 1_796_396_400), duration: 61,
            state: .transcribed(text: "We ship on Friday.")
        )
        try library.save(recording)
        try library.saveNotes("- Book the room", sessionID: recording.sessionID, keepingPreviousVersion: false)
        return recording.sessionID
    }

    @Test func aConversationRoundTripsThroughTheLibrary() throws {
        let library = try launch()
        let id = try savedSession(library)
        let question = NewChatMessage.question("When do we ship?", sessionID: id, sendID: "send-1")
        try library.insertChatMessage(question)
        try library.insertChatMessage(.answer("On Friday.", sessionID: id, sendID: "send-1"))
        try library.insertChatMessage(.question("Who books the room?", sessionID: id, sendID: "send-2"))

        let reopened = try launch()
        let rows = try reopened.chatMessages(contextKey: ChatContextKey.session(id))
        // Written within one second, the rows sort as the desktop sorts them, by `created_at`
        // then `sequence`, so both questions come first; the fold groups them by send.
        #expect(rows.map(\.role) == [.user, .user, .assistant])
        #expect(rows.first == StoredChatMessage(
            id: question.id, role: .user, content: "When do we ship?", action: "general", sendID: "send-1", sequence: 0
        ))
        #expect(ChatExchange.fold(rows) == [
            ChatExchange(id: "send-1", question: "When do we ship?", answer: "On Friday."),
            ChatExchange(id: "send-2", question: "Who books the room?", answer: nil),
        ])

        try reopened.clearChat(contextKey: id)
        #expect(try reopened.chatMessages(contextKey: id).isEmpty)
    }

    @Test func theChatsModelIsStoredAsTheDesktopsReference() throws {
        let library = try launch()
        let ref = ModelRef(kind: .openai, label: "OpenAI", model: "gpt-5.4-mini")
        try library.setChatModel(ref, contextKey: "s")
        #expect(try library.database.chatModelRef(contextKey: "s") == #"{"kind":"openai","label":"OpenAI","model":"gpt-5.4-mini"}"#)
        #expect(try launch().chatModel(contextKey: "s") == ref)
        try library.setChatModel(nil, contextKey: "s")
        #expect(try library.chatModel(contextKey: "s") == nil)
    }

    @Test func theContextIsTheTranscriptAndTheNotes() throws {
        let library = try launch()
        let id = try savedSession(library)
        let context = try library.chatContext(sessionID: id, budget: ChatContextBudget.desktop)
        #expect(context.transcript.hasSuffix("0:00] (You) We ship on Friday."))
        #expect(context.notes == "- Book the room")
        #expect(context.citations.values.sorted() == [0])
        #expect(!context.isCut)

        let tight = try library.chatContext(sessionID: id, budget: "- Book the room".count)
        #expect(tight.transcript.isEmpty)
        #expect(tight.segmentsLeftOut == 1)
        #expect(tight.transcriptCutAt == 0)
    }
}
