import CoreGraphics
import Testing
import YapCore
@testable import YapKeyboardUI

@MainActor
struct KeyboardStateTypingTests {
    @Test func aKeyThatTypesSeveralCharactersNeverShifts() {
        let state = KeyboardState()
        state.shift = ShiftLatch(.once)
        #expect(state.displayed("a") == "A")
        #expect(state.displayed(".com") == ".com")
    }

    @Test func theHeightFollowsTheOrientation() {
        let state = KeyboardState()
        state.width = 375
        #expect(state.height == 235)
        state.orientation = .landscape
        state.width = 667
        #expect(state.height == 206)
    }

    /// Measured on iOS 27: the system's band of glass above a keyboard, and Apple's own keyboard,
    /// whose glass starts 52pt above its first key row and, at 402pt wide, is 328pt tall.
    private static let systemBand: CGFloat = 17
    /// The system's row under every keyboard (globe and dictation), below our view.
    private static let systemBottomRow: CGFloat = 75
    private static let appleGlassToFirstRow: CGFloat = 52
    private static let appleGlassHeight402: CGFloat = 328
    /// Ours may be this much taller: Apple's last row ends lower than a keyboard view reaches.
    private static let glassSlack: CGFloat = 5

    @Test(arguments: [CGFloat(375), 402, 440])
    func underTheSystemGlassTheFirstRowSitsWhereApplesDoes(width: CGFloat) {
        let state = KeyboardState()
        state.width = width
        state.systemGlassAbove = true
        let firstRow = state.grid.slot(for: .character("q"))!.frame.minY + state.stripHeight
        #expect(abs(Self.systemBand + firstRow - Self.appleGlassToFirstRow) <= 2)
        // No bottom inset under the glass: the last row ends at the grid's edge.
        let lastRow = state.grid.slots.map(\.frame.maxY).max()!
        #expect(lastRow == state.grid.height)
    }

    @Test func underTheSystemGlassTheKeyboardIsAboutApplesHeight() {
        let state = KeyboardState()
        state.width = 402
        state.systemGlassAbove = true
        let ours = Self.systemBand + state.height + Self.systemBottomRow
        #expect(ours >= Self.appleGlassHeight402)
        #expect(ours <= Self.appleGlassHeight402 + Self.glassSlack)
    }

    @Test func theSystemGlassLeavesLandscapeAlone() {
        let state = KeyboardState()
        state.orientation = .landscape
        state.width = 874
        let plain = state.height
        state.systemGlassAbove = true
        #expect(state.height == plain)
    }
}
