import SwiftUI
import YapCore
import YapLibrary

/// Which recordings the library shows.
enum LibraryFilter: CaseIterable, Hashable {
    case all
    case meetings
    case voiceNotes
    /// The keyboard's dictations, from `dictation_history`.
    case dictations

    var title: String {
        switch self {
        case .all: "All"
        case .meetings: "Meetings"
        case .voiceNotes: "Voice notes"
        case .dictations: "Dictations"
        }
    }

    /// The desktop's "No pinned notes" form.
    var emptyTitle: String {
        switch self {
        case .all: "No recordings"
        case .meetings: "No meetings"
        case .voiceNotes: "No voice notes"
        case .dictations: "No dictations"
        }
    }

    /// A session from elsewhere has no kind, so it shows under All only.
    func includes(_ item: LibraryEntry) -> Bool {
        switch self {
        case .all: true
        case .meetings: item.kind == .meeting
        case .voiceNotes: item.kind == .voiceNote
        case .dictations: false
        }
    }
}

/// One library, as on the desktop: recordings still waiting for a transcript, then Pinned, then
/// Today, Yesterday and dated days. Search runs the desktop's full-text search over the library.
struct LibraryList: View {
    @Environment(CaptureModel.self) private var model
    @Binding var filter: LibraryFilter
    let open: (LibraryEntry.ID) -> Void
    @State private var query = ""
    /// Nil until the current query's search returns.
    @State private var results: [(item: LibraryEntry, snippet: String?)]?
    /// Why the current query's library search failed.
    @State private var searchFailure: LibraryFailure?
    @State private var pendingDelete: LibraryEntry?

