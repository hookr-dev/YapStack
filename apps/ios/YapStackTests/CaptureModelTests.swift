import Foundation
import SQLite3
import Testing
import YapCore
import YapLibrary
import YapSpeech
@testable import YapStack

/// Answers each transcription with the next scripted result. `holdFirst` keeps the first one
/// waiting until the test finishes the stream.
private final class ScriptedSpeech: SpeechModelLoader, LoadedSpeechModel, @unchecked Sendable {
    private let lock = NSLock()
    private var results: [Result<String, TranscriptionFailure>]
    private var hold: AsyncStream<Void>?
    private var calls = 0

    init(_ results: [Result<String, TranscriptionFailure>], holdFirst: AsyncStream<Void>? = nil) {
        self.results = results
        hold = holdFirst
    }

    var callCount: Int { lock.withLock { calls } }

    func load() async throws(TranscriptionFailure) -> any LoadedSpeechModel { self }

    func transcribe(audioAt url: URL) async throws(TranscriptionFailure) -> String {
        let (result, hold) = lock.withLock {
            calls += 1
            let next = (results.removeFirst(), self.hold)
            self.hold = nil
            return next
        }
        if let hold { for await _ in hold {} }
        return try result.get()
    }

    func unload() async {}
}

@MainActor
private final class FakeBackgroundTime: BackgroundTime {
    final class Grant: BackgroundTimeGrant {
        let expired: @MainActor () -> Void
        var isEnded = false

        init(expired: @escaping @MainActor () -> Void) {
            self.expired = expired
        }

        func end() { isEnded = true }
    }

    private(set) var grants: [Grant] = []
    var active: [Grant] { grants.filter { !$0.isEnded } }

    func begin(_ name: String, expired: @escaping @MainActor () -> Void) -> any BackgroundTimeGrant {
        let grant = Grant(expired: expired)
        grants.append(grant)
        return grant
    }

    /// iOS runs out of background time: the handler runs and the grant ends.
    func expireActive() {
        for grant in active {
            grant.expired()
            grant.end()
        }
    }
}

@MainActor
private final class FakeNotice: RecordingNotice {
    private(set) var log: [String] = []
    func arm() { log.append("arm") }
    func withdraw() { log.append("withdraw") }
}

@MainActor
struct CaptureModelTests {
    let root = FileManager.default.temporaryDirectory.appending(path: "capture-\(UUID().uuidString)")
    var recordingsDirectory: URL { root.appending(path: "Recordings") }
    var databaseURL: URL { root.appending(path: "yapstack.db") }

    private func makeModel(_ speech: ScriptedSpeech, backgroundTime: FakeBackgroundTime = FakeBackgroundTime()) -> CaptureModel {
        CaptureModel(
            directory: recordingsDirectory,
            databaseURL: databaseURL,
            speechInstaller: ModelInstaller(manifest: .parakeetTdtV3CoreML, parentDirectory: root.appending(path: "Models")),
            transcription: TranscriptionScheduler(loader: speech),
            notice: FakeNotice(),
            backgroundTime: backgroundTime
        )
    }

    /// A recording a previous run left in the index, with its audio file.
    private func leftInIndex(_ recording: Recording) throws {
        let store = RecordingStore(directory: recordingsDirectory)
        try store.upsert(recording)
        try Data().write(to: store.audioURL(for: recording))
    }

    private func eventually(_ condition: () -> Bool) async {
        for _ in 0..<500 where !condition() {
            try? await Task.sleep(for: .milliseconds(10))
        }
    }

    // MARK: Transcription and background time

    @Test func aRecordingClosedMidTranscriptIsTranscribedAtTheNextLaunch() async throws {
        let recording = Recording(kind: .meeting, startedAt: Date(), duration: 1_200, state: .transcribing)
        try leftInIndex(recording)
        let speech = ScriptedSpeech([.success("Quarterly planning.")])
        let background = FakeBackgroundTime()

        let model = makeModel(speech, backgroundTime: background)
        await eventually { model.saved.contains { $0.id == recording.sessionID } }

        #expect(speech.callCount == 1)
        #expect(model.saved.contains { $0.id == recording.sessionID })
        #expect(!model.recordings.contains { $0.id == recording.id })
        #expect(background.grants.count == 1)
        #expect(background.active.isEmpty)
    }

    @Test func aRecordingThatClosedTheAppTwiceStaysFailed() async throws {
        var recording = Recording(kind: .meeting, startedAt: Date(), duration: 1_200, state: .transcribing)
        recording.retriedAtLaunch = true
        try leftInIndex(recording)
        let speech = ScriptedSpeech([.success("never")])

        let model = makeModel(speech)
        try? await Task.sleep(for: .milliseconds(100))

        #expect(speech.callCount == 0)
        #expect(model.recordings.first { $0.id == recording.id }?.state == .transcriptionFailed(.appClosed))
    }

