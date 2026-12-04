import SwiftUI
import YapCore

/// Which recordings the library shows.
enum LibraryFilter: CaseIterable, Hashable {
    case all
    case meetings
    case voiceNotes

    var title: String {
        switch self {
        case .all: "All"
        case .meetings: "Meetings"
        case .voiceNotes: "Voice notes"
        }
    }

    /// The desktop's "No pinned notes" form.
    var emptyTitle: String {
        switch self {
        case .all: "No recordings"
        case .meetings: "No meetings"
        case .voiceNotes: "No voice notes"
        }
    }

    func includes(_ recording: Recording) -> Bool {
        switch self {
        case .all: true
        case .meetings: recording.kind == .meeting
        case .voiceNotes: recording.kind == .voiceNote
        }
    }
}

/// One library, as on the desktop: Pinned first, then Today, Yesterday and dated days.
struct LibraryList: View {
    @Environment(CaptureModel.self) private var model
    @Binding var filter: LibraryFilter
    let open: (Recording.ID) -> Void
    @State private var query = ""
    @State private var pendingDelete: Recording?

    var body: some View {
        let saved = model.recordings.filter { $0.state != .capturing }
        let sections = LibrarySections().sections(of: saved.filter(filter.includes), matching: query)
        // Search stays attached in both states: attached late, iOS moves the field to the bottom bar.
        Group {
            if saved.isEmpty {
                EmptyLibrary()
            } else {
                list(saved: saved, sections: sections)
            }
        }
        .searchable(text: $query, placement: .navigationBarDrawer, prompt: "Search recordings")
        #if DEBUG
        .task {
            if let seeded = UserDefaults.standard.string(forKey: "libraryQuery") { query = seeded }
        }
        #endif
        .confirmationDialog(
            "Delete this recording?",
            isPresented: Binding(get: { pendingDelete != nil }, set: { if !$0 { pendingDelete = nil } }),
            titleVisibility: .visible,
            presenting: pendingDelete
        ) { recording in
            Button("Delete Recording", role: .destructive) { model.delete(recording) }
        } message: { _ in
            Text("The audio and transcript will be deleted from this iPhone.")
        }
    }

    private func list(saved: [Recording], sections: [LibrarySection]) -> some View {
        List {
            Picker("Show", selection: $filter) {
                ForEach(LibraryFilter.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            .listRowInsets(EdgeInsets(top: 4, leading: 16, bottom: 0, trailing: 16))
            .listRowSeparator(.hidden)

            if model.speechModel != .ready, saved.contains(where: { $0.state == .transcriptionFailed(.speechModelMissing) }) {
                SpeechModelRow()
                    .listRowInsets(EdgeInsets(top: 20, leading: 16, bottom: 4, trailing: 16))
                    .listRowSeparator(.hidden)
            }

            ForEach(sections) { section in
                Section {
                    ForEach(section.recordings) { recording in
                        NavigationLink(value: recording.id) {
                            LibraryRow(recording: recording)
                        }
                        .listRowInsets(EdgeInsets(top: 11, leading: 16, bottom: 11, trailing: 16))
                        .swipeActions(edge: .leading) { pinButton(recording) }
                        .swipeActions(edge: .trailing) {
                            deleteButton(recording)
                            shareLink(recording)
                        }
                        .contextMenu {
                            Button("Open", systemImage: "arrow.up.forward.square") { open(recording.id) }
                            pinButton(recording)
                            Divider()
                            deleteButton(recording)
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
            if sections.isEmpty {
                if query.trimmingCharacters(in: .whitespaces).isEmpty {
                    Text(filter.emptyTitle)
                        .font(.subheadline)
                        .foregroundStyle(.inkSecondary)
                } else {
                    ContentUnavailableView.search(text: query)
                }
            }
        }
    }

    private func pinButton(_ recording: Recording) -> some View {
        Button(
            recording.isPinned ? "Unpin" : "Pin",
            systemImage: recording.isPinned ? "pin.slash" : "pin"
        ) {
            model.setPinned(!recording.isPinned, recording)
        }
    }

    private func deleteButton(_ recording: Recording) -> some View {
        Button("Delete", systemImage: "trash", role: .destructive) { pendingDelete = recording }
    }

    /// The transcript when there is one; otherwise the saved audio.
    @ViewBuilder
    private func shareLink(_ recording: Recording) -> some View {
        if case .transcribed(let text) = recording.state {
            ShareLink(item: text) { Label("Share", systemImage: "square.and.arrow.up") }
        } else {
            ShareLink(item: model.store.audioURL(for: recording)) { Label("Share", systemImage: "square.and.arrow.up") }
        }
    }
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
                Text("Record a meeting in the room, or a quick voice note. Audio saves on this iPhone as you record, and the transcript appears here.")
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
