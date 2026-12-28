import Foundation
import Observation
import os
import Security

/// The AI settings and the dictation slots on this iPhone, and every change to them. Only the
/// app writes them. Both files sit in the App Group so the keyboard can read them, and keys sit
/// in the Keychain under the App Group's access group (`ProviderKeychain`).
@Observable @MainActor
public final class AISettings {
    public private(set) var config: AIConfig
    public private(set) var slots: [DictationSlot]
    /// The ids of the providers being checked now, whoever asked.
    public private(set) var checking: Set<String> = []
    @ObservationIgnored private var checks: [String: Task<Void, Never>] = [:]

    /// Nil when there is no file, or when the file couldn't be read: then changes stay in memory
    /// and never overwrite what's there.
    @ObservationIgnored private var configFile: SharedFile<AIConfig>?
    @ObservationIgnored private var slotsFile: SharedFile<[DictationSlot]>?
    @ObservationIgnored public let keys: any ProviderKeyStore
    @ObservationIgnored private let client: OpenAICompatibleClient
    @ObservationIgnored private let rewriter: TextRewriter
    @ObservationIgnored private let onDeviceReason: @Sendable () -> String?

    /// Nil files keep everything in memory, for tests and screenshots.
    public init(
        configFile: SharedFile<AIConfig>?,
        slotsFile: SharedFile<[DictationSlot]>?,
        keys: any ProviderKeyStore,
        client: OpenAICompatibleClient = OpenAICompatibleClient(),
        rewriter: TextRewriter? = nil,
        onDeviceReason: @escaping @Sendable () -> String? = { OnDeviceModel.unavailableReason() }
    ) {
        (config, self.configFile) = Self.open(configFile, orElse: .empty)
        (slots, self.slotsFile) = Self.open(slotsFile, orElse: DictationSlot.defaults)
        self.keys = keys
        self.client = client
        self.rewriter = rewriter ?? TextRewriter(keys: keys, client: client)
        self.onDeviceReason = onDeviceReason
        let upgraded = DictationSlot.replacingRetiredPrompts(slots)
        if upgraded != slots {
            slots = upgraded
            saveSlots()
        }
    }

    /// The file's value and the file to save to. An unreadable file gives the defaults and no
    /// file to save to, so it is never replaced by them.
    private static func open<Value>(_ file: SharedFile<Value>?, orElse defaults: Value) -> (Value, SharedFile<Value>?) {
        switch file?.load() {
        case nil, .absent: return (defaults, file)
        case let .value(value): return (value, file)
        case let .unreadable(error):
            Logger(subsystem: "dev.yapstack.app", category: "ai-settings").error(
                "Not saving over unreadable \(file!.url.lastPathComponent, privacy: .public): \(String(describing: error), privacy: .public)"
            )
            return (defaults, nil)
        }
    }

    /// The files in the App Group container, or nil when the container isn't available.
    nonisolated public static func sharedFiles() -> (config: SharedFile<AIConfig>, slots: SharedFile<[DictationSlot]>)? {
        guard let container = AppGroup.containerURL() else { return nil }
        let folder = container.appending(path: "Settings", directoryHint: .isDirectory)
        return (
            SharedFile(url: folder.appending(path: "ai-config.json")),
            SharedFile(url: folder.appending(path: "dictation-slots.json"))
        )
    }

    // MARK: Providers

    public enum ConnectFailure: Error, Equatable, Sendable {
        case labelTaken(String)
        case modelList(ModelListError)
        case onDeviceUnavailable(String)
        case keychain(KeychainError)
    }

    /// Lists the provider's models and, only if that works, saves it turned on with its key.
    /// On failure nothing is saved. `label` defaults to the kind's name, made unique.
    public func connect(
        kind: AIProviderKind,
        label: String? = nil,
        baseURL: String,
        key: String?
    ) async throws(ConnectFailure) -> AIProvider {
        let desired = label?.trimmingCharacters(in: .whitespacesAndNewlines)
        let finalLabel: String
        if let desired, !desired.isEmpty {
            guard !config.providers.contains(where: { $0.kind == kind && $0.label == desired }) else {
                throw .labelTaken(desired)
            }
            finalLabel = desired
        } else {
            finalLabel = config.providers.uniqueLabel(kind: kind, desired: kind.name)
        }

        let models: [String]
        let address = kind.isOnDevice ? "" : baseURL.trimmingCharacters(in: .whitespacesAndNewlines)
        if kind.isOnDevice {
            if let reason = onDeviceReason() { throw .onDeviceUnavailable(reason) }
            models = [OnDeviceModel.modelID]
        } else {
            do throws(ModelListError) {
                models = try await client.listModels(kind: kind, baseURL: address, key: key)
            } catch {
                throw .modelList(error)
            }
        }

        let provider = AIProvider(
            kind: kind, label: finalLabel, baseURL: address, availableModels: models, checkedAt: Date()
        )
        if let key = key?.trimmingCharacters(in: .whitespacesAndNewlines), !key.isEmpty {
            do throws(KeychainError) {
                try keys.setKey(key, for: provider.id)
            } catch {
                throw .keychain(error)
            }
        }
        config.providers.append(provider)
        saveConfig()
        return provider
    }

