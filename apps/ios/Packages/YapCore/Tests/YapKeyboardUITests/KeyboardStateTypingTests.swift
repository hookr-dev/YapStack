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

    /// Apple fills go, search, send, done, join, route and emergency call with its blue, and
    /// leaves return, next and continue plain. Ours fill the same ones with amber.
    @Test func goAndSearchAreActionKeysAndAPlainReturnIsNot() {
        let filled = [1, 2, 3, 5, 6, 7, 8, 9, 10]
        let plain = [4, 11]
        for type in filled { #expect(ReturnKeyFace.forReturnKeyType(type)?.isAction == true, "\(type)") }
        for type in plain { #expect(ReturnKeyFace.forReturnKeyType(type)?.isAction == false, "\(type)") }
        #expect(ReturnKeyFace.forReturnKeyType(0) == nil)
        #expect(ReturnKeyFace.plain.isAction == false)
        #expect(KeyboardState().returnKey == .plain)
    }

    /// Apple greys return while a field that asks for text (`enablesReturnKeyAutomatically`) is empty.
    @Test func returnWaitsForTextOnlyWhereTheFieldAsks() {
        #expect(!ReturnKeyFace.isEnabled(enablesAutomatically: true, hasText: false))
        #expect(ReturnKeyFace.isEnabled(enablesAutomatically: true, hasText: true))
        #expect(ReturnKeyFace.isEnabled(enablesAutomatically: false, hasText: false))
        #expect(KeyboardState().returnKeyEnabled)
    }

    @Test func aDigitPadIgnoresShiftLayersAndLongPresses() {
        let state = KeyboardState()
        state.fieldKeyboard = .decimalPad
        state.shift = ShiftLatch(.locked)
        state.layer = .numbers
        #expect(state.alternates(for: "0") == nil)
        #expect(state.grid.slot(for: .character(".")) != nil)
        #expect(state.grid.slot(for: .layer(.letters)) == nil)
    }

    @Test func aDigitPadResizesTheKeyboard() {
        let state = KeyboardState()
        var changes = 0
        state.onLayoutChange = { changes += 1 }
        let letters = state.height
        state.fieldKeyboard = .numberPad
        #expect(changes == 1)
        #expect(state.height != letters)
        state.fieldKeyboard = .numberPad
        #expect(changes == 1)
    }

    /// Apple's digit pads start their first row 25pt below the glass's top edge on every phone
    /// (iOS 27.2), with no bar above it; ours has no strip either.
    @Test(arguments: [FieldTraits.Keyboard.numberPad, .decimalPad])
    func aDigitPadHasNoStripAndStartsWhereApplesDoes(keyboard: FieldTraits.Keyboard) {
        let state = KeyboardState()
        state.showsGlobeKey = false
        state.systemGlassAbove = true
        state.fieldKeyboard = keyboard
        #expect(!state.showsStrip)
        #expect(state.gridTop == 0)
        let firstRow = state.grid.slot(for: .character("1"))!.frame.minY
        #expect(Self.systemBand + firstRow == 25)
        #expect(state.height == state.grid.height)
    }

    /// A Home button phone's decimal pad has no free key for the globe, so a strip carries it.
    @Test func aDecimalPadKeepsAStripOnlyForTheGlobe() {
        let state = KeyboardState()
        state.phone = .homeButton
        state.width = 375
        state.showsGlobeKey = true
        state.fieldKeyboard = .decimalPad
        #expect(state.showsStrip)
        state.fieldKeyboard = .numberPad
        #expect(!state.showsStrip)
    }

    @Test func aDigitPadShowsItsKeysOnTheCompactFaceAndClosesPanels() {
        let state = KeyboardState()
        state.face = .compact
        state.panel = .menu
        state.fieldKeyboard = .numberPad
        #expect(state.panel == nil)
        #expect(state.showsKeys)
        #expect(state.height == state.grid.height)
    }

    /// When iOS draws its band inside the view as a top inset, the keyboard goes under it: the
    /// keys sit as far below the glass's top edge as when the band sits above the view.
    @Test func aTopInsetMovesTheKeyboardUnderIt() {
        let state = KeyboardState()
        state.systemGlassAbove = true
        let above = state.height
        var changes = 0
        state.onLayoutChange = { changes += 1 }
        state.systemTopInset = Self.systemBand
        #expect(changes == 1)
        #expect(state.height == above + Self.systemBand)
        #expect(state.gridTop == Self.systemBand + state.stripHeight)
    }

    @Test func onlyTheLettersDotOffersDomainEndings() {
        let state = KeyboardState()
        state.fieldKeyboard = .email
        #expect(state.alternates(for: ".")?.contains(".com") == true)
        for layer in [TypingRules.Layer.numbers, .symbols] {
            state.layer = layer
            #expect(state.alternates(for: ".") == [".", "…"])
        }
    }

    @Test func theHeightFollowsTheOrientation() {
        let state = KeyboardState()
        state.phone = .homeButton
        state.width = 375
        #expect(state.height == 251)
        state.orientation = .landscape
        state.width = 667
        #expect(state.height == 206)
    }

    /// Measured on iOS 27.2: the system's band of glass above a keyboard, and Apple's own
    /// keyboard, whose glass starts 52pt above its first key row on every phone.
    private static let systemBand = KeyGrid.Metrics.systemBand
    private static let appleGlassToFirstRow: CGFloat = 52
    private nonisolated static let mini = KeyGrid.Phone(systemRowBelow: true, rowScale: 3 / 2.88)

    /// Per phone: the system's row under the keyboard (globe and dictation, below our view; none
    /// on a Home button phone), Apple's glass height, how far Apple's last key row ends above our
    /// view's bottom edge, and how much taller ours is. On the phones up to 402pt wide Apple's last
    /// row ends 4pt below where any keyboard view reaches, so ours ends at the edge, 4pt higher.
    @Test(arguments: [
        (CGFloat(375), KeyGrid.Phone.homeButton, CGFloat(0), CGFloat(260), CGFloat(4), CGFloat(0)),
        (375, mini, 75, 337, 0, 4),
        (390, .faceID, 75, 328, 0, 4),
        (393, .faceID, 75, 328, 0, 4),
        (402, .faceID, 75, 328, 0, 4),
        (414, .faceID, 75, 347, 7, 0),
        (420, .faceID, 75, 347, 7, 0),
        (428, .faceID, 75, 347, 7, 0),
        (430, .faceID, 75, 347, 7, 0),
        (440, .faceID, 75, 347, 7, 0),
    ])
    func underTheSystemGlassTheRowsSitWhereApplesDo(width: CGFloat, phone: KeyGrid.Phone, systemBottomRow: CGFloat, appleGlass: CGFloat, lastRowGap: CGFloat, taller: CGFloat) {
        let state = KeyboardState()
        state.phone = phone
        state.showsGlobeKey = !phone.systemRowBelow
        state.width = width
        state.systemGlassAbove = true
        let firstRow = state.grid.slot(for: .character("q"))!.frame.minY + state.stripHeight
        #expect(abs(Self.systemBand + firstRow - Self.appleGlassToFirstRow) <= 1)
        let lastRow = state.grid.slots.map(\.frame.maxY).max()!
        #expect(state.grid.height - lastRow == lastRowGap)
        #expect(abs(Self.systemBand + state.height + systemBottomRow - (appleGlass + taller)) <= 1)
    }

    @Test func theSystemGlassLeavesLandscapeAlone() {
        let state = KeyboardState()
        state.orientation = .landscape
        state.width = 724
        let plain = state.height
        state.systemGlassAbove = true
        #expect(state.height == plain)
    }
}
