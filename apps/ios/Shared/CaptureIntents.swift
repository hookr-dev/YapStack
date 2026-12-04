import AppIntents
import Foundation
import WidgetKit
import YapCore

// Compiled into the app and the widget extension. The widget only displays these intents; the
// system runs their `perform` in the app's process, where `CaptureCommands.handler` is set.

@MainActor
protocol CaptureCommandHandling: AnyObject {
    func togglePause()
    func endDictationSession()
    func setMeetingRecording(_ isOn: Bool) async
    func startVoiceNote() async
}

@MainActor
enum CaptureCommands {
    static var handler: (any CaptureCommandHandling)?
}

/// The one interactive control on the Live Activity. Pause is reversible; Stop stays in the app.
struct TogglePauseIntent: LiveActivityIntent {
    static let title: LocalizedStringResource = "Pause or Resume Recording"
    static let isDiscoverable = false

    @MainActor
    func perform() async throws -> some IntentResult {
        CaptureCommands.handler?.togglePause()
        return .result()
    }
}

/// Releases the microphone the warm dictation session holds.
struct EndDictationSessionIntent: LiveActivityIntent {
    static let title: LocalizedStringResource = "End Dictation Session"
    static let isDiscoverable = false

    @MainActor
    func perform() async throws -> some IntentResult {
        CaptureCommands.handler?.endDictationSession()
        return .result()
    }
}

/// The Control Center toggle, which the Action Button can also run.
struct RecordMeetingIntent: SetValueIntent, AudioRecordingIntent {
    static let title: LocalizedStringResource = "Record Meeting"

    @Parameter(title: "Recording")
    var value: Bool

    @MainActor
    func perform() async throws -> some IntentResult {
        await CaptureCommands.handler?.setMeetingRecording(value)
        return .result()
    }
}

struct StartVoiceNoteIntent: AudioRecordingIntent {
    static let title: LocalizedStringResource = "Record Voice Note"

    @MainActor
    func perform() async throws -> some IntentResult {
        await CaptureCommands.handler?.startVoiceNote()
        return .result()
    }
}

/// The Record meeting control's value, which the app writes and the widget extension reads.
enum MeetingControl {
    static let kind = "dev.yapstack.app.record-meeting"
    private static let key = "meetingRecording"

    static var isRecording: Bool {
        get { UserDefaults(suiteName: AppGroup.identifier)?.bool(forKey: key) ?? false }
        set {
            UserDefaults(suiteName: AppGroup.identifier)?.set(newValue, forKey: key)
            ControlCenter.shared.reloadControls(ofKind: kind)
        }
    }
}
