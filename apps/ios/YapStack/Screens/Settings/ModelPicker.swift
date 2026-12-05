import SwiftUI
import YapCore

/// The modes a picker's host can store besides a model. The picker never offers a mode its
/// host can't store.
enum ModelPickerModes {
    /// The main default: a model, or nothing chosen yet.
    case modelOnly
    /// A usage default: a model or "Use default".
    case inherit
    /// A dictation slot: Off, Follow dictation default, or a model.
    case offOrInherit
}

/// One row that chooses a model, used for the defaults, each slot and the "Use it" step. It
/// shows the choice, what it resolves to now, and where the text goes, or why it can't run.
struct ModelPickerRow: View {
    let title: String
    let modes: ModelPickerModes
    @Binding var choice: SlotModelChoice
    /// What the choice resolves to now, from the host's own request.
    let resolution: ModelResolution
    /// What "inherit" follows, shown as "Default · <model>".
    var inheritTarget: ModelRef?

    var body: some View {
        NavigationLink {
            ModelPickerList(title: title, modes: modes, choice: $choice, inheritTarget: inheritTarget)
        } label: {
            VStack(alignment: .leading, spacing: 3) {
                LabeledContent(title) {
                    Text(valueText)
                        .lineLimit(1)
                }
                if let note {
                    note
                }
            }
        }
    }

    private var valueText: String {
        switch choice {
        case .off: modes == .modelOnly ? "Choose a model" : "Off"
        case .inherit: "Default · \(inheritTarget?.model ?? "not set")"
        case let .model(ref):
            if case .unavailable = resolution { "\(displayName(ref.model)) · Unavailable" } else { displayName(ref.model) }
        }
    }

    private var note: LocalityNote? {
        switch resolution {
        case .off:
            return nil
        case let .ready(_, provider, _):
            return LocalityNote(text: provider.locality, symbol: provider.kind.isOnDevice ? "iphone" : "arrow.up.right")
        case let .unavailable(unavailable):
            return choice == .off ? nil : LocalityNote(text: unavailable.message, symbol: "exclamationmark.circle")
        }
    }
}

/// Where a model's requests go, or why it can't run: neutral text with an icon, or the
/// destructive colour for a failure. Never amber.
struct LocalityNote: View {
    let text: String
    let symbol: String
    var isFailure = false

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 5) {
            Image(systemName: symbol)
                .imageScale(.small)
                .accessibilityHidden(true)
            Text(text)
        }
        .font(.footnote)
        .foregroundStyle(isFailure ? AnyShapeStyle(.failure) : AnyShapeStyle(.inkSecondary))
    }
}

/// The picker itself: the host's modes, then one section per provider with its models, its
/// locality and its status. Search also offers "Use <text> as the model id".
struct ModelPickerList: View {
    @Environment(AISettings.self) private var ai
    @Environment(\.dismiss) private var dismiss
    let title: String
    let modes: ModelPickerModes
    @Binding var choice: SlotModelChoice
    var inheritTarget: ModelRef?
    @State private var query = ""

    var body: some View {
        List {
            if let stored = choice.ref, ai.config.providers.named(by: stored) == nil {
                Section {
                    LocalityNote(
                        text: "\(displayName(stored.model)) · Unavailable. Needs a model on this iPhone. Pick one below.",
                        symbol: "exclamationmark.circle"
                    )
                }
            }

            if modes != .modelOnly, needle.isEmpty {
                Section {
                    if modes == .offOrInherit {
                        option("Off — no AI rewrite", selected: choice == .off) { choice = .off }
                    }
                    option(
                        modes == .offOrInherit ? "Follow dictation default" : "Use default",
                        detail: inheritTarget.map { displayName($0.model) } ?? "Not set",
                        selected: choice == .inherit
                    ) { choice = .inherit }
                }
            }

            if ai.config.providers.isEmpty {
                Section {
                    Text("No providers yet. Connect one to choose a model.")
                        .foregroundStyle(.inkSecondary)
                }
            }

            ForEach(ai.config.providers) { provider in
                providerSection(provider)
            }

            Section {
                NavigationLink("Manage providers") { AIProvidersView() }
            }
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $query, prompt: "Search models or type a model id")
        .autocorrectionDisabled()
        .textInputAutocapitalization(.never)
    }

    private var needle: String {
        query.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    @ViewBuilder
    private func providerSection(_ provider: AIProvider) -> some View {
        let models = (provider.availableModels ?? []).filter {
            needle.isEmpty || $0.localizedCaseInsensitiveContains(needle)
        }
        Section {
            if !provider.enabled {
                LocalityNote(text: "Off. Turn it on in Providers to use its models.", symbol: "power")
            } else {
                if let failure = provider.checkFailure {
                    LocalityNote(text: "Last check failed: \(failure)", symbol: "exclamationmark.circle")
                }
                ForEach(models, id: \.self) { model in
                    let ref = ModelRef(kind: provider.kind, label: provider.label, model: model)
                    option(displayName(model), selected: choice == .model(ref)) { choice = .model(ref) }
                }
                if !needle.isEmpty, !provider.kind.isOnDevice, !(provider.availableModels ?? []).contains(needle) {
                    let ref = ModelRef(kind: provider.kind, label: provider.label, model: needle)
                    option("Use “\(needle)” as the model id", selected: false) { choice = .model(ref) }
                } else if models.isEmpty, needle.isEmpty {
                    Text("No models listed. Type a model id in the search field.")
                        .foregroundStyle(.inkSecondary)
                }
            }
        } header: {
            HStack {
                Text(provider.label)
                Spacer()
                Text(provider.locality)
                    .textCase(nil)
            }
        }
    }

    private func option(_ title: String, detail: String? = nil, selected: Bool, select: @escaping () -> Void) -> some View {
        Button {
            select()
            dismiss()
        } label: {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .foregroundStyle(.ink)
                    if let detail {
                        Text(detail)
                            .font(.subheadline)
                            .foregroundStyle(.inkSecondary)
                    }
                }
                Spacer()
                if selected {
                    Image(systemName: "checkmark")
                        .foregroundStyle(.ink)
                        .accessibilityLabel("Selected")
                }
            }
            .contentShape(.rect)
        }
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// The on-device model has an internal id; people see its name.
func displayName(_ model: String) -> String {
    model == OnDeviceModel.modelID ? "Apple on-device model" : model.isEmpty ? "Unnamed model" : model
}
