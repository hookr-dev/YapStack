import Testing
import YapCore
@testable import YapKeyboardUI

@MainActor
struct KeyboardStateStripTests {
    static let chosen = SlotOption(id: "3", name: "Engineer", detail: "Formal · AI with Gemini")
    static let untouched = SlotOption(id: "1", name: "Dictate", detail: "Standard · No AI", isUntouchedDefault: true)

    @Test func anOpenPanelPutsTheWholeStatusBackInTheStrip() {
        let state = KeyboardState()
        state.face = .compact
        state.phase = .finishing(elapsed: 3)
        #expect(state.strip.lane == .empty)
        state.panel = .slots
        #expect(state.strip.lane == .dictation)
        #expect(state.strip.showsProgress)
    }

    @Test func aStoredSlotIDWithoutTheSlotShowsNoChip() {
        let state = KeyboardState()
        state.slots = [Self.chosen]
        state.slotID = "gone"
        #expect(state.strip.lane == .empty)
        state.slotID = Self.chosen.id
        #expect(state.strip.lane == .slot)
    }

    @Test func theUntouchedDefaultSlotShowsNoChip() {
        let state = KeyboardState()
        state.slots = [Self.untouched, Self.chosen]
        state.slotID = Self.untouched.id
        #expect(state.strip.lane == .empty)
    }

    @Test func aRescuedDictationAndAFailureShareOneChip() {
        let state = KeyboardState()
        state.rescued = RescuedDictation(text: "Pick up milk.")
        state.phase = .failed(.dictation(.transcription(.noSpeech, audio: .nothingToSave)))
        #expect(state.strip.lane == .rescued)
        #expect(state.strip.mic == .microphone)
    }
}
