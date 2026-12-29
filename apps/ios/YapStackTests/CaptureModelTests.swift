import ActivityKit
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
        let expired: @MainActor () async -> Void
        var isEnded = false

        init(expired: @escaping @MainActor () async -> Void) {
            self.expired = expired
        }

        func end() { isEnded = true }
    }

    var remaining: TimeInterval = .greatestFiniteMagnitude
    private(set) var grants: [Grant] = []
    var active: [Grant] { grants.filter { !$0.isEnded } }

    func begin(_ name: String, expired: @escaping @MainActor () async -> Void) -> any BackgroundTimeGrant {
        let grant = Grant(expired: expired)
        grants.append(grant)
        return grant
    }

    /// iOS runs out of background time: the handler runs, then the grant ends.
    func expireActive() async {
        for grant in active {
            await grant.expired()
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
private final class Flag {
    var value: Bool
    init(_ value: Bool) { self.value = value }
}

/// Records the stale dates pushed to a stopped recording's card.
@MainActor
private final class FakeCard: TranscriptCard {
    private(set) var staleDates: [Date] = []
    private(set) var refreshes = 0

    func markStale(at date: Date) async { staleDates.append(date) }
    func refresh() { refreshes += 1 }
    func end(_ phase: CaptureActivityAttributes.Phase?, dismissal: ActivityUIDismissalPolicy) {}
}

@MainActor
struct CaptureModelTests {
    let root = FileManager.default.temporaryDirectory.appending(path: "capture-\(UUID().uuidString)")
    var recordingsDirectory: URL { root.appending(path: "Recordings") }
    var databaseURL: URL { root.appending(path: "yapstack.db") }

    /// Off screen until a test says otherwise, so nothing depends on the test host's state.
    private func makeModel(
        _ speech: ScriptedSpeech, backgroundTime: FakeBackgroundTime = FakeBackgroundTime(), notice: FakeNotice = FakeNotice()
    ) -> CaptureModel {
        let model = CaptureModel(
            directory: recordingsDirectory,
            databaseURL: databaseURL,
            speechInstaller: ModelInstaller(manifest: .parakeetTdtV3CoreML, parentDirectory: root.appending(path: "Models")),
            transcription: TranscriptionScheduler(loader: speech),
            notice: notice,
            backgroundTime: backgroundTime
        )
        model.heldBackDelay = .milliseconds(10)
        model.isOnScreen = { false }
        return model
    }

    /// A launch: the model, then the app coming on screen.
    private func launch(_ speech: ScriptedSpeech, backgroundTime: FakeBackgroundTime = FakeBackgroundTime()) -> CaptureModel {
        let model = makeModel(speech, backgroundTime: backgroundTime)
        model.becameActive()
        return model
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

    @Test func aRecordingClosedMidTranscriptIsTranscribedOnceTheAppIsOnScreen() async throws {
        let recording = Recording(kind: .meeting, startedAt: Date(), duration: 1_200, state: .transcribing)
        try leftInIndex(recording)
        let speech = ScriptedSpeech([.success("Quarterly planning.")])
        let background = FakeBackgroundTime()

        let model = makeModel(speech, backgroundTime: background)
        try? await Task.sleep(for: .milliseconds(100))
        #expect(speech.callCount == 0)
        #expect(model.recordings.first { $0.id == recording.id }?.state == .transcriptionFailed(.appClosed))

        model.becameActive()
        await eventually { model.saved.contains { $0.id == recording.sessionID } }

        #expect(speech.callCount == 1)
        #expect(model.saved.contains { $0.id == recording.sessionID })
        #expect(!model.recordings.contains { $0.id == recording.id })
        #expect(background.grants.count == 1)
        #expect(background.active.isEmpty)
    }

    @Test func theLaunchRetryIsUsedUpOnlyWhenItRuns() async throws {
        let recording = Recording(kind: .meeting, startedAt: Date(), duration: 1_200, state: .transcribing)
        try leftInIndex(recording)
        let speech = ScriptedSpeech([.failure(.recognitionFailed)])

        let model = launch(speech)
        await eventually { model.recordings.first { $0.id == recording.id }?.state == .transcriptionFailed(.recognitionFailed) }

        let retried = try #require(model.recordings.first { $0.id == recording.id })
        #expect(retried.retriedAtLaunch)
    }

    @Test func aLaunchThatNeverCameOnScreenLeavesTheRetryForTheNext() async throws {
        let recording = Recording(kind: .meeting, startedAt: Date(), duration: 1_200, state: .transcribing)
        try leftInIndex(recording)
        let first = ScriptedSpeech([])
        _ = makeModel(first)
        #expect(first.callCount == 0)

        let speech = ScriptedSpeech([.success("Quarterly planning.")])
        let model = launch(speech)
        await eventually { model.saved.contains { $0.id == recording.sessionID } }

        #expect(speech.callCount == 1)
        #expect(model.saved.contains { $0.id == recording.sessionID })
    }

    @Test func anOldRecordingClosedMidTranscriptIsLeftForTheUser() async throws {
        let startedAt = Date().addingTimeInterval(-CaptureModel.launchRetryWindow - 60)
        let recording = Recording(kind: .meeting, startedAt: startedAt, duration: 1_200, state: .transcriptionFailed(.appClosed))
        try leftInIndex(recording)
        let speech = ScriptedSpeech([.success("never")])

        let model = launch(speech)
        try? await Task.sleep(for: .milliseconds(100))

        #expect(speech.callCount == 0)
        #expect(model.recordings.first { $0.id == recording.id }?.state == .transcriptionFailed(.appClosed))
    }

    @Test func aLaunchRetryWaitsForAKeyboardDictation() async throws {
        let recording = Recording(kind: .meeting, startedAt: Date(), duration: 1_200, state: .transcribing)
        try leftInIndex(recording)
        let speech = ScriptedSpeech([.success("Quarterly planning.")])
        let model = makeModel(speech)
        let dictation = Flag(true)
        model.isDictationPending = { dictation.value }

        model.becameActive()
        try? await Task.sleep(for: .milliseconds(150))
        #expect(speech.callCount == 0)

        dictation.value = false
        await eventually { speech.callCount == 1 }
        #expect(speech.callCount == 1)
    }

    @Test func aRecordingThatClosedTheAppTwiceStaysFailed() async throws {
        var recording = Recording(kind: .meeting, startedAt: Date(), duration: 1_200, state: .transcribing)
        recording.retriedAtLaunch = true
        try leftInIndex(recording)
        let speech = ScriptedSpeech([.success("never")])

        let model = launch(speech)
        try? await Task.sleep(for: .milliseconds(100))

        #expect(speech.callCount == 0)
        #expect(model.recordings.first { $0.id == recording.id }?.state == .transcriptionFailed(.appClosed))
    }

    @Test func eachTranscriptionHoldsBackgroundTimeUntilItEnds() async throws {
        let (hold, release) = AsyncStream<Void>.makeStream()
        let speech = ScriptedSpeech([.success("Ask about the boiler.")], holdFirst: hold)
        let background = FakeBackgroundTime()
        try leftInIndex(Recording(kind: .voiceNote, startedAt: Date(), duration: 8, state: .transcribing))

        let model = launch(speech, backgroundTime: background)
        await eventually { speech.callCount == 1 }
        #expect(background.active.count == 1)

        release.finish()
        await eventually { !model.saved.isEmpty }
        #expect(background.active.isEmpty)
    }

    @Test func runningOutOfBackgroundTimeMarksTheCardStaleBeforeTheGrantEnds() async throws {
        let (hold, release) = AsyncStream<Void>.makeStream()
        let speech = ScriptedSpeech([.failure(.recognitionFailed)], holdFirst: hold)
        let background = FakeBackgroundTime()
        let recording = Recording(kind: .meeting, startedAt: Date(), duration: 600, state: .transcribing)
        try leftInIndex(recording)
        let model = launch(speech, backgroundTime: background)
        let card = FakeCard()
        model.savedActivities[recording.id] = card
        await eventually { speech.callCount == 1 }

        let expiredAt = Date()
        await background.expireActive()

        let stale = try #require(card.staleDates.last)
        #expect(abs(stale.timeIntervalSince(expiredAt)) < 1)
        release.finish()
    }

    @Test func leavingTheAppTellsTheCardWhenItWillBeStale() async throws {
        let background = FakeBackgroundTime()
        background.remaining = 25
        let model = makeModel(ScriptedSpeech([]), backgroundTime: background)
        let card = FakeCard()
        model.savedActivities[UUID()] = card

        let leftAt = Date()
        model.enteredBackground()
        await eventually { !card.staleDates.isEmpty }

        let stale = try #require(card.staleDates.first)
        #expect(abs(stale.timeIntervalSince(leftAt.addingTimeInterval(25))) < 1)

        model.becameActive()
        #expect(card.refreshes == 1)
    }

    @Test func aTranscriptStoppedByTheBackgroundLimitRunsAgainOnScreen() async throws {
        let (hold, release) = AsyncStream<Void>.makeStream()
        let speech = ScriptedSpeech([.failure(.recognitionFailed), .success("Tell Sam the venue moved.")], holdFirst: hold)
        let background = FakeBackgroundTime()
        let recording = Recording(kind: .voiceNote, startedAt: Date(), duration: 11, state: .transcribing)
        try leftInIndex(recording)

        let model = launch(speech, backgroundTime: background)
        await eventually { speech.callCount == 1 }
        await background.expireActive()
        release.finish()
        try? await Task.sleep(for: .milliseconds(100))

        // Not failed: still waiting, so a launch would retry it too if iOS ended the app.
        #expect(speech.callCount == 1)
        #expect(model.recordings.first { $0.id == recording.id }?.state == .transcribing)

        model.becameActive()
        await eventually { model.saved.contains { $0.id == recording.sessionID } }
        #expect(speech.callCount == 2)
        #expect(model.saved.contains { $0.id == recording.sessionID })
    }

    @Test func aFailureOnScreenIsStillAFailure() async throws {
        let speech = ScriptedSpeech([.failure(.noSpeech)])
        let recording = Recording(kind: .voiceNote, startedAt: Date(), duration: 3, state: .transcribing)
        try leftInIndex(recording)

        let model = launch(speech)
        await eventually { model.recordings.first { $0.id == recording.id }?.state == .transcriptionFailed(.noSpeech) }

        #expect(model.recordings.first { $0.id == recording.id }?.state == .transcriptionFailed(.noSpeech))
    }

    // MARK: Leftovers from a previous process

    @Test func launchWithdrawsALeftoverInterruptionNotice() {
        let notice = FakeNotice()
        _ = makeModel(ScriptedSpeech([]), notice: notice)
        #expect(notice.log == ["withdraw"])
    }

    @Test func theRecordMeetingControlIsClearedAtLaunch() {
        MeetingControl.isRecording = true
        defer { MeetingControl.isRecording = false }

        _ = makeModel(ScriptedSpeech([]))

        #expect(!MeetingControl.isRecording)
    }

    // MARK: Library failures

    @Test func aLibraryFromANewerVersionAsksForAnUpdate() throws {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        _ = try LibraryStore(databaseURL: databaseURL, recordings: RecordingStore(directory: recordingsDirectory), phoneID: nil)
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
