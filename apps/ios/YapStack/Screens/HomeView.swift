import SwiftUI
import YapCore

struct HomeView: View {
    @Environment(CaptureModel.self) private var model
    @State private var page: RecordingKind = .meeting

    var body: some View {
        @Bindable var model = model
        NavigationStack {
            VStack(spacing: 0) {
                Picker("Recordings", selection: $page) {
                    ForEach(RecordingKind.allCases, id: \.self) { kind in
                        Text(kind.pluralTitle).tag(kind)
                    }
                }
                .pickerStyle(.segmented)
                .padding(.horizontal)
                .padding(.bottom, 8)

                TabView(selection: $page) {
                    ForEach(RecordingKind.allCases, id: \.self) { kind in
                        RecordingList(kind: kind).tag(kind)
                    }
                }
                .tabViewStyle(.page(indexDisplayMode: .never))
            }
            .background(.paper)
            .safeAreaInset(edge: .bottom) {
                StartButton(kind: page)
            }
            .navigationTitle("YapStack")
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    NavigationLink {
                        SettingsView()
                    } label: {
                        Label("Settings", systemImage: "gearshape")
                    }
                }
            }
            .navigationDestination(for: Recording.ID.self) { id in
                RecordingDetailView(id: id)
            }
        }
        .fullScreenCover(item: capture(of: .meeting)) { _ in
            RecorderView()
        }
        .sheet(item: capture(of: .voiceNote)) { _ in
            RecorderView()
                .presentationDetents([.medium])
                .interactiveDismissDisabled()
        }
        .alert(item: $model.problem) { problem in
            Alert(
                title: Text(problem.title),
                message: Text(problem.message),
                dismissButton: .default(Text("OK"))
            )
        }
    }

    /// The recorder is dismissed only by Stop or Cancel, so the setter ignores dismissal.
    private func capture(of kind: RecordingKind) -> Binding<ActiveCapture?> {
        Binding(
            get: { model.capture?.recording.kind == kind ? model.capture : nil },
            set: { _ in }
        )
    }
}

private struct RecordingList: View {
    @Environment(CaptureModel.self) private var model
    let kind: RecordingKind

    var body: some View {
        let recordings = model.recordings.filter { $0.kind == kind && $0.state != .capturing }
        List {
            Section {
                Text(kind.promise)
                    .font(.subheadline)
                    .foregroundStyle(.inkMuted)
                    .listRowBackground(Color.clear)
                    .listRowSeparator(.hidden)
                if model.transcriber == nil {
                    SpeechNotInstalledRow()
                        .listRowBackground(Color.clear)
                        .listRowSeparator(.hidden)
                }
            }

            Section {
                ForEach(recordings) { recording in
                    NavigationLink(value: recording.id) {
                        RecordingRow(recording: recording)
                    }
                    .listRowBackground(Color.clear)
                    .listRowSeparatorTint(.hairline)
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .overlay {
            if recordings.isEmpty {
                Text(kind.emptyText)
                    .font(.subheadline)
                    .foregroundStyle(.inkMuted)
            }
        }
    }
}

private struct SpeechNotInstalledRow: View {
    var body: some View {
        Label {
            Text("Speech recognition isn't on this iPhone yet. Recordings keep their audio until it is.")
                .font(.footnote)
                .foregroundStyle(.ink)
        } icon: {
            Image(systemName: "waveform")
                .foregroundStyle(.inkMuted)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.surface, in: .rect(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.hairline))
    }
}

struct RecordingRow: View {
    let recording: Recording

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline) {
                Text(recording.startedAt.formatted(.dateTime.weekday(.abbreviated).day().month(.abbreviated).hour().minute()))
                    .font(.body)
                    .foregroundStyle(.ink)
                Spacer()
                Text(recording.duration.lengthText)
                    .font(.subheadline.monospacedDigit())
                    .foregroundStyle(.inkMuted)
            }
            if recording.state.needsTranscript {
                Text(recording.state.statusLine)
                    .font(.footnote)
                    .foregroundStyle(.inkMuted)
            } else if case .transcribed(let text) = recording.state {
                Text(text)
                    .font(.footnote)
                    .foregroundStyle(.inkMuted)
                    .lineLimit(2)
            }
        }
        .padding(.vertical, 4)
    }
}

private struct StartButton: View {
    @Environment(CaptureModel.self) private var model
    let kind: RecordingKind

    var body: some View {
        Button {
            Task { await model.start(kind) }
        } label: {
            Label(kind.startLabel, systemImage: "record.circle")
                .font(.headline)
                .frame(maxWidth: .infinity, minHeight: 56)
        }
        .buttonStyle(.plain)
        .foregroundStyle(.onInk)
        .background(.ink, in: .capsule)
        .padding(.horizontal)
        .padding(.bottom, 8)
        .disabled(model.capture != nil)
        .animation(.stateChange, value: kind)
    }
}

private extension RecordingKind {
    var promise: String {
        switch self {
        case .meeting: "Records the microphone, for meetings in the room. Audio is saved on this iPhone as you record."
        case .voiceNote: "A quick thought, kept the moment you say it. Audio is saved on this iPhone as you record."
        }
    }

    var emptyText: String {
        switch self {
        case .meeting: "No meetings yet."
        case .voiceNote: "No voice notes yet."
        }
    }

    var startLabel: String {
        switch self {
        case .meeting: "Start meeting"
        case .voiceNote: "Record voice note"
        }
    }
}
