#if canImport(UIKit)
import SwiftUI

/// The keyboard: a 48pt bar over a 216pt face, either the dictation face or the letters. The
/// background stays clear so the system keyboard material shows through.
public struct YapKeyboardView: View {
    let state: KeyboardState
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    public static let height = KeyboardBar.height + DictationFace.height

    public init(state: KeyboardState) {
        self.state = state
    }

    public var body: some View {
        Group {
            if state.phase == .recent {
                RecentPanel(state: state)
            } else {
                VStack(spacing: 0) {
                    KeyboardBar(state: state)
                    switch state.face {
                    case .dictation: DictationFace(state: state)
                    case .letters: TypingKeys(state: state)
                    }
                }
            }
        }
        .frame(height: Self.height)
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
        .animation(reduceMotion ? .easeInOut(duration: 0.2) : .spring(duration: 0.42, bounce: 0.12), value: state.face)
        .sensoryFeedback(trigger: state.hapticCue) { _, cue in cue?.haptic.feedback }
    }
}

private extension KeyboardHaptic {
    var feedback: SensoryFeedback {
        switch self {
        case .started: .start
        case .stopped: .stop
        case .discarded: .impact(weight: .medium)
        case .inserted: .impact(flexibility: .soft, intensity: 0.6)
        case .undone: .impact(weight: .light)
        case .faceChanged: .selection
        case .failed: .error
        }
    }
}
#endif
