import AVFAudio
import SwiftUI
import YapCore

struct GeneralSettings: View {
    @AppStorage(PreferenceKey.haptics) private var hapticsEnabled = true

    var body: some View {
        List {
            Section {
                Toggle("Haptics", isOn: $hapticsEnabled)
            } footer: {
                Text("Taps you feel when recording starts, pauses, stops or needs attention.")
            }

            Section {
                LabeledContent("Usage analytics", value: "None")
            } footer: {
                Text("YapStack on iPhone collects no usage data.")
            }
        }
    }
}

struct RecordingSettings: View {
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var scenePhase
    @State private var permission = AVAudioApplication.shared.recordPermission

    var body: some View {
        List {
            Section {
                LabeledContent("Microphone access", value: permissionText)
                if permission == .denied {
                    Button("Open iOS Settings") {
                        if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
                    }
                }
            } footer: {
                Text("Meetings record the microphone only. iOS doesn't let apps record other apps' sound.")
            }

            Section {
                LabeledContent("Saved audio", value: "On this iPhone")
            } footer: {
                Text("Every recording keeps its audio until you delete it.")
            }
        }
        .onChange(of: scenePhase) {
            permission = AVAudioApplication.shared.recordPermission
        }
    }

    private var permissionText: String {
        switch permission {
        case .granted: "Allowed"
        case .denied: "Off"
        default: "Asks when you record"
        }
    }
}

struct SpeechRecognitionSettings: View {
    @Environment(CaptureModel.self) private var model

    var body: some View {
        List {
            Section {
                if model.speechModel == .ready {
                    LabeledContent("Transcribes", value: "On this iPhone")
                    LabeledContent("Model", value: model.speechInstaller.manifest.name)
                } else {
                    SpeechModelRow()
                        .padding(.vertical, 4)
                }
                LabeledContent("Languages", value: "25 European languages")
            } footer: {
                Text("Speech becomes text on this iPhone, even offline.")
            }
        }
    }
}

struct DictationSettings: View {
    var body: some View {
        List {
            Section {
                ForEach(DictationSlot.defaults) { slot in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(slot.name)
                            .foregroundStyle(.ink)
                        Text("\(slot.style.title) · AI: Off")
                            .font(.subheadline)
                            .foregroundStyle(.inkSecondary)
                    }
                    .accessibilityElement(children: .combine)
                }
            } header: {
                Text("Slots")
            } footer: {
                Text("The same slots as on your computer. On iPhone, the keyboard writes what it hears for now.")
            }

            Section("Styles") {
                ForEach(DictationStyle.allCases, id: \.self) { style in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(style.title)
                            .foregroundStyle(.ink)
                        Text(style.hint)
                            .font(.subheadline)
                            .foregroundStyle(.inkSecondary)
                    }
                    .accessibilityElement(children: .combine)
                }
            }
        }
    }
}

struct AISettings: View {
    var body: some View {
        List {
            Section {
                NavigationLink {
                    AIProvidersView()
                } label: {
                    LabeledContent("Providers", value: "None connected")
                }
            } footer: {
                Text("YapStack works without AI. Nothing goes to a provider until you connect one.")
            }
        }
    }
}

/// Every provider the desktop connects to, in its order. Connecting from iPhone isn't built
/// yet, so each Connect stays disabled and says so.
struct AIProvidersView: View {
    var body: some View {
        List {
            Section {
                ForEach(AIProviderKind.allCases) { kind in
                    HStack(spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(kind.name)
                                .foregroundStyle(.ink)
                            Text(kind.detail)
                                .font(.subheadline)
                                .foregroundStyle(.inkSecondary)
                        }
                        Spacer(minLength: 8)
                        VStack(alignment: .trailing, spacing: 2) {
                            Button("Connect") {}
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                                .disabled(true)
                            Text("Coming next")
                                .font(.caption)
                                .foregroundStyle(.inkSecondary)
                        }
                        .accessibilityElement(children: .ignore)
                        .accessibilityLabel("Connect, coming next")
                    }
                }
            } footer: {
                Text("Connecting a provider on iPhone comes in a later update.")
            }
        }
        .navigationTitle("Providers")
        .navigationBarTitleDisplayMode(.inline)
    }
}

private extension AIProviderKind {
    var detail: String {
        if isLocalServer { return "Runs on your computer" }
        if needsKey { return "Needs an API key" }
        return "Any OpenAI-compatible server"
    }
}

struct SyncSettings: View {
    var body: some View {
        List {
            Section {
                Text("Sync with your computer isn't on iPhone yet. Recordings stay on this iPhone. Use Share to move one now.")
                    .foregroundStyle(.ink)
            }
        }
    }
}

/// The licences of code and data adapted from other projects, from the bundled
/// THIRD_PARTY_NOTICES.md.
struct AcknowledgementsView: View {
    private let notices = Bundle.main.url(forResource: "THIRD_PARTY_NOTICES", withExtension: "md")
        .flatMap { try? String(contentsOf: $0, encoding: .utf8) } ?? ""

    var body: some View {
        ScrollView {
            Text(notices)
                .font(.footnote.monospaced())
                .foregroundStyle(.ink)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding()
        }
        .navigationTitle("Acknowledgements")
        .navigationBarTitleDisplayMode(.inline)
    }
}

struct AboutSettings: View {
    var body: some View {
        List {
            Section {
                NavigationLink("Recording log") {
                    RecordingLogView()
                }
            } footer: {
                Text("What happened to each recording, never what was said.")
            }

            Section {
                LabeledContent("Version", value: Self.version)
                NavigationLink("Acknowledgements") {
                    AcknowledgementsView()
                }
            }
        }
    }

    private static var version: String {
        let info = Bundle.main.infoDictionary
        let short = info?["CFBundleShortVersionString"] as? String ?? "?"
        let build = info?["CFBundleVersion"] as? String ?? "?"
        return "\(short) (\(build))"
    }
}
