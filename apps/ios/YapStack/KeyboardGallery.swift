#if DEBUG
import SwiftUI
import YapCore
import YapKeyboardUI

/// Renders the keyboard in a fixed phase for design review screenshots:
/// launch with `-galleryPhase idle|slots|listening|finishing|inserted|failed|fullAccess`.
struct KeyboardGallery: View {
    let state: KeyboardState

    init(phaseName: String) {
        let state = KeyboardState(selectedSlotID: "casual")
        state.showsGlobeKey = false
        state.phase = switch phaseName {
        case "listening":
            .listening(startedAt: Date().addingTimeInterval(-7), levels: Self.sampleLevels)
        case "finishing": .finishing(slotName: "Casual")
        case "inserted": .inserted(wordCount: 9)
        case "failed": .failed(reason: "OpenRouter rejected the API key (401)")
        case "fullAccess": .needsFullAccess
        default: .idle
        }
        state.isPickingSlot = phaseName == "slots"
        self.state = state
    }

    var body: some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 8) {
                Bubble(text: "Are we still on for the design review tomorrow?", incoming: true)
                Bubble(text: "Yes! Moving it to 2pm", incoming: false)
                Bubble(text: "Can you send the agenda before then?", incoming: true)
                Spacer()
                Text("Sure, I'll send the agenda tonight so you have it before the review.")
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .overlay(Capsule().stroke(Color(uiColor: .separator)))
            }
            .padding()
            YapKeyboardView(state: state)
                .padding(.bottom, 34)
                .background(Color(uiColor: .systemGray5).opacity(0.9))
        }
        .ignoresSafeArea(edges: .bottom)
    }

    private static let sampleLevels: [Float] = [
        0.15, 0.3, 0.55, 0.4, 0.75, 0.5, 0.25, 0.65, 0.85, 0.45, 0.2, 0.5, 0.7, 0.35, 0.15,
        0.4, 0.6, 0.3, 0.12, 0.25, 0.45, 0.62, 0.38, 0.2, 0.42, 0.7, 0.55, 0.3, 0.18, 0.35,
    ]
}

private struct Bubble: View {
    let text: String
    let incoming: Bool

    var body: some View {
        Text(text)
            .padding(.horizontal, 13)
            .padding(.vertical, 8)
            .foregroundStyle(incoming ? Color.primary : .white)
            .background(incoming ? Color(uiColor: .systemGray5) : .blue, in: RoundedRectangle(cornerRadius: 18))
            .frame(maxWidth: .infinity, alignment: incoming ? .leading : .trailing)
    }
}
#endif
