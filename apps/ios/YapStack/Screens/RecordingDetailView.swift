import SwiftUI
import YapCore

struct RecordingDetailView: View {
    @Environment(CaptureModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var confirmingDelete = false
    let id: Recording.ID

    var body: some View {
        if let recording = model.recordings.first(where: { $0.id == id }) {
            List {
                Section {
                    LabeledContent("Recorded", value: recording.startedAt.formatted(date: .abbreviated, time: .shortened))
                    LabeledContent("Length", value: recording.duration.lengthText)
                }

                Section("Transcript") {
                    switch recording.state {
                    case .transcribed(let text):
                        Text(text)
                            .foregroundStyle(.ink)
                            .textSelection(.enabled)
                        ShareLink("Share text", item: text)
                    case .transcribing:
                        HStack(spacing: 8) {
                            ProgressView()
                            Text(recording.state.statusLine)
                                .foregroundStyle(.inkMuted)
                        }
                    case .transcriptionFailed(.speechModelMissing) where model.speechModel != .ready:
                        SpeechDownloadCard()
                            .listRowInsets(EdgeInsets())
                            .listRowBackground(Color.clear)
                    case .interrupted, .transcriptionFailed:
                        Text(recording.state.statusLine)
                            .foregroundStyle(.inkMuted)
                        Button(recording.state == .interrupted ? "Transcribe" : "Retry") {
                            model.transcribeAgain(recording)
                        }
                    case .capturing:
                        Text(recording.state.statusLine)
                            .foregroundStyle(.inkMuted)
                    }
                }

                Section {
                    ShareLink("Share audio", item: model.store.audioURL(for: recording))
                    Button("Delete recording", role: .destructive) { confirmingDelete = true }
                }
            }
            .scrollContentBackground(.hidden)
            .background(.paper)
            .navigationTitle(recording.kind.title)
            .navigationBarTitleDisplayMode(.inline)
            .confirmationDialog("Delete this recording?", isPresented: $confirmingDelete, titleVisibility: .visible) {
                Button("Delete recording", role: .destructive) {
                    model.delete(recording)
                    dismiss()
                }
            } message: {
                Text("The audio and transcript will be deleted from this iPhone.")
            }
        }
    }
}
