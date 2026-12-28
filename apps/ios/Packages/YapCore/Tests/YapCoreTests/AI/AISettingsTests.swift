import Foundation
import Security
import Testing
@testable import YapCore

@MainActor @Suite(.serialized)
struct AISettingsTests {
    let keys = InMemoryKeyStore()

    func settings(folder: URL? = nil, onDevice: String? = "Not on this Mac") -> AISettings {
        AISettings(
            configFile: folder.map { SharedFile(url: $0.appending(path: "ai-config.json")) },
            slotsFile: folder.map { SharedFile(url: $0.appending(path: "dictation-slots.json")) },
            keys: keys,
            client: OpenAICompatibleClient(session: URLSession(configuration: .ephemeral)),
            onDeviceReason: { onDevice }
        )
    }

    @Test func connectSavesTheProviderOnlyAfterItListsModels() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json(#"{"data":[{"id":"gpt-5.4-mini"}]}"#))
        let ai = settings()

        let provider = try await ai.connect(kind: .openai, baseURL: server.baseURL, key: "sk-live")

        #expect(provider.label == "OpenAI")
        #expect(provider.enabled)
        #expect(provider.availableModels == ["gpt-5.4-mini"])
        #expect(ai.config.providers == [provider])
        #expect(try keys.key(for: provider.id) == "sk-live")
    }

