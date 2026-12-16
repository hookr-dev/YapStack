import AVFoundation
import YapCore

/// Sends intents and the keyboard's requests to whichever recorder they belong to. The microphone
/// has one owner at a time: a meeting or voice note ends the warm dictation session, and the
/// keyboard is refused while one records.
@MainActor
final class CaptureRouter: CaptureCommandHandling {
    let capture: CaptureModel
    let dictation: DictationSession

    init(capture: CaptureModel, dictation: DictationSession) {
        self.capture = capture
        self.dictation = dictation
        capture.onWillCapture = { [dictation] in dictation.end() }
    }

    func dictate(_ request: DictationRequest) async {
        guard capture.capture == nil else {
            dictation.refuse(request, because: .captureInProgress)
            return
        }
        await dictation.begin(request)
    }

    /// The keyboard menu's Start: Keyboard dictation becomes Ready without dictating. A refusal
    /// goes back to the keyboard as the request's failure, as a refused dictation does.
    func makeReady(for request: DictationRequest) async {
        let hold = await setDictationSessionHeld(true, canAskForPermission: true)
        if let failure = hold.failure { dictation.refuse(request, because: failure) }
    }

    func togglePause() {
        guard let active = capture.capture else {
            dictation.togglePause()
            return
        }
        if active.pause == nil { capture.pause() } else { capture.resume() }
    }

    func endDictationSession() {
        dictation.end()
    }

    func setDictationSessionHeld(_ isHeld: Bool, canAskForPermission: Bool) async -> DictationSessionHold {
        guard isHeld else {
            dictation.end()
            return .released
        }
        guard capture.capture == nil else { return .recording }
        // The permission prompt can't show from the background, so an unanswered one opens the app.
        let permission = AVAudioApplication.shared.recordPermission
        if permission == .undetermined, !canAskForPermission { return .needsApp }
        guard permission != .denied else { return .microphoneUnavailable }
        return await dictation.hold() ? .held : .microphoneUnavailable
    }

    func setMeetingRecording(_ isOn: Bool) async {
        if isOn {
            await capture.start(.meeting)
        } else if capture.capture?.recording.kind == .meeting {
            capture.stop()
        }
    }

    func startVoiceNote() async {
        await capture.start(.voiceNote)
    }
}

extension RecordingKind {
    var activityKind: CaptureActivityAttributes.Kind {
        switch self {
        case .meeting: .meeting
        case .voiceNote: .voiceNote
        }
    }
}

private extension DictationSessionHold {
    /// What the keyboard shows when Start couldn't make Keyboard dictation Ready.
    var failure: DictationFailure? {
        switch self {
        case .held, .released: nil
        case .recording: .captureInProgress
        case .needsApp, .microphoneUnavailable: .microphoneUnavailable
        }
    }
}