    /// How old a model list gets before opening a picker checks it again.
    static let listMaxAge: TimeInterval = 24 * 60 * 60
    /// How long after a failed check opening a picker tries again.
    static let retryAfterFailure: TimeInterval = 60 * 60

    /// Checks every provider that's on and was last checked too long ago, or never, each at its
    /// own address.
    public func refreshDue(now: Date = Date()) {
        for provider in config.providers where provider.enabled {
            let maxAge = provider.checkFailure == nil ? Self.listMaxAge : Self.retryAfterFailure
            if let checked = provider.checkedAt, now.timeIntervalSince(checked) <= maxAge { continue }
            _ = check(provider.id)
        }
    }

    /// Lists the provider's models again. A failure keeps the last-known catalogue and goes on
    /// the status line. Asking again while a check runs waits for that one.
    public func refresh(_ id: String) async {
        await check(id).value
    }

    private func check(_ id: String) -> Task<Void, Never> {
        if let running = checks[id] { return running }
        checking.insert(id)
        let task = Task {
            await runCheck(id)
            checks[id] = nil
            checking.remove(id)
        }
        checks[id] = task
        return task
    }

    private func runCheck(_ id: String) async {
        guard let provider = config.provider(id: id) else { return }
        var failure: String?
        var models = provider.availableModels
        if provider.kind.isOnDevice {
            failure = onDeviceReason()
            if failure == nil { models = [OnDeviceModel.modelID] }
        } else {
            // A key the Keychain won't give back is its own failure, never a rejected key.
            do throws(KeychainError) {
                let key = try keys.key(for: id)
                do throws(ModelListError) {
                    models = try await client.listModels(kind: provider.kind, baseURL: provider.baseURL, key: key)
                } catch {
                    failure = error.summary(kind: provider.kind, baseURL: provider.baseURL)
                }
            } catch {
                Logger(subsystem: "dev.yapstack.app", category: "ai-settings").error(
                    "Keychain read failed: \(error.status, privacy: .public)"
                )
                failure = error.status == errSecInteractionNotAllowed
                    ? "Couldn't read \(provider.label)'s key. Unlock your iPhone and try again."
                    : "Couldn't read \(provider.label)'s key from the Keychain. Try again."
            }
        }
        update(id) {
            $0.availableModels = models
            $0.checkedAt = Date()
            $0.checkFailure = failure
        }
    }

    public func setEnabled(_ id: String, _ enabled: Bool) {
        update(id) { $0.enabled = enabled }
    }

    /// Renames a provider. This is the one action that rewrites stored choices: every choice on
    /// this iPhone that names the old label moves with it. False when the label is taken.
    @discardableResult
    public func rename(_ id: String, to newLabel: String) -> Bool {
        let label = newLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let provider = config.provider(id: id), !label.isEmpty else { return false }
        guard label != provider.label else { return true }
        guard !config.providers.contains(where: { $0.kind == provider.kind && $0.label == label && $0.id != id })
        else { return false }

        func move(_ ref: ModelRef) -> ModelRef {
            ref.names(provider) ? ModelRef(kind: ref.kind, label: label, model: ref.model) : ref
        }
        func move(_ choice: ModelChoice) -> ModelChoice {
            if case let .model(ref) = choice { .model(move(ref)) } else { choice }
        }
        config.defaultModel = config.defaultModel.map(move)
        for usage in ModelUsage.allCases {
            config.usageDefaults[usage] = move(config.usageDefaults[usage])
        }
        config.favorites = config.favorites?.map(move)
        config.recents = config.recents?.map(move)
        for index in slots.indices {
            if case let .model(ref) = slots[index].model { slots[index].model = .model(move(ref)) }
        }
        update(id) { $0.label = label }
        saveSlots()
        return true
    }

    /// Removes a provider and its key. Stored choices that name it are kept and read Unavailable;
    /// nothing is re-pointed to another provider. When the Keychain won't delete the key, the
    /// provider stays, so no key is left behind without one.
    public func remove(_ id: String) throws(KeychainError) {
        try keys.removeKey(for: id)
        config.providers.removeAll { $0.id == id }
        saveConfig()
    }

    /// Every place on this iPhone that a provider's choices are used, for the Remove dialog.
    public func uses(of provider: AIProvider) -> [String] {
        var names: [String] = []
        if config.defaultModel?.names(provider) == true { names.append("Default model") }
        if case let .model(ref) = config.usageDefaults.dictation, ref.names(provider) {
            names.append("Dictation AI rewrite")
        }
        for slot in slots {
            if slot.model.ref?.names(provider) == true { names.append("Slot “\(slot.name)”") }
        }
        return names
    }

