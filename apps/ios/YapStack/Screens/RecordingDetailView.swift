import SwiftUI
import YapCore

/// Text first, metadata second. Share leads the toolbar; Delete lives in the menu, so red
/// never shows at rest.
struct RecordingDetailView: View {
    @Environment(CaptureModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var confirmingDelete = false
    let id: Recording.ID

    var body: some View {
        if let recording = model.recordings.first(where: { $0.id == id }) {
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
