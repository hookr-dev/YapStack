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
                        Button("Copy Transcript", systemImage: "doc.on.doc") {
                            UIPasteboard.general.string = text
                        }
                    }
                    ShareLink(item: model.store.audioURL(for: recording)) {
                        Label("Share Audio", systemImage: "waveform")
                    }
                    Divider()
                    Button("Delete", systemImage: "trash", role: .destructive) { confirmingDelete = true }
                } label: {
                    Label("More", systemImage: "ellipsis")
                }
            }
        }
        .confirmationDialog("Delete this recording?", isPresented: $confirmingDelete, titleVisibility: .visible) {
            Button("Delete Recording", role: .destructive) {
                model.delete(recording)
                dismiss()
            }
        } message: {
            Text("The audio and transcript will be deleted from this iPhone.")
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
                Text("Transcribing on this iPhone. You can leave this screen.")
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
                Text("\(failure.reason). The audio is safe on this iPhone.")
                    .font(.subheadline)
                    .foregroundStyle(.inkSecondary)
                Button("Try Again") { model.transcribeAgain(recording) }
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

/// A session from the library: its transcript as turns, and its notes when it has any.
private struct SavedSessionDetail: View {
    @Environment(CaptureModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var confirmingDelete = false
    @State private var content: Content?
    let item: LibraryEntry

    private struct Content: Sendable {
        var turns: [TranscriptTurn] = []
        var notes: String?
        var failed = false

        var text: String { turns.map(\.text).joined(separator: "\n\n") }
        /// One voice is the iPhone's case; speaker labels only help when there are several.
        var showsSpeakers: Bool { Set(turns.map(\.speaker)).count > 1 }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text(item.title)
                    .font(.title2.bold())
                    .foregroundStyle(.ink)
                    .lineLimit(3)
                Text(metadata)
                    .font(.footnote)
                    .foregroundStyle(.inkSecondary)
                    .padding(.top, 4)
                if let content {
                    body(content)
                        .padding(.top, 20)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.top, 6)
            .padding(.bottom, 32)
        }
        .background(.canvas)
        .navigationBarTitleDisplayMode(.inline)
        .task(id: item.id) { content = await load() }
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                if let content, !content.turns.isEmpty {
                    ShareLink(item: content.text) {
                        Label("Share", systemImage: "square.and.arrow.up")
                    }
                }
                Menu {
                    if let content, !content.turns.isEmpty {
                        Button("Copy Transcript", systemImage: "doc.on.doc") {
                            UIPasteboard.general.string = content.text
                        }
                    }
                    if let audio = model.library?.audioURL(of: item.id) {
                        ShareLink(item: audio) {
                            Label("Share Audio", systemImage: "waveform")
                        }
                    }
                    Divider()
                    Button("Delete", systemImage: "trash", role: .destructive) { confirmingDelete = true }
                } label: {
                    Label("More", systemImage: "ellipsis")
                }
            }
        }
        .confirmationDialog("Delete this recording?", isPresented: $confirmingDelete, titleVisibility: .visible) {
            Button("Delete Recording", role: .destructive) {
                model.delete(item)
                dismiss()
            }
        } message: {
            Text("The audio and transcript will be deleted from this iPhone.")
        }
    }

    private var metadata: String {
        let date = item.startedAt.formatted(.dateTime.weekday(.abbreviated).month(.abbreviated).day())
        let time = item.startedAt.formatted(date: .omitted, time: .shortened)
        return ([item.kind?.title, date, time, item.duration?.lengthText] as [String?]).compactMap { $0 }.joined(separator: " · ")
    }

    @ViewBuilder
    private func body(_ content: Content) -> some View {
        if content.failed {
            Label("Couldn't read this transcript.", systemImage: "exclamationmark.circle")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.failure)
        } else {
            VStack(alignment: .leading, spacing: 16) {
                ForEach(Array(content.turns.enumerated()), id: \.offset) { _, turn in
                    VStack(alignment: .leading, spacing: 4) {
                        if content.showsSpeakers {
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
                if let notes = content.notes {
                    Divider()
                        .padding(.vertical, 8)
                    Text("Notes")
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(.inkSecondary)
                    Text((try? AttributedString(
                        markdown: notes,
                        options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)
                    )) ?? AttributedString(notes))
                        .font(.body)
                        .foregroundStyle(.ink)
                        .textSelection(.enabled)
                }
            }
        }
    }

    private func load() async -> Content {
        guard let library = model.library else { return Content(failed: true) }
        let id = item.id
        return await Task.detached {
            do {
                return Content(turns: try library.transcript(of: id), notes: try library.notes(of: id))
            } catch {
                return Content(failed: true)
            }
        }.value
    }
}
