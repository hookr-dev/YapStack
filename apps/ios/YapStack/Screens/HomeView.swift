import SwiftUI
import YapCore
import YapKeyboardUI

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

    func includes(_ recording: Recording) -> Bool {
        switch self {
        case .all: true
        case .meetings: recording.kind == .meeting
        case .voiceNotes: recording.kind == .voiceNote
        }
    }
}

struct HomeView: View {
    @Environment(CaptureModel.self) private var model
    @AppStorage(PreferenceKey.haptics) private var hapticsEnabled = true
    @State private var filter = LibraryFilter.all
    @State private var path: [Recording.ID] = []
    /// A meeting keeps recording when its recorder is minimized to the live capsule.
    @State private var isMeetingMinimized = false

    var body: some View {
        @Bindable var model = model
        NavigationStack(path: $path) {
            Library(filter: $filter)
                .safeAreaInset(edge: .bottom, spacing: 0) {
                    BottomBar(isMeetingMinimized: $isMeetingMinimized)
                }
                .background(.canvas)
                .navigationTitle("Library")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .topBarLeading) {
                        Image.yapStackMark
                            .resizable()
                            .scaledToFit()
                            .frame(height: 26)
                            .foregroundStyle(.ink)
                            .accessibilityLabel("YapStack")
                    }
                    .sharedBackgroundVisibility(.hidden)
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
        .sensoryFeedback(.selection, trigger: filter) { _, _ in hapticsEnabled }
        #if DEBUG
        .task {
            if let file = UserDefaults.standard.string(forKey: "transcribeFile"),
               let id = model.importForTranscription(from: URL(filePath: file)) {
                path = [id]
            }
            if let index = Int(UserDefaults.standard.string(forKey: "openRecording") ?? ""),
               model.recordings.indices.contains(index) {
                path = [model.recordings[index].id]
            }
        }
        #endif
        .fullScreenCover(isPresented: meetingRecorderShown) {
            RecorderView { isMeetingMinimized = true }
        }
        .sheet(item: capture(of: .voiceNote)) { _ in
            RecorderView()
                .presentationDetents([.fraction(0.64)])
                .presentationBackground(.canvas)
                .interactiveDismissDisabled()
        }
        .onChange(of: model.capture?.id) {
            isMeetingMinimized = false
            #if DEBUG
            isMeetingMinimized = UserDefaults.standard.bool(forKey: "minimizeRecorder")
            #endif
        }
        .alert(item: $model.problem) { problem in
            Alert(
                title: Text(problem.title),
                message: Text(problem.message),
                dismissButton: .default(Text("OK"))
            )
        }
    }

    private var meetingRecorderShown: Binding<Bool> {
        Binding(
            get: { model.capture?.recording.kind == .meeting && !isMeetingMinimized },
            set: { if !$0 { isMeetingMinimized = true } }
        )
    }

    /// The voice-note recorder is dismissed only by Stop or Discard, so the setter ignores dismissal.
    private func capture(of kind: RecordingKind) -> Binding<ActiveCapture?> {
        Binding(
            get: { model.capture?.recording.kind == kind ? model.capture : nil },
            set: { _ in }
        )
    }
}

private struct Library: View {
    @Environment(CaptureModel.self) private var model
    @Binding var filter: LibraryFilter

    var body: some View {
        let saved = model.recordings.filter { $0.state != .capturing }
        if saved.isEmpty {
            EmptyLibrary()
        } else {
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

                ForEach(days(saved.filter(filter.includes)), id: \.day) { group in
                    Section {
                        ForEach(group.recordings) { recording in
                            NavigationLink(value: recording.id) {
                                RecordingRow(recording: recording)
                            }
                            .listRowInsets(EdgeInsets(top: 12, leading: 16, bottom: 12, trailing: 16))
                        }
                        .listSectionSeparator(.hidden)
                    } header: {
                        Text(dayTitle(group.day))
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.ink)
                            .textCase(nil)
                    }
                }
            }
            .listStyle(.plain)
            .listSectionSpacing(8)
            .scrollContentBackground(.hidden)
        }
    }

    private func dayTitle(_ day: Date) -> String {
        let calendar = Calendar.current
        if calendar.isDateInToday(day) { return "Today" }
        if calendar.isDateInYesterday(day) { return "Yesterday" }
        return day.formatted(.dateTime.weekday(.wide).month(.abbreviated).day())
    }

    private func days(_ recordings: [Recording]) -> [(day: Date, recordings: [Recording])] {
        let calendar = Calendar.current
        var groups: [(day: Date, recordings: [Recording])] = []
        for recording in recordings {
            let day = calendar.startOfDay(for: recording.startedAt)
            if groups.last?.day == day {
                groups[groups.count - 1].recordings.append(recording)
            } else {
                groups.append((day, [recording]))
            }
        }
        return groups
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

struct RecordingRow: View {
    let recording: Recording

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Image(systemName: recording.kind == .meeting ? "person.2" : "waveform")
                .font(.system(size: 17))
                .foregroundStyle(.inkSecondary)
                .frame(width: 28)
            VStack(alignment: .leading, spacing: 0) {
                Text(recording.title)
                    .font(.body)
                    .foregroundStyle(.ink)
                    .lineLimit(1)
                Text(recording.subtitle)
                    .font(.subheadline)
                    .foregroundStyle(.inkSecondary)
                    .lineLimit(1)
                if recording.state == .transcribing {
                    IndeterminateLine()
                        .frame(width: 120)
                        .padding(.top, 7)
                }
            }
            .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
            Spacer(minLength: 8)
            Text(recording.duration.clockText)
                .font(.callout.monospacedDigit())
                .foregroundStyle(.inkSecondary)
        }
    }
}

