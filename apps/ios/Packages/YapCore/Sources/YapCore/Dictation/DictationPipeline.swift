import Foundation

/// The on-device rules: `crates/yapstack-polish` through the FFI in the apps, a stub in tests.
public protocol TextPolisher: Sendable {
    func polish(_ text: String, style: DictationStyle, words: [PersonalWord]) -> String
    /// Only hesitations, which the desktop drops instead of inserting.
    func isNonActionable(_ text: String) -> Bool
}

/// What a dictation becomes under a slot: the recognizer's words, the slot's style and personal
/// words applied, then the slot's AI rewrite if it has one.
public struct DictatedText: Equatable, Sendable {
    public let slotID: String
    public let slotName: String
    public let raw: String
    public let polished: String
    public let ai: AIStep

    public init(slotID: String, slotName: String, raw: String, polished: String, ai: AIStep) {
        self.slotID = slotID
        self.slotName = slotName
        self.raw = raw
        self.polished = polished
        self.ai = ai
    }

    /// What gets inserted: the rewrite when there is one, the polished text otherwise.
    public var text: String {
        if case let .rewritten(output, _, _) = ai { output } else { polished }
    }
}

public enum AIStep: Equatable, Sendable {
    /// The slot's AI is off or has no instructions: nothing was sent anywhere.
    case off
    case rewritten(String, provider: AIProvider, model: String)
    /// The rewrite couldn't run or failed. The polished text stands; nothing else was tried.
    case failed(RewriteFailure)
    /// The user tapped Skip while it ran.
    case skipped
    /// A password, code, user name, email or URL field: the text never goes to a model.
    case privateField
}

/// Runs one dictation through a slot. The keyboard's own speech and the warm session's text take
/// this same path, so a slot behaves the same whichever recorded it.
public struct DictationPipeline: Sendable {
    let polisher: any TextPolisher
    let rewriter: TextRewriter

    public init(polisher: any TextPolisher, rewriter: TextRewriter) {
        self.polisher = polisher
        self.rewriter = rewriter
    }

    /// The slot's style and personal words applied. Nil when only hesitations were heard.
    public func polish(_ raw: String, slot: DictationSlot, words: [PersonalWord]) -> String? {
        let polished = polisher.polish(raw, style: slot.style, words: words)
        let trimmed = polished.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !polisher.isNonActionable(trimmed) else { return nil }
        return polished
    }

    /// Where the slot's rewrite would go, or nil when it sends nothing anywhere. The keyboard
    /// names it while the rewrite runs.
    public func rewriteTarget(_ slot: DictationSlot, config: AIConfig) -> AIProvider? {
        guard slot.rewritesText else { return nil }
        if case let .ready(_, provider, _) = ModelResolver.resolve(config, .dictation(slot.model)) { return provider }
        return nil
    }

    /// The slot's AI rewrite of already-polished text, on the one model the slot resolves to.
    /// In a private field nothing is sent.
    public func rewrite(_ polished: String, raw: String, slot: DictationSlot, config: AIConfig, isPrivateField: Bool) async -> DictatedText {
        guard !isPrivateField else {
            return DictatedText(slotID: slot.id, slotName: slot.name, raw: raw, polished: polished, ai: .privateField)
        }
        let ai: AIStep = switch await rewriter.rewrite(polished, with: slot, config: config) {
        case .skipped: .off
        case let .rewritten(text, provider, model): .rewritten(text, provider: provider, model: model)
        case let .failed(failure): .failed(failure)
        }
        return DictatedText(slotID: slot.id, slotName: slot.name, raw: raw, polished: polished, ai: ai)
    }

    /// The rewrite of a dictation, unless it started in a private field: then nothing is sent
    /// and the polished text stands.
    public func rewrite(_ input: RewriteInput) async -> DictatedText {
        await rewrite(
            input.polished, raw: input.raw, slot: input.slot, config: input.config,
            isPrivateField: input.startedInPrivateField
        )
    }

    /// Whether the slot's rewrite would run, so the keyboard shows Rewriting while it does.
    public static func rewrites(_ slot: DictationSlot, isPrivateField: Bool) -> Bool {
        !isPrivateField && slot.rewritesText
    }
}

/// A polished dictation and the slot whose rewrite it runs, or waits for while it sits in the
/// strip after the keyboard closed or the document changed under it.
public struct RewriteInput: Sendable {
    /// The dictation's id in the history, and when it was dictated: a later rewrite updates
    /// the same row and the same Recents entry.
    public let id: UUID
    public let createdAt: Date
    /// How long the captured audio was, or nil when it isn't known.
    public let duration: TimeInterval?
    public let raw: String
    /// The field was private when the dictation started. It stays private wherever it goes in.
    public let startedInPrivateField: Bool
    public let polished: String
    public let slot: DictationSlot
    public let config: AIConfig

    public init(
        id: UUID = UUID(), raw: String, polished: String, slot: DictationSlot, config: AIConfig,
        startedInPrivateField: Bool, duration: TimeInterval?, createdAt: Date = Date()
    ) {
        self.id = id
        self.duration = duration
        self.createdAt = createdAt
        self.raw = raw
        self.startedInPrivateField = startedInPrivateField
        self.polished = polished
        self.slot = slot
        self.config = config
    }

    /// Whether the slot's rewrite runs: the slot rewrites, and neither the field the dictation
    /// started in nor the open field is private.
    public func mayRewrite(fieldNowPrivate: Bool) -> Bool {
        DictationPipeline.rewrites(slot, isPrivateField: startedInPrivateField || fieldNowPrivate)
    }

    /// Whether tapping Insert on the waiting `text` runs the slot's rewrite now: it is this
    /// dictation, and `mayRewrite`.
    public func rewritesOnInsert(of text: String, fieldNowPrivate: Bool) -> Bool {
        text == polished && mayRewrite(fieldNowPrivate: fieldNowPrivate)
    }
}

/// What the keyboard knew of the field when it asked for a dictation, kept beside the pending
/// request in the App Group, so a result collected after the keyboard relaunched still knows.
/// Only the keyboard writes it.
public struct DictationOrigin: Codable, Equatable, Sendable {
    public let requestID: UUID
    public let startedInPrivateField: Bool
    /// Nil in a file written before fingerprints were kept.
    public let document: DocumentFingerprint?
    /// The keyboard is opening the app with this request, so only its URL may start it. A start
    /// signal sent earlier can reach the app first, while iOS still refuses the microphone.
    public let opensApp: Bool?

    public init(requestID: UUID, startedInPrivateField: Bool, document: DocumentFingerprint? = nil, opensApp: Bool? = nil) {
        self.requestID = requestID
        self.startedInPrivateField = startedInPrivateField
        self.document = document
        self.opensApp = opensApp
    }

    /// Whether the result for `requestID` started in a private field. A result whose origin
    /// wasn't recorded counts as private: it never reaches a model or the history.
    public static func startedInPrivateField(_ requestID: UUID, stored: DictationOrigin?) -> Bool {
        guard let stored, stored.requestID == requestID else { return true }
        return stored.startedInPrivateField
    }

    /// Whether the result for `requestID` goes straight into `document`: the text around the
    /// cursor is what it was when the dictation started, as after the screen locks and unlocks.
    /// Otherwise the user may be in another field or app, and the text waits in the strip.
    public static func insertsInPlace(_ requestID: UUID, stored: DictationOrigin?, document: DocumentFingerprint) -> Bool {
        guard let stored, stored.requestID == requestID, let started = stored.document else { return false }
        return started == document
    }
}
