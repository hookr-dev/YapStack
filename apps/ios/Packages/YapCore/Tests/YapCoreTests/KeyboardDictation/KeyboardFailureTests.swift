import Testing
@testable import YapCore

struct KeyboardFailureTests {
    static let every: [KeyboardFailure] = [.appNotRunning, .dictation(.captureInProgress), .dictation(.microphoneUnavailable)]
        + TranscriptionFailure.allCases.map { .dictation(.transcription($0)) }
        + [.inKeyboard(.microphone), .inKeyboard(.recognition), .inKeyboard(.stoppedEarly)]
        + [.recognizerUnavailable, .speechAssetNotInstalled, .lowMemory, .heldOffAfterFailures].map { .cannotDictateHere($0) }

    @Test(arguments: every) func theStripLabelIsTwoToFourWords(_ failure: KeyboardFailure) {
        let words = failure.stripLabel.split(separator: " ").count
        #expect((2...4).contains(words), "\(failure.stripLabel)")
        #expect(!failure.stripLabel.hasSuffix("."))
    }

    @Test func speechThatCantRunSaysWhyAndOpensTheAppOnlyWhenAsked() {
        let failure = KeyboardFailure.cannotDictateHere(.lowMemory)
        #expect(failure.stripLabel == "Low memory")
        #expect(failure.action == .dictateInApp)
        #expect(failure.action.accessibilityLabel == "Open YapStack")
    }

    @Test func actionsNameWhatTheyActOn() {
        #expect(KeyboardFailure.dictation(.transcription(.noSpeech)).action.title == "Retry")
        #expect(KeyboardFailure.dictation(.transcription(.noSpeech)).action.accessibilityLabel == "Retry dictation")
        #expect(KeyboardFailure.appNotRunning.action.title == "Open")
        #expect(KeyboardFailure.appNotRunning.action.accessibilityLabel == "Open YapStack")
        #expect(KeyboardFailure.inKeyboard(.recognition).action.accessibilityLabel == "Open YapStack")
    }
}
