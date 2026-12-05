import Foundation
import Testing
@testable import YapCore

/// The desktop resolver's own vectors (`apps/desktop/src/lib/model-resolver-vectors.json`),
/// copied to `Fixtures/model-resolver-vectors.json`. Every case must give the desktop's answer.
struct ModelResolverTests {
    struct Vectors: Decodable {
        struct Config: Decodable {
            struct Usage: Decodable { let actions: String; let dictation: String; let insights: String }
            let defaultModel: String?
            let usageDefaults: Usage
        }

        struct Case: Decodable {
            struct Request: Decodable {
                let usage: String
                let override: String?
                let choice: String?
            }

            struct Expected: Decodable {
                let status: String
                let source: String?
                let providerId: String?
                let model: String?
                let reason: String?
                let message: String?
            }

            let name: String
            let config: String
            let request: Request
            let expected: Expected
        }

        let providers: [AIProvider]
        let refs: [String: ModelRef]
        let configs: [String: Config]
        let cases: [Case]

        static let shared: Vectors = {
            let url = URL(filePath: #filePath)
                .deletingLastPathComponent()
                .deletingLastPathComponent()
                .deletingLastPathComponent()
                .appending(path: "Fixtures/model-resolver-vectors.json")
            return try! JSONDecoder().decode(Vectors.self, from: Data(contentsOf: url))
        }()

        func choice(_ name: String) -> ModelChoice {
            name == "inherit" ? .inherit : .model(refs[name]!)
        }

        func slotChoice(_ name: String) -> SlotModelChoice {
            switch name {
            case "off": .off
            case "inherit": .inherit
            default: .model(refs[name]!)
            }
        }

        func config(_ name: String) -> AIConfig {
            let config = configs[name]!
            return AIConfig(
                providers: providers,
                defaultModel: config.defaultModel.map { refs[$0]! },
                usageDefaults: UsageDefaults(
                    actions: choice(config.usageDefaults.actions),
                    dictation: choice(config.usageDefaults.dictation),
                    insights: choice(config.usageDefaults.insights)
                )
            )
        }

        func request(_ request: Case.Request) -> ModelRequest {
            switch request.usage {
            case "chat": .chat(override: request.override.map { refs[$0]! })
            case "actions": .actions(override: request.override.map { refs[$0]! })
            case "dictation": .dictation(slotChoice(request.choice!))
            case "insights": .insights(choice(request.choice!))
            default: fatalError("Unknown usage \(request.usage)")
            }
        }
    }

    @Test func theVectorsCoverEveryUsageAndOutcome() {
        let cases = Vectors.shared.cases
        #expect(cases.count >= 30)
        #expect(Set(cases.map(\.request.usage)) == ["chat", "actions", "dictation", "insights"])
        #expect(Set(cases.map(\.expected.status)) == ["ready", "unavailable", "off"])
    }

    @Test(arguments: Vectors.shared.cases.map(\.name))
    func matchesTheDesktop(_ name: String) {
        let vectors = Vectors.shared
        let vector = vectors.cases.first { $0.name == name }!
        let expected = vector.expected
        // The desktop's messages say "this computer"; the iPhone passes its own device name.
        let resolution = ModelResolver.resolve(vectors.config(vector.config), vectors.request(vector.request), device: "computer")

        switch resolution {
        case .off:
            #expect(expected.status == "off")
        case let .ready(source, provider, model):
            #expect(expected.status == "ready")
            #expect(source.rawValue == expected.source)
            #expect(provider.id == expected.providerId)
            #expect(model == expected.model)
        case let .unavailable(unavailable):
            #expect(expected.status == "unavailable")
            #expect(unavailable.source?.rawValue == expected.source)
            #expect(unavailable.reason.rawValue == expected.reason)
            #expect(unavailable.message == expected.message)
        }
    }

