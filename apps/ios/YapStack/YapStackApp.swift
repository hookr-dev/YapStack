import SwiftUI
import YapCore

@main
struct YapStackApp: App {
    @State private var pendingRequest: DictationRequest?

    private var root: some View {
        ContentView(pendingRequest: pendingRequest)
            .onOpenURL { url in
                pendingRequest = DictationRequest(url: url)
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