    @Test func aFailedConnectSavesNothing() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json("{}", status: 401))
        let ai = settings()

        await #expect(throws: AISettings.ConnectFailure.modelList(ModelListError(.keyRejected, "HTTP 401"))) {
            try await ai.connect(kind: .openai, baseURL: server.baseURL, key: "sk-bad")
        }
        #expect(ai.config.providers.isEmpty)
    }

    @Test func onDeviceConnectsOnlyWhenTheModelCanRun() async throws {
        await #expect(throws: AISettings.ConnectFailure.onDeviceUnavailable("Not on this Mac")) {
            try await settings().connect(kind: .foundationModels, baseURL: "", key: nil)
        }
        let ai = settings(onDevice: nil)
        let provider = try await ai.connect(kind: .foundationModels, baseURL: "", key: nil)
        #expect(provider.availableModels == [OnDeviceModel.modelID])
        #expect(provider.locality == "On this iPhone")
    }

    @Test func aSecondAccountNeedsItsOwnLabel() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json(#"{"data":[{"id":"m"}]}"#))
        let ai = settings()
        _ = try await ai.connect(kind: .openai, baseURL: server.baseURL, key: "k1")

        await #expect(throws: AISettings.ConnectFailure.labelTaken("OpenAI")) {
            try await ai.connect(kind: .openai, label: "OpenAI", baseURL: server.baseURL, key: "k2")
        }
        let second = try await ai.connect(kind: .openai, baseURL: server.baseURL, key: "k2")
        #expect(second.label == "OpenAI (2)")
        #expect(second.locality == "Sent to OpenAI (2)")
    }

    @Test func aFailedRefreshKeepsTheCatalogueAndSaysWhy() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json(#"{"data":[{"id":"llama3.2"}]}"#))
        let ai = settings()
        let provider = try await ai.connect(kind: .ollama, baseURL: server.baseURL, key: nil)
        server.route("/v1/models", .json("{}", status: 500))

        await ai.refresh(provider.id)

        let refreshed = try #require(ai.config.provider(id: provider.id))
        #expect(refreshed.availableModels == ["llama3.2"])
        #expect(refreshed.checkFailure == "Couldn't list models from 127.0.0.1:\(server.port).")
    }

    @Test func aKeyTheKeychainWontReadIsNotCalledRejected() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json(#"{"data":[{"id":"gpt-5.4-mini"}]}"#))
        let failing = FailingKeyStore(status: errSecInteractionNotAllowed)
        let ai = AISettings(configFile: nil, slotsFile: nil, keys: failing, onDeviceReason: { nil })
        let provider = AIProvider(id: "p", kind: .openai, label: "OpenAI", baseURL: server.baseURL)
        ai.seed(AIConfig(providers: [provider]))

        await ai.refresh("p")

        let checked = try #require(ai.config.provider(id: "p"))
        #expect(checked.checkFailure == "Couldn't read OpenAI's key. Unlock your iPhone and try again.")
        #expect(server.requests.isEmpty)
    }

    @Test func aKeyTheKeychainWontDeleteKeepsTheProvider() throws {
        let ai = AISettings(configFile: nil, slotsFile: nil, keys: FailingKeyStore(status: errSecInteractionNotAllowed))
        ai.seed(AIConfig(providers: [AIProvider(id: "p", kind: .openai, label: "OpenAI", baseURL: "https://api.openai.com/v1")]))

        #expect(throws: KeychainError(status: errSecInteractionNotAllowed)) { try ai.remove("p") }
        #expect(ai.config.provider(id: "p") != nil)
    }

    private func waitForChecks(_ ai: AISettings) async {
        for provider in ai.config.providers where ai.checking.contains(provider.id) { await ai.refresh(provider.id) }
    }

    @Test func openingAPickerChecksOnlyProvidersThatAreOnAndDue() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json(#"{"data":[{"id":"new"}]}"#))
        let ai = settings()
        let now = Date()
        func provider(_ id: String, hoursOld: Double?, enabled: Bool = true) -> AIProvider {
            AIProvider(
                id: id, kind: .custom, label: id, baseURL: server.baseURL, enabled: enabled,
                availableModels: ["old"], checkedAt: hoursOld.map { now.addingTimeInterval(-$0 * 3600) }
            )
        }
        ai.seed(AIConfig(providers: [
            provider("stale", hoursOld: 25), provider("never", hoursOld: nil),
            provider("fresh", hoursOld: 23), provider("off", hoursOld: 99, enabled: false),
        ]))

        ai.refreshDue(now: now)
        #expect(ai.checking == ["stale", "never"])
        await waitForChecks(ai)

        #expect(ai.config.providers.map(\.availableModels) == [["new"], ["new"], ["old"], ["old"]])
        #expect(ai.checking.isEmpty)
        ai.refreshDue()
        #expect(ai.checking.isEmpty)
    }

    @Test func aFailedCheckWaitsAnHourBeforeAPickerTriesAgain() async throws {
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json("{}", status: 500))
        let ai = settings()
        ai.seed(AIConfig(providers: [
            AIProvider(id: "p", kind: .custom, label: "p", baseURL: server.baseURL, availableModels: ["old"]),
        ]))

        ai.refreshDue()
        await waitForChecks(ai)
        #expect(ai.config.providers[0].availableModels == ["old"])
        #expect(ai.config.providers[0].checkFailure != nil)

        ai.refreshDue()
        #expect(ai.checking.isEmpty)
        ai.refreshDue(now: Date().addingTimeInterval(2 * 3600))
        #expect(ai.checking == ["p"])
        await waitForChecks(ai)
    }

    @Test func recentModelsKeepTheReplacedOneAndMoveWithARename() {
        let ai = settings()
        let ref = { (model: String) in ModelRef(kind: .openai, label: "OpenAI", model: model) }
        ai.seed(AIConfig(providers: [AIProvider(id: "p", kind: .openai, label: "OpenAI", baseURL: "https://api.openai.com/v1")]))

        ai.recordRecent(ref("b"), replacing: ref("a"))
        ai.recordRecent(ref("c"), replacing: ref("b"))
        ai.recordRecent(ref("a"), replacing: nil)
        #expect(ai.config.recents == [ref("a"), ref("c"), ref("b")])

        ai.rename("p", to: "Work")
        #expect(ai.config.recents?.map(\.label) == ["Work", "Work", "Work"])
    }

    @Test func connectingAnotherProviderKeepsTheDefaultModel() {
        let ai = settings()
        let first = AIProvider(
            id: "p", kind: .openai, label: "OpenAI", baseURL: "https://api.openai.com/v1", availableModels: ["gpt-6-luna"]
        )
        let second = AIProvider(
            id: "q", kind: .ollama, label: "Ollama", baseURL: "http://localhost:11434/v1", availableModels: ["llama3.2"]
        )
        let luna = ModelRef(kind: .openai, label: "OpenAI", model: "gpt-6-luna")

        ai.seed(AIConfig(providers: [first]))
        #expect(ai.startingDefault(for: first) == luna)
        ai.useIt(defaultModel: ai.startingDefault(for: first), forDictation: false)

        ai.seed(AIConfig(providers: [first, second], defaultModel: ai.config.defaultModel))
        ai.useIt(defaultModel: ai.startingDefault(for: second), forDictation: false)
        #expect(ai.config.defaultModel == luna)
    }

    @Test func useItIsTheConsentForDictation() {
        let ai = settings()
        let ref = ModelRef(kind: .openai, label: "OpenAI", model: "gpt-5.4-mini")
        #expect(ai.slotsOfferedForDictation.map(\.name) == ["Clean & Focus", "Engineer"])

        ai.useIt(defaultModel: ref, forDictation: false)
        #expect(ai.config.defaultModel == ref)
        #expect(ai.slots.allSatisfy { $0.model == .off })

        ai.useIt(defaultModel: ref, forDictation: true)
        #expect(ai.slots.map(\.model) == [.off, .inherit, .inherit])
        #expect(ai.slotsOfferedForDictation.isEmpty)
    }

    @Test func renameMovesThisIPhonesChoicesWithIt() {
        let ai = settings()
        let provider = AIProvider(id: "p", kind: .openai, label: "OpenAI", baseURL: "https://api.openai.com/v1")
        let other = AIProvider(id: "q", kind: .openrouter, label: "OpenAI", baseURL: "https://openrouter.ai/api/v1")
        let ref = ModelRef(kind: .openai, label: "OpenAI", model: "gpt")
        let otherRef = ModelRef(kind: .openrouter, label: "OpenAI", model: "router")
        ai.seed(AIConfig(providers: [provider, other], defaultModel: ref, usageDefaults: UsageDefaults(dictation: .model(otherRef))))
        ai.setSlotModel("2", .model(ref))
        ai.toggleFavorite(ref)
        ai.toggleFavorite(otherRef)

        #expect(ai.rename("p", to: "OpenAI (work)"))

        let moved = ModelRef(kind: .openai, label: "OpenAI (work)", model: "gpt")
        #expect(ai.config.defaultModel == moved)
        #expect(ai.slot("2")?.model == .model(moved))
        #expect(ai.config.usageDefaults.dictation == .model(otherRef), "A reference of another kind stays")
        #expect(ai.config.favorites == [moved, otherRef])
    }

    @Test func favoritesToggleAndNeverChangeAChoice() {
        let ai = settings()
        let provider = AIProvider(id: "p", kind: .openai, label: "OpenAI", baseURL: "https://api.openai.com/v1")
        let ref = ModelRef(kind: .openai, label: "OpenAI", model: "gpt-5.4")
        ai.seed(AIConfig(providers: [provider]))
        ai.toggleFavorite(ref)
        #expect(ai.isFavorite(ref))
        #expect(ai.config.defaultModel == nil)
        ai.toggleFavorite(ref)
        #expect(!ai.isFavorite(ref))
    }

    @Test func configSavedBeforeFavoritesStillDecodes() throws {
        let json = #"{"providers":[{"id":"p","kind":"openai","label":"OpenAI","baseUrl":"https://api.openai.com/v1","enabled":true}],"defaultModel":null,"usageDefaults":{"actions":"inherit","dictation":"inherit","insights":"inherit"}}"#
        let config = try JSONDecoder().decode(AIConfig.self, from: Data(json.utf8))
        #expect(config.favorites == nil)
        #expect(config.providers[0].hiddenModels == nil)
        #expect(config.providers[0].customModels == nil)
    }

    @Test func removeKeepsChoicesUnavailableAndDeletesTheKey() throws {
        let ai = settings()
        let provider = AIProvider(id: "p", kind: .openai, label: "OpenAI", baseURL: "https://api.openai.com/v1")
        let ref = ModelRef(kind: .openai, label: "OpenAI", model: "gpt")
        ai.seed(AIConfig(providers: [provider], defaultModel: ref))
        try keys.setKey("sk", for: "p")
        ai.setSlotModel("3", .inherit)
        #expect(ai.uses(of: provider) == ["Default model"])

        try ai.remove("p")

        #expect(try keys.key(for: "p") == nil)
        #expect(ai.config.defaultModel == ref)
        guard case let .unavailable(unavailable) = ai.resolve(.dictation(.inherit)) else {
            Issue.record("Expected Unavailable"); return
        }
        #expect(unavailable.reason == .noProvider)
    }

    @Test func settingsAndSlotsPersistWithoutKeys() async throws {
        let folder = URL.temporaryDirectory.appending(path: "AISettingsTests-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let server = try StubHTTPServer()
        try await server.start()
        defer { server.stop() }
        server.route("/v1/models", .json(#"{"data":[{"id":"m"}]}"#))

        let ai = settings(folder: folder)
        let provider = try await ai.connect(kind: .openai, baseURL: server.baseURL, key: "sk-secret")
        ai.setSlotPrompt("1", "Fix typos.")
        ai.setSlotModel("1", .inherit)

        let reopened = settings(folder: folder)
        #expect(reopened.config.providers.map(\.id) == [provider.id])
        #expect(reopened.slot("1")?.prompt == "Fix typos.")
        #expect(reopened.slot("1")?.model == .inherit)
        let onDisk = try String(contentsOf: folder.appending(path: "ai-config.json"), encoding: .utf8)
        #expect(!onDisk.contains("sk-secret"))
    }

    static let configWithAnUnknownKind = #"""
    {"providers":[\#
    {"id":"p1","kind":"mistral","label":"Mistral","baseUrl":"https://api.mistral.ai/v1","enabled":true},\#
    {"id":"p2","kind":"openai","label":"OpenAI","baseUrl":"https://api.openai.com/v1","enabled":true}],\#
    "defaultModel":{"kind":"mistral","label":"Mistral","model":"mistral-large"},\#
    "usageDefaults":{"actions":"inherit","dictation":{"kind":"openai","label":"OpenAI","model":"gpt-5.4"},"insights":"inherit"}}
    """#
    static let slotsWithAnUnknownKind = #"""
    [{"id":"1","name":"Dictate","enabled":true,"style":"standard",\#
    "model":{"kind":"mistral","label":"Mistral","model":"mistral-small"},\#
    "prompt":"Tidy it.","outputAction":"paste"}]
    """#

    func folder(config: String?, slots: String?) throws -> URL {
        let folder = URL.temporaryDirectory.appending(path: "AISettingsTests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try config?.write(to: folder.appending(path: "ai-config.json"), atomically: true, encoding: .utf8)
        try slots?.write(to: folder.appending(path: "dictation-slots.json"), atomically: true, encoding: .utf8)
        return folder
    }

    @Test func aFileWithUnknownKindsLoadsEverythingAndKeepsThemOnSave() throws {
        let folder = try folder(config: Self.configWithAnUnknownKind, slots: Self.slotsWithAnUnknownKind)
        defer { try? FileManager.default.removeItem(at: folder) }

        let ai = settings(folder: folder)

        #expect(ai.config.providers.map(\.kind) == [.unknown("mistral"), .openai])
        #expect(ai.config.usageDefaults.dictation == .model(ModelRef(kind: .openai, label: "OpenAI", model: "gpt-5.4")))
        #expect(ai.slots.first?.model.ref?.kind == .unknown("mistral"))
        ai.setEnabled("p2", false)
        ai.setSlotPrompt("1", "Tidy it more.")
        let reopened = settings(folder: folder)
        #expect(reopened.config.providers.map(\.kind) == [.unknown("mistral"), .openai])
        #expect(reopened.config.defaultModel?.kind.rawValue == "mistral")
        #expect(reopened.slots.first?.model.ref?.kind.rawValue == "mistral")
        #expect(reopened.slots.first?.prompt == "Tidy it more.")
    }

    @Test func anUnreadableFileIsNeverSavedOver() throws {
        let corrupt = #"{"providers": [ not json"#
        let folder = try folder(config: corrupt, slots: corrupt)
        defer { try? FileManager.default.removeItem(at: folder) }

        let ai = settings(folder: folder)
        #expect(ai.config == .empty)
        #expect(ai.slots == DictationSlot.defaults)
        ai.setDefaultModel(ModelRef(kind: .openai, label: "OpenAI", model: "gpt-5.4"))
        ai.setSlotPrompt("1", "Changed")

        for name in ["ai-config.json", "dictation-slots.json"] {
            #expect(try String(contentsOf: folder.appending(path: name), encoding: .utf8) == corrupt)
        }
    }

    @Test func missingFilesAreCreatedOnSave() throws {
        let folder = try folder(config: nil, slots: nil)
        defer { try? FileManager.default.removeItem(at: folder) }

        settings(folder: folder).setSlotPrompt("1", "Changed")

        #expect(settings(folder: folder).slots.first?.prompt == "Changed")
    }

    // MARK: Retired built-in prompts

    /// A slots file whose Engineer slot holds `engineerPrompt`, written with a trailing newline
    /// the app's encoder never adds, so a rewrite shows in the bytes.
    func folder(engineerPrompt: String) throws -> URL {
        var slots = DictationSlot.defaults
        slots[2].prompt = engineerPrompt
        let json = String(decoding: try JSONEncoder.shared.encode(slots), as: UTF8.self) + "\n"
        return try folder(config: nil, slots: json)
    }

    func slotsOnDisk(_ folder: URL) throws -> String {
        try String(contentsOf: folder.appending(path: "dictation-slots.json"), encoding: .utf8)
    }

    @Test func aRetiredBuiltInPromptIsUpgradedAndSavedOnce() throws {
        let folder = try folder(engineerPrompt: DictationSlotTests.retiredEngineerPrompt)
        defer { try? FileManager.default.removeItem(at: folder) }

        let ai = settings(folder: folder)

        #expect(ai.slot("3")?.prompt == DictationSlot.engineerPrompt)
        #expect(ai.slots.map(\.prompt) == DictationSlot.defaults.map(\.prompt))
        let saved = try slotsOnDisk(folder)
        #expect(!saved.hasSuffix("\n"), "The upgraded slots are saved")
        #expect(settings(folder: folder).slot("3")?.prompt == DictationSlot.engineerPrompt)
        #expect(try slotsOnDisk(folder) == saved, "A second launch has nothing to upgrade")
    }

    @Test func anEditedPromptIsKeptAndTheFileIsLeftAlone() throws {
        let edited = DictationSlotTests.retiredEngineerPrompt + "\n\n16. Use British spelling."
        let folder = try folder(engineerPrompt: edited)
        defer { try? FileManager.default.removeItem(at: folder) }
        let before = try slotsOnDisk(folder)

        #expect(settings(folder: folder).slot("3")?.prompt == edited)
        #expect(try slotsOnDisk(folder) == before)
    }

    @Test func currentPromptsLeaveTheFileAlone() throws {
        let folder = try folder(engineerPrompt: DictationSlot.engineerPrompt)
        defer { try? FileManager.default.removeItem(at: folder) }
        let before = try slotsOnDisk(folder)

        #expect(settings(folder: folder).slots == DictationSlot.defaults)
        #expect(try slotsOnDisk(folder) == before)
    }
}

struct ProviderKeychainTests {
    @Test func itemsAreThisDeviceOnlyInTheAppGroup() {
        let keychain = ProviderKeychain()
        let item = keychain.addAttributes("provider-1")
        #expect(item[kSecAttrService as String] as? String == "dev.yapstack.ai-provider")
        #expect(item[kSecAttrAccount as String] as? String == "provider-1")
        #expect(item[kSecAttrAccessGroup as String] as? String == AppGroup.identifier)
        #expect(item[kSecAttrAccessible as String] as? String == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
        #expect(item[kSecAttrSynchronizable as String] as? Bool == false)
    }

    @Test func lookupsMatchOnlyOneProvidersItem() {
        let query = ProviderKeychain().baseQuery("provider-1")
        #expect(query[kSecAttrAccount as String] as? String == "provider-1")
        #expect(query[kSecAttrAccessible as String] == nil, "A lookup never filters on accessibility")
    }

    @Test func theInMemoryStoreRoundTrips() throws {
        let store = InMemoryKeyStore()
        try store.setKey("a", for: "p")
        try store.setKey("b", for: "p")
        #expect(try store.key(for: "p") == "b")
        try store.removeKey(for: "p")
        #expect(try store.key(for: "p") == nil)
    }
}

/// A Keychain that refuses every read and delete, as a locked or misconfigured one does.
private struct FailingKeyStore: ProviderKeyStore {
    let status: OSStatus

    func key(for providerID: String) throws(KeychainError) -> String? { throw KeychainError(status: status) }
    func setKey(_ key: String, for providerID: String) throws(KeychainError) { throw KeychainError(status: status) }
    func removeKey(for providerID: String) throws(KeychainError) { throw KeychainError(status: status) }
}
