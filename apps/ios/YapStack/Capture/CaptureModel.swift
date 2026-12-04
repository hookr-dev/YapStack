import AVFoundation
import Observation
import YapCore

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

/// Owns the one recording in progress and the list of saved recordings.
/// Audio-first: the recording's index entry and audio file exist before the first sample,
/// and transcription only starts after Stop.
@Observable @MainActor
final class CaptureModel {
    private(set) var recordings: [Recording] = []
    private(set) var capture: ActiveCapture?
    var problem: CaptureProblem?

    /// Nil until the on-device speech model ships. Without it, recordings keep their audio and say so.
    let transcriber: (any Transcriber)?
    let store: RecordingStore
    let journal: RecordingJournal

    @ObservationIgnored private var recorder: AVAudioRecorder?
    @ObservationIgnored private var saveTimer: Timer?
    @ObservationIgnored private var interruptionObserver: NSObjectProtocol?
    /// Set across the permission prompt so a double tap can't start two recorders.
    @ObservationIgnored private var isStarting = false
    private let notice = InterruptionNotice()

    private static let saveTickInterval: TimeInterval = 15

    init(directory: URL, transcriber: (any Transcriber)?) {
        store = RecordingStore(directory: directory)
        journal = RecordingJournal(directory: directory)
        self.transcriber = transcriber
        notice.withdraw()
        do {
            for var recording in try store.recoverInterrupted() {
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
        Task { await transcribe(recording) }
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
        Task { await transcribe(recording) }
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

    private func transcribe(_ recording: Recording) async {
        var recording = recording
        guard let transcriber else {
            recording.state = .transcriptionFailed(.engineNotInstalled)
            log(.transcriptionFailed(.engineNotInstalled), recording.id)
            save(recording)
            return
        }
        do {
            recording.state = .transcribed(text: try await transcriber.transcribe(audioAt: store.audioURL(for: recording)))
            log(.transcribed, recording.id)
        } catch {
            recording.state = .transcriptionFailed(error)
            log(.transcriptionFailed(error), recording.id)
        }
        save(recording)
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
