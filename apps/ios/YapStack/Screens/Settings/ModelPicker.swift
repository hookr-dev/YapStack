import SwiftUI
import YapCore

/// The modes a picker's host can store besides a model. The picker never offers a mode its
/// host can't store.
enum ModelPickerModes {
    /// The main default: a model, or nothing chosen yet.
    case modelOnly
    /// A usage default: a model or "Use default".
    case inherit
    /// A dictation slot: Off, Use default, or a model.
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
        case .inherit: "Default · \(inheritTarget.map(displayName) ?? "not set")"
        case let .model(ref):
            if case .unavailable = resolution { "\(displayName(ref)) · Unavailable" } else { displayName(ref) }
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

/// The picker itself: the host's modes, Favorites, then one section per provider with the
/// current choice, recent and recommended models up front, More and Older models folded, its
/// locality and its status. Opening it checks the providers whose list is due. Search ranks every provider's models in one list and offers "Use <text> on
/// <provider>". Swipe a model, or long-press it, to star it.
struct ModelPickerList: View {
    @Environment(AISettings.self) private var ai
    @Environment(\.dismiss) private var dismiss
    let title: String
    let modes: ModelPickerModes
    @Binding var choice: SlotModelChoice
    var inheritTarget: ModelRef?
    @State private var query = ""
    /// What each provider listed when the picker opened. A check that finishes meanwhile doesn't
    /// move the rows on show: they change when the person asks, or searches.
    @State private var held: [String: ListSnapshot] = [:]

    private struct ListSnapshot: Equatable {
        let models: [String]?
        let failure: String?

        init(_ provider: AIProvider) {
            models = provider.availableModels
            failure = provider.checkFailure
        }
    }

