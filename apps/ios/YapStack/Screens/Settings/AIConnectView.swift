import SwiftUI
import YapCore

/// Connect, then "Use it". Connect lists the provider's models; only success saves it, turned
/// on. "Use it" sets the default model and, only if ticked, sends the shipped AI slots'
/// dictations to it: that tick is the consent.
struct AIConnectView: View {
    @Environment(AISettings.self) private var ai
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL

    @State private var kind: AIProviderKind
    @State private var key = ""
    @State private var address: String
    @State private var label = ""
    @State private var isConnecting = false
    @State private var failure: Failure?
    @State private var connected: AIProvider?

    struct Failure: Equatable {
        let summary: String
        let detail: String?
    }

    init(kind: AIProviderKind) {
        _kind = State(initialValue: kind)
        _address = State(initialValue: kind.defaultBaseURL)
        #if DEBUG
        // `-connectKey <text>` types a key, for screenshots of the key-format note.
        if let typed = UserDefaults.standard.string(forKey: "connectKey") {
            _key = State(initialValue: typed)
        }
        if let seeded = UserDefaults.standard.string(forKey: "connectFailure") {
            _failure = State(initialValue: Failure(summary: seeded, detail: nil))
        }
        #endif
    }

    var body: some View {
        NavigationStack {
            Group {
                if let connected {
                    UseItStep(provider: connected) { dismiss() }
                } else {
                    connectForm
                }
            }
            .background(Color(.systemGroupedBackground))
        }
    }

    private var hasOtherAccount: Bool {
        ai.config.providers.contains { $0.kind == kind }
    }

    private var connectForm: some View {
        Form {
            Section {
                Text(intro)
                    .foregroundStyle(.ink)
                if let keyURL = kind.keyURL.flatMap(URL.init(string:)) {
                    Button("Get a key from \(kind.name)") { openURL(keyURL) }
                }
            }

            if kind.isLocalServer {
                Section {
                    TextField("192.168.1.20 or my-mac.local", text: $address)
                        .keyboardType(.URL)
                        .textContentType(.URL)
                } header: {
                    Text("Your computer’s address")
                } footer: {
                    Text(localServerHint)
                }
            } else if kind == .custom {
                Section("Address") {
                    TextField("https://llm.example.com/v1", text: $address)
                        .keyboardType(.URL)
                        .textContentType(.URL)
                }
            }

            if !kind.isOnDevice {
                Section {
                    SecureField(kind.keyPrefix.map { "\($0)…" } ?? "Leave blank if the server needs none", text: $key)
                        .textContentType(.password)
                } header: {
                    Text(kind.needsKey ? "API key" : "API key (optional)")
                } footer: {
                    VStack(alignment: .leading, spacing: 8) {
                        if let keyKind = mismatchedKeyKind {
                            Text("This looks like \(article(keyKind.name)) \(keyKind.name) key.")
                                .foregroundStyle(.ink)
                            Button("Connect \(keyKind.name) instead") { switchKind(to: keyKind) }
                                .font(.footnote.weight(.semibold))
                        }
                        if kind.needsKey {
                            Text("Kept in this iPhone’s Keychain. It never syncs or leaves this iPhone except to \(kind.name).")
                        }
                    }
                }
            }

            if hasOtherAccount {
                Section {
                    TextField("\(kind.name) (work)", text: $label)
                } header: {
                    Text("Account name")
                } footer: {
                    Text("Tells this account apart from your other \(kind.name) account.")
                }
            }

            if kind.needsKey {
                Section {
                    DisclosureGroup("Advanced") {
                        TextField("Address", text: $address)
                            .keyboardType(.URL)
                            .font(.subheadline)
                    }
                }
            }

            if let failure {
                Section {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Image(systemName: "exclamationmark.circle.fill")
                            .accessibilityHidden(true)
                        Text(failure.summary)
                    }
                    .foregroundStyle(.failure)
                    if let detail = failure.detail {
                        DisclosureGroup("Details") {
                            Text(detail)
                                .font(.footnote.monospaced())
                                .foregroundStyle(.inkSecondary)
                        }
                    }
                }
            }
        }
        .autocorrectionDisabled()
        .textInputAutocapitalization(.never)
        .navigationTitle(hasOtherAccount ? "Add another \(kind.name)" : "Connect \(kind.name)")
        .toolbar {
            ToolbarItem(placement: .principal) {
                HStack(spacing: 6) {
                    ProviderMarkView(kind: kind, size: 16)
                    Text(hasOtherAccount ? "Add another \(kind.name)" : "Connect \(kind.name)")
                        .font(.headline)
                }
                .accessibilityElement(children: .combine)
            }
        }
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Cancel") { dismiss() }
            }
            ToolbarItem(placement: .confirmationAction) {
                if isConnecting {
                    ProgressView()
                } else {
                    Button(failure == nil ? "Connect" : "Try again") { connect() }
                        .disabled(!canConnect)
                }
            }
        }
        .interactiveDismissDisabled(isConnecting)
    }

    private var intro: String {
        switch kind {
        case .foundationModels:
            "Apple’s on-device model rewrites text on this iPhone. Nothing you dictate leaves it."
        case .openai, .anthropic, .gemini, .openrouter:
            "Paste an API key from \(kind.name). YapStack checks it by listing your models."
        case .custom:
            "Enter the address of a server that speaks the OpenAI API."
        case .ollama, .lmstudio, .llamacpp:
            "Use \(kind.name) on your computer from this iPhone, over your Wi-Fi."
        }
    }

    private var localServerHint: String {
        let port = kind.defaultPort.map { " on port \($0)" } ?? ""
        let reach = switch kind {
        case .ollama: "Start Ollama with OLLAMA_HOST=0.0.0.0 so it answers your network, not only your computer."
        case .lmstudio: "In LM Studio’s server settings, turn on Serve on Local Network."
        default: "Start llama-server with --host 0.0.0.0 so it answers your network."
        }
        return "YapStack looks for \(kind.name)\(port). \(reach)"
    }

    /// The cloud kind the typed key belongs to, when it isn't this sheet's. Connect never
    /// switches on its own: the user picks "Connect … instead".
    private var mismatchedKeyKind: AIProviderKind? {
        guard kind.group == .cloud, let keyKind = AIProviderKind.kind(forKey: key),
              keyKind != kind, keyKind.group == .cloud
        else { return nil }
        return keyKind
    }

    private func article(_ name: String) -> String {
        name.first.map { "AEIOUaeiou".contains($0) } == true ? "an" : "a"
    }

    private func switchKind(to other: AIProviderKind) {
        kind = other
        address = other.defaultBaseURL
        label = ""
        failure = nil
    }

    private var canConnect: Bool {
        if kind.isOnDevice { return true }
        if kind.needsKey { return !key.trimmingCharacters(in: .whitespaces).isEmpty }
        return !address.trimmingCharacters(in: .whitespaces).isEmpty
    }

    private func connect() {
        let baseURL = kind.baseURL(fromAddress: address)
        isConnecting = true
        failure = nil
        Task {
            defer { isConnecting = false }
            do throws(AISettings.ConnectFailure) {
                connected = try await ai.connect(
                    kind: kind, label: hasOtherAccount ? label : nil, baseURL: baseURL, key: key
                )
            } catch {
                failure = describe(error, baseURL: baseURL)
            }
        }
    }

    private func describe(_ error: AISettings.ConnectFailure, baseURL: String) -> Failure {
        switch error {
        case let .labelTaken(label):
            Failure(summary: "Another \(kind.name) account is already called \(label). Pick another name.", detail: nil)
        case let .modelList(listError):
            Failure(
                summary: listError.summary(kind: kind, baseURL: baseURL),
                detail: listError.failure == .other ? listError.detail : nil
            )
        case let .onDeviceUnavailable(reason):
            Failure(summary: reason, detail: nil)
        case let .keychain(keychainError):
            Failure(summary: "Couldn't save the key in the Keychain.", detail: "OSStatus \(keychainError.status)")
        }
    }
}