    @Test func eachTranscriptionHoldsBackgroundTimeUntilItEnds() async throws {
        let (hold, release) = AsyncStream<Void>.makeStream()
        let speech = ScriptedSpeech([.success("Ask about the boiler.")], holdFirst: hold)
        let background = FakeBackgroundTime()
        try leftInIndex(Recording(kind: .voiceNote, startedAt: Date(), duration: 8, state: .transcribing))

        let model = makeModel(speech, backgroundTime: background)
        await eventually { speech.callCount == 1 }
        #expect(background.active.count == 1)

        release.finish()
        await eventually { !model.saved.isEmpty }
        #expect(background.active.isEmpty)
    }

    @Test func aTranscriptStoppedByTheBackgroundLimitRunsAgainOnScreen() async throws {
        let (hold, release) = AsyncStream<Void>.makeStream()
        let speech = ScriptedSpeech([.failure(.recognitionFailed), .success("Tell Sam the venue moved.")], holdFirst: hold)
        let background = FakeBackgroundTime()
        let recording = Recording(kind: .voiceNote, startedAt: Date(), duration: 11, state: .transcribing)
        try leftInIndex(recording)

        let model = makeModel(speech, backgroundTime: background)
        await eventually { speech.callCount == 1 }
        background.expireActive()
        release.finish()

        // Not failed: it runs again once the app is on screen, which the test host already is.
        model.becameActive()
        await eventually { model.saved.contains { $0.id == recording.sessionID } }
        #expect(speech.callCount == 2)
        #expect(model.saved.contains { $0.id == recording.sessionID })
    }

    @Test func aFailureOnScreenIsStillAFailure() async throws {
        let speech = ScriptedSpeech([.failure(.noSpeech)])
        let recording = Recording(kind: .voiceNote, startedAt: Date(), duration: 3, state: .transcribing)
        try leftInIndex(recording)

        let model = makeModel(speech)
        await eventually { model.recordings.first { $0.id == recording.id }?.state == .transcriptionFailed(.noSpeech) }

        #expect(model.recordings.first { $0.id == recording.id }?.state == .transcriptionFailed(.noSpeech))
    }

    // MARK: Leftovers from a previous process

    @Test func theRecordMeetingControlIsClearedAtLaunch() {
        MeetingControl.isRecording = true
        defer { MeetingControl.isRecording = false }

        _ = makeModel(ScriptedSpeech([]))

        #expect(!MeetingControl.isRecording)
    }

    // MARK: Library failures

    @Test func aLibraryFromANewerVersionAsksForAnUpdate() throws {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        _ = try LibraryStore(databaseURL: databaseURL, recordings: RecordingStore(directory: recordingsDirectory))
        var db: OpaquePointer?
        #expect(sqlite3_open(databaseURL.path, &db) == SQLITE_OK)
        let insert = """
        INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
        VALUES (99999999999999, 'from the future', 1, x'', 0)
        """
        #expect(sqlite3_exec(db, insert, nil, nil, nil) == SQLITE_OK)
        sqlite3_close(db)

        let model = makeModel(ScriptedSpeech([]))

        #expect(model.library == nil)
        #expect(model.libraryOpenFailure == .newerVersion)
        #expect(model.problem == .library(.newerVersion))
        #expect(model.problem?.message.contains("Update YapStack") == true)
    }

    @Test func anUnknownLibraryFailureDoesNotBlameStorage() {
        let failure = LibraryFailure(LibraryError.Failed(message: "The library database failed: database is locked"))
        #expect(failure == .other)
        #expect(!failure.message.contains("space"))
        #expect(LibraryFailure(LibraryError.Failed(message: "The library database failed: database or disk is full")) == .storageFull)
    }
}

@MainActor
struct InterruptionWatchTests {
    @Test func aPausedRecordingWithdrawsTheNoticeAndTicksDontArmIt() {
        let notice = FakeNotice()
        let watch = InterruptionWatch(notice: notice)

        watch.recorderRunning()
        watch.tick()
        watch.recorderStopped()
        watch.tick()
        watch.tick()

        #expect(notice.log == ["arm", "arm", "withdraw"])
    }

    @Test func resumingArmsItAgain() {
        let notice = FakeNotice()
        let watch = InterruptionWatch(notice: notice)

        watch.recorderRunning()
        watch.recorderStopped()
        watch.recorderRunning()
        watch.tick()

        #expect(notice.log == ["arm", "withdraw", "arm", "arm"])
    }
}
