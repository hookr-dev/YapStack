#if canImport(UIKit)
import SwiftUI
import YapCore

/// One capsule that carries the slot and whatever is happening, beside the
/// YapStack mark, which is the dictation button. The mark's ring speaks the
/// same state language as the desktop dictation bubble.
struct DictationToolbar: View {
    @Bindable var state: KeyboardState
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    static let height: CGFloat = 48

    var body: some View {
        HStack(spacing: 8) {
            StatusCapsule(state: state)
                .frame(maxWidth: capsuleFillsBar ? .infinity : nil, alignment: .leading)
            if !capsuleFillsBar { Spacer(minLength: 0) }
            MarkButton(state: state)
        }
        .padding(.horizontal, 8)
        .frame(height: Self.height)
        .animation(reduceMotion ? nil : .snappy(duration: 0.28), value: state.phase.kind)
        .animation(reduceMotion ? nil : .snappy(duration: 0.28), value: state.isPickingSlot)
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
        .onChange(of: state.phase.kind) { state.isPickingSlot = false }
    }

    private var capsuleFillsBar: Bool {
        state.isPickingSlot || state.phase.kind != .idle
    }
}

extension DictationPhase {
    enum Kind { case idle, needsFullAccess, openingApp, listening, finishing, inserted, failed }

    var kind: Kind {
        switch self {
        case .idle: .idle
        case .needsFullAccess: .needsFullAccess
        case .openingApp: .openingApp
        case .listening: .listening
        case .finishing: .finishing
        case .inserted: .inserted
        case .failed: .failed
        }
    }
}

private struct StatusCapsule: View {
    @Bindable var state: KeyboardState