    private var isSearching: Bool { !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    var body: some View {
        let items = model.items
        // Search stays attached in both states: attached late, iOS moves the field to the bottom bar.
        Group {
            if items.isEmpty, model.dictations.isEmpty {
                EmptyLibrary()
            } else {
                list(items: items)
            }
        }
        .searchable(text: $query, placement: .navigationBarDrawer, prompt: "Search recordings")
        .task(id: SearchKey(query: query, items: items)) {
            guard isSearching else {
                results = nil
                searchFailure = nil
                return
            }
            // Typing settles before the search runs.
            try? await Task.sleep(for: .milliseconds(120))
            guard !Task.isCancelled else { return }
            let found = await model.search(query)
            guard !Task.isCancelled else { return }
            results = found.matches
            searchFailure = found.failure
        }
        #if DEBUG
        .task {
            if let seeded = UserDefaults.standard.string(forKey: "libraryQuery") { query = seeded }
        }
        #endif
        .confirmationDialog(
            pendingDelete?.deleteTitle ?? "",
            isPresented: Binding(get: { pendingDelete != nil }, set: { if !$0 { pendingDelete = nil } }),
            titleVisibility: .visible,
            presenting: pendingDelete
        ) { item in
            Button(item.deleteButton, role: .destructive) { model.delete(item) }
        } message: { item in
            Text(item.deleteMessage)
        }
    }

    private func list(items: [LibraryEntry]) -> some View {
        let sections: [LibrarySection] = if isSearching {
            searchSections
        } else {
            LibrarySections().sections(of: items.filter(filter.includes))
        }
        return List {
            Picker("Show", selection: $filter) {
                ForEach(LibraryFilter.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            .listRowInsets(EdgeInsets(top: 4, leading: 16, bottom: 0, trailing: 16))
            .listRowSeparator(.hidden)

            if model.speechModel != .ready,
               items.contains(where: { $0.pendingRecording?.state == .transcriptionFailed(.speechModelMissing) }) {
                SpeechModelRow()
                    .listRowInsets(EdgeInsets(top: 20, leading: 16, bottom: 4, trailing: 16))
                    .listRowSeparator(.hidden)
            }

            // With matches from recordings not in the library yet, say why the rest are missing.
            if isSearching, let searchFailure, !sections.isEmpty {
                Label("Search isn't working. \(searchFailure.message)", systemImage: "exclamationmark.circle")
                    .font(.footnote)
                    .foregroundStyle(.failure)
                    .listRowInsets(EdgeInsets(top: 12, leading: 16, bottom: 4, trailing: 16))
                    .listRowSeparator(.hidden)
            }

            if filter == .dictations, !isSearching {
                ForEach(model.dictations) { dictation in
                    NavigationLink {
                        DictationDetailView(id: dictation.id)
                    } label: {
                        DictationRow(dictation: dictation)
                    }
                    .listRowInsets(EdgeInsets(top: 11, leading: 16, bottom: 11, trailing: 16))
                    .swipeActions(edge: .trailing) {
                        Button("Delete", systemImage: "trash", role: .destructive) { model.deleteDictation(dictation.id) }
                    }
                }
            }

            ForEach(sections) { section in
                Section {
                    ForEach(section.items) { item in
                        NavigationLink(value: item.id) {
                            LibraryRow(item: item, snippet: snippets[item.id])
                        }
                        .listRowInsets(EdgeInsets(top: 11, leading: 16, bottom: 11, trailing: 16))
                        .swipeActions(edge: .leading) { pinButton(item) }
                        .swipeActions(edge: .trailing) {
                            deleteButton(item)
                            shareLink(item)
                        }
                        .contextMenu {
                            Button("Open", systemImage: "arrow.up.forward.square") { open(item.id) }
                            pinButton(item)
                            Divider()
                            deleteButton(item)
                        }
                    }
                    .listSectionSeparator(.hidden)
                } header: {
                    Text(section.title)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(.inkSecondary)
                        .textCase(nil)
                }
            }
        }
        .listStyle(.plain)
        .listSectionSpacing(4)
        .scrollContentBackground(.hidden)
        .overlay {
            if sections.isEmpty, filter != .dictations || model.dictations.isEmpty || isSearching {
                if !isSearching {
                    Text(filter.emptyTitle)
                        .font(.subheadline)
                        .foregroundStyle(.inkSecondary)
                } else if let searchFailure {
                    ContentUnavailableView(
                        "Search isn't working",
                        systemImage: "exclamationmark.magnifyingglass",
                        description: Text(searchFailure.message)
                    )
                } else if results != nil {
                    ContentUnavailableView.search(text: query)
                }
            }
        }
    }

    /// Matches in rank order, under one header, filtered like the list.
    private var searchSections: [LibrarySection] {
        let found = (results ?? []).map(\.item).filter(filter.includes)
        guard !found.isEmpty else { return [] }
        return [LibrarySection(id: .results, title: "Results", items: found)]
    }

    private var snippets: [LibraryEntry.ID: String] {
        guard isSearching, let results else { return [:] }
        return Dictionary(results.compactMap { r in r.snippet.map { (r.item.id, $0) } }, uniquingKeysWith: { first, _ in first })
    }

    private func pinButton(_ item: LibraryEntry) -> some View {
        Button(
            item.isPinned ? "Unpin" : "Pin",
            systemImage: item.isPinned ? "pin.slash" : "pin"
        ) {
            model.setPinned(!item.isPinned, item)
        }
    }

    private func deleteButton(_ item: LibraryEntry) -> some View {
        Button("Delete", systemImage: "trash", role: .destructive) { pendingDelete = item }
    }

    /// A saved session as Markdown; a recording not saved yet as its transcript, or its audio.
    @ViewBuilder
    private func shareLink(_ item: LibraryEntry) -> some View {
        if let recording = item.pendingRecording {
            if case .transcribed(let text) = recording.state {
                ShareLink(item: text) { Label("Share", systemImage: "square.and.arrow.up") }
            } else {
                ShareLink(item: model.store.audioURL(for: recording)) { Label("Share", systemImage: "square.and.arrow.up") }
            }
        } else if let library = model.library {
            ShareLink(item: SessionMarkdown(sessionID: item.id, title: item.title, library: library), preview: SharePreview(item.title)) {
                Label("Share", systemImage: "square.and.arrow.up")
            }
        }
    }
}

/// Reruns the search when the query or the library changes.
private struct SearchKey: Equatable {
    let query: String
    let items: [LibraryEntry]
}

/// The explainer lives here only: the first thing a new user reads.
private struct EmptyLibrary: View {
    @Environment(CaptureModel.self) private var model

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                Text("Nothing recorded yet")
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(.ink)
                Text("Record a meeting or a quick voice note. Transcripts appear here.")
                    .font(.body)
                    .foregroundStyle(.inkSecondary)
                if model.speechModel != .ready {
                    Divider()
                        .padding(.top, 28)
                    SpeechModelRow()
                        .padding(.top, 8)
                }
            }
            .padding(.horizontal, 24)
            .padding(.top, 96)
        }
    }
}
