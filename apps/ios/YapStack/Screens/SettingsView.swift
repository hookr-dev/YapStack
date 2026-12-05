import SwiftUI
import YapCore

/// The pages of the desktop's settings sidebar, as a grouped list. Search matches the
/// desktop's words for each row, so "parakeet" or "api key" lands where it would there.
struct SettingsView: View {
    @Environment(CaptureModel.self) private var model
    @Environment(AISettings.self) private var ai
    @AppStorage(DictationSessionLength.storageKey) private var sessionLength = DictationSessionLength.default
    @State private var query = ""

    var body: some View {
        List {
            if query.trimmingCharacters(in: .whitespaces).isEmpty {
                pages
            } else {
                results
            }
        }
        .navigationTitle("Settings")
        .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Search settings")
        #if DEBUG
        .task {
            if let seeded = UserDefaults.standard.string(forKey: "settingsSearch") { query = seeded }
        }
        #endif
    }

    @ViewBuilder
    private var pages: some View {
        Section {
            row(.general)
            row(.recording)
            row(.speechRecognition, value: model.speechModel == .ready ? "Ready" : "Not set up")
        }
        Section {
            row(.keyboard, value: sessionLength.title)
            row(.dictation, value: "\(ai.slots.count) slots")
            row(.ai, value: ai.config.defaultModel.map { displayName($0.model) } ?? "Off")
        }
        Section {
            row(.sync, value: "Not yet")
            row(.about)
        }
    }

    @ViewBuilder
    private var results: some View {
        let hits = SettingsIndex.search(query)
        if hits.isEmpty {
            ContentUnavailableView.search(text: query)
                .listRowBackground(Color.clear)
        } else {
            Section {
                ForEach(hits) { entry in
                    NavigationLink {
                        SettingsPageView(page: entry.page)
                    } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(entry.title)
                                .foregroundStyle(.ink)
                            Text(entry.page.title)
                                .font(.subheadline)
                                .foregroundStyle(.inkSecondary)
                        }
                    }
                }
            }
        }
    }

    private func row(_ page: SettingsPage, value: String? = nil) -> some View {
        NavigationLink {
            SettingsPageView(page: page)
        } label: {
            LabeledContent {
                if let value { Text(value) }
            } label: {
                Label {
                    Text(page.title)
                } icon: {
                    Image(systemName: page.symbol)
                        .foregroundStyle(.ink)
                }
            }
        }
    }
}

extension SettingsPage {
    var symbol: String {
        switch self {
        case .general: "gearshape"
        case .recording: "mic"
        case .speechRecognition: "waveform"
        case .keyboard: "keyboard"
        case .dictation: "text.cursor"
        case .ai: "sparkles"
        case .sync: "arrow.triangle.2.circlepath"
        case .about: "info.circle"
        }
    }
}

struct SettingsPageView: View {
    let page: SettingsPage

    var body: some View {
        Group {
            switch page {
            case .general: GeneralSettings()
            case .recording: RecordingSettings()
            case .speechRecognition: SpeechRecognitionSettings()
            case .keyboard: KeyboardSettings()
            case .dictation: DictationSettings()
            case .ai: AISettingsPage()
            case .sync: SyncSettings()
            case .about: AboutSettings()
            }
        }
        .navigationTitle(page.title)
        .navigationBarTitleDisplayMode(.inline)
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
