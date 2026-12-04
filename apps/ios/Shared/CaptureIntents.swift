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
    /// Arms or ends the warm dictation session. `canAskForPermission` is true once the app is in
    /// the foreground, where the microphone prompt can show.
    func setDictationSessionHeld(_ isHeld: Bool, canAskForPermission: Bool) async -> DictationSessionHold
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

/// What arming or ending the warm dictation session came to.
enum DictationSessionHold: Equatable, Sendable {
    case held
    case released
    /// The microphone needs a permission answer, which only the app in the foreground can ask for.
    case needsApp
    /// A meeting or voice note holds the microphone.
    case recording
    case microphoneUnavailable
}

enum DictationSessionIntentError: Error, CustomLocalizedStringResourceConvertible {
    case recording
    case microphoneUnavailable

    var localizedStringResource: LocalizedStringResource {
        switch self {
        case .recording: "YapStack is recording. Stop that recording to dictate."
        case .microphoneUnavailable: "YapStack couldn't use the microphone. Open YapStack to check."
        }
    }
}

/// Holds the microphone for the keyboard without opening the app, so the YapStack keyboard
/// dictates in place in any app for the length set in Settings. The Control Center and Lock
/// Screen toggle, which the Action Button and Shortcuts can also run. As an audio-recording
/// intent it may start the microphone from the background; the session's Live Activity shows for
/// as long as it is held. When the microphone has never been allowed, it opens the app to ask.
struct SetDictationSessionIntent: SetValueIntent, AudioRecordingIntent {
    static let title: LocalizedStringResource = "Keyboard Dictation"
    static let description = IntentDescription(
        "Keeps the microphone ready so the YapStack keyboard can dictate in any app without opening YapStack."
    )
    static let supportedModes: IntentModes = [.background, .foreground(.dynamic)]

    @Parameter(title: "Ready")
    var value: Bool

    init() {}

    init(value: Bool) {
        self.value = value
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        guard let handler = CaptureCommands.handler else { throw DictationSessionIntentError.microphoneUnavailable }
        var hold = await handler.setDictationSessionHeld(value, canAskForPermission: false)
        if hold == .needsApp {
            try await continueInForeground("Open YapStack to allow the microphone.", alwaysConfirm: false)
            hold = await handler.setDictationSessionHeld(value, canAskForPermission: true)
        }
        switch hold {
        case .held, .released: return .result()
        case .recording: throw DictationSessionIntentError.recording
        case .needsApp, .microphoneUnavailable: throw DictationSessionIntentError.microphoneUnavailable
        }
    }
}

/// The Keyboard dictation control's value: whether a warm session holds the microphone, read from
/// the session file the app writes.
enum DictationSessionControl {
    static let kind = "dev.yapstack.app.keyboard-dictation"

    static var isHeld: Bool {
        DictationAvailability(DictationExchange()?.session.read()).isReady
    }

    static func reload() {
        ControlCenter.shared.reloadControls(ofKind: kind)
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
