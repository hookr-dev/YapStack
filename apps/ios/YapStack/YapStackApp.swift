import AVFoundation
import SwiftUI
import YapCore
import YapSpeech

enum PreferenceKey {
    static let haptics = "haptics"
    static let firstRunDone = "firstRunDone"
}

@main
struct YapStackApp: App {
    @State private var model: CaptureModel
    @State private var ai: AISettings
    @State private var personalWords = PersonalWordsSettings(file: PersonalWord.sharedFile())
    private let router: CaptureRouter
    @AppStorage(PreferenceKey.haptics) private var hapticsEnabled = true
    @AppStorage(PreferenceKey.firstRunDone) private var firstRunDone = false
    @AppStorage(DictationSessionLength.storageKey) private var sessionLength = DictationSessionLength.default
    @Environment(\.scenePhase) private var scenePhase
    /// The swipe-back coach, shown when the keyboard opened the app and a session is ready.
    @State private var coach: ShowingCounter.Detail?

    /// Builds the recorders here rather than in a view, because an intent can launch the app in
    /// the background, where no view appears.
    init() {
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
            guard let request = DictationRequest(url: url) else { return }
            Task {
                await router.dictate(request)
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
                .presentationDetents([.height(DictationReadyCoach.height(for: coach))])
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
            if let kind = defaults.string(forKey: "captureOnLaunch").flatMap(RecordingKind.init) {
                await model.start(kind)
                if defaults.bool(forKey: "pauseOnLaunch") { model.pause() }
                if defaults.bool(forKey: "expandActivityOnLaunch") {
                    try? await Task.sleep(for: .seconds(5))
                    model.presentActivityExpanded()
                }
                if defaults.bool(forKey: "interruptOnLaunch") { model.simulateInterruption() }
                if defaults.bool(forKey: "resumeOnLaunch") {
                    try? await Task.sleep(for: .seconds(2))
                    model.resume()
                }
            }
            if let id = defaults.string(forKey: "dictateOnLaunch").flatMap(UUID.init(uuidString:)) {
                await router.dictate(DictationRequest(id: id))
            }
            if let detail = defaults.string(forKey: "coachGallery") {
                coach = detail == "compact" ? .compact : .full
            }
            if defaults.bool(forKey: "downloadSpeechModel") {
                await model.downloadSpeechModel()
            }
            if let clip = defaults.string(forKey: "benchmarkTranscription") {
                await TranscriptionBenchmark.run(
                    clip: URL(filePath: clip),
                    models: defaults.integer(forKey: "benchmarkModels"),
                    transcription: model.transcription,
                    loader: FluidAudioModelLoader(installer: model.speechInstaller)
                )
            }
            #endif
        }
    }

    /// Tells the keyboard whether YapStack may use the microphone (its own reading can lag), and
    /// takes any recording the keyboard left behind.
    private func syncWithKeyboard() {
        KeyboardPreference.shared?.set(
            AVAudioApplication.shared.recordPermission == .granted, forKey: KeyboardPreference.microphoneGranted
        )
        model.pickUpKeyboardCaptures()
    }

    private var coachShown: Binding<Bool> {
        Binding(get: { coach != nil }, set: { if !$0 { coach = nil } })
    }

    private var firstRunStep: FirstRunStep? {
        #if DEBUG
        if let forced = UserDefaults.standard.string(forKey: "firstRunStep").flatMap(FirstRunStep.init) {
            return firstRunDone ? nil : forced
        }
        #endif
        return firstRunDone ? nil : FirstRunView.firstStep(speechModel: model.speechModel)
    }

    var body: some Scene {
        WindowGroup {
            #if DEBUG
            if let phase = UserDefaults.standard.string(forKey: "galleryPhase") {
                KeyboardGallery(phaseName: phase)
            } else if UserDefaults.standard.bool(forKey: "keyboardHost") {
                KeyboardHost()
            } else if let name = UserDefaults.standard.string(forKey: "activityGallery") {
                LiveActivityGallery(name: name)
            } else {
                root
            }
            #else
            root
            #endif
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
