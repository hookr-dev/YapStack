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
    @Environment(AISettings.self) private var ai
    @Environment(PersonalWordsSettings.self) private var words

    var body: some View {
        List {
            Section {
                ForEach(ai.slots) { slot in
                    NavigationLink {
                        DictationSlotView(id: slot.id)
                    } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(slot.name)
                                .foregroundStyle(.ink)
                            Text(slot.enabled ? "\(slot.style.title) · AI: \(aiSummary(slot))" : "Off")
                                .font(.subheadline)
                                .foregroundStyle(.inkSecondary)
                        }
                        .accessibilityElement(children: .combine)
                    }
                }
            } header: {
                Text("Slots")
            } footer: {
                Text("The same slots as on your computer. The keyboard dictates with the one you pick: tap its name beside the microphone, or hold the microphone.")
            }

            Section {
                NavigationLink {
                    PersonalWordsView()
                } label: {
                    LabeledContent("Personal words", value: words.words.isEmpty ? "None" : "\(words.words.count)")
                }
            } footer: {
                Text("Names and terms written your way in every slot, even Verbatim.")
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

    private func aiSummary(_ slot: DictationSlot) -> String {
        guard slot.rewritesText else { return slot.model == .off ? "Off" : "No instructions" }
        return switch (slot.model, ai.resolve(.dictation(slot.model))) {
        case (.off, _): "Off"
        case (_, .unavailable): "Unavailable"
        case (.inherit, _): "Follows default"
        case let (.model(ref), _): displayName(ref)
        }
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
