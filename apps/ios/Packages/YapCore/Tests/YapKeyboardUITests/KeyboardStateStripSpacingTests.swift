import CoreGraphics
import Testing
import YapCore
@testable import YapKeyboardUI

/// Under the system's glass crown the strip's faces sit the crown's depth from the glass's top,
/// from its sides, and from the first key row.
@MainActor
struct KeyboardStateStripSpacingTests {
    static let crown = KeyGrid.Metrics.systemBand

    static func state(glass: Bool = true, orientation: KeyGrid.Orientation = .portrait, width: CGFloat = 402) -> KeyboardState {
        let state = KeyboardState()
        state.width = width
        state.systemGlassAbove = glass
        state.orientation = orientation
        return state
    }

    @Test(arguments: [375, 393, 402, 440] as [CGFloat])
    func theStripHasEqualMarginsUnderTheCrown(width: CGFloat) {
        let state = Self.state(width: width)
        let firstRow = state.gridTop + state.grid.slot(for: .character("q"))!.frame.minY
        #expect(firstRow - state.stripHeight == Self.crown)
        #expect(state.stripEdgeClearance == Self.crown)
        #expect(Self.crown + firstRow == 66)
    }

    @Test func theSpaceBelowAddsToTheHeightNotTheKeys() {
        let glass = Self.state()
        let plain = Self.state(glass: false)
        #expect(glass.grid.metrics.rowPitch == plain.grid.metrics.rowPitch)
        #expect(glass.grid.metrics.keyHeight == plain.grid.metrics.keyHeight)
        #expect(glass.gridTop == glass.stripHeight + 14)
        #expect(glass.height == glass.gridTop + glass.grid.height)
    }

    @Test func theCompactFaceAndPanelsKeepTheSameSpaceBelowTheStrip() {
        let state = Self.state()
        state.face = .compact
        #expect(state.height == state.stripHeight + 14 + KeyboardState.compactHeight)
        state.panel = .menu
        #expect(state.gridTop == state.stripHeight + 14)
    }

    @Test(arguments: [(false, KeyGrid.Orientation.portrait), (true, .landscape)])
    func outsideTheCrownTheStripSitsOnTheGrid(glass: Bool, orientation: KeyGrid.Orientation) {
        let state = Self.state(glass: glass, orientation: orientation)
        #expect(state.gridTop == state.stripHeight)
        #expect(state.stripEdgeClearance == 12)
    }

    @Test(arguments: [FieldTraits.Keyboard.numberPad, .decimalPad])
    func digitPadsKeepTheirOwnTopInset(keyboard: FieldTraits.Keyboard) {
        let state = Self.state()
        state.showsGlobeKey = false
        state.fieldKeyboard = keyboard
        #expect(state.gridTop == 0)
        #expect(state.stripExtraSpace == 0)
    }

    /// A decimal pad on a Home button phone keeps a strip for the globe alone; it sits under the
    /// crown with the even side margin but adds no space below.
    @Test func aGlobeOnlyStripAddsNoSpaceBelow() {
        let state = Self.state()
        state.showsGlobeKey = true
        state.fieldKeyboard = .decimalPad
        #expect(state.stripKind == .globeOnly)
        #expect(state.stripExtraSpace == 0)
        #expect(state.gridTop == state.stripHeight + state.systemTopInset)
    }
}
