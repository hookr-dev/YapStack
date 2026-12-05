import SwiftUI
import YapCore

/// Settings › Keyboard. Each keyboard setting is its own section with a one-line footer.
struct KeyboardSettings: View {
    @AppStorage(DictationSessionLength.storageKey) private var sessionLength = DictationSessionLength.default

    var body: some View {
        List {
            Section {
                Picker("Keep microphone ready", selection: $sessionLength) {
                    ForEach(DictationSessionLength.allCases, id: \.self) { length in
                        Text(length.title).tag(length)
                    }
                }
            } footer: {
                Text(sessionLengthFooter)
            }
        }
    }

    private var sessionLengthFooter: String {
        let base = "How long the keyboard can dictate without opening YapStack. A Live Activity shows while the microphone is ready, and nothing is kept until you tap the mic."
        return sessionLength == .untilEnded
            ? base + " iOS ends it after 8 hours."
            : base + " Each dictation starts the time again."
    }
}
