import AppIntents
import SwiftUI
import YapKeyboardUI
import WidgetKit

/// A toggle, because recording a meeting is binary. Assigned to the Action Button, it starts and
/// stops a meeting from anywhere.
struct RecordMeetingControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: MeetingControl.kind, provider: MeetingRecordingValue()) { isRecording in
            ControlWidgetToggle("Record meeting", isOn: isRecording, action: RecordMeetingIntent()) { isOn in
                Label(isOn ? "Recording" : "Off", systemImage: isOn ? "record.circle.fill" : "record.circle")
                    .symbolEffect(.variableColor, isActive: isOn)
                    .controlWidgetActionHint(isOn ? "Stop" : "Record")
            }
            .tint(.capture)
        }
        .displayName("Record meeting")
        .description("Starts or stops a meeting recording.")
    }
}

struct MeetingRecordingValue: ControlValueProvider {
    var previewValue: Bool { false }

    func currentValue() async throws -> Bool {
        MeetingControl.isRecording
    }
}

/// A one-shot button that starts a voice note.
struct VoiceNoteControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: "dev.yapstack.app.voice-note") {
            ControlWidgetButton(action: StartVoiceNoteIntent()) {
                Label("Voice note", systemImage: "mic")
            }
        }
        .displayName("Voice note")
        .description("Starts recording a voice note.")
    }
}

/// A toggle that holds the microphone for the keyboard, so the first dictation doesn't open
/// YapStack. On while a warm session is ready; off ends it.
struct KeyboardDictationControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: DictationSessionControl.kind, provider: DictationSessionValue()) { isHeld in
            ControlWidgetToggle("Keyboard dictation", isOn: isHeld, action: SetDictationSessionIntent()) { isOn in
                Label(isOn ? "Ready" : "Off", systemImage: isOn ? "keyboard.fill" : "keyboard")
                    .controlWidgetActionHint(isOn ? "End" : "Start")
            }
        }
        .displayName("Keyboard dictation")
        .description("Keeps the microphone ready so the YapStack keyboard dictates without opening the app.")
    }
}

struct DictationSessionValue: ControlValueProvider {
    var previewValue: Bool { false }

    func currentValue() async throws -> Bool {
        DictationSessionControl.isHeld
    }
}

extension ShapeStyle where Self == Color {
    static var capture: Color { .captureAmber }
}
