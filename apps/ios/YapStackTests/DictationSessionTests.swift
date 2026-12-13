import AVFoundation
import Foundation
import Testing
import YapCore
@testable import YapStack

/// Writes a second of tone, or of silence, for each dictation, in place of the microphone.
private final class FakeMicrophone: DictationMicrophone, @unchecked Sendable {
    var onInterruptionBegan: @MainActor () -> Void = {}
    var isPaused = false
    let level = 0.0
    let amplitude: Float
    private(set) var url: URL?
    private var isWriting = false

    init(amplitude: Float) {
        self.amplitude = amplitude
    }

    func requestPermission() async -> Bool { true }
    func open() throws {}
    func close() {}

    func startWriting(to url: URL) throws {
        let format = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1)!
        let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 48_000)!
        buffer.frameLength = 48_000
        for i in 0..<48_000 { buffer.floatChannelData![0][i] = amplitude * sin(Float(i) * 2 * .pi * 440 / 48_000) }
        let file = try AVAudioFile(forWriting: url, settings: format.settings)
        try file.write(from: buffer)
        self.url = url
        isWriting = true
    }

    func stopWriting() -> DictationTake? {
        guard isWriting else { return nil }
        isWriting = false
        return DictationTake(startedAt: Date(timeIntervalSince1970: 1_800_000_000), duration: 1, peak: amplitude)
    }

    var fileExists: Bool { url.map { FileManager.default.fileExists(atPath: $0.path) } ?? false }
}

/// Answers once the test says so, and only if the audio is still there to read.
private final class FakeSpeech: SpeechModelLoader, LoadedSpeechModel {
    let result: Result<String, TranscriptionFailure>
    private let gate: AsyncStream<Void>
    let open: AsyncStream<Void>.Continuation

    init(_ result: Result<String, TranscriptionFailure>) {
        self.result = result
        (gate, open) = AsyncStream.makeStream()
    }

    func load() async throws(TranscriptionFailure) -> any LoadedSpeechModel { self }
    func unload() async {}

    func transcribe(audioAt url: URL) async throws(TranscriptionFailure) -> String {
        for await _ in gate { break }
        guard FileManager.default.fileExists(atPath: url.path) else { throw .recognitionFailed }
        return try result.get()
    }
}

@MainActor
struct DictationSessionTests {
    private let root = FileManager.default.temporaryDirectory.appending(path: "session-\(UUID().uuidString)")
    private let request = DictationRequest()
    private var exchange: DictationExchange { DictationExchange(directory: root.appending(path: "Dictation")) }
    private var inbox: SealedAudioInbox { SealedAudioInbox(directory: root.appending(path: "Inbox")) }

    private func dictate(
        into microphone: FakeMicrophone, speech: FakeSpeech = FakeSpeech(.success("Hi there.")), inbox: SealedAudioInbox? = nil
    ) async -> DictationSession {
        let session = DictationSession(
            transcription: TranscriptionScheduler(loader: speech), exchange: exchange, input: microphone,
            inbox: inbox ?? self.inbox, length: { .fiveMinutes }
        )
        await session.begin(request)
        return session
    }

    private func result() async throws -> DictationResult.Outcome {
        for _ in 0..<500 {
            if let result = exchange.mailbox.take(requestID: request.id) { return result.outcome }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw CancellationError()
    }

    private func stop(_ session: DictationSession, _ speech: FakeSpeech) async throws -> DictationResult.Outcome {
        session.stop()
        speech.open.yield()
        return try await result()
    }

    @Test func aCallMidDictationKeepsTheAudioAndInsertsNothing() async throws {
        let microphone = FakeMicrophone(amplitude: 0.5)
        let session = await dictate(into: microphone)
        microphone.onInterruptionBegan()
        #expect(try await result() == .failed(.interrupted(audio: .saved)))
        let kept = try #require(inbox.pending().first)
        #expect(kept.startedAt == Date(timeIntervalSince1970: 1_800_000_000))
        #expect(abs(inbox.frameCount(kept.id) - 16_000) <= 1)
        #expect(!microphone.fileExists)
        #expect(session.state?.requestID == nil)
        session.end()
    }

    @Test(arguments: [TranscriptionFailure.recognitionFailed, .speechModelMissing, .speechModelUnusable, .noSpeech])
    func aFailedRecognitionKeepsTheAudio(_ failure: TranscriptionFailure) async throws {
        let microphone = FakeMicrophone(amplitude: 0.5)
        let speech = FakeSpeech(.failure(failure))
        let session = await dictate(into: microphone, speech: speech)
        #expect(try await stop(session, speech) == .failed(.transcription(failure, audio: .saved)))
        #expect(inbox.pending().count == 1)
        #expect(!microphone.fileExists)
        session.end()
    }

    @Test func silenceIsNoSpeechAndKeepsNothing() async throws {
        let microphone = FakeMicrophone(amplitude: 0)
        let speech = FakeSpeech(.failure(.noSpeech))
        let session = await dictate(into: microphone, speech: speech)
        #expect(try await stop(session, speech) == .failed(.transcription(.noSpeech, audio: .nothingToSave)))
        #expect(inbox.pending().isEmpty)
        #expect(!microphone.fileExists)
        session.end()
    }

    @Test func aTranscribedDictationKeepsNoAudio() async throws {
        let microphone = FakeMicrophone(amplitude: 0.5)
        let speech = FakeSpeech(.success("Hi there."))
        let session = await dictate(into: microphone, speech: speech)
        #expect(try await stop(session, speech) == .transcribed("Hi there."))
        #expect(inbox.pending().isEmpty)
        #expect(!microphone.fileExists)
        session.end()
    }

    @Test func aDiscardedDictationKeepsNoAudio() async {
        let microphone = FakeMicrophone(amplitude: 0.5)
        let session = await dictate(into: microphone)
        session.discard()
        #expect(inbox.pending().isEmpty)
        #expect(!microphone.fileExists)
        session.end()
    }

    @Test func endingTheSessionAfterStopStillDeliversTheText() async throws {
        let speech = FakeSpeech(.success("Hi there."))
        let session = await dictate(into: FakeMicrophone(amplitude: 0.5), speech: speech)
        session.stop()
        session.end()
        speech.open.yield()
        #expect(try await result() == .transcribed("Hi there."))
    }

    @Test func audioThatCantBeKeptSaysSoAndLeavesTheRecording() async throws {
        let file = root.appending(path: "not-a-directory")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try Data().write(to: file)
        let microphone = FakeMicrophone(amplitude: 0.5)
        let session = await dictate(into: microphone, inbox: SealedAudioInbox(directory: file))
        microphone.onInterruptionBegan()
        #expect(try await result() == .failed(.interrupted(audio: .notSaved)))
        #expect(microphone.fileExists)
        session.end()
    }
}
