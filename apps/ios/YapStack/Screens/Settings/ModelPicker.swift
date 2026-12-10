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
/// catalogue's models up front and its More and Older models folded, its locality and its
/// status. Search ranks every provider's models in one list and offers "Use <text> on
/// <provider>". Swipe a model, or long-press it, to star it.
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
                        modes == .offOrInherit ? "Follow dictation default" : "Use default",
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
                    providerSection(provider)
                }
            } else {
                searchSection
            }

            Section {
                NavigationLink("Manage providers") { AIProvidersView() }
            }
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $query, prompt: "Search all models or type a model id")
        .autocorrectionDisabled()
        .textInputAutocapitalization(.never)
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
            ModelCatalogue.catalogue(for: provider).models.map { (provider, $0) }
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
                modelRow(ModelRef(kind: provider.kind, label: provider.label, model: model.id), detail: provider.label)
            }
            if !needle.contains(" ") {
                ForEach(enabled.filter { !$0.kind.isOnDevice && !exact.contains($0.id) }) { provider in
                    let ref = ModelRef(kind: provider.kind, label: provider.label, model: needle)
                    option("Use “\(needle)” on \(provider.label)", selected: false) { choice = .model(ref) }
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
        let upFront = catalogue.models.filter(\.group.isUpFront)
        let more = catalogue.models.filter { $0.group == .more }
        let older = catalogue.models.filter { $0.group == .older }
        let ref = { (model: String) in ModelRef(kind: provider.kind, label: provider.label, model: model) }
        Section {
            if !provider.enabled {
                LocalityNote(text: "Off. Turn it on in Providers to use its models.", symbol: "power")
            } else {
                if let failure = provider.checkFailure {
                    LocalityNote(text: "Last check failed: \(failure)", symbol: "exclamationmark.circle")
                }
                // A stored model this list doesn't offer stays in view: it still runs.
                if let stored = choice.ref, stored.names(provider), !catalogue.models.contains(where: { $0.id == stored.model }) {
                    modelRow(stored, detail: catalogue.hidden.contains { $0.id == stored.model } ? "Hidden" : "Not listed")
                }
                ForEach(upFront) { model in
                    modelRow(ref(model.id))
                }
                if upFront.isEmpty, more.isEmpty, older.isEmpty {
                    Text("No models listed. Type a model id in the search field.")
                        .foregroundStyle(.inkSecondary)
                }
                foldedGroup("More models", more, ref)
                foldedGroup("Older models", older, ref)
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

    @ViewBuilder
    private func foldedGroup(_ title: String, _ models: [CatalogueModel], _ ref: @escaping (String) -> ModelRef) -> some View {
        if !models.isEmpty {
            DisclosureGroup {
                ForEach(models) { model in
                    modelRow(ref(model.id))
                }
            } label: {
                LabeledContent(title) {
                    Text("\(models.count)").monospacedDigit()
                }
                .foregroundStyle(.inkSecondary)
            }
        }
    }

    /// One row shape for every model: its name, an optional detail (the provider, or why it
    /// isn't listed), a star when it is a favorite, and the check.
    private func modelRow(_ ref: ModelRef, detail: String? = nil) -> some View {
        let name = displayName(ref)
        let subtitle = [name == ref.model ? nil : ref.model, detail].compactMap { $0 }.joined(separator: " · ")
        return option(name, detail: subtitle.isEmpty ? nil : subtitle, mark: ref, favorite: ai.isFavorite(ref), selected: choice == .model(ref)) {
            choice = .model(ref)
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
    model == OnDeviceModel.modelID ? "Apple on-device model" : model.isEmpty ? "Unnamed model" : model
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
