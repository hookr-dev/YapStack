#if canImport(UIKit)
import SwiftUI
import YapCore

/// The keyboard: the strip over the typing keys (or the compact face), with a panel taking
/// the keys' place when the clock or the mark opens one. The background stays clear so the
/// system keyboard glass shows through.
public struct YapKeyboardView: View {
    let state: KeyboardState

    public init(state: KeyboardState) {
        self.state = state
    }

    public var body: some View {
        VStack(spacing: 0) {
            if state.showsStrip {
                KeyboardStripView(state: state, showsMic: state.face == .typing || state.panel != nil)
                    .padding(.bottom, state.stripExtraSpace)
            }
            Group {
                switch state.panel {
                case let .recents(fromMenu): RecentPanel(state: state, fromMenu: fromMenu)
                case .menu: MenuPanel(state: state)
                case .slots: SlotPanel(state: state)
                case .emoji where state.isSearchingEmoji:
                    VStack(spacing: 0) {
                        EmojiSearchBand(state: state)
                        KeyGridView(state: state)
                    }
                case .emoji: EmojiPanel(state: state)
                case nil:
                    if state.showsKeys {
                        KeyGridView(state: state)
                    } else {
                        CompactFace(state: state)
                    }
                }
            }
            .frame(maxHeight: .infinity, alignment: .top)
            // A drag that starts on a panel's empty space reaches its scroll view.
            .background(state.panel == nil ? Color.clear : KeyboardPalette.touchableClear)
        }
        .padding(.top, state.systemTopInset)
        .overlay(alignment: .topLeading) {
            if state.showsKeyGrid {
                KeyPopover(state: state, gridTop: state.gridTop)
            }
        }
        .frame(width: state.width, height: state.height, alignment: .top)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
        .sensoryFeedback(trigger: state.hapticCue) { _, cue in state.playsHaptics ? cue?.haptic.feedback : nil }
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