    var body: some View {
        List {
            if let stored = choice.ref, ai.config.providers.named(by: stored) == nil {
                Section {
                    LocalityNote(
                        text: "\(displayName(stored)) · Unavailable. Needs a model on this iPhone. Pick one below.",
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
                        "Use default",
                        detail: inheritTarget.map(displayName) ?? "Not set",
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

            if needle.isEmpty {
                favoritesSection
                ForEach(ai.config.providers) { provider in
                    providerSection(shown(provider))
                }
            } else {
                searchSection
            }

            Section {
                NavigationLink("Manage providers") { AIProvidersView() }
            }
        }
        // Section headings are shorter than the default minimum; every other row is taller.
        .environment(\.defaultMinListRowHeight, 1)
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $query, prompt: "Search all models or type a model id")
        .autocorrectionDisabled()
        .textInputAutocapitalization(.never)
        .toolbar {
            if ai.config.providers.contains(where: \.enabled) {
                ToolbarItem(placement: .topBarTrailing) { refreshControl }
            }
        }
        .onAppear {
            showLatest()
            ai.refreshDue()
        }
        .onChange(of: query) { showLatest() }
    }

    /// Refresh, a spinner while a check runs, or what a finished check brought.
    @ViewBuilder
    private var refreshControl: some View {
        let changed = ai.config.providers.filter { $0.enabled && isChanged($0) }
        if !ai.checking.isEmpty {
            ProgressView()
                .accessibilityLabel("Checking models")
        } else if !changed.isEmpty {
            Button(changed.allSatisfy { $0.checkFailure != nil } ? "Check failed" : "Show updates") {
                withAnimation { showLatest() }
            }
        } else {
            Button("Refresh models", systemImage: "arrow.clockwise") { refresh() }
        }
    }

    private func refresh() {
        Task {
            await withTaskGroup { group in
                for provider in ai.config.providers where provider.enabled {
                    group.addTask { await ai.refresh(provider.id) }
                }
            }
            showLatest()
        }
    }

    private func showLatest() {
        held = Dictionary(uniqueKeysWithValues: ai.config.providers.map { ($0.id, ListSnapshot($0)) })
    }

    /// The provider as it was when the picker opened. One with no models to show takes a new
    /// list at once.
    private func shown(_ provider: AIProvider) -> AIProvider {
        guard let snapshot = held[provider.id], snapshot != ListSnapshot(provider) else { return provider }
        var old = provider
        old.availableModels = snapshot.models
        old.checkFailure = snapshot.failure
        return ModelCatalogue.catalogue(for: old).models.isEmpty ? provider : old
    }

    private func isChanged(_ provider: AIProvider) -> Bool {
        let old = shown(provider)
        guard old != provider else { return false }
        return old.checkFailure != provider.checkFailure
            || ModelCatalogue.catalogue(for: old).models != ModelCatalogue.catalogue(for: provider).models
    }

    private var needle: String {
        query.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    @ViewBuilder
    private var favoritesSection: some View {
        let favorites = ai.config.favorites ?? []
        if !favorites.isEmpty {
            Section("Favorites") {
                ForEach(favorites, id: \.self) { ref in
                    if let provider = ai.config.providers.named(by: ref), provider.enabled {
                        modelRow(ref, detail: provider.label)
                    } else {
                        // A favorite whose provider is off or gone stays listed, but can't be picked.
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(displayName(ref)).foregroundStyle(.inkSecondary)
                                Text("Unavailable").font(.subheadline).foregroundStyle(.failure)
                            }
                            Spacer()
                        }
                        .swipeActions { favoriteButton(ref) }
                        .contextMenu { favoriteButton(ref) }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var searchSection: some View {
        let enabled = ai.config.providers.filter(\.enabled)
        let entries = enabled.flatMap { provider in
            ModelCatalogue.catalogue(for: shown(provider)).models.map { (provider, $0) }
        }
        let hits = ModelCatalogue.rank(query: needle, entries) { provider, model in
            ModelSearchEntry(
                id: model.id,
                name: model.name,
                providerLabel: provider.label,
                group: model.group,
                favorite: ai.isFavorite(ModelRef(kind: provider.kind, label: provider.label, model: model.id))
            )
        }
        let exact = Set(hits.filter { $0.1.id == needle }.map(\.0.id))
        Section {
            ForEach(hits.prefix(60), id: \.1.id) { provider, model in
                modelRow(ModelRef(kind: provider.kind, label: provider.label, model: model.id), role: model.role, detail: provider.label)
            }
            if !needle.contains(" ") {
                ForEach(enabled.filter { !$0.kind.isOnDevice && !exact.contains($0.id) }) { provider in
                    let ref = ModelRef(kind: provider.kind, label: provider.label, model: needle)
                    option("Use “\(needle)” on \(provider.label)", selected: false) { pick(ref) }
                }
            }
            if hits.isEmpty, needle.contains(" ") {
                Text("No models match.").foregroundStyle(.inkSecondary)
            }
        }
    }

    @ViewBuilder
    private func providerSection(_ provider: AIProvider) -> some View {
        let catalogue = ModelCatalogue.catalogue(for: provider)
        let sections = ModelCatalogue.sections(
            kind: provider.kind,
            catalogue: catalogue,
            current: choice.ref.flatMap { $0.names(provider) ? $0.model : nil },
            recents: (ai.config.recents ?? []).filter { $0.names(provider) }.map(\.model)
        )
        Section {
            if !provider.enabled {
                LocalityNote(text: "Off. Turn it on in Providers to use its models.", symbol: "power")
            } else {
                if let failure = provider.checkFailure {
                    LocalityNote(text: "Last check failed: \(failure)", symbol: "exclamationmark.circle")
                }
                ForEach(sections) { section in
                    pickerSection(section, provider: provider, catalogue: catalogue)
                }
                if catalogue.models.isEmpty {
                    Text(emptyReason(provider, catalogue))
                        .foregroundStyle(.inkSecondary)
                    Button("Refresh") { refresh() }
                        .disabled(!ai.checking.isEmpty)
                }
            }
        } header: {
            HStack(spacing: 6) {
                ProviderMarkView(kind: provider.kind, label: provider.label, size: 13)
                Text(provider.label)
                Spacer()
                Text(provider.locality)
                    .textCase(nil)
            }
        }
    }

    private func emptyReason(_ provider: AIProvider, _ catalogue: ProviderCatalogue) -> String {
        let reason = if !catalogue.hidden.isEmpty {
            "Every \(provider.label) model is hidden."
        } else if provider.availableModels == nil {
            "\(provider.label) hasn’t listed its models yet."
        } else {
            "\(provider.label) lists no text models."
        }
        return provider.kind.isOnDevice ? reason : "\(reason) Type a model id in the search field to add one."
    }

    /// What an open section is called. The rest need no heading: the checkmark marks the current
    /// choice, and the list's header names the provider.
    private func heading(_ key: PickerSection.Key) -> String? {
        switch key {
        case .recent: "Recent"
        case .group(.recommended): "Recommended"
        case .group(.newest): "Newest available"
        case .group(.added): "Added by you"
        default: nil
        }
    }

    @ViewBuilder
    private func pickerSection(_ section: PickerSection, provider: AIProvider, catalogue: ProviderCatalogue) -> some View {
        let rows = ForEach(section.models) { model in
            let ref = ModelRef(kind: provider.kind, label: provider.label, model: model.id)
            // A stored model the list doesn't offer still runs: the provider decides.
            let missing = catalogue.models.contains { $0.id == model.id } ? nil
                : catalogue.hidden.contains { $0.id == model.id } ? "Hidden" : "Not listed"
            modelRow(ref, role: model.role, detail: missing)
        }
        if section.folded {
            DisclosureGroup {
                rows
            } label: {
                LabeledContent(section.key == .group(.more) ? "More models" : "Older models") {
                    Text("\(section.models.count)").monospacedDigit()
                }
                .foregroundStyle(.inkSecondary)
            }
        } else {
            if let heading = heading(section.key) {
                Text(heading)
                    .font(.footnote)
                    .foregroundStyle(.inkSecondary)
                    .padding(.top, 12)
                    .listRowInsets(.vertical, 0)
                    .listRowSeparator(.hidden, edges: .bottom)
                    .accessibilityAddTraits(.isHeader)
            }
            rows
        }
    }

    private func pick(_ ref: ModelRef) {
        ai.recordRecent(ref, replacing: choice.ref)
        choice = .model(ref)
    }

    /// One row shape for every model: its name, what a recommended model is for (or its id), an
    /// optional detail (the provider, or why it isn't listed), a star when it is a favorite, and the check.
    private func modelRow(_ ref: ModelRef, role: String? = nil, detail: String? = nil) -> some View {
        let name = displayName(ref)
        let subtitle = [role ?? (name == ref.model ? nil : ref.model), detail].compactMap { $0 }.joined(separator: " · ")
        return option(name, detail: subtitle.isEmpty ? nil : subtitle, mark: ref, favorite: ai.isFavorite(ref), selected: choice == .model(ref)) {
            pick(ref)
        }
        .swipeActions { favoriteButton(ref) }
        .contextMenu { favoriteButton(ref) }
    }

    private func favoriteButton(_ ref: ModelRef) -> some View {
        let starred = ai.isFavorite(ref)
        return Button {
            ai.toggleFavorite(ref)
        } label: {
            Label(starred ? "Remove from Favorites" : "Add to Favorites", systemImage: starred ? "star.slash" : "star")
        }
        .tint(.ink)
    }

    private func option(
        _ title: String,
        detail: String? = nil,
        mark: ModelRef? = nil,
        favorite: Bool = false,
        selected: Bool,
        select: @escaping () -> Void
    ) -> some View {
        Button {
            select()
            dismiss()
        } label: {
            HStack(spacing: 10) {
                if let mark {
                    ProviderMarkView(kind: mark.kind, label: mark.label, size: 16)
                        .foregroundStyle(.inkSecondary)
                }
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
                if favorite {
                    Image(systemName: "star.fill")
                        .imageScale(.small)
                        .foregroundStyle(.inkSecondary)
                        .accessibilityLabel("Favorite")
                }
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
    model == OnDeviceModel.modelID ? "Apple Intelligence" : model.isEmpty ? "Unnamed model" : model
}

/// A reference's name: the catalogue's display name for its kind, else as `displayName(_:)`.
func displayName(_ ref: ModelRef) -> String {
    let name = ModelCatalogue.displayName(kind: ref.kind, id: ref.model)
    return name == ref.model ? displayName(ref.model) : name
}


/// A provider's logo mark (a template image from the asset catalogue, tinted like the text
/// around it) or its monogram tile. The same glyph the desktop draws for that provider.
struct ProviderMarkView: View {
    @Environment(AISettings.self) private var ai
    let kind: AIProviderKind
    var label: String?
    var size: CGFloat = 18

    var body: some View {
        GlyphView(glyph: ProviderGlyphs.glyph(kind: kind, label: label, providers: ai.config.providers), size: size)
            .accessibilityHidden(true)
    }
}

struct GlyphView: View {
    let glyph: ProviderGlyph
    var size: CGFloat = 18

    var body: some View {
        switch glyph {
        case let .mark(kind):
            if kind == .foundationModels {
                Image(systemName: "apple.intelligence")
                    .font(.system(size: size * 0.85))
                    .frame(width: size, height: size)
            } else {
                Image(Self.assetName(kind))
                    .renderingMode(.template)
                    .resizable()
                    .scaledToFit()
                    .frame(width: size, height: size)
            }
        case let .monogram(text):
            // A key-shaped tile: a rounded square with a heavier bottom edge.
            Text(text)
                .font(.system(size: size * 0.6, weight: .semibold))
                .minimumScaleFactor(0.6)
                .lineLimit(1)
                .padding(.horizontal, 2)
                .frame(minWidth: size, minHeight: size)
                .overlay(RoundedRectangle(cornerRadius: size * 0.22).strokeBorder(lineWidth: 1))
                .overlay(alignment: .bottom) {
                    RoundedRectangle(cornerRadius: 1).frame(height: 1.5).padding(.horizontal, size * 0.12)
                }
        }
    }

    static func assetName(_ kind: AIProviderKind) -> String {
        switch kind {
        case .openai: "ProviderMarkOpenAI"
        case .anthropic: "ProviderMarkAnthropic"
        case .gemini: "ProviderMarkGemini"
        case .openrouter: "ProviderMarkOpenRouter"
        case .ollama: "ProviderMarkOllama"
        case .lmstudio: "ProviderMarkLMStudio"
        default: ""
        }
    }
}
