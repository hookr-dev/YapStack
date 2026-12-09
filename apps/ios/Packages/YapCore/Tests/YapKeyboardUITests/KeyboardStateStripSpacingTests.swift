import CoreGraphics
import Testing
import YapCore
@testable import YapKeyboardUI

/// The temporary strip tuner (`KeyboardState.stripSpaceBelow`, `stripSidesFollowKeys`).
@MainActor
struct KeyboardStateStripSpacingTests {
    static func state(glass: Bool = true, orientation: KeyGrid.Orientation = .portrait) -> KeyboardState {
        let state = KeyboardState()
        state.systemGlassAbove = glass
        state.orientation = orientation
        return state
    }

    @Test(arguments: [(8, 5), (11, 8), (17, 14)] as [(CGFloat, CGFloat)])
    func extraSpaceBelowTheStripAddsToHeightAndGridTopUnderTheGlass(spaceBelow: CGFloat, extra: CGFloat) {
        let state = Self.state()
        let height = state.height
        let gridTop = state.gridTop
        state.stripSpaceBelow = spaceBelow
        #expect(state.height == height + extra)
        #expect(state.gridTop == gridTop + extra)
        #expect(state.grid.metrics == Self.state().grid.metrics)
    }

    @Test func theCompactFaceAndPanelsGrowByTheSameSpace() {
        let state = Self.state()
        state.face = .compact
        let compact = state.height
        state.panel = .menu
        let panel = state.height
        state.stripSpaceBelow = 11
        #expect(state.height == panel + 8)
        state.panel = nil
        #expect(state.height == compact + 8)
    }

    @Test(arguments: [(false, KeyGrid.Orientation.portrait), (true, .landscape)])
    func spaceBelowChangesNothingOutsideTheGlass(glass: Bool, orientation: KeyGrid.Orientation) {
        let state = Self.state(glass: glass, orientation: orientation)
        let height = state.height
        let gridTop = state.gridTop
        state.stripSpaceBelow = 17
        #expect(state.height == height)
        #expect(state.gridTop == gridTop)
    }

    @Test(arguments: [FieldTraits.Keyboard.numberPad, .decimalPad])
    func digitPadsIgnoreTheTuner(keyboard: FieldTraits.Keyboard) {
        let state = Self.state()
        state.fieldKeyboard = keyboard
        let height = state.height
        state.stripSpaceBelow = 17
        state.stripSidesFollowKeys = true
        #expect(state.height == height)
        #expect(state.stripEdgeClearance == KeyGrid.Metrics.systemBand)
    }

    @Test func sidesInLineWithTheKeysUseTheGridSideInsetUnderTheGlass() {
        let state = Self.state()
        #expect(state.stripEdgeClearance == KeyGrid.Metrics.systemBand)
        state.stripSidesFollowKeys = true
        #expect(state.stripEdgeClearance == state.grid.metrics.sideInset)
        #expect(state.stripEdgeClearance == 6.5)
        state.orientation = .landscape
        #expect(state.stripEdgeClearance == 12)
    }
}
