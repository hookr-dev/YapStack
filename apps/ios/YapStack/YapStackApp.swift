import SwiftUI
import YapCore

@main
struct YapStackApp: App {
    @State private var model = CaptureModel(
        directory: .applicationSupportDirectory.appending(path: "Recordings", directoryHint: .isDirectory),
        transcriber: nil
    )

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
