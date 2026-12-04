import SwiftUI
import YapCore

// Placeholder until recording (G0.3) and the design pass land.
struct ContentView: View {
    let pendingRequest: DictationRequest?

    var body: some View {
        VStack(spacing: 12) {
            Text("YapStack")
                .font(.largeTitle.weight(.semibold))
            if let pendingRequest {
                Text("Dictation requested · \(pendingRequest.slotID ?? "default")")
                    .foregroundStyle(.secondary)
            }
        }
        .padding()
    }
}
