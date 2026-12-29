import AVFoundation
import Observation
import os
import UIKit
import YapCore
import YapLibrary
import YapSpeech

/// The stretch an interruption took out of a recording, named after recording resumes.
struct CaptureGap: Equatable {
    let at: TimeInterval
    let length: TimeInterval
}

struct ActiveCapture: Identifiable {
    var recording: Recording
    var pause: PauseReason?
    var gap: CaptureGap?

    var id: UUID { recording.id }
}

enum CaptureProblem: Identifiable, Equatable {
    case microphoneDenied
    case recorderFailed
    case storageFailed
    case library(LibraryFailure)
    case dictationsNotSaved

    var id: String { "\(title) \(message)" }

    var title: String {
        switch self {
        case .microphoneDenied: "Microphone access is off"
        case .recorderFailed: "Couldn't start recording"
        case .storageFailed: "Couldn't save the recording list"
        case let .library(failure): failure.title
        case .dictationsNotSaved: "Some dictations aren't in your history"
        }
    }

    var message: String {
        switch self {
        case .microphoneDenied: "Allow YapStack to use the microphone in Settings, then try again."
        case .recorderFailed: "Another app may be using the microphone. Try again in a moment."
        case .storageFailed: "Your audio is still on this iPhone. Free some space, then reopen YapStack."
        case let .library(failure): failure.message
        case .dictationsNotSaved: "They're still on this iPhone, and YapStack will keep trying. Free some space if this keeps happening."
        }
    }
}

/// Why the library database failed, sorted into what the user can do about it. The database's
/// own words go to the log, not the screen.
enum LibraryFailure: Error, Equatable {
    /// A newer version of YapStack saved the library.
    case newerVersion
    case storageFull
    case other

    init(_ error: any Error) {
        let detail = if case let LibraryError.Failed(message) = error { message } else { String(describing: error) }
        Logger(subsystem: "dev.yapstack.app", category: "library").error("\(detail, privacy: .public)")
        self = if detail.contains("newer than this version") {
            .newerVersion
        } else if detail.localizedCaseInsensitiveContains("disk is full") || detail.localizedCaseInsensitiveContains("no space left") {
            .storageFull
        } else {
            .other
        }
    }

    var title: String {
        switch self {
        case .newerVersion: "Update YapStack"
        case .storageFull: "iPhone storage is full"
        case .other: "Something went wrong with your library"
        }
    }

    var message: String {
        switch self {
        case .newerVersion: "A newer version of YapStack saved your library. Update YapStack to open it."
        case .storageFull: "Your recordings and transcripts are still on this iPhone. Free some space, then reopen YapStack."
        case .other: "Your recordings and transcripts are still on this iPhone. Reopen YapStack to try again."
        }
    }
}

/// What a library search found, and why it found nothing in the library when that failed.
struct LibrarySearch {
    var matches: [(item: LibraryEntry, snippet: String?)]
    var failure: LibraryFailure?
}

/// The on-device speech model's download, which the user starts after seeing its size and host.
enum SpeechModelStatus: Equatable {
    case notDownloaded
    case downloading(fraction: Double)
    case downloadFailed(ModelInstallFailure)
    case ready
}

/// A moment the user should feel. The model raises it where the event happens; the app plays it.
enum Haptic {
    case captureStarted
    case captureStopped
    case pauseToggled
    case discarded
    case interrupted
    case failed
    case speechModelReady
}

/// A haptic plus a serial, so the same haptic twice in a row still plays twice.
struct HapticCue: Equatable {
    let haptic: Haptic
    let serial: Int
}

/// Owns the one recording in progress, the recordings waiting for a transcript, and the library.
/// Audio-first: the recording's index entry and audio file exist before the first sample,
/// and transcription only starts after Stop, one recording at a time. A finished transcript
/// moves from the device-local index into the library database.
@Observable @MainActor
final class CaptureModel {
    /// The device-local index: recordings on their way to a transcript.
    private(set) var recordings: [Recording] = []
    /// Sessions in the library database, newest first.
    private(set) var saved: [LibraryEntry] = []
    /// The keyboard's dictations in the library, newest first.
    private(set) var dictations: [DictationEntry] = []
    private(set) var capture: ActiveCapture?
    private(set) var speechModel: SpeechModelStatus
    /// The newest smoothed input levels, oldest first, sampled at the shared UI rate.
    private(set) var levels = CaptureModel.silentLevels
    private(set) var hapticCue: HapticCue?
    var problem: CaptureProblem? {
        didSet {
            if let problem, problem != .microphoneDenied { play(.failed) }
        }
    }

