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
        guard !slot.prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        if case let .ready(_, provider, _) = ModelResolver.resolve(config, .dictation(slot.model)) { return provider }
        return nil
    }

    /// The slot's AI rewrite of already-polished text, on the one model the slot resolves to.
    public func rewrite(_ polished: String, raw: String, slot: DictationSlot, config: AIConfig) async -> DictatedText {
        let ai: AIStep = switch await rewriter.rewrite(polished, instructions: slot.prompt, choice: slot.model, config: config) {
        case .skipped: .off
        case let .rewritten(text, provider, model): .rewritten(text, provider: provider, model: model)
        case let .failed(failure): .failed(failure)
        }
        return DictatedText(slotID: slot.id, slotName: slot.name, raw: raw, polished: polished, ai: ai)
    }

    /// Polish, then the rewrite. Nil when only hesitations were heard.
    public func run(_ raw: String, slot: DictationSlot, words: [PersonalWord], config: AIConfig) async -> DictatedText? {
        guard let polished = polish(raw, slot: slot, words: words) else { return nil }
        return await rewrite(polished, raw: raw, slot: slot, config: config)
    }
}
