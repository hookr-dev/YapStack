import SwiftUI
import WidgetKit

@main
struct YapWidgetsBundle: WidgetBundle {
    var body: some Widget {
        CaptureLiveActivity()
        RecordMeetingControl()
        VoiceNoteControl()
        KeyboardDictationControl()
    }
}
