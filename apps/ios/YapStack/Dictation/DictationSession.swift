import AVFoundation
import Observation
import os
import YapCore

/// The warm dictation session the keyboard dictates through. While it lasts the app holds the
/// microphone, with a Live Activity saying so, and keeps audio only between a request and its
/// Stop. The session mixes with other apps' audio throughout: dictations start and stop while the
/// app is in the background, where iOS lets an app mix but not pause others. The keyboard pauses
/// music itself (`OtherAudioPause`). The text is transcribed on this iPhone and posted to the
/// keyboard through the App Group.
@Observable @MainActor
final class DictationSession {
    /// Nil while there is no session.
    private(set) var state: DictationSessionState?

    private let transcription: TranscriptionScheduler
    @ObservationIgnored private let exchange: DictationExchange?
    @ObservationIgnored private let level = DarwinNotifyState(name: DictationSignal.level)
    @ObservationIgnored private let input: any DictationMicrophone
    /// Where audio that didn't become text goes, for the library to list and transcribe.
    @ObservationIgnored private let inbox: SealedAudioInbox?
    @ObservationIgnored private let temporary: URL
    @ObservationIgnored private var activity = CaptureActivity()
    @ObservationIgnored private var observers: [DarwinNotificationObserver] = []
    @ObservationIgnored private var timeout: Task<Void, Never>?
    @ObservationIgnored private var levelTimer: Timer?
    /// Read each time the session becomes ready, so a change in Settings applies from the next one.
    @ObservationIgnored private let length: () -> DictationSessionLength
    /// The arming in progress. A second Start or dictation while the permission prompt is up waits
    /// for it rather than opening the microphone again.
    @ObservationIgnored private var arming: Task<Bool, Never>?

    init(
        transcription: TranscriptionScheduler,
        exchange: DictationExchange? = DictationExchange(),
        input: any DictationMicrophone = DictationInput(),
        inbox: SealedAudioInbox? = .keyboardCaptures(),
        temporary: URL = .temporaryDirectory,
        length: @escaping () -> DictationSessionLength = { DictationSessionLength(in: KeyboardPreference.shared) }
    ) {
        self.transcription = transcription
        self.exchange = exchange
        self.input = input
        self.inbox = inbox
        self.temporary = temporary
        self.length = length
        // A session file left by a previous process describes a microphone nobody holds.
        exchange?.session.clear()
        DarwinNotificationObserver.post(DictationSignal.sessionChanged)
        // Audio it left when iOS ended it mid-dictation. This process hasn't recorded any yet.
        let files = (try? FileManager.default.contentsOfDirectory(at: temporary, includingPropertiesForKeys: nil)) ?? []
        for file in files where file.lastPathComponent.hasPrefix(Self.audioPrefix) && file.pathExtension == "caf" {
            try? FileManager.default.removeItem(at: file)
        }
    }

    /// The keyboard opened the app with a request: arm a session if needed, then dictate.
    func begin(_ request: DictationRequest) async {
        if state == nil {
            guard await armOnce() else {
                post(DictationResult(requestID: request.id, outcome: .failed(.microphoneUnavailable)))
                return
            }
        }
        if state?.requestID != nil { discard() }
        start(request.id)
    }

    /// Arms a session without dictating, from a control or a Shortcut, so the keyboard can
    /// dictate in place. An armed session restarts its countdown. False when the microphone
    /// couldn't be opened.
    func hold() async -> Bool {
        guard state == nil else {
            if case .ready = state { becomeReady() }
            return true
        }
        return await armOnce()
    }

    /// The keyboard can't dictate while a meeting or voice note holds the microphone.
    func refuse(_ request: DictationRequest, because failure: DictationFailure) {
        post(DictationResult(requestID: request.id, outcome: .failed(failure)))
    }

    func togglePause() {
        switch state {
        case let .dictating(id, startedAt):
            input.isPaused = true
            let elapsed = Date().timeIntervalSince(startedAt)
            publish(.paused(requestID: id, elapsed: elapsed))
            activity.update(.paused(elapsed: elapsed))
            stopLevel()
        case let .paused(id, elapsed):
            input.isPaused = false
            let since = Date().addingTimeInterval(-elapsed)
            publish(.dictating(requestID: id, startedAt: since))
            activity.update(.live(since: since))
            startLevel()
        default:
            break
        }
    }

    /// Releases the microphone. A dictation in progress is dropped; one already stopped still
    /// posts its text.
    func end() {
        guard let state else { return }
        if let id = state.requestID, state != .finishing(requestID: id) { discard() }
        timeout?.cancel()
        observers = []
        input.close()
        self.state = nil
        exchange?.session.clear()
        DarwinNotificationObserver.post(DictationSignal.sessionChanged)
        DictationSessionControl.reload()
        activity.end(nil, dismissal: .immediate)
        transcription.keepModelLoaded(false)
    }

