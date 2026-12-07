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

extension ShapeStyle where Self == Color {
    static var capture: Color { .captureAmber }
}
