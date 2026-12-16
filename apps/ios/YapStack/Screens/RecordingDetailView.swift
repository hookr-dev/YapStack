import SwiftUI
import YapCore
import YapLibrary

/// Text first, metadata second. Share leads the toolbar; Delete lives in the menu, so red
/// never shows at rest. A recording waiting for its transcript reads from the device-local index;
/// once transcribed it reads from the library, under the same id.
struct RecordingDetailView: View {
    @Environment(CaptureModel.self) private var model
    let id: LibraryEntry.ID

    var body: some View {
        if let recording = model.recordings.first(where: { $0.sessionID == id }) {
            PendingRecordingDetail(recording: recording)
        } else if let item = model.saved.first(where: { $0.id == id }) {
            SavedSessionDetail(item: item)
        }
    }
}

private struct PendingRecordingDetail: View {
    @Environment(CaptureModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var confirmingDelete = false
    let recording: Recording

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text(recording.title)
                    .font(.title2.bold())
                    .foregroundStyle(.ink)
                    .lineLimit(3)
                Text(metadata(recording))
                    .font(.footnote)
                    .foregroundStyle(.inkSecondary)
                    .padding(.top, 4)
                content(recording)
                    .padding(.top, 20)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.top, 6)
            .padding(.bottom, 32)
        }
        .background(.canvas)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                if case .transcribed(let text) = recording.state {
                    ShareLink(item: text) {
                        Label("Share", systemImage: "square.and.arrow.up")
                    }
                }
                Menu {
                    if case .transcribed(let text) = recording.state {
                        Button("Copy transcript", systemImage: "doc.on.doc") {
                            UIPasteboard.general.string = text
                        }
                    }
                    ShareLink(item: model.store.audioURL(for: recording)) {
                        Label("Share audio", systemImage: "waveform")
                    }
                    Divider()
                    Button("Delete", systemImage: "trash", role: .destructive) { confirmingDelete = true }
                } label: {
                    Label("More", systemImage: "ellipsis")
                }
            }
        }
        .confirmationDialog("Delete this recording?", isPresented: $confirmingDelete, titleVisibility: .visible) {
            Button("Delete recording", role: .destructive) {
                model.delete(recording)
                dismiss()
            }
        } message: {
            Text("The audio and transcript will be deleted.")
        }
    }

    private func metadata(_ recording: Recording) -> String {
        let date = recording.startedAt.formatted(.dateTime.weekday(.abbreviated).month(.abbreviated).day())
        let time = recording.startedAt.formatted(date: .omitted, time: .shortened)
        return [recording.kind.title, date, time, recording.duration.lengthText].joined(separator: " · ")
    }

    @ViewBuilder
    private func content(_ recording: Recording) -> some View {
        switch recording.state {
        case .transcribed(let text):
            Text(text)
                .font(.body)
                .lineSpacing(2)
                .foregroundStyle(.ink)
                .textSelection(.enabled)
        case .transcribing:
            VStack(alignment: .leading, spacing: 8) {
                Text("Transcribing. You can leave this screen.")
                    .font(.footnote)
                    .foregroundStyle(.inkSecondary)
                IndeterminateLine()
            }
        case .transcriptionFailed(.speechModelMissing) where model.speechModel != .ready:
            SpeechModelRow()
        case .transcriptionFailed(let failure):
            VStack(alignment: .leading, spacing: 4) {
                Label("Couldn't transcribe this recording.", systemImage: "exclamationmark.circle")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.failure)
                Text("\(failure.reason). The audio is safe.")
                    .font(.subheadline)
                    .foregroundStyle(.inkSecondary)
                Button("Try again") { model.transcribeAgain(recording) }
                    .buttonStyle(FillCapsuleStyle())
                    .padding(.top, 12)
            }
        case .interrupted:
            VStack(alignment: .leading, spacing: 4) {
                Text(recording.state.statusLine)
                    .font(.subheadline)
                    .foregroundStyle(.inkSecondary)
                Button("Transcribe") { model.transcribeAgain(recording) }
                    .buttonStyle(FillCapsuleStyle())
                    .padding(.top, 12)
            }
        case .capturing:
            Text(recording.state.statusLine)
                .font(.subheadline)
                .foregroundStyle(.inkSecondary)
        }
    }
}

