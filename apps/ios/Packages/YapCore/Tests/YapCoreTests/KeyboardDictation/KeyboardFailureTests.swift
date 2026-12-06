import Testing
@testable import YapCore

struct KeyboardFailureTests {
    static let every: [KeyboardFailure] = [.appNotRunning, .dictation(.captureInProgress), .dictation(.microphoneUnavailable)]
        + TranscriptionFailure.allCases.map { .dictation(.transcription($0)) }
        + [.inKeyboard(.microphone), .inKeyboard(.recognition), .inKeyboard(.stoppedEarly)]

    @Test(arguments: every) func theStripLabelIsTwoToFourWords(_ failure: KeyboardFailure) {
        let words = failure.stripLabel.split(separator: " ").count
        #expect((2...4).contains(words), "\(failure.stripLabel)")
        #expect(!failure.stripLabel.hasSuffix("."))
    }

    @Test func labelsNameTheFailure() {
        #expect(KeyboardFailure.dictation(.transcription(.noSpeech)).stripLabel == "No speech")
        #expect(KeyboardFailure.dictation(.microphoneUnavailable).stripLabel == "Mic unavailable")
        #expect(KeyboardFailure.inKeyboard(.microphone).stripLabel == "Mic unavailable")
    }

    @Test func actionsNameWhatTheyActOn() {
        #expect(KeyboardFailure.dictation(.transcription(.noSpeech)).action.title == "Retry")
        #expect(KeyboardFailure.dictation(.transcription(.noSpeech)).action.accessibilityLabel == "Retry dictation")
        #expect(KeyboardFailure.appNotRunning.action.title == "Open")
        #expect(KeyboardFailure.appNotRunning.action.accessibilityLabel == "Open YapStack")
        #expect(KeyboardFailure.inKeyboard(.recognition).action.accessibilityLabel == "Open YapStack")
    }
}
