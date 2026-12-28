import Foundation
import Testing
@testable import YapCore

/// A dictation under a slot: the slot's style and words reach polish, and the AI rewrite either
/// replaces the polished text or leaves it standing with the reason. Provider B never hears
/// about a failure on provider A.
@Suite(.serialized)
struct DictationPipelineTests {
    /// Tags the text with the style and words it was given, so each test sees what reached polish.
    struct TaggingPolisher: TextPolisher {
        func polish(_ text: String, style: DictationStyle, words: [PersonalWord]) -> String {
            let spellings = words.map(\.spelling).joined(separator: ",")
            return text == "um" ? "um" : "\(style.rawValue)[\(spellings)]: \(text)"
        }

        func isNonActionable(_ text: String) -> Bool { text == "um" }
    }

    struct Fixture {
        let a: StubHTTPServer
        let b: StubHTTPServer
        let config: AIConfig
        let pipeline: DictationPipeline

        init(aStatus: Int) async throws {
            a = try StubHTTPServer()
            b = try StubHTTPServer()
            try await a.start()
            try await b.start()
            a.route("/v1/chat/completions", aStatus == 200
                ? .json(#"{"choices":[{"message":{"content":"Rewritten by A."}}]}"#)
                : .json(#"{"error":"nope"}"#, status: aStatus))
            b.route("/v1/chat/completions", .json(#"{"choices":[{"message":{"content":"Rewritten by B."}}]}"#))
            config = AIConfig(
                providers: [
                    AIProvider(id: "a", kind: .custom, label: "Server A", baseURL: a.baseURL),
                    AIProvider(id: "b", kind: .custom, label: "Server B", baseURL: b.baseURL),
                ],
                // B is the main default, so a fall-through would land there.
                defaultModel: ModelRef(kind: .custom, label: "Server B", model: "b-model"),
                usageDefaults: UsageDefaults(dictation: .model(ModelRef(kind: .custom, label: "Server A", model: "a-model")))
            )
            pipeline = DictationPipeline(
                polisher: TaggingPolisher(),
                rewriter: TextRewriter(
                    keys: InMemoryKeyStore(["a": "key-a", "b": "key-b"]),
                    client: OpenAICompatibleClient(session: URLSession(configuration: .ephemeral)),
                    onDevice: { _, _ throws(AIRequestFailure) in throw .other("on-device must not be called") }
                )
            )
        }

        func stop() {
            a.stop()
            b.stop()
        }
    }

    static func slot(_ style: DictationStyle, model: SlotModelChoice, prompt: String = "Clean it.") -> DictationSlot {
        DictationSlot(
            id: "9", name: "Engineer", enabled: true, style: style, model: model,
            prompt: prompt, outputAction: .paste, defaultBinding: nil
        )
    }

    static let words = [PersonalWord(spelling: "Kubernetes", soundsLike: ["cooper netties"])]

    @Test(arguments: DictationStyle.allCases)
    func theSlotsStyleAndWordsReachPolish(style: DictationStyle) async throws {
        let fixture = try await Fixture(aStatus: 200)
        defer { fixture.stop() }

        let result = try #require(await fixture.pipeline.polishAndRewrite(
            "deploy cooper netties", slot: Self.slot(style, model: .off), words: Self.words, config: fixture.config
        ))

        #expect(result.polished == "\(style.rawValue)[Kubernetes]: deploy cooper netties")
        #expect(result.text == result.polished)
        #expect(result.ai == .off)
        #expect(result.raw == "deploy cooper netties")
        #expect(fixture.a.requests.isEmpty && fixture.b.requests.isEmpty)
    }

    @Test func aiOnRewritesThePolishedText() async throws {
        let fixture = try await Fixture(aStatus: 200)
        defer { fixture.stop() }

        let result = try #require(await fixture.pipeline.polishAndRewrite(
            "the text", slot: Self.slot(.standard, model: .inherit), words: [], config: fixture.config
        ))

        #expect(result.text == "Rewritten by A.")
        #expect(result.polished == "standard[]: the text")
        #expect(fixture.a.requests.count == 1)
        #expect(String(decoding: fixture.a.requests[0].body, as: UTF8.self).contains("standard[]: the text"))
        #expect(fixture.b.requests.isEmpty)
    }

