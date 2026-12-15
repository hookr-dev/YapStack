import SwiftUI
import YapCore

/// Settings › AI: the providers, the default model and the dictation default.
struct AISettingsPage: View {
    @Environment(AISettings.self) private var ai

    var body: some View {
        List {
            Section {
                NavigationLink {
                    AIProvidersView()
                } label: {
                    LabeledContent("Providers", value: providersSummary)
                }
            } footer: {
                Text("YapStack works without AI. Nothing goes to a provider until you choose a model for it.")
            }

            Section {
                ModelPickerRow(
                    title: "Default model",
                    modes: .modelOnly,
                    choice: defaultModel,
                    resolution: ai.resolve(.chat(override: nil))
                )
                ModelPickerRow(
                    title: "Dictation AI rewrite",
                    modes: .inherit,
                    choice: dictationDefault,
                    resolution: ai.resolve(.dictation(.inherit)),
                    inheritTarget: ai.config.defaultModel
                )
            } header: {
                Text("Models")
            } footer: {
                Text("Slots set to Use default rewrite with the Dictation AI rewrite model. If that's unset, they use the default model.")
            }
        }
    }

    private var providersSummary: String {
        let count = ai.config.providers.count
        return count == 0 ? "None connected" : "\(count) connected"
    }

    /// The main default is a model or nothing; the picker shows nothing as "Choose a model".
    private var defaultModel: Binding<SlotModelChoice> {
        Binding(
            get: { ai.config.defaultModel.map(SlotModelChoice.model) ?? .off },
            set: { ai.setDefaultModel($0.ref) }
        )
    }

    private var dictationDefault: Binding<SlotModelChoice> {
        Binding(
            get: {
                if case let .model(ref) = ai.config.usageDefaults.dictation { .model(ref) } else { .inherit }
            },
            set: { ai.setUsageDefault(.dictation, $0.ref.map(ModelChoice.model) ?? .inherit) }
        )
    }
}

/// Connected providers first, then every kind grouped by where its requests go. Connecting
/// validates by listing the provider's models; nothing is saved until that works.
struct AIProvidersView: View {
    @Environment(AISettings.self) private var ai
    @State private var connecting: AIProviderKind?

    var body: some View {
        List {
            if !ai.config.providers.isEmpty {
                Section("Connected") {
                    ForEach(ai.config.providers) { provider in
                        NavigationLink {
                            ProviderDetailView(id: provider.id)
                        } label: {
                            HStack(spacing: 12) {
                                ProviderMarkView(kind: provider.kind, label: provider.label)
                                    .foregroundStyle(provider.enabled ? .ink : .inkTertiary)
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(provider.label)
                                        .foregroundStyle(.ink)
                                    ProviderStatusLine(provider: provider, summarizesFailure: true)
                                }
                            }
                        }
                    }
                }
            }

            ForEach(ProviderGroup.allCases, id: \.self) { group in
                Section {
                    ForEach(AIProviderKind.kinds(in: group)) { kind in
                        HStack(spacing: 12) {
                            ProviderMarkView(kind: kind)
                                .foregroundStyle(.inkSecondary)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(kind.name)
                                    .foregroundStyle(.ink)
                                Text(kind.tagline)
                                    .font(.subheadline)
                                    .foregroundStyle(.inkSecondary)
                            }
                            .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
                            Spacer(minLength: 8)
                            Button(isConnected(kind) ? "Add" : "Connect") { connecting = kind }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                                .accessibilityLabel(isConnected(kind) ? "Add another \(kind.name) account" : "Connect \(kind.name)")
                        }
                    }
                } header: {
                    Text(group.title)
                } footer: {
                    if group == .cloud {
                        Text("Keys stay in this iPhone’s Keychain and never sync.")
                    }
                }
            }
        }
        .navigationTitle("Providers")
        .navigationBarTitleDisplayMode(.inline)
        .sheet(item: $connecting) { kind in
            AIConnectView(kind: kind)
        }
        #if DEBUG
        .task {
            // `-connectKind <kind>` opens Connect, for screenshots.
            connecting = AIProviderKind.allCases.first { $0.rawValue == UserDefaults.standard.string(forKey: "connectKind") }
        }
        #endif
    }

    private func isConnected(_ kind: AIProviderKind) -> Bool {
        ai.config.providers.contains { $0.kind == kind }
    }
}

extension ProviderGroup {
    var title: String {
        switch self {
        case .onDevice: "On this iPhone"
        case .cloud: "Cloud"
        case .local: "On your computer"
        case .custom: "Other"
        }
    }
}

