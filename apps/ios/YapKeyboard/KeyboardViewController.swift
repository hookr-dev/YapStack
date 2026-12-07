import AVFoundation
import SwiftUI
import UIKit
import os
import YapCore
import YapKeyboardUI

/// Each tap takes one route (`DictationRoute`): the app's warm session dictates and posts the
/// text back; otherwise the keyboard records through a web view and transcribes with Apple's
/// on-device dictation model itself; otherwise YapStack opens. Every route inserts through `insert`.
final class KeyboardViewController: UIInputViewController {
    private let state = KeyboardState()
    /// Nil without Full Access: the App Group is unreachable.
    private var exchange: DictationExchange?
    private var observers: [DarwinNotificationObserver] = []
    private let level = DarwinNotifyState(name: DictationSignal.level)
    private var levelTimer: Timer?
    private var acknowledgement: Task<Void, Never>?
    private var receiptDismissal: Task<Void, Never>?
    /// Re-reads the session when its countdown runs out, in case the app isn't alive to say so.
    private var availabilityExpiry: Task<Void, Never>?

    /// The keyboard's own dictation in progress.
    private var ownDictation: InKeyboardDictation?
    /// True while a tap is being routed, so a second tap can't start another.
    private var isRouting = false

    private static let faceKey = "face"
    private static let holdOffKey = "inKeyboardFailureHoldOff"
    /// How long a warm session has to confirm a request before the keyboard says it isn't running.
    private static let acknowledgementWindow: Duration = .milliseconds(300)

    override func loadView() {
        inputView = ClickingInputView(frame: .zero, inputViewStyle: .keyboard)
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        state.inputModeController = self
        state.face = UserDefaults.standard.string(forKey: Self.faceKey).flatMap(KeyboardFace.init) ?? .dictation
        wireActions()

        let host = UIHostingController(rootView: YapKeyboardView(state: state))
        host.view.backgroundColor = .clear
        // iOS 27 gives the input view a top safe-area inset of about 17pt. The keyboard draws its
        // own fixed layout, so SwiftUI must not pad for it: the padding pushed the bar down into
        // the system's glass edge and blurred it.
        host.safeAreaRegions = []
        host.view.translatesAutoresizingMaskIntoConstraints = false
        addChild(host)
        view.addSubview(host.view)
        NSLayoutConstraint.activate([
            host.view.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            host.view.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            host.view.topAnchor.constraint(equalTo: view.topAnchor),
            host.view.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            view.heightAnchor.constraint(equalToConstant: YapKeyboardView.height),
        ])
        host.didMove(toParent: self)

        observers = [
            DarwinNotificationObserver(name: DictationSignal.sessionChanged) { [weak self] in
                Task { @MainActor in self?.syncSession() }
            },
            DarwinNotificationObserver(name: DictationSignal.resultPosted) { [weak self] in
                Task { @MainActor in self?.collectResult() }
            },
        ]
    }