    @Test func noInstructionsSendsNothing() async throws {
        let fixture = try await Fixture(aStatus: 200)
        defer { fixture.stop() }
        let slot = Self.slot(.formal, model: .inherit, prompt: " ")

        let result = try #require(await fixture.pipeline.polishAndRewrite("the text", slot: slot, words: [], config: fixture.config))

        #expect(result.ai == .off)
        #expect(result.text == "formal[]: the text")
        #expect(fixture.pipeline.rewriteTarget(slot, config: fixture.config) == nil)
        #expect(fixture.a.requests.isEmpty)
    }

    @Test(arguments: [401, 500, 503])
    func aFailedRewriteKeepsThePolishedTextAndNeverTriesProviderB(status: Int) async throws {
        let fixture = try await Fixture(aStatus: status)
        defer { fixture.stop() }

        let result = try #require(await fixture.pipeline.polishAndRewrite(
            "the text", slot: Self.slot(.casual, model: .inherit), words: [], config: fixture.config
        ))

        guard case let .failed(failure) = result.ai else { Issue.record("Expected a failure, got \(result.ai)"); return }
        #expect(failure.provider?.id == "a")
        #expect(failure.message.hasPrefix("Server A: "))
        #expect(result.text == "casual[]: the text")
        #expect(fixture.a.requests.count == 1)
        #expect(fixture.b.requests.isEmpty)
    }

    @Test func anUnavailableModelKeepsThePolishedTextAndSendsNothing() async throws {
        let fixture = try await Fixture(aStatus: 200)
        defer { fixture.stop() }
        var config = fixture.config
        config.providers[0].enabled = false
        let slot = Self.slot(.standard, model: .inherit)

        let result = try #require(await fixture.pipeline.polishAndRewrite("the text", slot: slot, words: [], config: config))

        guard case let .failed(failure) = result.ai else { Issue.record("Expected a failure"); return }
        #expect(failure.provider == nil)
        #expect(result.text == "standard[]: the text")
        #expect(fixture.pipeline.rewriteTarget(slot, config: config) == nil)
        #expect(fixture.a.requests.isEmpty && fixture.b.requests.isEmpty)
    }

    @Test func rewriteTargetNamesTheResolvedProvider() async throws {
        let fixture = try await Fixture(aStatus: 200)
        defer { fixture.stop() }

        #expect(fixture.pipeline.rewriteTarget(Self.slot(.standard, model: .inherit), config: fixture.config)?.id == "a")
        #expect(fixture.pipeline.rewriteTarget(Self.slot(.standard, model: .off), config: fixture.config) == nil)
    }

    @Test(arguments: PrivateFieldTests.privateFields)
    func aPrivateFieldNeverReachesTheProvider(field: FieldTraits) async throws {
        let fixture = try await Fixture(aStatus: 200)
        defer { fixture.stop() }
        let slot = Self.slot(.standard, model: .inherit)
        let isPrivate = SuggestionPolicy(field).isPrivateField

        let result = try #require(await fixture.pipeline.polishAndRewrite(
            "the text", slot: slot, words: [], config: fixture.config, isPrivateField: isPrivate
        ))

        #expect(result.ai == .privateField)
        #expect(result.text == "standard[]: the text")
        #expect(!DictationPipeline.rewrites(slot, isPrivateField: isPrivate))
        #expect(fixture.a.requests.isEmpty && fixture.b.requests.isEmpty)
    }

    @Test func onlyHesitationsGiveNothingToInsert() async throws {
        let fixture = try await Fixture(aStatus: 200)
        defer { fixture.stop() }

        #expect(await fixture.pipeline.polishAndRewrite("um", slot: Self.slot(.standard, model: .inherit), words: [], config: fixture.config) == nil)
        #expect(fixture.a.requests.isEmpty)
    }
}

struct SlotSelectionTests {
    static func slot(_ id: String, enabled: Bool = true) -> DictationSlot {
        DictationSlot(id: id, name: id, enabled: enabled, style: .standard, model: .off, prompt: "", outputAction: .paste, defaultBinding: nil)
    }

