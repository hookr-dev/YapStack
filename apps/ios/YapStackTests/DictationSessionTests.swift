import AVFoundation
import Foundation
import Testing
import YapCore
@testable import YapStack

/// Writes a tone, or silence, for each dictation, in place of the microphone.
private final class FakeMicrophone: DictationMicrophone, @unchecked Sendable {
    var onInterruptionBegan: @MainActor () -> Void = {}
    var isPaused = false
    let level = 0.0
    let amplitude: Float
    let duration: TimeInterval
    private(set) var url: URL?
    private var isWriting = false

    init(amplitude: Float, duration: TimeInterval = 1) {
        self.amplitude = amplitude
        self.duration = duration
    }

    func requestPermission() async -> Bool { true }
    func open() throws {}
    func close() {}

    func startWriting(to url: URL) throws {
        let format = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1)!
        let frames = Int(duration * 48_000)
        let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames))!
        buffer.frameLength = AVAudioFrameCount(frames)
        for i in 0..<frames { buffer.floatChannelData![0][i] = amplitude * sin(Float(i) * 2 * .pi * 440 / 48_000) }
        let file = try AVAudioFile(forWriting: url, settings: format.settings)
        try file.write(from: buffer)
        self.url = url
        isWriting = true
    }

    func stopWriting() -> DictationTake? {
        guard isWriting else { return nil }
        isWriting = false
        return DictationTake(startedAt: Date(timeIntervalSince1970: 1_800_000_000), duration: duration, peak: amplitude)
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
    private var temporary: URL { root.appending(path: "Temporary") }
    private var inbox: SealedAudioInbox { SealedAudioInbox(directory: root.appending(path: "Inbox")) }

    private func dictate(
        into microphone: FakeMicrophone, speech: FakeSpeech = FakeSpeech(.success("Hi there.")), inbox: SealedAudioInbox? = nil,
        fromPrivateField isPrivate: Bool = false
    ) async throws -> DictationSession {
        try FileManager.default.createDirectory(at: temporary, withIntermediateDirectories: true)
        try exchange.origin.write(DictationOrigin(requestID: request.id, startedInPrivateField: isPrivate))
        let session = DictationSession(
            transcription: TranscriptionScheduler(loader: speech), exchange: exchange, input: microphone,
            inbox: inbox ?? self.inbox, temporary: temporary, length: { .fiveMinutes }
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
        let session = try await dictate(into: microphone)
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
        let session = try await dictate(into: microphone, speech: speech)
        #expect(try await stop(session, speech) == .failed(.transcription(failure, audio: .saved)))
        #expect(inbox.pending().count == 1)
        #expect(!microphone.fileExists)
        session.end()
    }

    @Test func silenceIsNoSpeechAndKeepsNothing() async throws {
        let microphone = FakeMicrophone(amplitude: 0)
        let speech = FakeSpeech(.failure(.noSpeech))
        let session = try await dictate(into: microphone, speech: speech)
        #expect(try await stop(session, speech) == .failed(.transcription(.noSpeech, audio: .nothingToSave)))
        #expect(inbox.pending().isEmpty)
        #expect(!microphone.fileExists)
        session.end()
    }

    @Test func aTakeTooShortToTranscribeIsNotKept() async throws {
        let microphone = FakeMicrophone(amplitude: 0.5, duration: 0.29)
        let speech = FakeSpeech(.failure(.noSpeech))
        let session = try await dictate(into: microphone, speech: speech)
        #expect(try await stop(session, speech) == .failed(.transcription(.noSpeech, audio: .nothingToSave)))
        #expect(inbox.pending().isEmpty)
        #expect(!microphone.fileExists)
        session.end()
    }

    @Test func aCallDuringAPrivateFieldsDictationLeavesNoAudio() async throws {
        let microphone = FakeMicrophone(amplitude: 0.5)
        let session = try await dictate(into: microphone, fromPrivateField: true)
        microphone.onInterruptionBegan()
        #expect(try await result() == .failed(.interrupted(audio: .nothingToSave)))
        #expect(inbox.pending().isEmpty)
        #expect(!microphone.fileExists)
        session.end()
    }

    @Test func aFailedRecognitionFromAPrivateFieldLeavesNoAudio() async throws {
        let microphone = FakeMicrophone(amplitude: 0.5)
        let speech = FakeSpeech(.failure(.recognitionFailed))
        let session = try await dictate(into: microphone, speech: speech, fromPrivateField: true)
        #expect(try await stop(session, speech) == .failed(.transcription(.recognitionFailed, audio: .nothingToSave)))
        #expect(inbox.pending().isEmpty)
        #expect(!microphone.fileExists)
        session.end()
    }

    @Test func aTranscribedDictationKeepsNoAudio() async throws {
        let microphone = FakeMicrophone(amplitude: 0.5)
        let speech = FakeSpeech(.success("Hi there."))
        let session = try await dictate(into: microphone, speech: speech)
        #expect(try await stop(session, speech) == .transcribed("Hi there."))
        #expect(inbox.pending().isEmpty)
        #expect(!microphone.fileExists)
        session.end()
    }

    @Test func aDiscardedDictationKeepsNoAudio() async throws {
        let microphone = FakeMicrophone(amplitude: 0.5)
        let session = try await dictate(into: microphone)
        session.discard()
        #expect(inbox.pending().isEmpty)
        #expect(!microphone.fileExists)
        session.end()
    }

    @Test func endingTheSessionAfterStopStillDeliversTheText() async throws {
        let speech = FakeSpeech(.success("Hi there."))
        let session = try await dictate(into: FakeMicrophone(amplitude: 0.5), speech: speech)
        session.stop()
        session.end()
        speech.open.yield()
        #expect(try await result() == .transcribed("Hi there."))
    }

    @Test func launchDeletesAudioAPreviousProcessLeftAndNothingElse() async throws {
        try FileManager.default.createDirectory(at: temporary, withIntermediateDirectories: true)
        let leftover = temporary.appending(path: "dictation-\(UUID().uuidString).caf")
        let other = temporary.appending(path: "export.caf")
        for file in [leftover, other] { try Data([1]).write(to: file) }
        let microphone = FakeMicrophone(amplitude: 0.5)
        let session = try await dictate(into: microphone)
        #expect(!FileManager.default.fileExists(atPath: leftover.path))
        #expect(FileManager.default.fileExists(atPath: other.path))
        #expect(microphone.fileExists)
        session.end()
    }

    @Test func audioThatCantBeKeptSaysSoAndLeavesTheRecording() async throws {
        let file = root.appending(path: "not-a-directory")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try Data().write(to: file)
        let microphone = FakeMicrophone(amplitude: 0.5)
        let session = try await dictate(into: microphone, inbox: SealedAudioInbox(directory: file))
        microphone.onInterruptionBegan()
        #expect(try await result() == .failed(.interrupted(audio: .notSaved)))
        #expect(microphone.fileExists)
        session.end()
    }
}