    @Test func messagesNameThisIPhone() {
        let ref = ModelRef(kind: .openai, label: "OpenAI (personal)", model: "gpt-gone")
        #expect(ModelResolver.unavailableMessage(ref) ==
            "gpt-gone is unavailable: no OpenAI provider named \"OpenAI (personal)\" is set up on this iPhone. Open Settings → AI to pick a model.")
    }

    @Test func aKindThisBuildDoesntKnowIsUnavailableByItsName() {
        let ref = ModelRef(kind: AIProviderKind(rawValue: "mistral"), label: "Mistral", model: "mistral-large")
        let config = AIConfig(
            providers: [AIProvider(kind: ref.kind, label: "Mistral", baseURL: "https://api.mistral.ai/v1")],
            defaultModel: ref
        )

        #expect(ModelResolver.resolve(config, .chat(override: nil)) == .unavailable(.init(
            source: .mainDefault, reason: .noProvider, ref: ref,
            message: "mistral-large is unavailable: no mistral provider named \"Mistral\" is set up on this iPhone. Open Settings → AI to pick a model."
        )))
        #expect(!AIProviderKind.allCases.contains(ref.kind))
    }

    @Test func choicesEncodeAsTheDesktopStoresThem() throws {
        let ref = ModelRef(kind: .openai, label: "OpenAI", model: "gpt-5.4-mini")
        let encoded = try JSONEncoder().encode([SlotModelChoice.off, .inherit, .model(ref)])
        let decoded = try JSONSerialization.jsonObject(with: encoded) as! [Any]
        #expect(decoded[0] as? String == "off")
        #expect(decoded[1] as? String == "inherit")
        #expect((decoded[2] as? [String: String]) == ["kind": "openai", "label": "OpenAI", "model": "gpt-5.4-mini"])
        #expect(try JSONDecoder().decode([SlotModelChoice].self, from: encoded) == [.off, .inherit, .model(ref)])
    }

    @Test func providerRecordsUseTheDesktopsFieldNamesAndHoldNoKey() throws {
        let provider = AIProvider(id: "p1", kind: .ollama, label: "Ollama", baseURL: "http://mac.local:11434/v1")
        let object = try JSONSerialization.jsonObject(with: JSONEncoder().encode(provider)) as! [String: Any]
        #expect(object["baseUrl"] as? String == "http://mac.local:11434/v1")
        #expect(object["apiKey"] == nil)
    }

    @Test func labelsStayUniquePerKind() {
        let providers = [
            AIProvider(kind: .openai, label: "OpenAI", baseURL: ""),
            AIProvider(kind: .openai, label: "OpenAI (2)", baseURL: ""),
            AIProvider(kind: .openrouter, label: "OpenRouter", baseURL: ""),
        ]
        #expect(providers.uniqueLabel(kind: .openai, desired: "OpenAI") == "OpenAI (3)")
        #expect(providers.uniqueLabel(kind: .ollama, desired: "OpenAI") == "OpenAI")
    }
}

struct ProviderAddressTests {
    @Test func aLocalServerTakesTheComputersAddress() {
        #expect(AIProviderKind.ollama.baseURL(fromAddress: " 192.168.1.20 ") == "http://192.168.1.20:11434/v1")
        #expect(AIProviderKind.lmstudio.baseURL(fromAddress: "studio.local") == "http://studio.local:1234/v1")
        #expect(AIProviderKind.llamacpp.baseURL(fromAddress: "10.0.0.2:9000") == "http://10.0.0.2:9000/v1")
        #expect(AIProviderKind.ollama.baseURL(fromAddress: "https://ollama.example.com/v1") == "https://ollama.example.com/v1")
    }

    @Test func otherKindsUseTheAddressAsTyped() {
        #expect(AIProviderKind.custom.baseURL(fromAddress: "https://llm.example.com/v1") == "https://llm.example.com/v1")
        #expect(AIProviderKind.openai.baseURL(fromAddress: "") == "")
    }
}
