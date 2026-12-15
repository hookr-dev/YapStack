import AVFoundation
import SwiftUI
import YapCore
import YapSpeech

enum PreferenceKey {
    static let firstRunDone = "firstRunDone"
}

@main
struct YapStackApp: App {
    @State private var model: CaptureModel
    @State private var ai: AISettings
    @State private var personalWords = PersonalWordsSettings(file: PersonalWord.sharedFile())
    private let router: CaptureRouter
    @AppStorage(KeyboardPreference.haptics, store: KeyboardPreference.shared) private var hapticsEnabled = true
    @AppStorage(PreferenceKey.firstRunDone) private var firstRunDone = false
    @AppStorage(KeyboardPreference.sessionLength, store: KeyboardPreference.shared) private var sessionLength = DictationSessionLength.default
    @Environment(\.scenePhase) private var scenePhase
    /// The swipe-back coach, shown when the keyboard opened the app and a session is ready.
    @State private var coach: ShowingCounter.Detail?

    /// Builds the recorders here rather than in a view, because an intent can launch the app in
    /// the background, where no view appears.
    init() {
        if let shared = KeyboardPreference.shared {
            for key in [KeyboardPreference.sessionLength, KeyboardPreference.haptics] {
                KeyboardPreference.moveStoredValue(forKey: key, from: .standard, to: shared)
            }
            if shared.bool(forKey: KeyboardPreference.forgetLearnedWords) {
                KeyboardPreference.raiseLearnedWordsReset(in: shared)
            }
        }
        CaptureActivity.endLeftovers()
        let installer = ModelInstaller(
            manifest: .parakeetTdtV3CoreML,
            parentDirectory: .applicationSupportDirectory.appending(path: "SpeechModels", directoryHint: .isDirectory)
        )
        let transcription = TranscriptionScheduler(loader: FluidAudioModelLoader(installer: installer))
        let model = CaptureModel(
            directory: .applicationSupportDirectory.appending(path: "Recordings", directoryHint: .isDirectory),
            databaseURL: .applicationSupportDirectory.appending(path: "yapstack.db", directoryHint: .notDirectory),
            speechInstaller: installer,
            transcription: transcription
        )
        router = CaptureRouter(capture: model, dictation: DictationSession(transcription: transcription))
        model.isDictationPending = { [router] in router.dictation.state?.requestID != nil }
        CaptureCommands.handler = router
        _model = State(initialValue: model)
        let files = AISettings.sharedFiles()
        _ai = State(initialValue: AISettings(configFile: files?.config, slotsFile: files?.slots, keys: ProviderKeychain()))
    }

    private var root: some View {
        Group {
            if let step = firstRunStep {
                FirstRunView(step: step) { recordVoiceNote in
                    firstRunDone = true
                    if recordVoiceNote {
                        Task { await model.start(.voiceNote) }
                    }
                }
            } else {
                HomeView()
            }
        }
        .environment(model)
        .environment(ai)
        .environment(personalWords)
        .tint(.ink)
        .toggleStyle(SystemSwitchStyle())
        .onOpenURL { url in
            guard let link = KeyboardLink(url: url) else { return }
            Task {
                switch link {
                case let .dictate(request): await router.dictate(request)
                case let .ready(request): await router.makeReady(for: request)
                }
                guard router.dictation.state != nil else { return }
                coach = DictationReadyCoach.counter.recordShowing()
            }
        }
        .sheet(isPresented: coachShown) {
            if let coach {
                DictationReadyCoach(
                    detail: coach,
                    length: sessionLength,
                    isListening: router.dictation.state?.requestID != nil
                ) { self.coach = nil }
                .presentationBackground(.canvas)
                .presentationDragIndicator(coach == .full ? .visible : .hidden)
            }
        }
        // Swiping back to the other app is the coach's whole point; it's done once that happens.
        .onChange(of: scenePhase) { _, phase in
            if phase == .background { coach = nil }
            if phase == .active {
                syncWithKeyboard()
                model.reloadLibrary()
            }
        }
        // The screen stays on while a dictation runs with YapStack in front; iOS ignores this
        // while it is in the background. Meetings and voice notes let the phone lock: background
        // audio keeps them recording.
        .onChange(of: router.dictation.state?.requestID != nil, initial: true) { _, dictating in
            UIApplication.shared.isIdleTimerDisabled = dictating
        }
        .sensoryFeedback(trigger: model.hapticCue) { _, cue in
            hapticsEnabled ? cue?.haptic.feedback : nil
        }
        .task {
            syncWithKeyboard()
            await model.authorizeNotices()
            #if DEBUG
            let defaults = UserDefaults.standard
            if defaults.bool(forKey: "seedLibrary") {
                model.seedLibrary()
            }
            if defaults.bool(forKey: "seedAI") {
                AISeed.apply(to: ai)
            }
            if defaults.bool(forKey: "downloadSpeechModel") {
                await model.downloadSpeechModel()
            }
            #endif
        }
    }

    /// Tells the keyboard whether YapStack may use the microphone (its own reading can lag), and
    /// takes any recording the keyboard left behind.
    private func syncWithKeyboard() {
        let permission = AVAudioApplication.shared.recordPermission
        KeyboardPreference.shared?.set(permission == .granted, forKey: KeyboardPreference.microphoneGranted)
        KeyboardPreference.shared?.set(permission == .denied, forKey: KeyboardPreference.microphoneDenied)
        model.pickUpKeyboardCaptures()
    }

    private var coachShown: Binding<Bool> {
        Binding(get: { coach != nil }, set: { if !$0 { coach = nil } })
    }

    private var firstRunStep: FirstRunStep? {
        firstRunDone ? nil : FirstRunView.firstStep(speechModel: model.speechModel)
    }

    var body: some Scene {
        WindowGroup {
            root
        }
    }
}

private extension Haptic {
    var feedback: SensoryFeedback {
        switch self {
        case .captureStarted: .start
        case .captureStopped: .stop
        case .pauseToggled: .impact(weight: .light)
        case .discarded: .impact(weight: .medium)
        case .interrupted: .warning
        case .failed: .error
        case .speechModelReady: .success
        }
    }
}
