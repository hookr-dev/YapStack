import SwiftUI
import YapCore

/// One dictation slot: its style, its AI rewrite (Off, Follow dictation default or a model),
/// the rewrite's instructions, and a place to try the rewrite with Retry AI.
struct DictationSlotView: View {
    @Environment(AISettings.self) private var ai
    let id: String

    var body: some View {
        if let slot = ai.slot(id) {
            content(slot)
        } else {
            ContentUnavailableView("No such slot", systemImage: "text.cursor")
        }
    }

    private func content(_ slot: DictationSlot) -> some View {
        let resolution = ai.resolve(.dictation(slot.model))
        return List {
            Section {
                SlotNameField(id: id, saved: slot.name)
                Toggle("In the keyboard", isOn: Binding(get: { slot.enabled }, set: { ai.setSlotEnabled(id, $0) }))
                    .disabled(slot.enabled && ai.slots.filter(\.enabled).count == 1)
            } footer: {
                Text(slot.enabled && ai.slots.filter(\.enabled).count == 1
                    ? "This is the only slot that's on, so the keyboard keeps it."
                    : "Slots that are on are listed when you hold the keyboard's microphone.")
            }

            Section {
                Picker("Style", selection: Binding(get: { slot.style }, set: { ai.setSlotStyle(id, $0) })) {
                    ForEach(DictationStyle.allCases, id: \.self) { Text($0.title).tag($0) }
                }
            } footer: {
                Text(slot.style.hint)
            }

            Section {
                ModelPickerRow(
                    title: "Model",
                    modes: .offOrInherit,
                    choice: Binding(get: { slot.model }, set: { ai.setSlotModel(id, $0) }),
                    resolution: resolution,
                    inheritTarget: dictationTarget
                )
                if slot.model != .off {
                    InstructionsEditor(text: Binding(get: { slot.prompt }, set: { ai.setSlotPrompt(id, $0) }))
                    if !slot.rewritesText {
                        LocalityNote(text: "Add instructions or turn AI off. With none, the rewrite is skipped.", symbol: "info.circle")
                    }
                }
            } header: {
                Text("AI rewrite")
            } footer: {
                Text(aiFooter(slot, resolution))
            }

            if slot.rewritesText {
                TryRewriteSection(slotID: id)
            }
        }
        .navigationTitle(slot.name)
        .navigationBarTitleDisplayMode(.inline)
    }

    /// What "Follow dictation default" follows: the dictation default, or the main default.
    private var dictationTarget: ModelRef? {
        if case let .model(ref) = ai.config.usageDefaults.dictation { ref } else { ai.config.defaultModel }
    }

    private func aiFooter(_ slot: DictationSlot, _ resolution: ModelResolution) -> String {
        guard slot.rewritesText else {
            return "This slot never sends what you dictate to a model. Its style still applies."
        }
        switch resolution {
        case .off:
            return "This slot never sends what you dictate to a model. Its style still applies."
        case let .ready(_, provider, _):
            return provider.kind.isOnDevice
                ? "What you dictate with this slot is rewritten on this iPhone."
                : "What you dictate with this slot is sent to \(provider.label) before it’s inserted. If the rewrite fails, you get the text without it and see why."
        case .unavailable:
            return "If the rewrite can’t run, you get the text without it and see why. YapStack never tries another provider."
        }
    }
}

/// Saves on Return or on leaving the field; a blank name goes back to the saved one.
private struct SlotNameField: View {
    @Environment(AISettings.self) private var ai
    let id: String
    let saved: String
    @State private var name = ""
    @FocusState private var focused: Bool

    var body: some View {
        TextField("Name", text: $name)
            .foregroundStyle(.ink)
            .focused($focused)
            .submitLabel(.done)
            .accessibilityLabel("Name")
            .onAppear { name = saved }
            .onSubmit(commit)
            .onChange(of: focused) { _, isFocused in if !isFocused { commit() } }
            .onDisappear(perform: commit)
    }

    private func commit() {
        ai.setSlotName(id, name)
        name = ai.slot(id)?.name ?? saved
    }
}

private struct InstructionsEditor: View {
    @Binding var text: String

    var body: some View {
        TextField("Instructions for the AI rewrite", text: $text, axis: .vertical)
            .lineLimit(3...6)
            .font(.subheadline)
            .foregroundStyle(.ink)
            .accessibilityLabel("Instructions")
    }
}

/// Runs the slot's rewrite on typed text. A failure keeps the text and says why, with Retry AI.
private struct TryRewriteSection: View {
    @Environment(AISettings.self) private var ai
    let slotID: String
    @State private var sample = "um so the thing that keeps jobs from running twice, we need that on the import worker, actually no the export worker"
    @State private var outcome: RewriteOutcome?
    @State private var isRunning = false

    var body: some View {
        Section {
            TextField("Text to rewrite", text: $sample, axis: .vertical)
                .lineLimit(2...6)
                .font(.subheadline)
                .foregroundStyle(.ink)

            switch outcome {
            case let .rewritten(text, provider, model):
                VStack(alignment: .leading, spacing: 6) {
                    Text(text)
                        .foregroundStyle(.ink)
                        .textSelection(.enabled)
                    LocalityNote(
                        text: "\(displayName(model)) · \(provider.locality)",
                        symbol: provider.kind.isOnDevice ? "iphone" : "arrow.up.right"
                    )
                }
            case let .failed(failure):
                VStack(alignment: .leading, spacing: 6) {
                    Text(sample)
                        .foregroundStyle(.ink)
                    LocalityNote(
                        text: "AI rewrite failed. \(failure.message)", symbol: "exclamationmark.circle.fill", isFailure: true
                    )
                }
            case .skipped:
                LocalityNote(text: "Nothing was sent: this slot has no instructions.", symbol: "info.circle")
            case nil:
                EmptyView()
            }

            Button {
                run()
            } label: {
                HStack {
                    Text(buttonTitle)
                    Spacer()
                    if isRunning { ProgressView() }
                }
            }
            .disabled(isRunning || sample.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        } header: {
            Text("Try it")
        } footer: {
            Text("Rewrites the text as typed here, without the style. Dictations in the keyboard get the style first, then this rewrite.")
        }
        #if DEBUG
        .task {
            if let seeded = UserDefaults.standard.string(forKey: "rewriteFailure") {
                outcome = .failed(RewriteFailure(message: seeded, provider: nil))
            }
        }
        #endif
    }

    private var buttonTitle: String {
        if isRunning { return "Rewriting…" }
        if case .failed = outcome { return "Retry AI" }
        return "Rewrite"
    }

    private func run() {
        isRunning = true
        Task {
            outcome = await ai.rewrite(sample, slotID: slotID)
            isRunning = false
        }
    }
}
