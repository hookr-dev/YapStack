import SwiftUI
import YapCore
import YapKeyboardUI

struct HomeView: View {
    @Environment(CaptureModel.self) private var model
    @AppStorage(KeyboardPreference.haptics, store: KeyboardPreference.shared) private var hapticsEnabled = true
    @State private var filter = LibraryFilter.all
    @State private var path: [LibraryEntry.ID] = []
    /// A meeting keeps recording when its recorder is minimized to the live capsule.
    @State private var isMeetingMinimized = false
    #if DEBUG
    /// `-openSettings root|providers|provider-<id>|slot-<id>|picker-<id>|<page>` opens Settings or
    /// one of its pages, for screenshots.
    @State private var settingsOnLaunch: String?
    #endif

    var body: some View {
        NavigationStack(path: $path) {
            LibraryList(filter: $filter) { path = [$0] }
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
                        Button("New note", systemImage: "square.and.pencil") {
                            if let id = model.createTypedNote() { path = [id] }
                        }
                        .disabled(model.library == nil)
                    }
                    ToolbarItem(placement: .topBarTrailing) {
                        NavigationLink {
                            SettingsView()
                        } label: {
                            Label("Settings", systemImage: "gearshape")
                        }
                    }
                }
                .navigationDestination(for: LibraryEntry.ID.self) { id in
                    RecordingDetailView(id: id)
                }
                #if DEBUG
                .navigationDestination(item: $settingsOnLaunch) { name in
                    if let page = SettingsPage(rawValue: name) {
                        SettingsPageView(page: page)
                    } else if name == "keyboard-tryout" {
                        KeyboardTryout()
                    } else if name == "providers" {
                        AIProvidersView()
                    } else if name.hasPrefix("slot-") {
                        DictationSlotView(id: String(name.dropFirst(5)))
                    } else if name.hasPrefix("picker-") {
                        SlotPickerPreview(slotID: String(name.dropFirst(7)))
                    } else if name.hasPrefix("provider-") {
                        ProviderDetailView(id: String(name.dropFirst(9)))
                    } else {
                        SettingsView()
                    }
                }
                #endif
        }
        .sensoryFeedback(.selection, trigger: filter) { _, _ in hapticsEnabled }
        #if DEBUG
        .task {
            settingsOnLaunch = UserDefaults.standard.string(forKey: "openSettings")
                ?? UserDefaults.standard.string(forKey: "tryoutVariant").map { _ in "keyboard-tryout" }
            if let file = UserDefaults.standard.string(forKey: "transcribeFile"),
               let id = model.importForTranscription(from: URL(filePath: file)) {
                path = [id.uuidString.lowercased()]
            }
            if let index = Int(UserDefaults.standard.string(forKey: "openRecording") ?? ""),
               model.items.indices.contains(index) {
                path = [model.items[index].id]
            }
        }
        #endif
        .fullScreenCover(isPresented: meetingRecorderShown) {
            RecorderView { isMeetingMinimized = true }
                .captureProblemAlert()
        }
        .sheet(item: capture(of: .voiceNote)) { _ in
            RecorderView()
                .captureProblemAlert()
                .presentationDetents([.fraction(0.64)])
                .presentationBackground(.canvas)
                .interactiveDismissDisabled()
        }
        .onChange(of: model.capture?.id) {
            isMeetingMinimized = false
        }
        .captureProblemAlert()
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

extension View {
    /// The capture model's problem as an alert. Home and the recorder both carry it: while the
    /// recorder covers Home, only the recorder can present one.
    func captureProblemAlert() -> some View {
        modifier(CaptureProblemAlert())
    }
}

private struct CaptureProblemAlert: ViewModifier {
    @Environment(CaptureModel.self) private var model

    func body(content: Content) -> some View {
        @Bindable var model = model
        content.alert(item: $model.problem) { problem in
            Alert(
                title: Text(problem.title),
                message: Text(problem.message),
                dismissButton: .default(Text("OK"))
            )
        }
    }
}
