import Foundation
import Testing
import YapCore
import YapSpeech
@testable import YapStack

private struct MissingModel: SpeechModelLoader {
    func load() async throws(TranscriptionFailure) -> any LoadedSpeechModel { throw .speechModelMissing }
}

@MainActor
struct KeyboardCapturePickupTests {
    let root = FileManager.default.temporaryDirectory.appending(path: "pickup-\(UUID().uuidString)")

    private func makeModel() -> CaptureModel {
        CaptureModel(
            directory: root.appending(path: "Recordings"),
            databaseURL: root.appending(path: "yapstack.db"),
            speechInstaller: ModelInstaller(manifest: .parakeetTdtV3CoreML, parentDirectory: root.appending(path: "Models")),
            transcription: TranscriptionScheduler(loader: MissingModel())
        )
    }

    @Test func aSealedKeyboardCaptureBecomesAKeyboardRecordingWithItsAudio() throws {
        let inbox = SealedAudioInbox(directory: root.appending(path: "Inbox"))
        let startedAt = Date(timeIntervalSince1970: 1_800_000_000)
        let writer = try inbox.begin(SealedAudio(startedAt: startedAt, sampleRate: 16_000))
        try writer.append(Data(repeating: 1, count: 32_000))
        try writer.seal()

        let model = makeModel()
        model.pickUpKeyboardCaptures(from: inbox)

        let recording = try #require(model.recordings.first)
        #expect(recording.origin == .keyboard)
        #expect(recording.kind == .voiceNote)
        #expect(recording.startedAt == startedAt)
        #expect(recording.duration == 1)
        #expect(recording.title.hasPrefix("Keyboard recording"))
        #expect(FileManager.default.fileExists(atPath: model.store.audioURL(for: recording).path))
        #expect(inbox.pending(now: startedAt.addingTimeInterval(3_600)).isEmpty)
        #expect(model.journalEntries().first?.event == .pickedUpFromKeyboard)
    }

    @Test func aCaptureStillBeingWrittenIsLeftAlone() throws {
        let inbox = SealedAudioInbox(directory: root.appending(path: "Inbox"))
        let writer = try inbox.begin(SealedAudio(startedAt: Date(), sampleRate: 16_000))
        try writer.append(Data(repeating: 1, count: 3_200))

        let model = makeModel()
        model.pickUpKeyboardCaptures(from: inbox)

        #expect(model.recordings.isEmpty)
        #expect(FileManager.default.fileExists(atPath: inbox.pcmURL(for: writer.audio.id).path))
    }

    @Test func anEmptyCaptureIsDroppedWithoutARecording() throws {
        let inbox = SealedAudioInbox(directory: root.appending(path: "Inbox"))
        let writer = try inbox.begin(SealedAudio(startedAt: Date(), sampleRate: 16_000))
        try writer.seal()

        let model = makeModel()
        model.pickUpKeyboardCaptures(from: inbox)

        #expect(model.recordings.isEmpty)
        #expect(inbox.pending().isEmpty)
    }
}
