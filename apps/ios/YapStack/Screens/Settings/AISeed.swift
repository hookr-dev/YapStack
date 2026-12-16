#if DEBUG
import SwiftUI
import YapCore

/// `-seedAI YES` fills the AI settings with providers in each state, for screenshots. Nothing
/// is written to disk or the Keychain. `-seedModels stale|fresh|newest|one|none` gives the picker
/// one OpenAI account with an old list, a current one, no recommended models or no text models, or an Ollama server with
/// one model. `-seedAddress <url>` is where that provider's checks go.
@MainActor
enum AISeed {
    static func apply(to ai: AISettings) {
        if let name = UserDefaults.standard.string(forKey: "seedModels"), let config = models(name) {
            var slots = DictationSlot.defaults
            slots[1].model = config.defaultModel.map(SlotModelChoice.model) ?? .inherit
            ai.seed(config, slots: slots)
            return
        }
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

private extension AISeed {
    static func models(_ name: String) -> AIConfig? {
        let address = UserDefaults.standard.string(forKey: "seedAddress") ?? "http://127.0.0.1:9/v1"
        let ref = { (model: String) in ModelRef(kind: .openai, label: "OpenAI", model: model) }
        let openAI = { (models: [String], checked: Date) in
            AIProvider(
                id: "seed-openai", kind: .openai, label: "OpenAI", baseURL: address,
                availableModels: models, checkedAt: checked
            )
        }
        switch name {
        case "stale":
            return AIConfig(
                providers: [openAI([
                    "chat-latest", "gpt-live-1", "gpt-6-astra", "gpt-5.6-luna", "gpt-5.6-terra", "gpt-5.6-sol",
                    "gpt-5.5", "gpt-5.4", "gpt-5.4-mini", "gpt-5.2", "gpt-4.1", "gpt-4o", "whisper-1",
                ], Date().addingTimeInterval(-89 * 86_400))],
                defaultModel: ref("gpt-5.4-mini")
            )
        case "fresh":
            return AIConfig(
                providers: [openAI([
                    "gpt-6.3-astra", "gpt-6.2-astra", "gpt-6.2-sol", "gpt-6.1-sol", "gpt-6.1-terra", "gpt-6-luna",
                    "gpt-6-cyber", "gpt-5.6-luna", "gpt-5.5", "gpt-5.4-mini", "chat-latest", "gpt-live-1.1",
                ], Date())],
                defaultModel: ref("gpt-6-luna"),
                recents: [ref("gpt-6-luna"), ref("gpt-5.4-mini")]
            )
        case "newest":
            return AIConfig(
                providers: [openAI(["gpt-5.5", "gpt-5.4", "gpt-5.4-mini", "gpt-5.2", "gpt-4o", "chat-latest"], Date())],
                defaultModel: ref("gpt-5.5")
            )
        case "one":
            return AIConfig(
                providers: [AIProvider(
                    id: "seed-ollama", kind: .ollama, label: "Ollama", baseURL: address,
                    availableModels: ["llama3.2", "nomic-embed-text"], checkedAt: Date()
                )],
                defaultModel: ModelRef(kind: .ollama, label: "Ollama", model: "llama3.2")
            )
        case "none":
            return AIConfig(providers: [openAI(["whisper-1", "gpt-live-1"], Date())])
        default:
            return nil
        }
    }
}

/// `-openSettings picker-<slot id>` opens a slot's model picker directly.
struct SlotPickerPreview: View {
    @Environment(AISettings.self) private var ai
    let slotID: String

    var body: some View {
        // The seed is applied after launch; the picker checks providers as it appears.
        if !ai.config.providers.isEmpty {
            ModelPickerList(
                title: "AI rewrite",
                modes: .offOrInherit,
                choice: Binding(get: { ai.slot(slotID)?.model ?? .off }, set: { ai.setSlotModel(slotID, $0) }),
                inheritTarget: ai.config.defaultModel
            )
        }
    }
}
#endif