    @Test func theStoredSlotWinsWhileItIsOn() {
        #expect(SlotSelection.current([Self.slot("1"), Self.slot("2")], storedID: "2")?.id == "2")
    }

    @Test func aMissingOrTurnedOffSlotFallsToTheFirstOnSlot() {
        let slots = [Self.slot("1", enabled: false), Self.slot("2"), Self.slot("3", enabled: false)]
        #expect(SlotSelection.current(slots, storedID: "3")?.id == "2")
        #expect(SlotSelection.current(slots, storedID: "gone")?.id == "2")
        #expect(SlotSelection.current(slots, storedID: nil)?.id == "2")
        #expect(SlotSelection.offered(slots).map(\.id) == ["2"])
    }

    @Test func everySlotOffGivesNone() {
        #expect(SlotSelection.current([Self.slot("1", enabled: false)], storedID: "1") == nil)
    }
}

struct PersonalWordTests {
    @Test func soundsLikeParsesAsTheDesktopDoes() {
        #expect(PersonalWord.parseSoundsLike(" cooper  netties, ,Cooper Netties, cube ") == ["cooper netties", "cube"])
        #expect(PersonalWord.parseSoundsLike("") == [])
    }
}

struct PrivateFieldTests {
    static let privateFields: [FieldTraits] = [
        FieldTraits(contentType: .password),
        FieldTraits(contentType: .newPassword),
        FieldTraits(contentType: .oneTimeCode),
        FieldTraits(contentType: .username),
        FieldTraits(contentType: .email),
        FieldTraits(contentType: .url),
        FieldTraits(keyboard: .url),
        FieldTraits(keyboard: .email),
        FieldTraits(isSecureTextEntry: true),
    ]

    @Test(arguments: privateFields)
    func eachPrivateTraitMakesThePrivateField(field: FieldTraits) {
        #expect(SuggestionPolicy(field).isPrivateField)
        #expect(!SuggestionPolicy(field).allowsSuggestions)
    }

    @Test func anOrdinaryFieldIsNotPrivateEvenWithoutAutocorrection() {
        #expect(!SuggestionPolicy(FieldTraits()).isPrivateField)
        #expect(!SuggestionPolicy(FieldTraits(autocorrectionDisabled: true)).isPrivateField)
        #expect(!SuggestionPolicy(FieldTraits(autocorrectionDisabled: true)).allowsSuggestions)
    }
}

/// An AI rewrite inserts only where the dictation started, and only if the user didn't type,
/// move the cursor or switch fields while it ran.
struct InsertionGateTests {
    struct Document: DictationDocument {
        var identifier: UUID? = UUID(uuidString: "00000000-0000-0000-0000-000000000001")
        var contextBefore: String? = "Sure, "
        var contextAfter: String? = nil
    }

    @Test func nothingChangedInserts() {
        let snapshot = DocumentSnapshot(Document(), edits: 3)
        #expect(snapshot.allowsInsert(into: Document(), edits: 3, fieldNowPrivate: false))
    }

    @Test func typingHolds() {
        let snapshot = DocumentSnapshot(Document(), edits: 3)
        #expect(!snapshot.allowsInsert(into: Document(contextBefore: "Sure, I"), edits: 4, fieldNowPrivate: false))
        // A keystroke the user deleted again leaves the text as it was, but still counts.
        #expect(!snapshot.allowsInsert(into: Document(), edits: 5, fieldNowPrivate: false))
    }

    @Test func aCursorMoveHolds() {
        let snapshot = DocumentSnapshot(Document(), edits: 3)
        #expect(!snapshot.allowsInsert(into: Document(contextBefore: "Sure", contextAfter: ", "), edits: 3, fieldNowPrivate: false))
    }

    @Test func aFieldThatTurnedPrivateHolds() {
        let snapshot = DocumentSnapshot(Document(), edits: 3)
        #expect(!snapshot.allowsInsert(into: Document(), edits: 3, fieldNowPrivate: true))
    }