    // MARK: Models

    public func setDefaultModel(_ ref: ModelRef?) {
        config.defaultModel = ref
        saveConfig()
    }

    public func setUsageDefault(_ usage: ModelUsage, _ choice: ModelChoice) {
        config.usageDefaults[usage] = choice
        saveConfig()
    }

    /// The shipped slots with instructions whose AI is still off: what "Use it" offers.
    public var slotsOfferedForDictation: [DictationSlot] {
        slots.filter { DictationSlot.shippedAISlotIDs.contains($0.id) && $0.model == .off }
    }

    /// The default model the Use it step starts on: the stored one, or for a first provider the
    /// newest of its default family, else the first model offered up front.
    public func startingDefault(for provider: AIProvider) -> ModelRef? {
        config.defaultModel ?? ModelCatalogue.catalogue(for: provider).defaultModel.map {
            ModelRef(kind: provider.kind, label: provider.label, model: $0)
        }
    }

    /// The "Use it" step. Ticking the dictation box is the consent to send dictated text: only
    /// then do the offered slots follow the dictation default.
    public func useIt(defaultModel: ModelRef?, forDictation: Bool) {
        if let defaultModel { config.defaultModel = defaultModel }
        saveConfig()
        guard forDictation else { return }
        let offered = Set(slotsOfferedForDictation.map(\.id))
        for index in slots.indices where offered.contains(slots[index].id) {
            slots[index].model = .inherit
        }
        saveSlots()
    }

    // MARK: Favorites

    public func isFavorite(_ ref: ModelRef) -> Bool {
        config.favorites?.contains(ref) ?? false
    }

    /// Stars a model, or unstars it. Favorites never change what a feature runs.
    public func toggleFavorite(_ ref: ModelRef) {
        var favorites = config.favorites ?? []
        if let index = favorites.firstIndex(of: ref) {
            favorites.remove(at: index)
        } else {
            favorites.append(ref)
        }
        config.favorites = favorites
        saveConfig()
    }

    // MARK: Recent models

    private static let maxRecents = 12

    /// Remembers a pick, and the model it replaced, for the picker's Recent models.
    public func recordRecent(_ picked: ModelRef, replacing replaced: ModelRef?) {
        var front = [picked]
        if let replaced, replaced != picked { front.append(replaced) }
        let rest = (config.recents ?? []).filter { !front.contains($0) }
        config.recents = Array((front + rest).prefix(Self.maxRecents))
        saveConfig()
    }

    // MARK: Slots

    public func slot(_ id: String) -> DictationSlot? {
        slots.first { $0.id == id }
    }

    /// Renames a slot. Blank names are refused.
    public func setSlotName(_ id: String, _ name: String) {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return }
        updateSlot(id) { $0.name = name }
    }

    public func setSlotStyle(_ id: String, _ style: DictationStyle) {
        updateSlot(id) { $0.style = style }
    }

    /// Turns a slot on or off. The last slot that's on stays on, so the keyboard always has one.
    public func setSlotEnabled(_ id: String, _ enabled: Bool) {
        guard enabled || slots.contains(where: { $0.enabled && $0.id != id }) else { return }
        updateSlot(id) { $0.enabled = enabled }
    }

    private func updateSlot(_ id: String, _ change: (inout DictationSlot) -> Void) {
        guard let index = slots.firstIndex(where: { $0.id == id }) else { return }
        change(&slots[index])
        saveSlots()
    }

    public func setSlotModel(_ id: String, _ choice: SlotModelChoice) {
        guard let index = slots.firstIndex(where: { $0.id == id }) else { return }
        slots[index].model = choice
        saveSlots()
    }

    public func setSlotPrompt(_ id: String, _ prompt: String) {
        guard let index = slots.firstIndex(where: { $0.id == id }) else { return }
        slots[index].prompt = prompt
        saveSlots()
    }

    public func resolve(_ request: ModelRequest) -> ModelResolution {
        ModelResolver.resolve(config, request)
    }

    /// Rewrites text with a slot's instructions and model. On failure the caller keeps the text.
    public func rewrite(_ text: String, slotID: String) async -> RewriteOutcome {
        guard let slot = slot(slotID) else { return .skipped }
        return await rewriter.rewrite(text, with: slot, config: config)
    }

    // MARK: Saving

    private func update(_ id: String, _ change: (inout AIProvider) -> Void) {
        guard let index = config.providers.firstIndex(where: { $0.id == id }) else { return }
        change(&config.providers[index])
        saveConfig()
    }

    private func saveConfig() {
        try? configFile?.write(config)
    }

    private func saveSlots() {
        try? slotsFile?.write(slots)
    }

    #if DEBUG
    /// Replaces everything, for screenshots. From then on changes stay in memory.
    public func seed(_ config: AIConfig, slots: [DictationSlot]? = nil) {
        configFile = nil
        slotsFile = nil
        self.config = config
        if let slots { self.slots = slots }
    }
    #endif
}
