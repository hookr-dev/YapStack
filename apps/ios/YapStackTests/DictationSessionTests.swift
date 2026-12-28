import AVFoundation
import Foundation
import Testing
import YapCore
@testable import YapStack

/// Writes a tone, or silence, for each dictation, in place of the microphone. Stopped, it records
/// nothing, as a real one does.
private final class FakeMicrophone: DictationMicrophone, @unchecked Sendable {
    var onInterrupted: @MainActor () -> Void = {}
    private(set) var isRunning = false
    /// Runs as the microphone opens; throwing refuses it.
    var onOpen: () throws -> Void = {}
    var onStartWriting: () -> Void = {}
    var isPaused = false
    let level = 0.0
    let amplitude: Float
    let duration: TimeInterval
    private(set) var url: URL?
    private var isWriting = false
    private var recorded: TimeInterval = 0

    init(amplitude: Float, duration: TimeInterval = 1) {
        self.amplitude = amplitude
        self.duration = duration
    }

    func requestPermission() async -> Bool { true }
    func open() throws {
        try onOpen()
        isRunning = true
    }
    func close() {}

    @MainActor func interrupt() {
        isRunning = false
        onInterrupted()
    }

    func startWriting(to url: URL) throws {
        onStartWriting()
        let format = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1)!
        let frames = isRunning ? Int(duration * 48_000) : 0
        let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 48_000)!
        buffer.frameLength = AVAudioFrameCount(frames)
        for i in 0..<frames { buffer.floatChannelData![0][i] = amplitude * sin(Float(i) * 2 * .pi * 440 / 48_000) }
        let file = try AVAudioFile(forWriting: url, settings: format.settings)
        try file.write(from: buffer)
        self.url = url
        recorded = isRunning ? duration : 0
        isWriting = true
    }

    func stopWriting() -> DictationTake? {
        guard isWriting else { return nil }
        isWriting = false
        return DictationTake(startedAt: Date(timeIntervalSince1970: 1_800_000_000), duration: recorded, peak: amplitude)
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

    private func result(of request: DictationRequest? = nil) async throws -> DictationResult.Outcome {
        for _ in 0..<500 {
            if let result = exchange.mailbox.take(requestID: (request ?? self.request).id) { return result.outcome }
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
        microphone.interrupt()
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
        microphone.interrupt()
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
        #expect(try await stop(session, speech) == .transcribed("Hi there.", duration: 1))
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
        #expect(try await result() == .transcribed("Hi there.", duration: 1))
    }

    @Test func aDictationAfterAnInterruptionRestartsTheMicrophone() async throws {
        let microphone = FakeMicrophone(amplitude: 0.5)
        let speech = FakeSpeech(.failure(.recognitionFailed))
        let session = try await dictate(into: microphone, speech: speech)
        microphone.interrupt()
        _ = try await result()
        inbox.pending().forEach { inbox.discard($0.id) }

        let next = DictationRequest()
        try exchange.origin.write(DictationOrigin(requestID: next.id, startedInPrivateField: false))
        var whileRestarting: DictationSessionState?
        microphone.onOpen = { [exchange] in whileRestarting = exchange.session.read() }
        await session.begin(next)
        #expect(whileRestarting == .starting(requestID: next.id))
        guard case .dictating(next.id, _) = exchange.session.read() else {
            Issue.record("not dictating")
            return
        }
        session.stop()
        speech.open.yield()
        #expect(try await result(of: next) == .failed(.transcription(.recognitionFailed, audio: .saved)))
        let kept = try #require(inbox.pending().first)
        #expect(abs(inbox.frameCount(kept.id) - 16_000) <= 1)
        session.end()
    }

    @Test func aRunningMicrophoneGoesStraightFromReadyToDictating() async throws {
        let microphone = FakeMicrophone(amplitude: 0.5)
        var beforeRecording: DictationSessionState?
        microphone.onStartWriting = { [exchange] in beforeRecording = exchange.session.read() }
        let session = try await dictate(into: microphone)
        guard case .ready = beforeRecording, case .dictating = exchange.session.read() else {
            Issue.record("started as \(String(describing: beforeRecording))")
            return
        }
        session.end()
    }

    /// The start signal of a tap made while YapStack was suspended arrives after Open wrote its own
    /// request, and before that request's URL.
    @Test func aWaitingStartSignalLeavesTheRequestThatOpensTheAppToItsURL() async throws {
        let microphone = FakeMicrophone(amplitude: 0.5)
        let speech = FakeSpeech(.success("Words after the call."))
        let session = try await dictate(into: microphone, speech: speech)
        microphone.interrupt()
        _ = try await result()

        let opened = DictationRequest()
        try exchange.origin.write(DictationOrigin(requestID: opened.id, startedInPrivateField: false, opensApp: true))
        try exchange.pendingRequest.write(opened.id)
        microphone.onOpen = { throw CocoaError(.featureUnsupported) }
        session.startPendingRequest()
        #expect(exchange.mailbox.take(requestID: opened.id) == nil)

        microphone.onOpen = {}
        await session.begin(opened)
        #expect(exchange.mailbox.take(requestID: opened.id) == nil)
        session.stop()
        speech.open.yield()
        #expect(try await result(of: opened) == .transcribed("Words after the call.", duration: 1))
        session.end()
    }

    @Test func aSignalledRequestStartsWithoutTheApp() async throws {
        let session = try await dictate(into: FakeMicrophone(amplitude: 0.5))
        session.discard()
        let next = DictationRequest()
        try exchange.origin.write(DictationOrigin(requestID: next.id, startedInPrivateField: false, opensApp: false))
        try exchange.pendingRequest.write(next.id)
        session.startPendingRequest()
        #expect(session.state?.requestID == next.id)
        session.end()
    }

    @Test func aMarkLeftByAnotherRequestDoesntHoldBackASignalledOne() async throws {
        let session = try await dictate(into: FakeMicrophone(amplitude: 0.5))
        session.discard()
        try exchange.origin.write(DictationOrigin(requestID: UUID(), startedInPrivateField: false, opensApp: true))
        let next = DictationRequest()
        try exchange.pendingRequest.write(next.id)
        session.startPendingRequest()
        #expect(session.state?.requestID == next.id)
        session.end()
    }

    @Test func aMicrophoneThatCantRestartIsReportedAndWorksOnceTheAppOpens() async throws {
        let microphone = FakeMicrophone(amplitude: 0.5)
        let session = try await dictate(into: microphone)
        microphone.interrupt()
        _ = try await result()

        let refused = DictationRequest()
        microphone.onOpen = { throw CocoaError(.featureUnsupported) }
        await session.begin(refused)
        #expect(try await result(of: refused) == .failed(.microphoneUnavailable))
        #expect(session.state != nil)
        #expect(session.state?.requestID == nil)

        let opened = DictationRequest()
        microphone.onOpen = {}
        await session.begin(opened)
        #expect(session.state?.requestID == opened.id)
        #expect(microphone.isRunning)
        session.end()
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

    /// The mailbox can't be written: the session goes back to ready, and a record for the request
    /// says what became of its audio, so the keyboard can say so.
    @Test(arguments: [false, true])
    func aResultThatCantBePostedLeavesARecordOfItsAudio(fromPrivateField isPrivate: Bool) async throws {
        let microphone = FakeMicrophone(amplitude: 0.5)
        let speech = FakeSpeech(.success("Hi there."))
        let session = try await dictate(into: microphone, speech: speech, fromPrivateField: isPrivate)
        // A file where the mailbox's folder goes makes every post fail.
        try Data().write(to: exchange.mailbox.directory)
        session.stop()
        speech.open.yield()
        for _ in 0..<500 where exchange.undelivered.read() == nil {
            try await Task.sleep(for: .milliseconds(10))
        }
        let audio: DictationAudio = isPrivate ? .nothingToSave : .saved
        #expect(exchange.undelivered.read() == UndeliveredResult(requestID: request.id, audio: audio))
        #expect(inbox.pending().count == (isPrivate ? 0 : 1))
        let isReady = if case .ready = session.state { true } else { false }
        #expect(isReady)
        session.end()
    }

    @Test func audioThatCantBeKeptSaysSoAndLeavesTheRecording() async throws {
        let file = root.appending(path: "not-a-directory")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try Data().write(to: file)
        let microphone = FakeMicrophone(amplitude: 0.5)
        let session = try await dictate(into: microphone, inbox: SealedAudioInbox(directory: file))
        microphone.interrupt()
        #expect(try await result() == .failed(.interrupted(audio: .notSaved)))
        #expect(microphone.fileExists)
        session.end()
    }
}