/// "Connected · 42 models", "Off", or the last check's failure. A list row summarizes the
/// failure in one plain line with a red icon; the provider's own page gives the full advice.
struct ProviderStatusLine: View {
    let provider: AIProvider
    var summarizesFailure = false

    var body: some View {
        if !provider.enabled {
            LocalityNote(text: "Off", symbol: "power")
        } else if let failure = provider.checkFailure {
            if summarizesFailure {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    Image(systemName: "exclamationmark.circle.fill")
                        .imageScale(.small)
                        .foregroundStyle(.failure)
                    Text("Last check failed")
                        .lineLimit(1)
                }
                .font(.footnote)
                .foregroundStyle(.inkSecondary)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Last check failed. \(failure)")
            } else {
                LocalityNote(text: failure, symbol: "exclamationmark.circle.fill", isFailure: true)
            }
        } else {
            Text(connectedText)
                .font(.footnote)
                .foregroundStyle(.inkSecondary)
        }
    }

    private var connectedText: String {
        if provider.kind.isOnDevice { return "Ready · On this iPhone" }
        let count = provider.availableModels?.count ?? 0
        return "Connected · \(count) model\(count == 1 ? "" : "s") · \(provider.locality)"
    }
}

/// One provider: its status, on/off, Refresh models, Rename and Remove.
struct ProviderDetailView: View {
    @Environment(AISettings.self) private var ai
    @Environment(\.dismiss) private var dismiss
    let id: String
    @State private var isRefreshing = false
    @State private var isRenaming = false
    @State private var newLabel = ""
    @State private var renameTaken = false
    @State private var isConfirmingRemove = false
    @State private var removeFailed = false

    var body: some View {
        if let provider = ai.config.provider(id: id) {
            content(provider)
        } else {
            ContentUnavailableView("Provider removed", systemImage: "sparkles")
        }
    }

    private func content(_ provider: AIProvider) -> some View {
        List {
            Section {
                Toggle("On", isOn: Binding(get: { provider.enabled }, set: { ai.setEnabled(id, $0) }))
                ProviderStatusLine(provider: provider)
                LabeledContent("Text goes", value: provider.kind.isOnDevice ? "Stays on this iPhone" : "To \(provider.label)")
                if !provider.kind.isOnDevice {
                    LabeledContent("Address", value: displayAddress(provider.baseURL))
                }
                if let checked = provider.checkedAt {
                    LabeledContent("Checked") {
                        Text(checked, format: .relative(presentation: .named))
                    }
                }
            } footer: {
                Text("Off keeps the key and model list. Choices that use this provider read Unavailable until you turn it on.")
            }

            Section {
                Button {
                    isRefreshing = true
                    Task {
                        await ai.refresh(id)
                        isRefreshing = false
                    }
                } label: {
                    HStack {
                        Text(isRefreshing ? "Checking…" : "Refresh models")
                        Spacer()
                        if isRefreshing { ProgressView() }
                    }
                }
                .disabled(isRefreshing)
                Button("Rename…") {
                    newLabel = provider.label
                    isRenaming = true
                }
            }

            Section {
                Button("Remove", role: .destructive) { isConfirmingRemove = true }
            }
        }
        .navigationTitle(provider.label)
        .navigationBarTitleDisplayMode(.inline)
        .alert("Rename \(provider.label)", isPresented: $isRenaming) {
            TextField("Name", text: $newLabel)
            Button("Cancel", role: .cancel) {}
            Button("Rename") {
                renameTaken = !ai.rename(id, to: newLabel)
            }
        } message: {
            Text("Choices on this iPhone that use \(provider.label) move to the new name.")
        }
        .alert("That name is taken", isPresented: $renameTaken) {
            Button("OK", role: .cancel) {}
        } message: {
            Text("Another \(provider.kind.name) provider already uses it.")
        }
        .confirmationDialog("Remove \(provider.label)?", isPresented: $isConfirmingRemove, titleVisibility: .visible) {
            Button("Remove", role: .destructive) {
                do {
                    try ai.remove(id)
                    dismiss()
                } catch {
                    removeFailed = true
                }
            }
        } message: {
            Text(removeMessage(provider))
        }
        .alert("Couldn't remove \(provider.label)", isPresented: $removeFailed) {
            Button("OK", role: .cancel) {}
        } message: {
            Text("The Keychain didn’t delete its key. Try again.")
        }
    }

    private func removeMessage(_ provider: AIProvider) -> String {
        let uses = ai.uses(of: provider)
        let base = "Its key and model list are deleted."
        return uses.isEmpty ? base : "\(base) These will read Unavailable until you pick another model: \(uses.joined(separator: ", "))."
    }
}
