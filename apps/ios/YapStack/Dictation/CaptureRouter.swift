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
