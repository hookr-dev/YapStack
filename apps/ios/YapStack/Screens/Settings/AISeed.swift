#if DEBUG
import SwiftUI
import YapCore

/// `-seedAI YES` fills the AI settings with providers in each state, for screenshots. Nothing
/// is written to disk or the Keychain.
@MainActor
enum AISeed {
    static func apply(to ai: AISettings) {
        let openAI = AIProvider(
            id: "seed-openai", kind: .openai, label: "OpenAI", baseURL: AIProviderKind.openai.defaultBaseURL,
            availableModels: ["gpt-5.4-mini", "gpt-5.4", "gpt-5.4-nano"], checkedAt: Date().addingTimeInterval(-120)
        )
        let ollama = AIProvider(
            id: "seed-ollama", kind: .ollama, label: "Ollama", baseURL: "http://192.168.1.20:11434/v1",
            availableModels: ["llama3.2", "qwen3:8b"], checkedAt: Date().addingTimeInterval(-600),
            checkFailure: "Can't reach 192.168.1.20:11434. Is Ollama running, and is this iPhone on the same Wi-Fi?"
        )
        let router = AIProvider(
            id: "seed-openrouter", kind: .openrouter, label: "OpenRouter", baseURL: AIProviderKind.openrouter.defaultBaseURL,
            enabled: false, availableModels: ["anthropic/claude-haiku-4.5"], checkedAt: Date().addingTimeInterval(-86_400)
        )
        var slots = DictationSlot.defaults
        slots[1].model = .inherit
        slots[2].model = .model(ModelRef(kind: .openrouter, label: "OpenRouter", model: "anthropic/claude-haiku-4.5"))
        ai.seed(
            AIConfig(
                providers: [openAI, ollama, router],
                defaultModel: ModelRef(kind: .openai, label: "OpenAI", model: "gpt-5.4-mini")
            ),
            slots: slots
        )
    }
}

/// `-openSettings picker-<slot id>` opens a slot's model picker directly.
struct SlotPickerPreview: View {
    @Environment(AISettings.self) private var ai
    let slotID: String

    var body: some View {
        ModelPickerList(
            title: "AI rewrite",
            modes: .offOrInherit,
            choice: Binding(get: { ai.slot(slotID)?.model ?? .off }, set: { ai.setSlotModel(slotID, $0) }),
            inheritTarget: ai.config.defaultModel
        )
    }
}
#endif
