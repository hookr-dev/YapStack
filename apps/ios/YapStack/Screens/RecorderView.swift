import SwiftUI
import YapCore

/// Calm on purpose: a meeting may sit on a table for hours. The screen edge is the level meter.
struct RecorderView: View {
    @Environment(CaptureModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ScaledMetric(relativeTo: .largeTitle) private var clockSize: CGFloat = 72
    @State private var confirmingCancel = false

    var body: some View {
        if let capture = model.capture {
            TimelineView(.periodic(from: .now, by: 0.1)) { _ in
                let level = capture.pause == nil ? model.level() : 0
                ZStack {
                    edgeMeter(level: level)
                    VStack(spacing: 0) {
                        header(capture.recording)
                        Spacer(minLength: 16)
                        Text(model.elapsed.clockText)
                            .font(.system(size: clockSize, weight: .light).monospacedDigit())
                            .foregroundStyle(.ink)
                            .contentTransition(.numericText())
                            .accessibilityLabel("Recorded \(model.elapsed.lengthText)")
                        status(capture.pause)
                            .padding(.top, 8)
                        Spacer(minLength: 16)
                        controls(capture)
                    }
                    .padding(24)
                }
            }
            .background(.paper)
            .animation(.stateChange, value: capture.pause)
            .confirmationDialog("Discard this recording?", isPresented: $confirmingCancel, titleVisibility: .visible) {
                Button("Discard recording", role: .destructive) { model.cancel() }
            } message: {
                Text("The audio will be deleted from this iPhone.")
            }
        }
    }

    private func edgeMeter(level: Double) -> some View {
        ConcentricRectangle()
            .stroke(.capture.opacity(0.5 + 0.5 * level), lineWidth: reduceMotion ? 12 : 8 + 16 * level)
            .ignoresSafeArea()
            .accessibilityHidden(true)
    }

    private func header(_ recording: Recording) -> some View {
        VStack(spacing: 2) {
            Text(recording.kind.title)
                .font(.headline)
                .foregroundStyle(.ink)
            Text("Started \(recording.startedAt.formatted(date: .omitted, time: .shortened))")
                .font(.subheadline)
                .foregroundStyle(.inkMuted)
        }
    }

    @ViewBuilder
    private func status(_ pause: PauseReason?) -> some View {
        switch pause {
        case nil:
            Label {
                Text("Recording")
            } icon: {
                Circle().fill(.capture).frame(width: 10, height: 10)
            }
            .font(.subheadline.weight(.medium))
            .foregroundStyle(.ink)
        case .user:
            Text("Paused")
                .font(.subheadline.weight(.medium))
                .foregroundStyle(.inkMuted)
        case .interruption:
            HStack(spacing: 6) {
                Text("Interrupted by a call or another app.")
                    .foregroundStyle(.inkMuted)
                Button("Resume") { model.resume() }
                    .fontWeight(.semibold)
                    .foregroundStyle(.ink)
            }
            .font(.subheadline)
        }
    }

    private func controls(_ capture: ActiveCapture) -> some View {
        HStack {
            Button("Cancel") { confirmingCancel = true }
                .foregroundStyle(.inkMuted)
                .frame(maxWidth: .infinity, minHeight: 44)

            Button {
                model.stop()
            } label: {
                Image(systemName: "stop.fill")
                    .font(.title)
                    .foregroundStyle(.onInk)
                    .frame(width: 76, height: 76)
                    .background(.ink, in: .circle)
            }
            .accessibilityLabel("Stop and save")

            Group {
                if capture.recording.kind == .meeting {
                    if capture.pause == nil {
                        Button("Pause", systemImage: "pause.fill") { model.pause() }
                    } else {
                        Button("Resume", systemImage: "play.fill") { model.resume() }
                    }
                } else {
                    Color.clear
                }
            }
            .foregroundStyle(.ink)
            .frame(maxWidth: .infinity, minHeight: 44)
        }
        .font(.body.weight(.medium))
    }
}
