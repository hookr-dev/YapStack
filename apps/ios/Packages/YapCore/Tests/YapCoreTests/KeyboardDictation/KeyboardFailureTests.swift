import Testing
@testable import YapCore

struct KeyboardFailureTests {
    static let every: [KeyboardFailure] = [.appNotRunning, .dictation(.captureInProgress), .dictation(.microphoneUnavailable)]
        + DictationAudio.allCases.map { .dictation(.interrupted(audio: $0)) }
        + TranscriptionFailure.allCases.flatMap { failure in DictationAudio.allCases.map { .dictation(.transcription(failure, audio: $0)) } }
        + [InKeyboardFailure.microphone, .recognition, .stoppedEarly].flatMap { [.inKeyboard($0, audioSaved: true), .inKeyboard($0, audioSaved: false)] }
        + [.microphoneNotGranted, .recognizerUnavailable, .speechAssetNotInstalled, .lowMemory, .heldOffAfterFailures].map { .cannotDictateHere($0) }
        + [.resultNotReceived(audioSaved: true), .resultNotReceived(audioSaved: false)]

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
        #expect(KeyboardFailure.dictation(.transcription(.noSpeech, audio: .nothingToSave)).action.title == "Retry")
        #expect(KeyboardFailure.dictation(.transcription(.noSpeech, audio: .nothingToSave)).action.accessibilityLabel == "Retry dictation")
        #expect(KeyboardFailure.appNotRunning.action.title == "Open")
        #expect(KeyboardFailure.appNotRunning.action.accessibilityLabel == "Open YapStack")
        #expect(KeyboardFailure.inKeyboard(.recognition, audioSaved: true).action.accessibilityLabel == "Open YapStack")
    }

    @Test func anUnavailableMicrophoneOpensTheAppToDictateThere() {
        let failure = KeyboardFailure.dictation(.microphoneUnavailable)
        #expect(failure.stripLabel == "Mic unavailable")
        #expect(failure.sentence == "Couldn't use the microphone. Open YapStack to dictate.")
        #expect(KeyboardFailure.inKeyboard(.microphone, audioSaved: false).sentence == "The keyboard couldn't use the microphone. Open YapStack to dictate.")
        #expect(failure.action == .dictateInApp)
    }

    @Test func anInterruptedDictationSaysItsAudioIsSavedAndOpensTheApp() {
        let failure = KeyboardFailure.dictation(.interrupted(audio: .saved))
        #expect(failure.stripLabel == "Mic interrupted")
        #expect(failure.sentence == "The microphone was interrupted. The audio is saved in YapStack.")
        #expect(failure.action == .openApp)
    }

    @Test(arguments: [
        KeyboardFailure.dictation(.interrupted(audio: .nothingToSave)), .dictation(.transcription(.recognitionFailed, audio: .nothingToSave)),
        .inKeyboard(.recognition, audioSaved: false), .inKeyboard(.stoppedEarly, audioSaved: false),
    ])
    func withoutSavedAudioItOffersRetryAndPromisesNothingInTheApp(_ failure: KeyboardFailure) {
        #expect(failure.detail == "Try again.")
        #expect(failure.action == .retry)
    }

    @Test func audioThatCouldntBeSavedIsSaidInTheStripItself() {
        for failure in [DictationFailure.interrupted(audio: .notSaved), .transcription(.recognitionFailed, audio: .notSaved)] {
            #expect(KeyboardFailure.dictation(failure).stripLabel == "Audio not saved")
            #expect(KeyboardFailure.dictation(failure).detail == "The audio couldn't be saved.")
        }
    }

    @Test func aMissingMicrophoneSaysSoAndOpensTheAppOnlyWhenAsked() {
        let failure = KeyboardFailure.cannotDictateHere(.microphoneNotGranted)
        #expect(failure.stripLabel == "Needs microphone")
        #expect(failure.sentence == "The keyboard needs microphone access. Open YapStack to dictate there.")
        #expect(failure.action == .dictateInApp)
    }

    @Test func wordsThatNeverArriveSaySoAndPointToTheSavedAudio() {
        let saved = KeyboardFailure.resultNotReceived(audioSaved: true)
        #expect(saved.stripLabel == "Words not received")
        #expect(saved.sentence == "Couldn't get the words. The audio is saved in YapStack.")
        #expect(saved.action == .openApp)
        let unsaved = KeyboardFailure.resultNotReceived(audioSaved: false)
        #expect(unsaved.sentence == "Couldn't get the words. Try again.")
        #expect(unsaved.action == .retry)
    }

    @Test func soundWithoutWordsDoesNotClaimThereWasNoSpeech() {
        let failure = KeyboardFailure.dictation(.transcription(.noSpeech, audio: .saved))
        #expect(failure.stripLabel == "No words found")
        #expect(failure.sentence == "Couldn't make out any words. The audio is saved in YapStack.")
        #expect(failure.action == .openApp)
    }

    @Test(arguments: every) func namesTheProductAtMostOnce(_ failure: KeyboardFailure) {
        #expect(failure.sentence.components(separatedBy: "YapStack").count <= 2, "\(failure.sentence)")
    }

    @Test func theHoldOffReadsAsTemporary() {
        let failure = KeyboardFailure.cannotDictateHere(.heldOffAfterFailures)
        #expect(failure.stripLabel == "Dictation paused")
        #expect(failure.sentence == "Dictation failed twice, so it's paused for an hour. Open YapStack to dictate there.")
    }
}