/// A 2pt line with a sweeping segment, for work whose progress isn't known.
struct IndeterminateLine: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        TimelineView(.animation(paused: reduceMotion)) { timeline in
            let phase = timeline.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.6) / 1.6
            GeometryReader { geometry in
                Capsule()
                    .fill(.ink)
                    .frame(width: geometry.size.width * 0.3)
                    .offset(x: reduceMotion ? 0 : geometry.size.width * (phase * 1.3 - 0.3))
            }
        }
        .frame(height: 2)
        .background(.controlFill, in: .capsule)
        .clipShape(.capsule)
        .accessibilityHidden(true)
    }
}

private struct BottomBar: View {
    @Environment(CaptureModel.self) private var model
    @Binding var isMeetingMinimized: Bool

    var body: some View {
        Group {
            if model.capture?.recording.kind == .meeting {
                LiveCapsule { isMeetingMinimized = false }
            } else {
                HStack(spacing: 12) {
                    Button {
                        Task { await model.start(.meeting) }
                    } label: {
                        Label("Record meeting", systemImage: "record.circle")
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(InkCapsuleStyle())

                    Button {
                        Task { await model.start(.voiceNote) }
                    } label: {
                        Image(systemName: "mic")
                            .font(.system(size: 22, weight: .medium))
                            .foregroundStyle(.ink)
                            .frame(width: 56, height: 56)
                    }
                    .glassEffect(.regular.interactive(), in: .circle)
                    .accessibilityLabel("Record voice note")
                }
                .disabled(model.capture != nil)
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 28)
        .padding(.bottom, 8)
        .background {
            LinearGradient(stops: [.init(color: .canvas.opacity(0), location: 0), .init(color: .canvas, location: 0.48)], startPoint: .top, endPoint: .bottom)
                .ignoresSafeArea()
        }
        .animation(.morph, value: model.capture?.id)
    }
}

/// A minimized meeting: always black, like the Dynamic Island it echoes.
private struct LiveCapsule: View {
    @Environment(CaptureModel.self) private var model
    let open: () -> Void

    var body: some View {
        Button(action: open) {
            HStack(spacing: 10) {
                Circle()
                    .fill(model.capture?.pause == nil ? AnyShapeStyle(.capture) : AnyShapeStyle(.clear))
                    .strokeBorder(.capture, lineWidth: model.capture?.pause == nil ? 0 : 1.5)
                    .frame(width: 7, height: 7)
                Text("Meeting")
                    .font(.headline)
                TimelineView(.periodic(from: .now, by: 1)) { _ in
                    Text(model.elapsed.clockText)
                        .font(.body.weight(.medium).monospacedDigit())
                        .foregroundStyle(.white.opacity(0.6))
                }
                Spacer(minLength: 8)
                LevelStrip(levels: model.levels, isLive: model.capture?.pause == nil, metrics: .capsule, rest: .white.opacity(0.3))
                Image(systemName: "chevron.up")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(.white.opacity(0.6))
            }
            .foregroundStyle(.white)
            .padding(.leading, 20)
            .padding(.trailing, 18)
            .frame(height: 56)
            .background(.black, in: .capsule)
            .overlay(Capsule().strokeBorder(.white.opacity(0.18), lineWidth: 0.5))
        }
        .buttonStyle(PressStyle())
        .accessibilityLabel("Return to the meeting recording")
    }
}

extension Recording {
    /// Voice notes are titled by their first words; everything else by kind and time.
    var title: String {
        if kind == .voiceNote, case .transcribed(let text) = state {
            let words = text.split(whereSeparator: \.isWhitespace).prefix(12)
            if !words.isEmpty { return words.joined(separator: " ").trimmingCharacters(in: .punctuationCharacters) }
        }
        return "\(kind.title), \(startedAt.formatted(date: .omitted, time: .shortened))"
    }

    /// A voice note's title is already its words, so its subtitle names it; a meeting's previews them.
    var subtitle: String {
        switch state {
        case .transcribed where kind == .voiceNote: "\(kind.title) · \(startedAt.formatted(date: .omitted, time: .shortened))"
        case .transcribed(let text): text
        default: state.statusLine
        }
    }
}
