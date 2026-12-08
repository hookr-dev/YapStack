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

    /// Apple's keyboard measured on iOS 27 (402pt, a message field): its glass starts 52pt above the
    /// first key row. With the system's 17pt band on top, ours must stay within a couple of points,
    /// and its glass no more than 5pt taller than Apple's 328pt, which ends 75pt under our view.
    @Test(arguments: [CGFloat(375), 402, 440])
    func underTheSystemGlassTheFirstRowSitsWhereApplesDoes(width: CGFloat) {
        let state = KeyboardState()
        state.width = width
        state.systemGlassAbove = true
        let band: CGFloat = 17
        let firstRow = state.grid.slot(for: .character("q"))!.frame.minY + state.stripHeight
        #expect(abs(band + firstRow - 52) <= 2)
        let wide = KeyboardState()
        wide.width = 402
        wide.systemGlassAbove = true
        #expect(band + wide.height + 75 <= 328 + 5)
        // The strip still holds its 32pt faces.
        #expect(state.stripHeight >= 32)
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