    // MARK: Session

    private func armOnce() async -> Bool {
        if let arming { return await arming.value }
        let task = Task { await arm() }
        arming = task
        defer { arming = nil }
        return await task.value
    }

    private func arm() async -> Bool {
        guard await input.requestPermission() else { return false }
        input.onInterrupted = { [weak self] in self?.failInterruptedDictation() }
        do {
            try input.open()
        } catch {
            return false
        }
        observers = [
            DarwinNotificationObserver(name: DictationSignal.startRequested) { [weak self] in
                Task { @MainActor in self?.startPendingRequest() }
            },
            DarwinNotificationObserver(name: DictationSignal.stopRequested) { [weak self] in
                Task { @MainActor in self?.stop() }
            },
            DarwinNotificationObserver(name: DictationSignal.discardRequested) { [weak self] in
                Task { @MainActor in self?.discard() }
            },
            DarwinNotificationObserver(name: DictationSignal.pauseToggleRequested) { [weak self] in
                Task { @MainActor in self?.togglePause() }
            },
            DarwinNotificationObserver(name: DictationSignal.endRequested) { [weak self] in
                Task { @MainActor in self?.end() }
            },
        ]
        activity = CaptureActivity()
        activity.start(kind: .dictation, startedAt: Date(), phase: .ready(until: nil))
        becomeReady()
        DictationSessionControl.reload()
        // Loaded for the whole session, so Stop goes straight to recognition.
        transcription.keepModelLoaded(true)
        return true
    }

