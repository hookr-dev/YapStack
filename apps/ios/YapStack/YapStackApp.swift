import SwiftUI
import YapCore
import YapSpeech

enum PreferenceKey {
    static let haptics = "haptics"
    static let firstRunDone = "firstRunDone"
}

@main
struct YapStackApp: App {
    @State private var model: CaptureModel = {
        let installer = ModelInstaller(
            manifest: .parakeetTdtV3CoreML,
            parentDirectory: .applicationSupportDirectory.appending(path: "SpeechModels", directoryHint: .isDirectory)
        )
        return CaptureModel(
            directory: .applicationSupportDirectory.appending(path: "Recordings", directoryHint: .isDirectory),
            speechInstaller: installer,
            transcriber: FluidAudioTranscriber(installer: installer)
        )
    }()
    @AppStorage(PreferenceKey.haptics) private var hapticsEnabled = true
    @AppStorage(PreferenceKey.firstRunDone) private var firstRunDone = false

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
        .tint(.ink)
        .sensoryFeedback(trigger: model.hapticCue) { _, cue in
            hapticsEnabled ? cue?.haptic.feedback : nil
        }
        .task {
            await model.authorizeNotices()
            #if DEBUG
            let defaults = UserDefaults.standard
            if defaults.bool(forKey: "seedLibrary") {
                model.seedLibrary()
            }
            if let kind = defaults.string(forKey: "captureOnLaunch").flatMap(RecordingKind.init) {
                await model.start(kind)
                if defaults.bool(forKey: "pauseOnLaunch") { model.pause() }
                if defaults.bool(forKey: "interruptOnLaunch") { model.simulateInterruption() }
                if defaults.bool(forKey: "resumeOnLaunch") {
                    try? await Task.sleep(for: .seconds(2))
                    model.resume()
                }
            }
            if defaults.bool(forKey: "downloadSpeechModel") {
                await model.downloadSpeechModel()
            }
            #endif
        }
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