    @Test func anotherFieldHolds() {
        let snapshot = DocumentSnapshot(Document(), edits: 3)
        #expect(!snapshot.isSameField(as: Document(identifier: UUID())))
        #expect(snapshot.isSameField(as: Document()))
        #expect(!snapshot.allowsInsert(into: Document(identifier: UUID()), edits: 3, fieldNowPrivate: false))
    }
}

/// A dictation held in the strip runs its slot's rewrite when Insert is tapped, unless the field
/// is private, the slot doesn't rewrite, or the chip now holds other text.
struct HeldRewriteTests {
    static func held(model: SlotModelChoice = .inherit, prompt: String = "Clean it.", startedPrivate: Bool = false, config: AIConfig = AIConfig()) -> RewriteInput {
        RewriteInput(
            raw: "um hi", polished: "Hi.",
            slot: DictationPipelineTests.slot(.standard, model: model, prompt: prompt), config: config,
            startedInPrivateField: startedPrivate, duration: nil
        )
    }

    @Test func heldTextFromAPrivateFieldNeverReachesTheProviderInANormalField() async throws {
        let fixture = try await DictationPipelineTests.Fixture(aStatus: 200)
        defer { fixture.stop() }
        let held = Self.held(startedPrivate: true, config: fixture.config)

        #expect(!held.rewritesOnInsert(of: "Hi.", fieldNowPrivate: false))
        let result = await fixture.pipeline.rewrite(held)

        #expect(result.ai == .privateField)
        #expect(result.text == "Hi.")
        #expect(fixture.a.requests.isEmpty && fixture.b.requests.isEmpty)
    }

    @Test func heldTextFromANormalFieldRewritesThroughItsSlot() async throws {
        let fixture = try await DictationPipelineTests.Fixture(aStatus: 200)
        defer { fixture.stop() }

        let result = await fixture.pipeline.rewrite(Self.held(config: fixture.config))

        #expect(result.text == "Rewritten by A.")
        #expect(fixture.a.requests.count == 1)
    }

    @Test func theOriginSurvivesARelaunchAndAnUnknownOneIsPrivate() throws {
        let file = SharedFile<DictationOrigin>(url: FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString)/origin.json"))
        let request = UUID()
        try file.write(DictationOrigin(requestID: request, startedInPrivateField: true))

        // A relaunched keyboard has only the file.
        let reread = SharedFile<DictationOrigin>(url: file.url).read()
        #expect(DictationOrigin.startedInPrivateField(request, stored: reread))

        try file.write(DictationOrigin(requestID: request, startedInPrivateField: false))
        #expect(!DictationOrigin.startedInPrivateField(request, stored: file.read()))
        #expect(DictationOrigin.startedInPrivateField(UUID(), stored: file.read()))
        #expect(DictationOrigin.startedInPrivateField(request, stored: nil))
    }

    @Test func insertRunsTheRewrite() {
        #expect(Self.held().rewritesOnInsert(of: "Hi.", fieldNowPrivate: false))
    }

    @Test func aPrivateFieldOrNoAIInsertsThePolishedText() {
        #expect(!Self.held().rewritesOnInsert(of: "Hi.", fieldNowPrivate: true))
        #expect(!Self.held(model: .off).rewritesOnInsert(of: "Hi.", fieldNowPrivate: false))
        #expect(!Self.held(prompt: "").rewritesOnInsert(of: "Hi.", fieldNowPrivate: false))
    }

    @Test func anotherDictationInTheChipIsNotRewritten() {
        #expect(!Self.held().rewritesOnInsert(of: "Something else.", fieldNowPrivate: false))
    }
}

private extension DictationPipeline {
    /// Polish, then the rewrite, as a dictation runs them. Nil when only hesitations were heard.
    func polishAndRewrite(
        _ raw: String, slot: DictationSlot, words: [PersonalWord], config: AIConfig, isPrivateField: Bool = false
    ) async -> DictatedText? {
        guard let polished = polish(raw, slot: slot, words: words) else { return nil }
        return await rewrite(polished, raw: raw, slot: slot, config: config, isPrivateField: isPrivateField)
    }
}
