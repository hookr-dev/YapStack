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
}