    let speechInstaller: ModelInstaller
    let transcription: TranscriptionScheduler
    let store: RecordingStore
    let journal: RecordingJournal
    /// Nil when the database couldn't open; transcripts then stay in the index until it can.
    let library: LibraryStore?
    /// Why the database couldn't open, when `library` is nil.
    private(set) var libraryOpenFailure: LibraryFailure?

    @ObservationIgnored private var recorder: AVAudioRecorder?
    @ObservationIgnored private var saveTimer: Timer?
    @ObservationIgnored private var levelTimer: Timer?
    @ObservationIgnored private var envelope = LevelEnvelope()
    @ObservationIgnored private var interruptionBegan: (elapsed: TimeInterval, date: Date)?
    @ObservationIgnored private var interruptionObserver: NSObjectProtocol?
    /// Set across the permission prompt so a double tap can't start two recorders.
    @ObservationIgnored private var isStarting = false
    @ObservationIgnored private var transcriptionQueue: [Recording.ID] = []
    @ObservationIgnored private var isDrainingQueue = false
    @ObservationIgnored private let watch: InterruptionWatch
    @ObservationIgnored private let backgroundTime: any BackgroundTime
    /// Transcriptions held until the app is on screen with no dictation starting: launch retries,
    /// and ones that failed after iOS took the app's background time.
    @ObservationIgnored private var heldBack: [Recording.ID] = []
    @ObservationIgnored private var heldBackRun: Task<Void, Never>?
    /// How long held-back work waits after the app comes on screen, and between checks while a
    /// dictation runs, so a keyboard request that opened the app goes first.
    @ObservationIgnored var heldBackDelay: Duration = .seconds(2)
    /// Whether a keyboard dictation is starting or running; held-back work waits for it.
    @ObservationIgnored var isDictationPending: @MainActor () -> Bool = { false }
    /// Whether the app is on screen now.
    @ObservationIgnored var isOnScreen: @MainActor () -> Bool = { UIApplication.shared.applicationState == .active }
    @ObservationIgnored private var activity = CaptureActivity()
    /// Stopped recordings whose Live Activity waits for the transcript.
    @ObservationIgnored var savedActivities: [Recording.ID: any TranscriptCard] = [:]
    /// Runs before a recording takes the microphone, so the dictation session can release it.
    @ObservationIgnored var onWillCapture: () -> Void = {}
    /// The keyboard finished a dictation while the app runs: it joins the library at once.
    @ObservationIgnored private var dictationObserver: DarwinNotificationObserver?

    private static let saveTickInterval: TimeInterval = 15
    /// How recent a recording closed mid-transcript must be for a launch to retry it.
    static let launchRetryWindow: TimeInterval = 2 * 24 * 60 * 60
    static let silentLevels = [Double](repeating: 0, count: 32)

