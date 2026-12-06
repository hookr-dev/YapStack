import Foundation
import Testing
@testable import YapCore

struct KeyboardStripTests {
    typealias Input = KeyboardStrip.Input

    @Test func dictationOutranksEverything() {
        let input = Input(dictation: .recording(pausable: true), hasRescued: true, warning: .fullAccess, hasSuggestions: true)
        #expect(KeyboardStrip.resolve(input).lane == .dictation)
    }

    @Test func aRescuedDictationOutranksWarningsAndSuggestions() {
        let input = Input(hasRescued: true, warning: .fullAccess, hasSuggestions: true)
        #expect(KeyboardStrip.resolve(input).lane == .rescued)
    }

    @Test func aWarningOutranksSuggestionsAtAWordBoundary() {
        #expect(KeyboardStrip.resolve(Input(warning: .fullAccess, hasSuggestions: true)).lane == .warning)
    }

    @Test func aWarningStepsAsideWhileAWordIsTyped() {
        let typing = Input(warning: .fullAccess, hasSuggestions: true, isComposingWord: true)
        #expect(KeyboardStrip.resolve(typing).lane == .suggestions)
    }

    @Test func suggestionsThenEmpty() {
        #expect(KeyboardStrip.resolve(Input(hasSuggestions: true)).lane == .suggestions)
        #expect(KeyboardStrip.resolve(Input()).lane == .empty)
    }

    @Test func aChosenSlotFillsTheLaneOnlyWhenNothingElseNeedsIt() {
        #expect(KeyboardStrip.resolve(Input(slot: .other)).lane == .slot)
        #expect(KeyboardStrip.resolve(Input(hasSuggestions: true, slot: .other)).lane == .suggestions)
        #expect(KeyboardStrip.resolve(Input(warning: .fullAccess, slot: .other)).lane == .warning)
        #expect(KeyboardStrip.resolve(Input(dictation: .rewriting, slot: .other)).lane == .dictation)
    }

    @Test func theDefaultSlotShowsNoChipOnEitherFace() {
        #expect(KeyboardStrip.resolve(Input(slot: .standard)).lane == .empty)
        #expect(KeyboardStrip.resolve(Input(slot: .standard, face: .compact)).lane == .empty)
        #expect(KeyboardStrip.resolve(Input(slot: .other, face: .compact)).lane == .slot)
    }

    @Test func theShippedDictateSlotIsTheDefault() {
        #expect(KeyboardStrip.SlotChoice(slotID: DictationSlot.defaults[0].id) == .standard)
        #expect(KeyboardStrip.SlotChoice(slotID: DictationSlot.defaults[1].id) == .other)
        #expect(KeyboardStrip.SlotChoice(slotID: nil) == .unknown)
    }

    @Test func theCompactLaneLeavesProgressToTheFace() {
        for status in [KeyboardStrip.DictationStatus.opening, .starting, .recording(pausable: true), .paused, .rewriting, .inserted] {
            let strip = KeyboardStrip.resolve(Input(dictation: status, face: .compact))
            #expect(strip.lane == .dictation)
            #expect(!strip.showsProgress)
        }
        #expect(KeyboardStrip.resolve(Input(dictation: .transcribing, face: .compact)).lane == .empty)
        #expect(KeyboardStrip.resolve(Input(dictation: .transcribing)).lane == .dictation)
        #expect(KeyboardStrip.resolve(Input(dictation: .recording(pausable: true))).showsProgress)
    }

    @Test func errorsStayInTheCompactLane() {
        #expect(KeyboardStrip.resolve(Input(hasRescued: true, slot: .other, face: .compact)).lane == .rescued)
        #expect(KeyboardStrip.resolve(Input(warning: .fullAccess, face: .compact)).lane == .warning)
    }

    @Test func theReceiptAfterAnInsertIsADictationLane() {
        for status in [KeyboardStrip.DictationStatus.inserted, .undone, .kept] {
            #expect(KeyboardStrip.resolve(Input(dictation: status, hasSuggestions: true)).lane == .dictation)
        }
    }

    @Test func theMicStaysPutAndChangesWhatItDoes() {
        func mic(_ status: KeyboardStrip.DictationStatus) -> KeyboardStrip.MicKey {
            KeyboardStrip.resolve(Input(dictation: status)).mic
        }
        #expect(mic(.idle) == .microphone)
        #expect(mic(.opening) == .processing)
        #expect(mic(.starting) == .processing)
        #expect(mic(.recording(pausable: false)) == .stop)
        #expect(mic(.paused) == .stop)
        #expect(mic(.transcribing) == .processing)
        #expect(mic(.inserted) == .microphone)
    }

    @Test func pauseSitsBesideStopOnlyWhenTheMicrophoneCanPause() {
        func companion(_ status: KeyboardStrip.DictationStatus) -> KeyboardStrip.Companion {
            KeyboardStrip.resolve(Input(dictation: status)).companion
        }
        #expect(companion(.idle) == .recents)
        #expect(companion(.recording(pausable: true)) == .pause)
        #expect(companion(.paused) == .resume)
        #expect(companion(.recording(pausable: false)) == .none)
        #expect(companion(.transcribing) == .none)
        #expect(companion(.inserted) == .recents)
    }

    @Test func discardTakesTwoTapsWithinTheWindow() {
        var confirmation = DiscardConfirmation()
        let start = Date(timeIntervalSinceReferenceDate: 0)
        #expect(confirmation.tap(at: start) == false)
        #expect(confirmation.isArmed(at: start.addingTimeInterval(1)))
        #expect(confirmation.tap(at: start.addingTimeInterval(1)) == true)
        #expect(!confirmation.isArmed(at: start.addingTimeInterval(1)))
    }

    @Test func anArmedDiscardLapses() {
        var confirmation = DiscardConfirmation()
        let start = Date(timeIntervalSinceReferenceDate: 0)
        _ = confirmation.tap(at: start)
        let late = start.addingTimeInterval(DiscardConfirmation.window + 0.1)
        #expect(!confirmation.isArmed(at: late))
        #expect(confirmation.tap(at: late) == false)
    }
}