    /// Publishes the deadline the current length gives, or none for a session that lasts until the
    /// user ends it. Either way the session releases the microphone after `length.timeout`.
    private func becomeReady() {
        let length = length()
        let until = length.deadline(from: Date())
        publish(.ready(until: until))
        activity.update(.ready(until: until))
        timeout?.cancel()
        timeout = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(length.timeout))
            guard !Task.isCancelled, let self, case .ready = state else { return }
            end()
        }
    }

    private func publish(_ state: DictationSessionState) {
        self.state = state
        try? exchange?.session.write(state)
        DarwinNotificationObserver.post(DictationSignal.sessionChanged)
    }

    // MARK: Dictation

    /// The keyboard wrote its request and signalled; a warm session answers within its window.
    func startPendingRequest() {
        guard case .ready = state, let id = exchange?.pendingRequest.read() else { return }
        if let origin = exchange?.origin.read(), origin.requestID == id, origin.opensApp == true { return }
        start(id)
    }

    private func start(_ id: UUID) {
        guard case .ready = state else { return }
        do {
            // A call or a new audio device stopped it while nothing was being dictated.
            if !input.isRunning {
                // The keyboard is answered first: a restart can take longer than it waits.
                publish(.starting(requestID: id))
                try input.open()
            }
            try input.startWriting(to: audioURL(for: id))
        } catch {
            becomeReady()
            post(DictationResult(requestID: id, outcome: .failed(.microphoneUnavailable)))
            return
        }
        timeout?.cancel()
        let now = Date()
        publish(.dictating(requestID: id, startedAt: now))
        activity.update(.live(since: now))
        startLevel()
    }

    func stop() {
        guard let id = state?.requestID, let take = input.stopWriting() else { return }
        stopLevel()
        publish(.finishing(requestID: id))
        activity.update(.saved(duration: take.duration, transcript: .transcribing))
        let isPrivate = startedInPrivateField(id)
        Task {
            let url = audioURL(for: id)
            do throws(TranscriptionFailure) {
                let text = try await transcription.transcribe(audioAt: url, lane: .urgent)
                // The audio goes only once the keyboard can have the text. If the result can't be
                // written, the recording goes to the library instead, so the dictation isn't lost.
                if post(DictationResult(requestID: id, outcome: .transcribed(text, duration: take.duration))) {
                    try? FileManager.default.removeItem(at: url)
                } else {
                    recordUndelivered(id, audio: isPrivate ? drop(url) : save(take, at: url))
                }
            } catch {
                let isSilent = error == .noSpeech && take.peak < InKeyboardOutcome.voicedPeak
                let audio = isSilent || isPrivate ? drop(url) : save(take, at: url)
                if !post(DictationResult(requestID: id, outcome: .failed(.transcription(error, audio: audio)))) {
                    recordUndelivered(id, audio: audio)
                }
            }
            guard state == .finishing(requestID: id) else { return }
            becomeReady()
        }
    }

    /// The microphone stopped mid-dictation. The audio is incomplete, so it goes to the library and
    /// the keyboard is told why, instead of getting text that reads as the whole dictation.
    private func failInterruptedDictation() {
        guard let id = state?.requestID, let take = input.stopWriting() else { return }
        stopLevel()
        let url = audioURL(for: id)
        let audio = startedInPrivateField(id) ? drop(url) : save(take, at: url)
        becomeReady()
        post(DictationResult(requestID: id, outcome: .failed(.interrupted(audio: audio))))
    }

    private func startedInPrivateField(_ id: UUID) -> Bool {
        DictationOrigin.startedInPrivateField(id, stored: exchange?.origin.read())
    }

    /// The temporary file goes only once its copy is sealed.
    private func save(_ take: DictationTake, at url: URL) -> DictationAudio {
        guard take.duration >= TranscriptionScheduler.shortestAudio else { return drop(url) }
        guard let inbox, (try? inbox.save(recordingAt: url, startedAt: take.startedAt)) != nil else { return .notSaved }
        try? FileManager.default.removeItem(at: url)
        return .saved
    }

    private func drop(_ url: URL) -> DictationAudio {
        try? FileManager.default.removeItem(at: url)
        return .nothingToSave
    }

    func discard() {
        guard let id = state?.requestID else { return }
        _ = input.stopWriting()
        stopLevel()
        try? FileManager.default.removeItem(at: audioURL(for: id))
        becomeReady()
    }

    /// Leaves the result for the keyboard. False when it couldn't be written, which is logged.
    @discardableResult
    private func post(_ result: DictationResult) -> Bool {
        guard let exchange else { return false }
        do {
            try exchange.mailbox.post(result)
        } catch {
            Self.log.error("dictation result not written: \((error as NSError).domain, privacy: .public) \((error as NSError).code, privacy: .public)")
            return false
        }
        DarwinNotificationObserver.post(DictationSignal.resultPosted)
        return true
    }

    /// Tells the keyboard, once the session is ready again, what became of a dictation whose result
    /// couldn't be posted. Without this record it can't say the audio was kept.
    private func recordUndelivered(_ id: UUID, audio: DictationAudio) {
        do {
            try exchange?.undelivered.write(UndeliveredResult(requestID: id, audio: audio))
        } catch {
            Self.log.error("undelivered record not written: \((error as NSError).domain, privacy: .public) \((error as NSError).code, privacy: .public)")
        }
    }

    private static let log = Logger(subsystem: "dev.yapstack.app", category: "dictation-session")

    private static let audioPrefix = "dictation-"

    private func audioURL(for id: UUID) -> URL {
        temporary.appending(path: "\(Self.audioPrefix)\(id.uuidString).caf")
    }

    // MARK: Level

    /// Publishes the smoothed level at the shared UI rate: to the keyboard through notify state,
    /// and to the Live Activity, which folds it into coarse bars within its update budget.
    private func startLevel() {
        guard levelTimer == nil else { return }
        let timer = Timer(timeInterval: AudioLevel.uiSampleInterval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                let current = self.input.level
                self.level?.unitValue = current
                self.activity.feed(current, at: Date())
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        levelTimer = timer
    }

    private func stopLevel() {
        levelTimer?.invalidate()
        levelTimer = nil
        level?.unitValue = 0
    }
}

/// What one dictation recorded, from start to Stop or an interruption.
struct DictationTake {
    var startedAt = Date()
    var duration: TimeInterval = 0
    /// The loudest sample.
    var peak: Float = 0
}

/// The microphone a session holds and the file it writes each dictation to.
protocol DictationMicrophone: AnyObject, Sendable {
    /// Runs on the main actor when the microphone stops by itself, as for a call or new headphones.
    var onInterrupted: @MainActor () -> Void { get set }
    var isRunning: Bool { get }
    var isPaused: Bool { get set }
    /// The smoothed level of the audio being kept, or 0 when nothing is.
    var level: Double { get }
    func requestPermission() async -> Bool
    /// Starts the microphone, or restarts it after it stopped by itself.
    func open() throws
    func close()
    func startWriting(to url: URL) throws
    /// Closes the file and returns what it holds, or nil if nothing was being written.
    func stopWriting() -> DictationTake?
}

/// The microphone input. While open it holds the microphone and discards every buffer unless a
/// file is being written. Its state is shared between the main actor and AVAudioEngine's tap
/// queue (not the real-time render thread), so a lock is fine here.
final class DictationInput: DictationMicrophone, @unchecked Sendable {
    private let log = Logger(subsystem: "dev.yapstack.app", category: "dictation-session")
    private(set) var engine = AVAudioEngine()
    private let lock = NSLock()
    private var file: AVAudioFile?
    private var buffers = 0
    private var take = DictationTake()
    private var sessionObservers: [NSObjectProtocol] = []
    var onInterrupted: @MainActor () -> Void = {}
    private var paused = false
    private var envelope = LevelEnvelope()