    init(
        directory: URL, databaseURL: URL, speechInstaller: ModelInstaller, transcription: TranscriptionScheduler,
        notice: any RecordingNotice = InterruptionNotice(), backgroundTime: any BackgroundTime = SystemBackgroundTime()
    ) {
        store = RecordingStore(directory: directory)
        journal = RecordingJournal(directory: directory)
        var openFailure: LibraryFailure?
        do {
            library = try LibraryStore(databaseURL: databaseURL, recordings: store, phoneID: PhoneIdentity().id())
        } catch {
            library = nil
            openFailure = LibraryFailure(error)
        }
        self.speechInstaller = speechInstaller
        self.transcription = transcription
        self.backgroundTime = backgroundTime
        speechModel = speechInstaller.isInstalled ? .ready : .notDownloaded
        watch = InterruptionWatch(notice: notice)
        // A fresh process holds no microphone, so nothing is recording: clear what a previous one
        // left behind, as `CaptureActivity.endLeftovers()` does for its Live Activity.
        watch.recorderStopped()
        MeetingControl.isRecording = false
        libraryOpenFailure = openFailure
        dictationObserver = DarwinNotificationObserver(name: DictationSignal.dictationRecorded) { [weak self] in
            Task { @MainActor in self?.reloadLibrary() }
        }
        do {
            for var recording in try store.recoverInterrupted() {
                guard recording.state == .interrupted else {
                    log(.transcriptionFailed(.appClosed), recording.id)
                    continue
                }
                log(.foundAfterUnexpectedExit, recording.id)
                if let file = try? AVAudioFile(forReading: store.audioURL(for: recording)) {
                    recording.duration = Double(file.length) / file.fileFormat.sampleRate
                    try store.upsert(recording)
                }
            }
            recordings = try store.load()
        } catch {
            problem = .storageFailed
        }
        if let libraryOpenFailure { problem = .library(libraryOpenFailure) }
        // The first launch with the database moves every finished transcript out of the index;
        // later launches finish any move a previous run was stopped in.
        moveTranscribedIntoLibrary()
        // iOS may have stopped the app mid-transcript in the background; try each such recording
        // once more, once the app is on screen, including one an earlier launch never got to.
        // One that closes the app again stays failed, and old ones are left for the user.
        let oldest = Date().addingTimeInterval(-Self.launchRetryWindow)
        heldBack = recordings.filter { $0.retriesAtLaunch && $0.startedAt > oldest }.map(\.id)
        _ = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.releaseSpeechModel() }
        }
        _ = NotificationCenter.default.addObserver(
            forName: UIApplication.didBecomeActiveNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.becameActive() }
        }
        _ = NotificationCenter.default.addObserver(
            forName: UIApplication.didEnterBackgroundNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.enteredBackground() }
        }
    }

    func authorizeNotices() async {
        await InterruptionNotice().authorize()
    }

    var elapsed: TimeInterval { recorder?.currentTime ?? 0 }

    func start(_ kind: RecordingKind) async {
        guard capture == nil, !isStarting else { return }
        isStarting = true
        defer { isStarting = false }
        guard await AVAudioApplication.requestRecordPermission() else {
            log(.microphoneDenied, nil)
            problem = .microphoneDenied
            return
        }
        onWillCapture()
        let recording = Recording(kind: kind, startedAt: Date())
        do {
            recordings = try store.upsert(recording)
        } catch {
            problem = .storageFailed
            return
        }
        do {
            let session = AVAudioSession.sharedInstance()
            try session.setCategory(.record, mode: .default)
            // iOS mutes haptics while the microphone records unless the app opts back in.
            try session.setAllowHapticsAndSystemSoundsDuringRecording(true)
            try session.setActive(true)
            let recorder = try AVAudioRecorder(url: store.audioURL(for: recording), settings: [
                AVFormatIDKey: kAudioFormatLinearPCM,
                AVSampleRateKey: 16_000,
                AVNumberOfChannelsKey: 1,
                AVLinearPCMBitDepthKey: 16,
                AVLinearPCMIsFloatKey: false,
            ])
            recorder.isMeteringEnabled = true
            guard recorder.record() else { throw CocoaError(.fileWriteUnknown) }
            self.recorder = recorder
        } catch {
            recordings = (try? store.delete(recording)) ?? recordings
            log(.recorderFailed, recording.id)
            problem = .recorderFailed
            return
        }
        capture = ActiveCapture(recording: recording)
        log(.started(kind), recording.id)
        play(.captureStarted)
        activity = CaptureActivity()
        activity.start(kind: kind.activityKind, startedAt: recording.startedAt, phase: .live(since: Date()))
        MeetingControl.isRecording = kind == .meeting
        observeInterruptions()
        watch.recorderRunning()
        saveTimer = Timer.scheduledTimer(withTimeInterval: Self.saveTickInterval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.saveTick() }
        }
        let levelTimer = Timer(timeInterval: AudioLevel.uiSampleInterval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.sampleLevel() }
        }
        // Common modes keep the level moving while Home scrolls.
        RunLoop.main.add(levelTimer, forMode: .common)
        self.levelTimer = levelTimer
    }

    func pause() {
        guard let recorder, capture?.pause == nil else { return }
        recorder.pause()
        capture?.pause = .user
        watch.recorderStopped()
        activity.update(.paused(elapsed: elapsed))
        log(.pausedByUser, capture?.recording.id)
        play(.pauseToggled)
    }

    func resume() {
        guard let recorder, capture?.pause != nil else { return }
        do {
            try AVAudioSession.sharedInstance().setActive(true)
        } catch {
            problem = .recorderFailed
            return
        }
        guard recorder.record() else {
            problem = .recorderFailed
            return
        }
        if capture?.pause == .interruption, let began = interruptionBegan {
            capture?.gap = CaptureGap(at: began.elapsed, length: Date().timeIntervalSince(began.date))
        }
        interruptionBegan = nil
        capture?.pause = nil
        watch.recorderRunning()
        envelope = LevelEnvelope()
        activity.update(.live(since: Date().addingTimeInterval(-elapsed)))
        log(.resumed, capture?.recording.id)
        play(.pauseToggled)
    }

    func stop() {
        guard var recording = capture?.recording, let recorder else { return }
        recording.duration = recorder.currentTime
        recorder.stop()
        activity.update(.saved(duration: recording.duration, transcript: .transcribing))
        savedActivities[recording.id] = activity
        endCapture()
        log(.stopped, recording.id)
        play(.captureStopped)
        save(recording)
        enqueueTranscription(recording)
    }

    func cancel() {
        guard let recording = capture?.recording, let recorder else { return }
        recorder.stop()
        activity.end(nil, dismissal: .immediate)
        endCapture()
        do {
            recordings = try store.delete(recording)
        } catch {
            problem = .storageFailed
        }
        log(.cancelled, recording.id)
        play(.discarded)
    }

    /// Takes what the keyboard or Keyboard dictation recorded but didn't turn into text (it was
    /// killed or interrupted, or recognition failed) and lists each as a keyboard recording,
    /// transcribed here.
    func pickUpKeyboardCaptures(from inbox: SealedAudioInbox? = .keyboardCaptures()) {
        guard let inbox else { return }
        for audio in inbox.pending() {
            let frames = inbox.frameCount(audio.id)
            guard frames > 0 else {
                inbox.discard(audio.id)
                continue
            }
            let recording = Recording(
                kind: .voiceNote, startedAt: audio.startedAt, duration: Double(frames) / Double(audio.sampleRate),
                state: .transcribing, origin: .keyboard
            )
            do {
                try FileManager.default.createDirectory(at: store.directory, withIntermediateDirectories: true)
                try inbox.exportCAF(audio, to: store.audioURL(for: recording))
            } catch {
                // Left in the inbox for the next launch.
                continue
            }
            save(recording)
            inbox.discard(audio.id)
            log(.pickedUpFromKeyboard, recording.id)
            enqueueTranscription(recording)
        }
    }

    func transcribeAgain(_ recording: Recording) {
        var recording = recording
        recording.retriedAtLaunch = false
        enqueueTranscription(recording)
    }

    /// Downloads the speech model, then transcribes every recording that was waiting for it.
    func downloadSpeechModel() async {
        switch speechModel {
        case .downloading, .ready: return
        case .notDownloaded, .downloadFailed: break
        }
        speechModel = .downloading(fraction: 0)
        // Leaving the app gives the download iOS's short background time; past that it pauses,
        // and trying again continues it.
        let grant = backgroundTime.begin("Download speech model") {}
        defer { grant.end() }
        do {
            try await speechInstaller.install { fraction in
                Task { @MainActor [weak self] in
                    guard let self, case .downloading = speechModel else { return }
                    speechModel = .downloading(fraction: fraction)
                }
            }
        } catch {
            speechModel = .downloadFailed(error)
            play(.failed)
            return
        }
        speechModel = .ready
        play(.speechModelReady)
        for recording in recordings where recording.state == .transcriptionFailed(.speechModelMissing) {
            enqueueTranscription(recording)
        }
    }

    /// Recordings waiting for a transcript, then the saved sessions. A recording still capturing
    /// isn't listed.
    var items: [LibraryEntry] {
        let savedIDs = Set(saved.map(\.id))
        let pending = recordings
            .filter { $0.state != .capturing && !savedIDs.contains($0.sessionID) }
            .map(LibraryEntry.init(pending:))
        return pending + saved
    }

    func setPinned(_ isPinned: Bool, _ item: LibraryEntry) {
        if let recording = item.pendingRecording {
            guard var current = recordings.first(where: { $0.id == recording.id }) else { return }
            current.isPinned = isPinned
            save(current)
            return
        }
        do {
            try library?.setPinned(isPinned, sessionID: item.id)
        } catch {
            problem = .library(LibraryFailure(error))
        }
        reloadLibrary()
    }

    func delete(_ item: LibraryEntry) {
        if let recording = item.pendingRecording {
            delete(recording)
            return
        }
        do {
            try library?.delete(sessionID: item.id)
        } catch {
            problem = .library(LibraryFailure(error))
        }
        reloadLibrary()
    }

    func delete(_ recording: Recording) {
        do {
            recordings = try store.delete(recording)
        } catch {
            problem = .storageFailed
        }
    }

    /// Full-text search over the library, plus a plain match over recordings not in it yet. Each
    /// match carries the words around it. A failed library search keeps the plain matches and
    /// says why the rest are missing.
    func search(_ query: String) async -> LibrarySearch {
        let pending = LibrarySections.pendingMatches(items, query: query).map { (item: $0, snippet: String?.none) }
        guard let library else { return LibrarySearch(matches: pending, failure: libraryOpenFailure ?? .other) }
        let found: Result<[SearchMatch], LibraryFailure> = await Task.detached {
            do { return .success(try library.search(query)) } catch { return .failure(LibraryFailure(error)) }
        }.value
        switch found {
        case let .success(matches):
            let byID = Dictionary(saved.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
            return LibrarySearch(
                matches: pending + matches.compactMap { match in byID[match.sessionId].map { (item: $0, snippet: match.snippet) } },
                failure: nil
            )
        case let .failure(failure):
            return LibrarySearch(matches: pending, failure: failure)
        }
    }

    func journalEntries() -> [JournalEntry] {
        (try? journal.entries()) ?? []
    }

    /// Marks the recording `transcribing` and runs the queue. Each recording waits in the shared
    /// backlog lane, behind any dictation.
    private func enqueueTranscription(_ recording: Recording) {
        guard !transcriptionQueue.contains(recording.id) else { return }
        var recording = recording
        recording.state = .transcribing
        save(recording)
        transcriptionQueue.append(recording.id)
        guard !isDrainingQueue else { return }
        isDrainingQueue = true
        Task {
            while !transcriptionQueue.isEmpty {
                let id = transcriptionQueue.removeFirst()
                guard let next = recordings.first(where: { $0.id == id }) else { continue }
                await transcribe(next)
            }
            isDrainingQueue = false
        }
    }

    /// Runs under a background-time grant, so leaving the app doesn't stop a short transcript.
    /// When iOS takes the time back first, the Live Activity says to open the app, and a
    /// transcript that fails because of it runs again once the app is back on screen.
    private func transcribe(_ recording: Recording) async {
        let expiry = Expiry()
        let grant = backgroundTime.begin("Transcribe recording") { [weak self] in
            expiry.happened = true
            await self?.ranOutOfBackgroundTime()
        }
        defer { grant.end() }
        // Started in the background, as after a Stop on the Lock Screen: the grant's time is known now.
        if !isOnScreen() { enteredBackground() }
        let state: RecordingState
        do {
            state = .transcribed(text: try await transcription.transcribe(audioAt: store.audioURL(for: recording), lane: .backlog))
            log(.transcribed, recording.id)
        } catch {
            if expiry.happened, error != .speechModelMissing, recordings.contains(where: { $0.id == recording.id }) {
                // Still `transcribing` in the index: a launch retries it if iOS ends the app first.
                heldBack.append(recording.id)
                if isOnScreen() { runHeldBack() }
                return
            }
            state = .transcriptionFailed(error)
            log(.transcriptionFailed(error), recording.id)
            if error != .speechModelMissing { play(.failed) }
        }
        // Deleted while it was transcribing.
        guard var current = recordings.first(where: { $0.id == recording.id }) else { return }
        current.state = state
        let moved = if case .transcribed = state { moveIntoLibrary(current) } else { false }
        if !moved { save(current) }
        let transcript: CaptureActivityAttributes.TranscriptStatus = if case .transcribed = state { .ready } else { .failed }
        savedActivities.removeValue(forKey: recording.id)?.end(
            .saved(duration: current.duration, transcript: transcript),
            dismissal: .after(Date().addingTimeInterval(CaptureActivity.savedCardLifetime))
        )
    }

    /// Set when iOS took back the background time a transcription held.
    private final class Expiry {
        var happened = false
    }

    /// Waits for each card to take the update, so it lands before iOS suspends the app.
    private func ranOutOfBackgroundTime() async {
        let now = Date()
        for card in savedActivities.values { await card.markStale(at: now) }
    }

    /// Leaving the app with transcripts on the way: each card turns stale by itself when the
    /// background time runs out, even if the app is suspended before it can say so.
    func enteredBackground() {
        guard !savedActivities.isEmpty else { return }
        let staleAt = Date().addingTimeInterval(min(backgroundTime.remaining, CaptureActivity.transcribingFloor))
        for card in savedActivities.values {
            Task { await card.markStale(at: staleAt) }
        }
    }

    /// Back on screen: the waiting cards say "Transcribing" again, and held-back work runs.
    func becameActive() {
        for card in savedActivities.values { card.refresh() }
        runHeldBack()
    }

    /// Queues the held-back transcriptions after `heldBackDelay`, and only once no dictation is
    /// starting or running, since a running transcription would hold the dictation up.
    private func runHeldBack() {
        guard heldBackRun == nil, !heldBack.isEmpty else { return }
        heldBackRun = Task { [weak self] in
            guard let delay = self?.heldBackDelay else { return }
            try? await Task.sleep(for: delay)
            while let self, isDictationPending() {
                try? await Task.sleep(for: heldBackDelay)
            }
            guard let self else { return }
            heldBackRun = nil
            let waiting = heldBack
            heldBack = []
            for id in waiting {
                guard var recording = recordings.first(where: { $0.id == id }) else { continue }
                // Marked only now that it runs, so a launch that never came on screen doesn't use it up.
                if recording.retriesAtLaunch { recording.retriedAtLaunch = true }
                enqueueTranscription(recording)
            }
        }
    }

    private func releaseSpeechModel() {
        Task {
            guard await transcription.unloadIfIdle() else { return }
            log(.speechModelUnloadedForMemory, nil)
        }
    }

    private func saveTick() {
        guard let recorder, var recording = capture?.recording else { return }
        recording.duration = recorder.currentTime
        capture?.recording = recording
        save(recording)
        watch.tick()
    }

    /// Feeds the recorder's average power, an RMS level in dBFS, through the shared envelope.
    private func sampleLevel() {
        guard let recorder, capture?.pause == nil else { return }
        recorder.updateMeters()
        let rms = pow(10, Double(recorder.averagePower(forChannel: 0)) / 20)
        levels.removeFirst()
        levels.append(envelope.feed(rms: rms, seconds: AudioLevel.uiSampleInterval))
        activity.feed(levels[levels.count - 1], at: Date())
    }

    private func play(_ haptic: Haptic) {
        hapticCue = HapticCue(haptic: haptic, serial: (hapticCue?.serial ?? 0) + 1)
    }

    private func endCapture() {
        saveTimer?.invalidate()
        saveTimer = nil
        levelTimer?.invalidate()
        levelTimer = nil
        levels = Self.silentLevels
        envelope = LevelEnvelope()
        interruptionBegan = nil
        if let interruptionObserver {
            NotificationCenter.default.removeObserver(interruptionObserver)
        }
        interruptionObserver = nil
        watch.recorderStopped()
        MeetingControl.isRecording = false
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        recorder = nil
        capture = nil
    }

    private func observeInterruptions() {
        interruptionObserver = NotificationCenter.default.addObserver(
            forName: AVAudioSession.interruptionNotification,
            object: AVAudioSession.sharedInstance(),
            queue: .main
        ) { [weak self] notification in
            let info = notification.userInfo
            let type = (info?[AVAudioSessionInterruptionTypeKey] as? UInt).flatMap(AVAudioSession.InterruptionType.init)
            let options = AVAudioSession.InterruptionOptions(rawValue: info?[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0)
            MainActor.assumeIsolated {
                self?.handleInterruption(type, shouldResume: options.contains(.shouldResume))
            }
        }
    }

    private func handleInterruption(_ type: AVAudioSession.InterruptionType?, shouldResume: Bool) {
        switch InterruptionStep(began: type.map { $0 == .began }, shouldResume: shouldResume, pausedBy: capture?.pause) {
        case .pause:
            interruptionBegan = (elapsed, Date())
            capture?.pause = .interruption
            watch.recorderStopped()
            activity.update(.paused(elapsed: elapsed))
            log(.pausedByInterruption, capture?.recording.id)
            play(.interrupted)
        case .resume:
            resume()
        case .ignore:
            break
        }
    }

    private func save(_ recording: Recording) {
        do {
            recordings = try store.upsert(recording)
        } catch {
            problem = .storageFailed
        }
    }

    /// Saves a transcribed recording to the library database. False when it couldn't, so the
    /// caller keeps it in the index and the next launch tries again.
    private func moveIntoLibrary(_ recording: Recording) -> Bool {
        guard let library else { return false }
        do {
            try library.save(recording)
        } catch {
            problem = .library(LibraryFailure(error))
            return false
        }
        recordings = (try? store.load()) ?? recordings.filter { $0.id != recording.id }
        reloadLibrary()
        return true
    }

    private func moveTranscribedIntoLibrary() {
        guard let library else { return }
        do {
            try library.importTranscribed()
        } catch {
            problem = .library(LibraryFailure(error))
        }
        recordings = (try? store.load()) ?? recordings
        reloadLibrary()
    }

    /// Creates a typed note and returns its id, or nil when the library couldn't take it.
    func createTypedNote() -> LibraryEntry.ID? {
        guard let library else {
            problem = .library(libraryOpenFailure ?? .other)
            return nil
        }
        do {
            let id = try library.createTypedNote()
            reloadLibrary()
            return id
        } catch {
            problem = .library(LibraryFailure(error))
            return nil
        }
    }

    func rename(_ item: LibraryEntry, to title: String) {
        do {
            try library?.rename(sessionID: item.id, to: title)
        } catch {
            problem = .library(LibraryFailure(error))
        }
        reloadLibrary()
    }

    /// Reads the library again, after a write here or elsewhere, such as a saved note.
    func reloadLibrary() {
        guard let library else { return }
        importDictations(into: library)
        do {
            saved = try library.items()
            dictations = try library.dictations()
        } catch {
            problem = .library(LibraryFailure(error))
        }
    }

    /// Imports in a row that left a dictation in the outbox.
    private var dictationImportFailures = ConsecutiveFailures()

    /// Saves the keyboard's dictations. Recents hold what was inserted, so they fill from the same
    /// records, and the keyboard reloads them. The keyboard already added most of them to Recents
    /// when it inserted them, so a record replaces its entry rather than adding a second. A record
    /// that won't save stays in the outbox and never blocks the rest of the library; when that
    /// keeps happening, the user is told once.
    private func importDictations(into library: LibraryStore) {
        guard let outbox = DictationOutbox.shared() else { return }
        let report = library.importDictations(from: outbox)
        if dictationImportFailures.record(failed: report.failed > 0) { problem = .dictationsNotSaved }
        guard !report.added.isEmpty || !report.updated.isEmpty else { return }
        for record in report.added {
            try? DictationExchange()?.rememberOrReplace(record.output, createdAt: record.createdAt)
        }
        for record in report.updated {
            try? DictationExchange()?.replaceRecent(createdAt: record.createdAt, with: record.output)
        }
        DarwinNotificationObserver.post(DictationSignal.recentsChanged)
    }

    /// Puts the text first in the keyboard's Recents.
    func offerToKeyboard(_ text: String) {
        try? DictationExchange()?.remember(text)
        DarwinNotificationObserver.post(DictationSignal.recentsChanged)
    }

    func deleteDictation(_ id: DictationEntry.ID) {
        do {
            try library?.deleteDictation(id)
        } catch {
            problem = .library(LibraryFailure(error))
        }
        reloadLibrary()
    }

    private func log(_ event: JournalEvent, _ recordingID: UUID?) {
        try? journal.append(event, recordingID: recordingID)
    }
}

#if DEBUG
extension CaptureModel {
    /// Saves a 16 kHz mono .caf from elsewhere as a stopped voice note and transcribes it, so the
    /// simulator, which has no voice to record, can run the real path.
    func importForTranscription(from source: URL) -> Recording.ID? {
        guard let file = try? AVAudioFile(forReading: source) else { return nil }
        let recording = Recording(kind: .voiceNote, startedAt: Date(), duration: Double(file.length) / file.fileFormat.sampleRate)
        do {
            try FileManager.default.createDirectory(at: store.directory, withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: source, to: store.audioURL(for: recording))
        } catch {
            return nil
        }
        save(recording)
        enqueueTranscription(recording)
        return recording.id
    }

    /// Fills an empty library with one recording in each state, for screenshots.
    func seedLibrary() {
        guard recordings.isEmpty, saved.isEmpty else { return }
        let today = Calendar.current.startOfDay(for: Date())
        func at(_ dayOffset: Int, _ hour: Int, _ minute: Int) -> Date {
            today.addingTimeInterval(TimeInterval(dayOffset * 86_400 + hour * 3_600 + minute * 60))
        }
        let meeting = """
        Okay, let's start with the onboarding flow, since that's where most of the drop-off happened last week. \
        The download step is the big one. People see six hundred megabytes and stop. Right, and I think part of it \
        is that we never say why it's that large. If we explain that transcription happens on the phone, and nothing \
        gets uploaded, the size reads as a feature instead of a cost. Can we let people record before the model \
        finishes? The audio keeps, and the transcript catches up once it's ready.
        """
        let seeds = [
            Recording(kind: .voiceNote, startedAt: at(-6, 8, 40), duration: 38, state: .transcribed(text: "Ask the landlord about the boiler service before the cold snap.")),
            Recording(kind: .meeting, startedAt: at(-4, 16, 0), duration: 2_710, state: .transcribed(text: "Quarterly planning. Hiring stays flat; the launch moves to March."), isPinned: true),
            Recording(kind: .meeting, startedAt: at(-1, 10, 2), duration: 1_864, state: .transcriptionFailed(.recognitionFailed)),
            Recording(kind: .meeting, startedAt: at(-1, 15, 30), duration: 3_100, state: .interrupted),
            Recording(kind: .voiceNote, startedAt: at(-1, 18, 14), duration: 11, state: .transcribed(text: "Tell Sam the venue moved to the east hall.")),
            Recording(kind: .meeting, startedAt: at(0, 9, 30), duration: 1_622, state: .transcribing),
            Recording(kind: .voiceNote, startedAt: at(0, 11, 52), duration: 24, state: .transcribed(text: "Pick up the prints before six and ask about the mat size.")),
            Recording(kind: .meeting, startedAt: at(0, 14, 7), duration: 2_538, state: .transcribed(text: meeting)),
        ]
        for seed in seeds { save(seed) }
        let dictations = [
            DictationRecord(slotID: "1", slotName: "Dictate", raw: "running about ten minutes late so start without me",
                            output: "Running about ten minutes late, so start without me.", aiPrompt: nil, aiRewrote: false,
                            createdAt: at(0, 8, 51)),
            DictationRecord(slotID: "3", slotName: "Engineer",
                            raw: "um so the thing that keeps jobs from running twice we need that on the import worker actually no the export worker",
                            output: "Add the idempotency guard to the export worker so jobs can't run twice.",
                            aiPrompt: DictationSlot.defaults[2].prompt, aiRewrote: true, createdAt: at(0, 10, 18)),
        ]
        for record in dictations { try? DictationOutbox.shared()?.post(record) }
        moveTranscribedIntoLibrary()
    }
}
#endif
