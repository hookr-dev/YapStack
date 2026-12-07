import SwiftUI
import YapCore
import YapSpeech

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

    private var root: some View {
        HomeView()
            .environment(model)
            .tint(.ink)
            .task {
                await model.authorizeNotices()
                #if DEBUG
                if let kind = UserDefaults.standard.string(forKey: "captureOnLaunch").flatMap(RecordingKind.init) {
                    await model.start(kind)
                }
                if UserDefaults.standard.bool(forKey: "downloadSpeechModel") {
                    await model.downloadSpeechModel()
                }
                #endif
            }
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
