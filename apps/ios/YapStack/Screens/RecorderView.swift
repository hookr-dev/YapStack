import SwiftUI
import YapCore

/// Calm on purpose: a meeting may sit on a table for hours. Meetings fill the screen and can be
/// minimized to Home; voice notes use the same clock, strip and controls in a sheet.
struct RecorderView: View {
    @Environment(CaptureModel.self) private var model
    @ScaledMetric(relativeTo: .largeTitle) private var clockSize: CGFloat = 76
    @State private var confirmingDiscard = false
    var minimize: (() -> Void)?

    var body: some View {
        if let capture = model.capture {
            VStack(spacing: 0) {
                header(capture.recording)
                Spacer(minLength: 24)
                clock(capture)
                status(capture)
                    .padding(.top, 14)
                LevelStrip(levels: model.levels, isLive: capture.pause == nil)
                    .padding(.top, capture.recording.kind == .meeting ? 44 : 28)
                gapNote(capture)
                    .padding(.top, 14)
                Spacer(minLength: 24)
                controls(capture)
            }
            .padding(.horizontal, 24)
            .padding(.top, capture.recording.kind == .meeting ? 0 : 20)
            .padding(.bottom, capture.recording.kind == .meeting ? 32 : 24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(.canvas)
            .animation(.state, value: capture.pause)
            .confirmationDialog("Discard this recording?", isPresented: $confirmingDiscard, titleVisibility: .visible) {
                Button("Discard recording", role: .destructive) { model.cancel() }
                Button("Keep recording", role: .cancel) {}
            } message: {
                Text("\(model.elapsed.lengthText) of audio will be deleted from this iPhone.")
            }
        }
    }

    private func header(_ recording: Recording) -> some View {
        ZStack {
            VStack(spacing: 2) {
                Text(recording.kind.title)
                    .font(.headline)
                    .foregroundStyle(.ink)
                Text("Started \(recording.startedAt.formatted(date: .omitted, time: .shortened))")
                    .font(.footnote)
                    .foregroundStyle(.inkSecondary)
            }
            if let minimize {
                Button("Minimize", systemImage: "chevron.down", action: minimize)
                    .labelStyle(.iconOnly)
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(.ink)
                    .frame(width: 44, height: 44)
                    .glassEffect(.regular.interactive(), in: .circle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, -8)
            }
        }
        .frame(minHeight: 60)
    }

    private func clock(_ capture: ActiveCapture) -> some View {
        TimelineView(.periodic(from: .now, by: 0.5)) { _ in
            Text(model.elapsed.clockText)
                .font(.system(size: clockSize, weight: .light).monospacedDigit())
                .foregroundStyle(capture.pause == nil ? .ink : .inkSecondary)
                .contentTransition(.numericText())
                .accessibilityLabel("\(capture.pause == nil ? "Recording" : "Paused"), \(model.elapsed.lengthText)")
        }
        .lineLimit(1)
        .minimumScaleFactor(0.5)
    }

    @ViewBuilder
    private func status(_ capture: ActiveCapture) -> some View {
        HStack(spacing: 8) {
            switch capture.pause {
            case nil:
                Circle().fill(.capture).frame(width: 7, height: 7)
                Text(capture.gap == nil ? "Recording" : "Recording · resumed")
            case .user:
                Circle().strokeBorder(.capture, lineWidth: 1.5).frame(width: 7, height: 7)
                Text("Paused")
            case .interruption:
                Text("Paused for a call or another app. Audio saved.")
            }
        }
        .font(.subheadline)
        .foregroundStyle(.inkSecondary)
        .frame(minHeight: 20)
    }

    @ViewBuilder
    private func gapNote(_ capture: ActiveCapture) -> some View {
        Group {
            if let gap = capture.gap, capture.pause == nil {
                Text("Paused at \(gap.at.clockText) for \(gap.length.clockText)")
            } else {
                Text(" ")
            }
        }
        .font(.footnote.monospacedDigit())
        .foregroundStyle(.inkSecondary)
    }

    /// Discard sits at the far edge and always confirms. Stop is centred, the most-pressed button.
    private func controls(_ capture: ActiveCapture) -> some View {
        HStack(alignment: .top) {
            ControlSlot(title: "Discard") {
                Button("Discard", systemImage: "xmark") { confirmingDiscard = true }
                    .buttonStyle(RoundControlStyle(filled: false))
            }
            Spacer()
            ControlSlot(title: "Stop") {
                Button {
                    model.stop()
                } label: {
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .frame(width: 24, height: 24)
                }
                .buttonStyle(StopStyle())
                .accessibilityLabel("Stop and save")
            }
            Spacer()
            ControlSlot(title: capture.pause == nil ? "Pause" : "Resume") {
                if capture.pause == nil {
                    Button("Pause", systemImage: "pause.fill") { model.pause() }
                        .buttonStyle(RoundControlStyle(filled: false))
                } else {
                    Button("Resume", systemImage: "play.fill") { model.resume() }
                        .buttonStyle(RoundControlStyle(filled: capture.pause == .interruption))
                }
            }
        }
    }
}

private struct ControlSlot<Content: View>: View {
    let title: String
    @ViewBuilder let content: Content

    var body: some View {
        VStack(spacing: 8) {
            content
            Text(title)
                .font(.caption)
                .foregroundStyle(.inkSecondary)
                .contentTransition(.opacity)
        }
        .frame(width: 76)
    }
}

/// A 52pt circular control. `filled` makes it the one obvious next step.
private struct RoundControlStyle: ButtonStyle {
    let filled: Bool

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .labelStyle(.iconOnly)
            .font(.system(size: 20, weight: .semibold))
            .foregroundStyle(filled ? .onInk : .ink)
            .frame(width: 52, height: 52)
            .background(filled ? AnyShapeStyle(.ink) : AnyShapeStyle(.controlFill), in: .circle)
            .padding(.vertical, 12)
            .pressScale(configuration.isPressed)
    }
}

private struct StopStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(.onInk)
            .frame(width: 76, height: 76)
            .background(.ink, in: .circle)
            .pressScale(configuration.isPressed)
    }
}
