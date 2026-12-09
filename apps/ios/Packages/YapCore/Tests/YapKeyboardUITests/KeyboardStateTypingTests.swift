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

    /// Before iOS 27 the pad keeps the letters' 4pt top inset: 4 + 3 × 54 + 48 + 3, against the
    /// letters' 40pt strip + 4 + 3 × 54 + 43 + 3.
    @Test func aDigitPadResizesTheKeyboard() {
        let state = KeyboardState()
        var changes = 0
        state.onLayoutChange = { changes += 1 }
        #expect(state.height == 252)
        state.fieldKeyboard = .numberPad
        #expect(changes == 1)
        #expect(state.height == 217)
        #expect(state.grid.slot(for: .character("1"))!.frame.minY == 4)
        state.fieldKeyboard = .numberPad
        #expect(changes == 1)
    }

    /// Apple's digit pads start their first row 24.7pt below the glass's top edge on the SE, the
    /// 17 Pro and the 17 Pro Max (iOS 27.2), with no bar above it; ours has no strip either.
    private static let appleDigitPadGlassToFirstRow: CGFloat = 24.7

    @Test(arguments: [FieldTraits.Keyboard.numberPad, .decimalPad])
    func aDigitPadHasNoStripAndStartsWhereApplesDoes(keyboard: FieldTraits.Keyboard) {
        let state = KeyboardState()
        state.showsGlobeKey = false
        state.systemGlassAbove = true
        state.fieldKeyboard = keyboard
        #expect(state.stripKind == .none)
        #expect(state.gridTop == 0)
        let firstRow = state.grid.slot(for: .character("1"))!.frame.minY
        #expect(abs(Self.systemBand + firstRow - Self.appleDigitPadGlassToFirstRow) <= 0.5)
        // 8 + 3 × 54 + 48, the last row at the view's bottom edge as the letters' is.
        #expect(state.height == 218)
    }

    /// A Home button phone's decimal pad has no free key for the globe, so a strip holds it, and
    /// only it, over the pad with the letters' top inset.
    @Test func aDecimalPadKeepsAStripOnlyForTheGlobe() {
        let state = KeyboardState()
        state.phone = .homeButton
        state.width = 375
        state.systemGlassAbove = true
        state.showsGlobeKey = true
        state.fieldKeyboard = .decimalPad
        #expect(state.stripKind == .globeOnly)
        #expect(state.gridTop == KeyboardState.stripHeightUnderGlass)
        // 32 + 3 + 3 × 54 + 48 + 4.
        #expect(state.height == 249)
        state.fieldKeyboard = .numberPad
        #expect(state.stripKind == .none)
    }

    @Test func aDigitPadShowsItsKeysOnTheCompactFaceAndClosesPanels() {
        let state = KeyboardState()
        state.face = .compact
        state.panel = .menu
        state.fieldKeyboard = .numberPad
        #expect(state.panel == nil)
        #expect(state.showsKeys)
        #expect(state.height == 217)
    }

    /// When iOS draws its band inside the view as a top inset, the keyboard goes under it: the
    /// keys sit as far below the glass's top edge as when the band sits above the view. The inset
    /// may arrive after the keyboard appears, and may go again.
    @Test func anInsetThatArrivesAfterAppearingMovesTheKeyboardUnderIt() {
        let state = KeyboardState()
        state.systemGlassAbove = true
        let above = state.height
        let gridTop = state.gridTop
        var changes = 0
        state.onLayoutChange = { changes += 1 }
        state.reportedTopInset = Self.systemBand
        #expect(changes == 1)
        #expect(state.height == above + Self.systemBand)
        #expect(state.gridTop == gridTop + Self.systemBand)
        state.reportedTopInset = 0
        #expect(changes == 2)
        #expect(state.height == above)
    }

    /// Only the band counts: an inset in landscape, or before iOS 27, never pads the keyboard, and
    /// turning the phone drops it in the same change as the orientation.
    @Test func anInsetOutsideTheBandIsIgnored() {
        let state = KeyboardState()
        state.reportedTopInset = 20
        #expect(state.systemTopInset == 0)
        state.systemGlassAbove = true
        #expect(state.systemTopInset == Self.systemBand)
        state.orientation = .landscape
        state.width = 724
        #expect(state.systemTopInset == 0)
        #expect(state.gridTop == state.stripHeight)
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

    /// Under the glass crown the strip's side margin equals the crown, so the mic sits as far from
    /// the glass's right edge as from its top; without a crown it keeps the corner clearance.
    @Test func theStripSideMarginMatchesTheCrown() {
        let state = KeyboardState()
        state.width = 402
        state.systemGlassAbove = true
        #expect(state.stripEdgeClearance == Self.systemBand)
        state.orientation = .landscape
        #expect(state.stripEdgeClearance == 12)
    }

    private static let systemBand = KeyGrid.Metrics.systemBand
    /// Measured on iOS 27.2: Apple's keyboard glass starts 52pt above its first key row on every
    /// phone. Ours starts 66pt above it, the crown, the strip and a crown-deep margin below the
    /// strip, by the owner's choice; the 14pt difference makes the keyboard that much taller.
    private static let appleGlassToFirstRow: CGFloat = 52
    private static let glassToFirstRow: CGFloat = 66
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
    func underTheSystemGlassTheRowsKeepApplesSizes(width: CGFloat, phone: KeyGrid.Phone, systemBottomRow: CGFloat, appleGlass: CGFloat, lastRowGap: CGFloat, taller: CGFloat) {
        let state = KeyboardState()
        state.phone = phone
        state.showsGlobeKey = !phone.systemRowBelow
        state.width = width
        state.systemGlassAbove = true
        let firstRow = state.grid.slot(for: .character("q"))!.frame.minY + state.gridTop
        #expect(Self.systemBand + firstRow == Self.glassToFirstRow)
        let lastRow = state.grid.slots.map(\.frame.maxY).max()!
        #expect(state.grid.height - lastRow == lastRowGap)
        let spaceBelowStrip = Self.glassToFirstRow - Self.appleGlassToFirstRow
        #expect(abs(Self.systemBand + state.height + systemBottomRow - (appleGlass + taller + spaceBelowStrip)) <= 1)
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
