import AVFoundation
import Observation
import YapCore
import YapSpeech

enum PauseReason {
    case user
    case interruption
}

struct ActiveCapture: Identifiable {
    var recording: Recording
    var pause: PauseReason?

    var id: UUID { recording.id }
}

enum CaptureProblem: String, Identifiable {
    case microphoneDenied
    case recorderFailed
    case storageFailed

    var id: String { rawValue }

    var title: String {
        switch self {
        case .microphoneDenied: "Microphone access is off"
        case .recorderFailed: "Couldn't start recording"
        case .storageFailed: "Couldn't save the recording list"
        }
    }

    var message: String {
        switch self {
        case .microphoneDenied: "Allow YapStack to use the microphone in Settings, then try again."
        case .recorderFailed: "Another app may be using the microphone. Try again in a moment."
        case .storageFailed: "Your audio is still on this iPhone. Free some space, then reopen YapStack."
        }
    }
}

/// The on-device speech model's download, which the user starts after seeing its size and host.
enum SpeechModelStatus: Equatable {
    case notDownloaded
    case downloading(fraction: Double)
    case downloadFailed(ModelInstallFailure)
    case ready
}

/// Owns the one recording in progress, the list of saved recordings and their transcription.
/// Audio-first: the recording's index entry and audio file exist before the first sample,
/// and transcription only starts after Stop, one recording at a time.
@Observable @MainActor
final class CaptureModel {
    private(set) var recordings: [Recording] = []
    private(set) var capture: ActiveCapture?
    private(set) var speechModel: SpeechModelStatus
    var problem: CaptureProblem?

    let speechInstaller: ModelInstaller
    let transcriber: any Transcriber
    let store: RecordingStore
    let journal: RecordingJournal

    @ObservationIgnored private var recorder: AVAudioRecorder?
    @ObservationIgnored private var saveTimer: Timer?
    @ObservationIgnored private var interruptionObserver: NSObjectProtocol?
    /// Set across the permission prompt so a double tap can't start two recorders.
    @ObservationIgnored private var isStarting = false
    @ObservationIgnored private var transcriptionQueue: [Recording.ID] = []
    @ObservationIgnored private var isDrainingQueue = false
    private let notice = InterruptionNotice()

    private static let saveTickInterval: TimeInterval = 15

    init(directory: URL, speechInstaller: ModelInstaller, transcriber: any Transcriber) {
        store = RecordingStore(directory: directory)
        journal = RecordingJournal(directory: directory)
        self.speechInstaller = speechInstaller
        self.transcriber = transcriber
        speechModel = speechInstaller.isInstalled ? .ready : .notDownloaded
        notice.withdraw()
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
    }

    func authorizeNotices() async {
        await notice.authorize()
    }

    var elapsed: TimeInterval { recorder?.currentTime ?? 0 }

    /// The input level from 0 to 1, read by the recorder's meter.
    func level() -> Double {
        guard let recorder, recorder.isRecording else { return 0 }
        recorder.updateMeters()
        let decibels = Double(recorder.averagePower(forChannel: 0))
        return min(max((decibels + 50) / 50, 0), 1)
    }

    func start(_ kind: RecordingKind) async {
        guard capture == nil, !isStarting else { return }
        isStarting = true
        defer { isStarting = false }
        guard await AVAudioApplication.requestRecordPermission() else {
            log(.microphoneDenied, nil)
            problem = .microphoneDenied
            return
        }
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
        observeInterruptions()
        notice.arm()
        saveTimer = Timer.scheduledTimer(withTimeInterval: Self.saveTickInterval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.saveTick() }
        }
    }

    func pause() {
        guard let recorder, capture?.pause == nil else { return }
        recorder.pause()
        capture?.pause = .user
        log(.pausedByUser, capture?.recording.id)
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
        capture?.pause = nil
        log(.resumed, capture?.recording.id)
    }

    func stop() {
        guard var recording = capture?.recording, let recorder else { return }
        recording.duration = recorder.currentTime
        recorder.stop()
        endCapture()
        log(.stopped, recording.id)
        save(recording)
        enqueueTranscription(recording)
    }

    func cancel() {
        guard let recording = capture?.recording, let recorder else { return }
        recorder.stop()
        endCapture()
        do {
            recordings = try store.delete(recording)
        } catch {
            problem = .storageFailed
        }
        log(.cancelled, recording.id)
    }

    func transcribeAgain(_ recording: Recording) {
        enqueueTranscription(recording)
    }

    /// Downloads the speech model, then transcribes every recording that was waiting for it.
    func downloadSpeechModel() async {
        switch speechModel {
        case .downloading, .ready: return
        case .notDownloaded, .downloadFailed: break
        }
        speechModel = .downloading(fraction: 0)
        do {
            try await speechInstaller.install { fraction in
                Task { @MainActor [weak self] in
                    guard let self, case .downloading = speechModel else { return }
                    speechModel = .downloading(fraction: fraction)
                }
            }
        } catch {
            speechModel = .downloadFailed(error)
            return
        }
        speechModel = .ready
        for recording in recordings where recording.state == .transcriptionFailed(.speechModelMissing) {
            enqueueTranscription(recording)
        }
    }

    func delete(_ recording: Recording) {
        do {
            recordings = try store.delete(recording)
        } catch {
            problem = .storageFailed
        }
    }

    func journalEntries() -> [JournalEntry] {
        (try? journal.entries()) ?? []
    }

    /// Marks the recording `transcribing` and runs the queue. One transcription at a time keeps
    /// a single model in memory.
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

    private func transcribe(_ recording: Recording) async {
        let state: RecordingState
        do {
            state = .transcribed(text: try await transcriber.transcribe(audioAt: store.audioURL(for: recording)))
            log(.transcribed, recording.id)
        } catch {
            state = .transcriptionFailed(error)
            log(.transcriptionFailed(error), recording.id)
        }
        // Deleted while it was transcribing.
        guard var current = recordings.first(where: { $0.id == recording.id }) else { return }
        current.state = state
        save(current)
    }

    private func saveTick() {
        guard let recorder, var recording = capture?.recording else { return }
        recording.duration = recorder.currentTime
        capture?.recording = recording
        save(recording)
        notice.arm()
    }

    private func endCapture() {
        saveTimer?.invalidate()
        saveTimer = nil
        if let interruptionObserver {
            NotificationCenter.default.removeObserver(interruptionObserver)
        }
        interruptionObserver = nil
        notice.withdraw()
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
        switch type {
        case .began where capture?.pause == nil:
            capture?.pause = .interruption
            log(.pausedByInterruption, capture?.recording.id)
        case .ended where shouldResume && capture?.pause == .interruption:
            resume()
        default:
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
}
#endif