    /// On iOS 27 the host document is not connected yet in `viewWillAppear`: reading
    /// `needsInputModeSwitchKey` there throws inside UIKit and kills the keyboard, and the other
    /// proxy-backed reads (`hasFullAccess`, the traits, the context) share that state. Nothing reads
    /// the proxy until `viewDidAppear` or the first document callback; until then the globe key shows.
    private var documentConnected = false

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        connectDocument()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        stopLevel()
        // The microphone never outlives the keyboard on screen; the audio waits for the app.
        ownDictation?.abandon()
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        // The next appearance may be in another host, whose document connects afresh.
        documentConnected = false
    }

    override func viewWillLayoutSubviews() {
        super.viewWillLayoutSubviews()
        guard documentConnected else { return }
        state.showsGlobeKey = needsInputModeSwitchKey
    }

    override func textDidChange(_ textInput: UITextInput?) {
        super.textDidChange(textInput)
        connectDocument()
    }

    override func selectionDidChange(_ textInput: UITextInput?) {
        super.selectionDidChange(textInput)
        connectDocument()
    }

    // MARK: Host document

    /// Reads everything that needs the host document. The first call after an appearance also
    /// resolves Full Access and catches up on the session: the extension may have been suspended or
    /// relaunched while the user was in the app, missing the Darwin notifications.
    private func connectDocument() {
        let firstRead = !documentConnected
        documentConnected = true
        state.showsGlobeKey = needsInputModeSwitchKey
        syncWithDocument()
        guard firstRead else { return }
        exchange = hasFullAccess ? DictationExchange() : nil
        if exchange == nil {
            state.phase = .failed(.needsFullAccess)
        } else if state.phase == .failed(.needsFullAccess) {
            state.phase = .idle
        }
        loadRecent()
        syncSession()
        collectResult()
        Task { state.dictatesHere = await inKeyboardReadiness().blocker == nil }
    }

    private func syncWithDocument() {
        view.overrideUserInterfaceStyle = switch textDocumentProxy.keyboardAppearance {
        case .dark: .dark
        case .light: .light
        default: .unspecified
        }
        state.returnKeyTitle = Self.returnKeyTitle(for: textDocumentProxy.returnKeyType)
        guard state.shift != .locked else { return }
        state.shift = shouldAutoCapitalize ? .once : .off
    }

    private var shouldAutoCapitalize: Bool {
        switch textDocumentProxy.autocapitalizationType ?? .sentences {
        case .none: return false
        case .allCharacters, .words: return true
        default:
            let before = textDocumentProxy.documentContextBeforeInput ?? ""
            let trimmed = before.trimmingCharacters(in: .whitespaces)
            return trimmed.isEmpty || before.hasSuffix("\n")
                || (before.hasSuffix(" ") && [".", "!", "?"].contains(trimmed.last.map(String.init) ?? ""))
        }
    }

    private static func returnKeyTitle(for type: UIReturnKeyType?) -> String? {
        switch type {
        case .go: "go"
        case .google, .yahoo, .search: "search"
        case .join: "join"
        case .next: "next"
        case .route: "route"
        case .send: "send"
        case .done: "done"
        case .continue: "continue"
        default: nil
        }
    }

    private func wireActions() {
        state.onDictate = { [weak self] in self?.dictate() }
        state.onStop = { [weak self] in self?.stop() }
        state.onDiscard = { [weak self] in self?.discard() }
        state.onEndSession = { [weak self] in self?.endSession() }
        state.onUndo = { [weak self] in self?.undo() }
        state.onInsertRecent = { [weak self] item in self?.insert(item.text) }
        state.onFailureAction = { [weak self] action in self?.perform(action) }
        state.onText = { [weak self] text in
            UIDevice.current.playInputClick()
            self?.textDocumentProxy.insertText(text)
        }
        state.onDeleteBackward = { [weak self] in
            UIDevice.current.playInputClick()
            self?.textDocumentProxy.deleteBackward()
        }
        state.onKeyClick = { UIDevice.current.playInputClick() }
        state.onFaceChange = { face in UserDefaults.standard.set(face.rawValue, forKey: Self.faceKey) }
    }

    // MARK: Route table

    private func dictate() {
        // A tap means the keyboard is on screen, so the document is connected.
        if !documentConnected { connectDocument() }
        guard let exchange else {
            state.phase = .failed(.needsFullAccess)
            return
        }
        guard acknowledgement == nil, ownDictation == nil, !isRouting else { return }
        isRouting = true
        Task { @MainActor in
            let warm = if case .ready = exchange.session.read() { true } else { false }
            let readiness = warm ? InKeyboardReadiness.unknown : await inKeyboardReadiness()
            isRouting = false
            state.dictatesHere = readiness.blocker == nil
            switch DictationRoute.decide(warmSessionReady: warm, inKeyboard: readiness) {
            case .warmSession: dictateThroughSession(exchange)
            case .inKeyboard: dictateHere()
            case let .cannotDictateHere(blocker): state.phase = .failed(.cannotDictateHere(blocker))
            case .openApp:
                let request = DictationRequest()
                try? exchange.pendingRequest.write(request.id)
                dictateInApp(request)
            }
        }
    }

    private func dictateThroughSession(_ exchange: DictationExchange) {
        state.source = .app
        state.liveText = LiveText()
        let request = DictationRequest()
        try? exchange.pendingRequest.write(request.id)
        DarwinNotificationObserver.post(DictationSignal.startRequested)
        acknowledgement = Task { @MainActor [weak self] in
            try? await Task.sleep(for: Self.acknowledgementWindow)
            guard !Task.isCancelled, let self else { return }
            acknowledgement = nil
            exchange.pendingRequest.clear()
            state.phase = .failed(.appNotRunning)
        }
    }

    // MARK: Dictating in the keyboard

    private func inKeyboardReadiness() async -> InKeyboardReadiness {
        let defaults = KeyboardPreference.shared
        var readiness = InKeyboardReadiness.unknown
        readiness.isEnabled = KeyboardPreference.dictatesInKeyboard(in: defaults)
        readiness.hasFullAccess = exchange != nil
        readiness.microphoneGranted = AVAudioApplication.shared.recordPermission == .granted
            || defaults?.bool(forKey: KeyboardPreference.microphoneGranted) == true
        readiness.availableMemory = UInt64(os_proc_available_memory())
        readiness.isHeldOff = FailureHoldOff.load(from: .standard, key: Self.holdOffKey).isHeldOff()
        guard readiness.isEnabled, readiness.hasFullAccess else { return readiness }
        let availability = await KeyboardTranscriber.availability()
        readiness.recognizerAvailable = availability.recognizerAvailable
        readiness.speechAssetInstalled = availability.assetInstalled
        return readiness
    }

    private func dictateHere() {
        guard let inbox = SealedAudioInbox.keyboardCaptures() else {
            state.phase = .failed(.needsFullAccess)
            return
        }
        let dictation = InKeyboardDictation(inbox: inbox)
        dictation.onStarted = { [weak self] in
            guard let self, state.phase == .starting else { return }
            state.phase = .listening(startedAt: Date())
        }
        dictation.onLevel = { [weak self] in self?.state.appendLevel($0) }
        dictation.onText = { [weak self] in self?.state.liveText = $0 }
        dictation.onFinishing = { [weak self] in
            guard let self, case .listening = state.phase else { return }
            state.phase = .finishing(elapsed: elapsed)
        }
        ownDictation = dictation
        state.source = .keyboard
        state.liveText = LiveText()
        state.clearLevels()
        state.phase = .starting
        Task { @MainActor in
            let outcome = await dictation.run(in: view)
            ownDictation = nil
            finishHere(outcome)
        }
    }

    private func finishHere(_ outcome: InKeyboardOutcome) {
        var holdOff = FailureHoldOff.load(from: .standard, key: Self.holdOffKey)
        defer { holdOff.save(to: .standard, key: Self.holdOffKey) }
        state.liveText = LiveText()
        holdOff.record(outcome)
        switch outcome {
        case let .text(text):
            insert(text)
        case .noSpeech:
            state.phase = .failed(.dictation(.transcription(.noSpeech)))
        case let .failed(failure):
            state.phase = .failed(.inKeyboard(failure))
        case .discarded, .setAside:
            if state.phase != .idle { state.phase = .idle }
        }
    }

    private func dictateInApp(_ request: DictationRequest) {
        state.phase = .opening
        HostAppOpener.open(request.url, from: self)
    }

    private func stop() {
        if let ownDictation {
            state.phase = .finishing(elapsed: elapsed)
            ownDictation.stop()
            return
        }
        DarwinNotificationObserver.post(DictationSignal.stopRequested)
        state.phase = .finishing(elapsed: elapsed)
        stopLevel()
    }

    /// Discard never confirms: dictation is short.
    private func discard() {
        if let ownDictation {
            ownDictation.discard()
            state.phase = .idle
            return
        }
        DarwinNotificationObserver.post(DictationSignal.discardRequested)
        exchange?.pendingRequest.clear()
        state.phase = .idle
        stopLevel()
    }

    private func perform(_ action: KeyboardFailure.Action) {
        switch action {
        case .dictateInApp:
            let request = DictationRequest()
            try? exchange?.pendingRequest.write(request.id)
            dictateInApp(request)
        case .openApp:
            if let url = URL(string: "\(DictationRequest.scheme)://") { HostAppOpener.open(url, from: self) }
            state.phase = .idle
        case .openSettings:
            if let url = URL(string: UIApplication.openSettingsURLString) { HostAppOpener.open(url, from: self) }
        case .retry:
            state.phase = .idle
            dictate()
        }
    }

    /// Ends the warm session from the keyboard. The app confirms by clearing the session file.
    private func endSession() {
        DarwinNotificationObserver.post(DictationSignal.endRequested)
        // The app clears the session when it ends it. If the app is gone, the file would keep
        // the keyboard showing Ready, so End clears it too.
        exchange?.session.clear()
        state.availability = .cold
    }

    /// Follows the app's session file: whether a session is ready, and the request this keyboard owns.
    private func syncSession() {
        guard let exchange else {
            state.availability = .cold
            return
        }
        let session = exchange.session.read()
        updateAvailability(session)
        guard let pending = exchange.pendingRequest.read() else { return }
        guard session?.requestID == pending else {
            // The session ended under a live dictation, from the island or by timing out.
            if session == nil, state.phase.isCapturing {
                exchange.pendingRequest.clear()
                state.phase = .idle
                stopLevel()
            }
            return
        }
        acknowledgement?.cancel()
        acknowledgement = nil
        switch session {
        case let .dictating(_, startedAt):
            state.phase = .listening(startedAt: startedAt)
            startLevel()
        case let .paused(_, elapsed):
            state.phase = .paused(elapsed: elapsed)
            stopLevel()
        case .finishing:
            if case .finishing = state.phase { break }
            state.phase = .finishing(elapsed: elapsed)
            stopLevel()
        case .ready, nil:
            break
        }
    }

    private func updateAvailability(_ session: DictationSessionState?) {
        state.availability = DictationAvailability(session)
        availabilityExpiry?.cancel()
        guard case let .ready(until?) = state.availability else { return }
        availabilityExpiry = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(max(0, until.timeIntervalSinceNow) + 1))
            guard !Task.isCancelled else { return }
            self?.syncSession()
        }
    }

    private var elapsed: TimeInterval {
        switch state.phase {
        case let .listening(startedAt): Date().timeIntervalSince(startedAt)
        case let .paused(elapsed), let .finishing(elapsed): elapsed
        default: 0
        }
    }

    private func collectResult() {
        guard
            let exchange,
            let pending = exchange.pendingRequest.read(),
            let result = exchange.mailbox.take(requestID: pending)
        else { return }
        exchange.pendingRequest.clear()
        stopLevel()
        switch result.outcome {
        case let .transcribed(text):
            insert(text)
            loadRecent()
        case let .failed(failure):
            state.phase = .failed(.dictation(failure))
        }
    }

    // MARK: Insertion

    private func insert(_ text: String) {
        textDocumentProxy.insertText(text)
        state.phase = .inserted(text: text)
        dismissReceipt(after: .seconds(5))
    }

    /// Deletes only what this keyboard inserted: if the text before the cursor no longer ends with
    /// it, the user has edited or moved, and the text stays.
    private func undo() {
        guard case let .inserted(text) = state.phase else { return }
        guard textDocumentProxy.documentContextBeforeInput?.hasSuffix(text) == true else {
            state.phase = .kept
            dismissReceipt(after: .seconds(3))
            return
        }
        for _ in text { textDocumentProxy.deleteBackward() }
        state.play(.undone)
        state.phase = .idle
    }

    private func dismissReceipt(after delay: Duration) {
        receiptDismissal?.cancel()
        receiptDismissal = Task { @MainActor [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled, let self else { return }
            switch state.phase {
            case .inserted, .kept: state.phase = .idle
            default: break
            }
        }
    }

    private func loadRecent() {
        state.recent = RecentDictation.pruned(exchange?.recent.read() ?? [])
    }

    // MARK: Level

    /// Polls the level the app publishes at the shared UI rate. Reading notify state costs no
    /// file access and keeps at most `KeyboardState.levelHistory` floats.
    private func startLevel() {
        guard levelTimer == nil, let level else { return }
        state.clearLevels()
        let timer = Timer(timeInterval: AudioLevel.uiSampleInterval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.state.appendLevel(level.unitValue) }
        }
        RunLoop.main.add(timer, forMode: .common)
        levelTimer = timer
    }

    private func stopLevel() {
        levelTimer?.invalidate()
        levelTimer = nil
    }
}

private extension DictationPhase {
    var isCapturing: Bool {
        switch self {
        case .starting, .listening, .paused: true
        default: false
        }
    }
}

/// Lets the keys play the system click, which respects the user's keyboard-click setting.
private final class ClickingInputView: UIInputView, UIInputViewAudioFeedback {
    var enableInputClicksWhenVisible: Bool { true }
}