extension LibraryEntry {
    /// A typed note is a note; anything recorded is a recording.
    var deleteTitle: String { isTypedNote ? "Delete this note?" : "Delete this recording?" }
    var deleteButton: String { isTypedNote ? "Delete note" : "Delete recording" }
    var deleteMessage: String {
        isTypedNote
            ? "The note will be deleted."
            : "The audio and transcript will be deleted."
    }
}

/// A session from the library. A typed note is its notes; a recording has its transcript and
/// its notes side by side on the desktop, and one tab each here. The title edits in place.
private struct SavedSessionDetail: View {
    enum Tab: String, CaseIterable {
        case transcript = "Transcript"
        case notes = "Notes"
    }

    @Environment(CaptureModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var confirmingDelete = false
    @State private var transcript: Transcript?
    @State private var draft: NoteDraft?
    @State private var draftFailed = false
    @State private var tab = Tab.transcript
    @State private var exporting: MarkdownFile?
    @State private var exportFailed = false
    @State private var chatting = false
    let item: LibraryEntry

    private struct Transcript: Sendable {
        var turns: [TranscriptTurn] = []
        var failed = false

        var text: String { turns.map(\.text).joined(separator: "\n\n") }
        /// One voice is the iPhone's case; speaker labels only help when there are several.
        var showsSpeakers: Bool { Set(turns.map(\.speaker)).count > 1 }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 0) {
                TitleField(item: item)
                Text(metadata)
                    .font(.footnote)
                    .foregroundStyle(.inkSecondary)
                    .padding(.top, 4)
                if !item.isTypedNote {
                    Picker("Show", selection: $tab) {
                        ForEach(Tab.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    .padding(.top, 16)
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 6)
            if item.isTypedNote || tab == .notes {
                notes
                    .padding(.top, 4)
            } else {
                ScrollView {
                    transcriptBody
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 16)
                        .padding(.top, 20)
                        .padding(.bottom, 32)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(.canvas)
        .navigationBarTitleDisplayMode(.inline)
        .task(id: item.id) {
            if draft == nil, let library = model.library {
                do { draft = try NoteDraft(sessionID: item.id, library: library) } catch { draftFailed = true }
            }
            if !item.isTypedNote { transcript = await loadTranscript() }
        }
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                if model.library != nil {
                    Button("Chat", systemImage: "bubble.left.and.text.bubble.right") {
                        draft?.flush()
                        chatting = true
                    }
                }
                if let library = model.library {
                    ShareLink(item: SessionMarkdown(sessionID: item.id, title: item.title, library: library), preview: SharePreview(item.title)) {
                        Label("Share", systemImage: "square.and.arrow.up")
                    }
                    .simultaneousGesture(TapGesture().onEnded { draft?.flush() })
                }
                Menu {
                    if let transcript, !transcript.turns.isEmpty {
                        Button("Copy transcript", systemImage: "doc.on.doc") {
                            UIPasteboard.general.string = transcript.text
                        }
                    }
                    Button("Export Markdown", systemImage: "square.and.arrow.down") { export() }
                    if let audio = model.library?.audioURL(of: item.id) {
                        ShareLink(item: audio) {
                            Label("Share audio", systemImage: "waveform")
                        }
                    }
                    Divider()
                    Button("Delete", systemImage: "trash", role: .destructive) { confirmingDelete = true }
                } label: {
                    Label("More", systemImage: "ellipsis")
                }
            }
        }
        .fileExporter(
            isPresented: Binding(get: { exporting != nil }, set: { if !$0 { exporting = nil } }),
            document: exporting,
            contentType: .markdownText,
            defaultFilename: LibraryStore.exportFileName(title: item.title)
        ) { result in
            if case let .failure(error) = result, (error as? CocoaError)?.code != .userCancelled { exportFailed = true }
        }
        .alert("Couldn't export Markdown", isPresented: $exportFailed) {
            Button("OK", role: .cancel) {}
        } message: {
            Text("Try again in a moment.")
        }
        .sheet(isPresented: $chatting) {
            if let library = model.library {
                ChatSheet(item: item, library: library)
                    .presentationDetents([.large])
                    .presentationBackground(.canvas)
            }
        }
        #if DEBUG
        .task { if UserDefaults.standard.bool(forKey: "openChat") { chatting = true } }
        #endif
        .confirmationDialog(item.deleteTitle, isPresented: $confirmingDelete, titleVisibility: .visible) {
            Button(item.deleteButton, role: .destructive) {
                model.delete(item)
                dismiss()
            }
        } message: {
            Text(item.deleteMessage)
        }
    }

    @ViewBuilder
    private var notes: some View {
        if let draft {
            // A new typed note opens ready to type, as the desktop's New note does.
            NoteEditor(draft: draft, focusOnAppear: item.isTypedNote && draft.text.isEmpty)
        } else if draftFailed {
            Label("Couldn't read these notes.", systemImage: "exclamationmark.circle")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.failure)
                .padding(16)
        }
    }

    private var metadata: String {
        let date = item.startedAt.formatted(.dateTime.weekday(.abbreviated).month(.abbreviated).day())
        let time = item.startedAt.formatted(date: .omitted, time: .shortened)
        return ([item.kind?.title, date, time, item.duration?.lengthText] as [String?]).compactMap { $0 }.joined(separator: " · ")
    }

    @ViewBuilder
    private var transcriptBody: some View {
        if let transcript {
            if transcript.failed {
                Label("Couldn't read this transcript.", systemImage: "exclamationmark.circle")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.failure)
            } else {
                VStack(alignment: .leading, spacing: 16) {
                    ForEach(Array(transcript.turns.enumerated()), id: \.offset) { _, turn in
                        VStack(alignment: .leading, spacing: 4) {
                            if transcript.showsSpeakers {
                                Text("\(turn.speaker) · \(turn.at)")
                                    .font(.footnote.weight(.medium).monospacedDigit())
                                    .foregroundStyle(.inkSecondary)
                            }
                            Text(turn.text)
                                .font(.body)
                                .lineSpacing(2)
                                .foregroundStyle(.ink)
                                .textSelection(.enabled)
                        }
                    }
                }
            }
        }
    }