    var body: some View {
        HStack(spacing: 0) {
            if state.isPickingSlot {
                SlotRail(state: state)
            } else {
                SlotLabel(state: state)
                if state.phase.kind != .idle {
                    Rectangle()
                        .fill(KeyboardPalette.hairline)
                        .frame(width: 1, height: 18)
                    content
                        .padding(.horizontal, 10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .transition(.opacity)
                }
            }
        }
        .frame(height: 36)
        .background(KeyboardPalette.capsule, in: Capsule())
        .shadow(color: KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
    }

    @ViewBuilder private var content: some View {
        switch state.phase {
        case .idle:
            EmptyView()
        case .needsFullAccess:
            Button(action: state.onOpenApp) {
                HStack(spacing: 4) {
                    Text("Allow Full Access to dictate")
                        .lineLimit(1)
                        .truncationMode(.tail)
                    Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold))
                }
                .font(.footnote)
                .foregroundStyle(KeyboardPalette.secondaryGlyph)
                .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint("Opens YapStack to show how")
        case .openingApp:
            Text("Opening YapStack…")
                .font(.footnote)
                .foregroundStyle(KeyboardPalette.secondaryGlyph)
                .lineLimit(1)
        case let .listening(startedAt, levels):
            HStack(spacing: 8) {
                Waveform(levels: levels)
                TimelineView(.periodic(from: startedAt, by: 1)) { context in
                    Text(DictationToolbar.elapsed(from: startedAt, to: context.date))
                        .font(.footnote.weight(.semibold).monospacedDigit())
                        .foregroundStyle(KeyboardPalette.secondaryGlyph)
                        .fixedSize()
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityLabel("Listening")
        case .finishing:
            Text(state.selectedSlot.id == "raw" ? "Transcribing…" : "Cleaning up…")
                .font(.footnote)
                .foregroundStyle(KeyboardPalette.secondaryGlyph)
                .lineLimit(1)
        case .inserted:
            HStack(spacing: 6) {
                Text("Inserted")
                    .font(.footnote)
                    .foregroundStyle(KeyboardPalette.secondaryGlyph)
                    .lineLimit(1)
                Spacer(minLength: 4)
                Button(action: state.onUndo) {
                    Label("Undo", systemImage: "arrow.uturn.backward")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(KeyboardPalette.glyph)
                        .frame(minHeight: 36)
                        .padding(.horizontal, 4)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Undo dictation")
            }
        case let .failed(reason):
            HStack(spacing: 6) {
                Image(systemName: "exclamationmark.circle.fill")
                    .font(.footnote)
                    .foregroundStyle(KeyboardPalette.failure)
                    .accessibilityHidden(true)
                Text(reason)
                    .font(.footnote)
                    .foregroundStyle(KeyboardPalette.glyph)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .layoutPriority(-1)
                Spacer(minLength: 4)
                Button("Use raw", action: state.onInsertRaw)
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(KeyboardPalette.glyph)
                    .buttonStyle(.plain)
                    .frame(minHeight: 36)
                    .fixedSize()
                    .accessibilityLabel("Insert the raw transcript")
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Cleanup failed: \(reason)")
        }
    }
}

private struct SlotLabel: View {
    let state: KeyboardState

    var body: some View {
        Button { state.isPickingSlot = true } label: {
            HStack(spacing: 5) {
                Text(state.selectedSlot.name)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(KeyboardPalette.glyph)
                    .lineLimit(1)
                    .fixedSize()
                Image(systemName: "chevron.down")
                    .font(.system(size: 9, weight: .bold))
                    .foregroundStyle(KeyboardPalette.secondaryGlyph)
            }
            .padding(.leading, 14)
            .padding(.trailing, 11)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Dictation slot: \(state.selectedSlot.name)")
        .accessibilityHint("Shows the other slots")
    }
}

/// The slot list opens inside the bar, so it can never be clipped by the
/// keyboard's window the way a popover can.
private struct SlotRail: View {
    @Bindable var state: KeyboardState

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 2) {
                ForEach(state.slots) { slot in
                    let isSelected = slot == state.selectedSlot
                    Button {
                        state.selectedSlot = slot
                        state.isPickingSlot = false
                    } label: {
                        Text(slot.name)
                            .font(.subheadline.weight(isSelected ? .semibold : .regular))
                            .foregroundStyle(isSelected ? KeyboardPalette.onMark : KeyboardPalette.glyph)
                            .padding(.horizontal, 12)
                            .frame(height: 30)
                            .background(isSelected ? KeyboardPalette.mark : .clear, in: Capsule())
                            .frame(minHeight: 44)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                }
            }
            .padding(.horizontal, 3)
        }
        .clipShape(Capsule())
    }
}

/// The YapStack mark is the dictation button. Its ring carries state:
/// amber while listening, an amber arc while finishing, green once inserted,
/// red when cleanup failed.
private struct MarkButton: View {
    let state: KeyboardState
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var spin = false

    var body: some View {
        Button(action: primaryAction) {
            ZStack {
                ring
                Circle()
                    .fill(isEnabled ? KeyboardPalette.mark : KeyboardPalette.capsule)
                    .frame(width: 36, height: 36)
                    .shadow(color: KeyboardPalette.keyShadow, radius: 0, x: 0, y: 1)
                glyph
                    .foregroundStyle(isEnabled ? KeyboardPalette.onMark : KeyboardPalette.secondaryGlyph)
            }
            .frame(width: 44, height: 44)
            .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .disabled(!isEnabled)
        .accessibilityLabel(label)
    }

    @ViewBuilder private var glyph: some View {
        switch state.phase {
        case .listening:
            RoundedRectangle(cornerRadius: 2.5, style: .continuous).frame(width: 11, height: 11)
        case .failed:
            Image(systemName: "arrow.clockwise").font(.system(size: 14, weight: .semibold))
        case .needsFullAccess:
            Image(systemName: "mic.slash").font(.system(size: 13, weight: .semibold))
        default:
            Image("YapStackMark", bundle: .module)
                .resizable()
                .renderingMode(.template)
                .scaledToFit()
                .frame(height: 21)
                .offset(y: 0.5)
        }
    }

    @ViewBuilder private var ring: some View {
        let lineWidth: CGFloat = 2
        switch state.phase {
        case .listening:
            Circle()
                .stroke(KeyboardPalette.voice, lineWidth: lineWidth)
                .frame(width: 43, height: 43)
                .phaseAnimator([1.0, 0.45]) { ring, opacity in
                    ring.opacity(reduceMotion ? 1 : opacity)
                } animation: { _ in .easeInOut(duration: 0.9) }
        case .finishing, .openingApp:
            Circle()
                .trim(from: 0, to: 0.28)
                .stroke(KeyboardPalette.voice, style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))
                .frame(width: 43, height: 43)
                .rotationEffect(.degrees(spin ? 360 : 0))
                .onAppear {
                    guard !reduceMotion else { return }
                    withAnimation(.linear(duration: 0.9).repeatForever(autoreverses: false)) { spin = true }
                }
                .onDisappear { spin = false }
        case .inserted:
            Circle().stroke(KeyboardPalette.success, lineWidth: lineWidth).frame(width: 43, height: 43)
        case .failed:
            Circle().stroke(KeyboardPalette.failure, lineWidth: lineWidth).frame(width: 43, height: 43)
        case .idle, .needsFullAccess:
            EmptyView()
        }
    }

    private var isEnabled: Bool {
        switch state.phase {
        case .idle, .inserted, .listening, .failed: true
        case .needsFullAccess, .openingApp, .finishing: false
        }
    }

    private var label: String {
        switch state.phase {
        case .listening: "Stop and insert"
        case .failed: "Retry"
        case .needsFullAccess: "Dictation needs Full Access"
        case .openingApp: "Opening YapStack"
        case .finishing: "Finishing"
        case .idle, .inserted: "Dictate with \(state.selectedSlot.name)"
        }
    }

    private func primaryAction() {
        switch state.phase {
        case .listening: state.onStopAndInsert()
        case .failed: state.onRetry()
        case .idle, .inserted: state.onDictate()
        case .needsFullAccess, .openingApp, .finishing: break
        }
    }
}

private struct Waveform: View {
    let levels: [Float]

    var body: some View {
        Canvas { context, size in
            let barWidth: CGFloat = 2.5
            let gap: CGFloat = 2.5
            let count = Int(size.width / (barWidth + gap))
            let recent = levels.suffix(count)
            let start = size.width - CGFloat(recent.count) * (barWidth + gap)
            for (offset, level) in recent.enumerated() {
                let height = max(2.5, CGFloat(level) * size.height)
                let rect = CGRect(
                    x: start + CGFloat(offset) * (barWidth + gap),
                    y: (size.height - height) / 2,
                    width: barWidth,
                    height: height
                )
                context.fill(Path(roundedRect: rect, cornerRadius: barWidth / 2), with: .color(KeyboardPalette.voice))
            }
        }
        .frame(height: 20)
        .mask(LinearGradient(stops: [.init(color: .clear, location: 0), .init(color: .black, location: 0.35)],
                             startPoint: .leading, endPoint: .trailing))
        .accessibilityHidden(true)
    }
}

extension DictationToolbar {
    static func elapsed(from start: Date, to now: Date) -> String {
        let seconds = max(0, Int(now.timeIntervalSince(start)))
        return String(format: "%d:%02d", seconds / 60, seconds % 60)
    }
}
#endif