    var isRunning: Bool { engine.isRunning }

    var isPaused: Bool {
        get { lock.withLock { paused } }
        set { lock.withLock { paused = newValue } }
    }

    var level: Double {
        lock.withLock { file == nil || paused ? 0 : envelope.level }
    }

    func requestPermission() async -> Bool {
        await AVAudioApplication.requestRecordPermission()
    }

    func open() throws {
        let session = AVAudioSession.sharedInstance()
        // Mixing, so arming doesn't stop music that nothing would restart until the session ends.
        // Speaker and A2DP keep that music where it was playing; the input stays the built-in
        // or wired microphone, since Bluetooth HFP isn't allowed.
        try session.setCategory(.playAndRecord, mode: .default, options: [.mixWithOthers, .defaultToSpeaker, .allowBluetoothA2DP])
        try session.setActive(true)
        // A new engine takes the current device's format, which a stopped one can still hold from
        // before. The session is never deactivated here: that would tell paused music to resume.
        engine = AVAudioEngine()
        // Without an input, installing the tap raises an exception rather than an error.
        guard engine.inputNode.outputFormat(forBus: 0).sampleRate > 0 else { throw CocoaError(.featureUnsupported) }
        engine.inputNode.installTap(onBus: 0, bufferSize: 2_048, format: nil) { [weak self] buffer, _ in
            self?.process(buffer)
        }
        engine.prepare()
        do {
            try engine.start()
        } catch {
            engine.inputNode.removeTap(onBus: 0)
            throw error
        }
        observeSession()
    }

    func close() {
        sessionObservers.forEach(NotificationCenter.default.removeObserver)
        sessionObservers = []
        engine.stop()
        engine.inputNode.removeTap(onBus: 0)
        do {
            try AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        } catch {
            log.error("audio session deactivation failed: \((error as NSError).code, privacy: .public)")
        }
    }

    /// Logged, so a device log shows whether the keyboard pausing other audio interrupts this
    /// recorder too.
    func observeSession() {
        let center = NotificationCenter.default
        sessionObservers.forEach(center.removeObserver)
        sessionObservers = [
            center.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] note in
                let type = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt ?? 99
                let options = note.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0
                let reason = note.userInfo?[AVAudioSessionInterruptionReasonKey] as? UInt ?? 99
                guard let self else { return }
                log.notice("interruption type \(type, privacy: .public) options \(options, privacy: .public) reason \(reason, privacy: .public), engine running \(self.engine.isRunning, privacy: .public)")
                guard type == AVAudioSession.InterruptionType.began.rawValue else { return }
                MainActor.assumeIsolated { self.onInterrupted() }
            },
            center.addObserver(forName: AVAudioSession.mediaServicesWereResetNotification, object: nil, queue: .main) { [weak self] _ in
                self?.log.error("media services were reset")
            },
            // The engine stops itself when the hardware's format changes. One still running has
            // nothing to report.
            center.addObserver(forName: .AVAudioEngineConfigurationChange, object: engine, queue: nil) { [weak self] _ in
                Task { @MainActor in
                    guard let self, !self.engine.isRunning else { return }
                    self.log.notice("the audio hardware changed and stopped the microphone")
                    self.onInterrupted()
                }
            },
        ]
    }

    func startWriting(to url: URL) throws {
        let file = try AVAudioFile(forWriting: url, settings: engine.inputNode.outputFormat(forBus: 0).settings)
        lock.withLock {
            self.file = file
            buffers = 0
            take = DictationTake()
            paused = false
            envelope = LevelEnvelope()
        }
    }

    func stopWriting() -> DictationTake? {
        lock.withLock {
            defer { file = nil }
            guard let file else { return nil }
            log.notice("dictation kept \(self.buffers, privacy: .public) buffers, engine running \(self.engine.isRunning, privacy: .public)")
            take.duration = Double(file.length) / file.processingFormat.sampleRate
            file.close()
            return take
        }
    }

    private func process(_ buffer: AVAudioPCMBuffer) {
        lock.withLock {
            guard let file, !paused else { return }
            try? file.write(from: buffer)
            buffers += 1
            take.peak = max(take.peak, PCMData.peak(buffer))
            guard let samples = buffer.floatChannelData?[0], buffer.frameLength > 0 else { return }
            var sum: Float = 0
            for index in 0..<Int(buffer.frameLength) { sum += samples[index] * samples[index] }
            let rms = Double(sqrt(sum / Float(buffer.frameLength)))
            envelope.feed(rms: rms, seconds: Double(buffer.frameLength) / buffer.format.sampleRate)
        }
    }
}