    private func export() {
        draft?.flush()
        guard let library = model.library,
              let markdown = try? library.exportMarkdown(of: item.id, title: item.title) else {
            exportFailed = true
            return
        }
        exporting = MarkdownFile(text: markdown)
    }

    private func loadTranscript() async -> Transcript {
        guard let library = model.library else { return Transcript(failed: true) }
        let id = item.id
        return await Task.detached {
            do {
                return Transcript(turns: try library.transcript(of: id))
            } catch {
                return Transcript(failed: true)
            }
        }.value
    }
}

/// The title, edited in place. As on the desktop, an empty or unchanged title is never written,
/// and an untitled session reads "Untitled".
private struct TitleField: View {
    @Environment(CaptureModel.self) private var model
    @FocusState private var focused: Bool
    @State private var text = ""
    let item: LibraryEntry

    var body: some View {
        TextField("Untitled", text: $text, axis: .vertical)
            .font(.title2.bold())
            .foregroundStyle(.ink)
            .lineLimit(1...3)
            .submitLabel(.done)
            .focused($focused)
            .accessibilityIdentifier("noteTitle")
            .onAppear { text = item.title }
            .onChange(of: item.title) { _, title in
                if !focused { text = title }
            }
            .onChange(of: text) { _, value in
                // A vertical field takes Return as a newline; here it ends the edit.
                if value.contains("\n") {
                    text = value.replacingOccurrences(of: "\n", with: "")
                    focused = false
                }
            }
            .onChange(of: focused) { _, isFocused in
                if !isFocused { commit() }
            }
    }

    private func commit() {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != item.title else {
            text = item.title
            return
        }
        model.rename(item, to: trimmed)
    }
}