/// The second step: "<label> is connected and lists N models", the default model, and the
/// one consent to send dictations from the shipped AI slots.
struct UseItStep: View {
    @Environment(AISettings.self) private var ai
    let provider: AIProvider
    let done: () -> Void
    @State private var choice: SlotModelChoice
    @State private var forDictation = false

    init(provider: AIProvider, done: @escaping () -> Void) {
        self.provider = provider
        self.done = done
        // The catalogue's default for the kind when listed, else the first model offered up front.
        let pick = ModelCatalogue.catalogue(for: provider).defaultModel
        _choice = State(initialValue: pick.map {
            .model(ModelRef(kind: provider.kind, label: provider.label, model: $0))
        } ?? .off)
    }

    var body: some View {
        let offered = ai.slotsOfferedForDictation
        Form {
            Section {
                Label {
                    Text(connectedText)
                        .foregroundStyle(.ink)
                } icon: {
                    Image(systemName: "checkmark.circle")
                        .foregroundStyle(.ink)
                }
            }

            Section {
                ModelPickerRow(
                    title: "Default model",
                    modes: .modelOnly,
                    choice: $choice,
                    resolution: resolution
                )
            } footer: {
                Text("Every AI feature uses this model unless you pick another.")
            }

            if !offered.isEmpty {
                Section {
                    Toggle(isOn: $forDictation) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Use this model for dictation AI rewrite (\(offered.map(\.name).joined(separator: ", ")))")
                            Text("Those slots send what you dictate to \(provider.kind.isOnDevice ? "this iPhone’s model" : provider.label) before inserting it.")
                                .font(.footnote)
                                .foregroundStyle(.inkSecondary)
                        }
                    }
                    .disabled(choice.ref == nil)
                }
            }
        }
        .navigationTitle("Use it")
        .navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden()
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                Button("Done") {
                    ai.useIt(defaultModel: choice.ref, forDictation: forDictation && choice.ref != nil)
                    done()
                }
            }
        }
        .interactiveDismissDisabled()
    }

    private var connectedText: String {
        if provider.kind.isOnDevice { return "Apple Intelligence is ready on this iPhone." }
        let models = ModelCatalogue.catalogue(for: provider).models
        let plural = { (n: Int) in n == 1 ? "" : "s" }
        guard !models.isEmpty else {
            return "\(provider.label) is connected but lists no models it can use for text. Type a model id in the picker."
        }
        let recommended = models.filter { $0.group == .recommended }.count
        let rest = models.filter { !$0.group.isUpFront }.count
        if recommended == 0 {
            return "\(provider.label) is connected and lists \(models.count) model\(plural(models.count))."
        }
        return "\(provider.label) is connected. \(recommended) recommended model\(plural(recommended))"
            + (rest > 0 ? ", and \(rest) more you can search." : ".")
    }

    private var resolution: ModelResolution {
        guard let ref = choice.ref else { return .off }
        return ModelResolver.resolve(ai.config, .chat(override: ref))
    }
}
