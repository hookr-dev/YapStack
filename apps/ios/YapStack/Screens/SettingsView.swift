import SwiftUI
import YapCore

struct SettingsView: View {
    @Environment(CaptureModel.self) private var model

    var body: some View {
        List {
            Section("Speech recognition") {
                if model.speechModel == .ready {
                    LabeledContent("Transcribes", value: "On this iPhone")
                    LabeledContent("Model", value: model.speechInstaller.manifest.name)
                } else {
                    SpeechDownloadCard()
                        .listRowInsets(EdgeInsets())
                        .listRowBackground(Color.clear)
                }
            }

            Section("Help") {
                NavigationLink("Recording log") {
                    RecordingLogView()
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(.paper)
        .navigationTitle("Settings")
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
                            .foregroundStyle(.inkMuted)
                    }
                }
            } footer: {
                Text("The log records what happened, never what was said. It stays on this iPhone unless you share it.")
            }
        }
        .scrollContentBackground(.hidden)
        .background(.paper)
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
