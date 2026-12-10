import AVFoundation
import Observation
import UIKit
import YapCore

/// The warm dictation session the keyboard dictates through. While it lasts the app holds the
/// microphone, with a Live Activity saying so, and keeps audio only between a request and its
/// Stop. Other apps' audio stops only while audio is kept, as `DictationSessionState.audioSharing`
/// says. The text is transcribed on this iPhone and posted to the keyboard through the App Group.
@Observable @MainActor
final class DictationSession {
    /// Nil while there is no session.
    private(set) var state: DictationSessionState?

    private let transcription: TranscriptionScheduler
    @ObservationIgnored private let exchange: DictationExchange?
    @ObservationIgnored private let level = DarwinNotifyState(name: DictationSignal.level)
    @ObservationIgnored private let input = DictationInput()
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
        length: @escaping () -> DictationSessionLength = { DictationSessionLength(in: KeyboardPreference.shared) }
    ) {
        self.transcription = transcription
        self.exchange = exchange
        self.length = length
        // A session file left by a previous process describes a microphone nobody holds.
        exchange?.session.clear()
        DarwinNotificationObserver.post(DictationSignal.sessionChanged)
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

    /// Releases the microphone. A dictation in progress is dropped.
    func end() {
        guard state != nil else { return }
        if state?.requestID != nil { discard() }
        timeout?.cancel()
        observers = []
        input.close()
        state = nil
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
        guard await AVAudioApplication.requestRecordPermission() else { return false }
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
                Task { @MainActor in
                    self?.discard()
                    self?.giveBackOtherAudio()
                }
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
    private func startPendingRequest() {
        guard case .ready = state, let id = exchange?.pendingRequest.read() else { return }
        start(id)
    }

    private func start(_ id: UUID) {
        guard case .ready = state else { return }
        let now = Date()
        let dictating = DictationSessionState.dictating(requestID: id, startedAt: now)
        do {
            try share(dictating.audioSharing)
            try input.startWriting(to: audioURL(for: id))
        } catch {
            post(DictationResult(requestID: id, outcome: .failed(.microphoneUnavailable)))
            giveBackOtherAudio()
            return
        }
        timeout?.cancel()
        publish(dictating)
        activity.update(.live(since: now))
        startLevel()
    }

    private func stop() {
        guard let id = state?.requestID, let duration = input.stopWriting() else { return }
        stopLevel()
        let finishing = DictationSessionState.finishing(requestID: id)
        // Before recognition, so the music resumes on Stop rather than once the text is ready.
        let isListening = (try? share(finishing.audioSharing)) != nil
        publish(finishing)
        activity.update(.saved(duration: duration, transcript: .transcribing))
        Task {
            let url = audioURL(for: id)
            let outcome: DictationResult.Outcome
            do throws(TranscriptionFailure) {
                outcome = .transcribed(try await transcription.transcribe(audioAt: url, lane: .urgent))
            } catch {
                outcome = .failed(.transcription(error))
            }
            try? FileManager.default.removeItem(at: url)
            post(DictationResult(requestID: id, outcome: outcome))
            guard state == finishing else { return }
            if isListening { becomeReady() } else { end() }
        }
    }

    private func discard() {
        guard let id = state?.requestID else { return }
        _ = input.stopWriting()
        stopLevel()
        try? FileManager.default.removeItem(at: audioURL(for: id))
        becomeReady()
    }

    /// Back to sharing the audio with other apps while the session waits, or the session ends
    /// when the microphone can't be reopened.
    private func giveBackOtherAudio() {
        guard let state else { return }
        do {
            try share(state.audioSharing)
        } catch {
            end()
        }
    }

    /// The input stops for a moment while the session switches, which would let iOS suspend an
    /// app in the background, so it asks for background time to cover the switch.
    private func share(_ sharing: AudioSharing) throws {
        let task = UIApplication.shared.beginBackgroundTask(withName: "Audio session switch")
        defer { if task != .invalid { UIApplication.shared.endBackgroundTask(task) } }
        try input.share(sharing)
    }

    private func post(_ result: DictationResult) {
        try? exchange?.mailbox.post(result)
        DarwinNotificationObserver.post(DictationSignal.resultPosted)
    }

    private func audioURL(for id: UUID) -> URL {
        URL.temporaryDirectory.appending(path: "dictation-\(id.uuidString).caf")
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

/// The microphone input. While open it holds the microphone and discards every buffer unless a
/// file is being written. Its state is shared between the main actor and AVAudioEngine's tap
/// queue (not the real-time render thread), so a lock is fine here.
private final class DictationInput: @unchecked Sendable {
    private let engine = AVAudioEngine()
    private let lock = NSLock()
    /// Nil while closed. Touched only from the main actor.
    private var sharing: AudioSharing?
    private var file: AVAudioFile?
    private var paused = false
    private var envelope = LevelEnvelope()

    var isPaused: Bool {
        get { lock.withLock { paused } }
        set { lock.withLock { paused = newValue } }
    }

    /// The smoothed level of the audio being kept, or 0 when nothing is.
    var level: Double {
        lock.withLock { file == nil || paused ? 0 : envelope.level }
    }

    func open() throws {
        try share(.mixWithOthers)
    }

    /// Reopens the microphone with the session set to `sharing`. Other apps learn of a change only
    /// when the session activates (they stop) or deactivates with `notifyOthersOnDeactivation`
    /// (they may resume), so a change deactivates and reactivates it, stopping the input around
    /// that.
    func share(_ sharing: AudioSharing) throws {
        guard sharing != self.sharing else { return }
        let session = AVAudioSession.sharedInstance()
        if self.sharing != nil { close() }
        // The same category and route either way, so only the mixing changes. Speaker and A2DP
        // keep other apps' audio where it was while this session listens.
        var options: AVAudioSession.CategoryOptions = [.defaultToSpeaker, .allowBluetoothA2DP]
        if sharing == .mixWithOthers { options.insert(.mixWithOthers) }
        try session.setCategory(.playAndRecord, mode: .default, options: options)
        try session.setActive(true)
        engine.inputNode.installTap(onBus: 0, bufferSize: 2_048, format: nil) { [weak self] buffer, _ in
            self?.process(buffer)
        }
        engine.prepare()
        do {
            try engine.start()
        } catch {
            engine.inputNode.removeTap(onBus: 0)
            try? session.setActive(false, options: .notifyOthersOnDeactivation)
            throw error
        }
        self.sharing = sharing
    }

    func close() {
        guard sharing != nil else { return }
        sharing = nil
        engine.stop()
        engine.inputNode.removeTap(onBus: 0)
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    func startWriting(to url: URL) throws {
        let file = try AVAudioFile(forWriting: url, settings: engine.inputNode.outputFormat(forBus: 0).settings)
        lock.withLock {
            self.file = file
            paused = false
            envelope = LevelEnvelope()
        }
    }

    /// Closes the file and returns the seconds it holds, or nil if nothing was being written.
    func stopWriting() -> TimeInterval? {
        lock.withLock {
            defer { file = nil }
            guard let file else { return nil }
            return Double(file.length) / file.processingFormat.sampleRate
        }
    }

    private func process(_ buffer: AVAudioPCMBuffer) {
        lock.withLock {
            guard let file, !paused else { return }
            try? file.write(from: buffer)
            guard let samples = buffer.floatChannelData?[0], buffer.frameLength > 0 else { return }
            var sum: Float = 0
            for index in 0..<Int(buffer.frameLength) { sum += samples[index] * samples[index] }
            let rms = Double(sqrt(sum / Float(buffer.frameLength)))
            envelope.feed(rms: rms, seconds: Double(buffer.frameLength) / buffer.format.sampleRate)
        }
    }
}
