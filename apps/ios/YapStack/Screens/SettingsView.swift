import SwiftUI
import YapCore

struct SettingsView: View {
    @Environment(CaptureModel.self) private var model
    @AppStorage(PreferenceKey.haptics) private var hapticsEnabled = true
    @AppStorage(DictationSessionLength.storageKey) private var sessionLength = DictationSessionLength.default

    var body: some View {
        List {
            Section("Speech recognition") {
                if model.speechModel == .ready {
                    LabeledContent("Transcribes", value: "On this iPhone")
                    LabeledContent("Model", value: model.speechInstaller.manifest.name)
                } else {
                    SpeechModelRow()
                        .padding(.vertical, 4)
                }
            }

            Section {
                Picker("Keep microphone ready", selection: $sessionLength) {
                    ForEach(DictationSessionLength.allCases, id: \.self) { length in
                        Text(length.title).tag(length)
                    }
                }
            } header: {
                Text("Keyboard")
            } footer: {
                Text(sessionLengthFooter)
            }

            Section {
                Toggle("Haptics", isOn: $hapticsEnabled)
            } footer: {
                Text("Taps you feel when recording starts, pauses, stops or needs attention.")
            }

            Section("Help") {
                NavigationLink("Recording log") {
                    RecordingLogView()
                }
            }
        }
        .navigationTitle("Settings")
    }

    private var sessionLengthFooter: String {
        let base = "Once you start dictating from the keyboard, it dictates in any app without opening YapStack for this long. YapStack holds the microphone, with a Live Activity showing, and keeps nothing until you tap the mic."
        return sessionLength == .untilEnded
            ? base + " iOS ends it after 8 hours."
            : base + " Each dictation starts the time again."
    }
}

/// What happened to each recording, never what was said.
struct RecordingLogView: View {
    @Environment(CaptureModel.self) private var model
    @State private var entries: [JournalEntry] = []

    var body: some View {
        List {
            Section {
                ForEach(entries) { entry in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(entry.event.phrase)
                            .foregroundStyle(.ink)
                        Text(entry.date.formatted(date: .abbreviated, time: .standard))
                            .font(.footnote.monospacedDigit())
                            .foregroundStyle(.inkSecondary)
                    }
                }
            } footer: {
                Text("The log records what happened, never what was said. It stays on this iPhone unless you share it.")
            }
        }
        .overlay {
            if entries.isEmpty {
                ContentUnavailableView("Nothing recorded yet", systemImage: "list.bullet.rectangle")
            }
        }
        .navigationTitle("Recording log")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if !entries.isEmpty {
                ShareLink(item: model.journal.fileURL) {
                    Label("Share log", systemImage: "square.and.arrow.up")
                }
            }
        }
        .onAppear { entries = model.journalEntries() }
    }
}
