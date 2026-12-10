#if canImport(UIKit)
import SwiftUI
import YapCore

/// The keyboard: the 40pt strip over the typing keys (or the compact face), with a panel taking
/// the keys' place when the clock or the mark opens one. The background stays clear so the
/// system keyboard glass shows through.
public struct YapKeyboardView: View {
    let state: KeyboardState

    public init(state: KeyboardState) {
        self.state = state
    }

    public var body: some View {
        VStack(spacing: 0) {
            KeyboardStripView(state: state, showsMic: state.face == .typing || state.panel != nil)
            Group {
                switch state.panel {
                case .recents: RecentPanel(state: state)
                case .menu: MenuPanel(state: state)
                case .slots: SlotPanel(state: state)
                case nil:
                    switch state.face {
                    case .typing: KeyGridView(state: state)
                    case .compact: CompactFace(state: state)
                    }
                }
            }
            .frame(maxHeight: .infinity, alignment: .top)
        }
        .overlay(alignment: .topLeading) {
            if state.panel == nil, state.face == .typing {
                KeyPopover(state: state, gridTop: KeyboardState.stripHeight)
            }
        }
        .frame(width: state.width, height: state.height, alignment: .top)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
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
