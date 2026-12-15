import Foundation
import UIKit
import YapCore
import YapKeyboardUI
import YapPolish

/// `crates/yapstack-polish` through the keyboard's `polish` build of the FFI.
struct RustPolisher: TextPolisher {
    func polish(_ text: String, style: DictationStyle, words: [YapCore.PersonalWord]) -> String {
        let lexicon = Lexicon(words: words.map { YapPolish.PersonalWord(spelling: $0.spelling, soundsLike: $0.soundsLike) })
        return polishText(input: text, style: Style(style), lexicon: lexicon)
    }

    func isNonActionable(_ text: String) -> Bool {
        YapPolish.isNonActionable(text: text)
    }
}

private extension Style {
    init(_ style: DictationStyle) {
        self = switch style {
        case .verbatim: .verbatim
        case .standard: .standard
        case .formal: .formal
        case .casual: .casual
        }
    }
}

/// What the app last saved for dictation, read from the App Group when a dictation needs it, so
/// a change in YapStack applies to the next dictation without reopening the keyboard.
struct SlotSettings {
    let slots: [DictationSlot]
    let config: AIConfig
    let words: [YapCore.PersonalWord]

    /// A missing slots file means the app never changed them: the defaults. An unreadable one
    /// means no slots, so the keyboard never stands in its own idea of them.
    static func load() -> SlotSettings {
        let files = AISettings.sharedFiles()
        let slots: [DictationSlot] = switch files?.slots.load() {
        case let .value(slots): slots
        case .unreadable: []
        case .absent, nil: DictationSlot.defaults
        }
        return SlotSettings(
            slots: slots,
            config: files?.config.read() ?? .empty,
            words: YapCore.PersonalWord.sharedFile()?.read() ?? []
        )
    }

    var storedSlotID: String? {
        KeyboardPreference.shared?.string(forKey: KeyboardPreference.dictationSlot)
    }

    var current: DictationSlot? {
        SlotSelection.current(slots, storedID: storedSlotID)
    }

    var options: [SlotOption] {
        SlotSelection.offered(slots).map { slot in
            SlotOption(
                id: slot.id, name: slot.name, detail: "\(slot.style.title) · \(aiSummary(slot))",
                isUntouchedDefault: slot.isUntouchedDefault
            )
        }
    }

    private func aiSummary(_ slot: DictationSlot) -> String {
        guard slot.rewritesText else { return "No AI" }
        return switch ModelResolver.resolve(config, .dictation(slot.model)) {
        case .off: "No AI"
        case let .ready(_, provider, _): provider.kind.isOnDevice ? "AI on this iPhone" : "AI with \(provider.label)"
        case .unavailable: "AI unavailable"
        }
    }
}

extension AINotice {
    /// Nil when the insert is what the slot asked for.
    init?(_ step: AIStep) {
        guard case let .failed(failure) = step else { return nil }
        self.init(
            headline: failure.provider == nil ? "AI didn't run" : "AI failed",
            detail: "\(failure.message) The text went in without the rewrite."
        )
    }
}

struct PendingRewrite {
    let token: UUID
    let task: Task<Void, Never>
    let input: RewriteInput
    let snapshot: DocumentSnapshot
}

struct ProxyDocument: DictationDocument {
    let proxy: any UITextDocumentProxy

    var identifier: UUID? { proxy.documentIdentifier }
    var contextBefore: String? { proxy.documentContextBeforeInput }
    var contextAfter: String? { proxy.documentContextAfterInput }
}

extension InputTraits {
    init(_ proxy: any UITextDocumentProxy) {
        self.init(
            keyboardType: proxy.keyboardType?.rawValue ?? -1,
            returnKeyType: proxy.returnKeyType?.rawValue ?? -1,
            autocapitalizationType: proxy.autocapitalizationType?.rawValue ?? -1,
            textContentType: (proxy.textContentType ?? nil)?.rawValue,
            isSecureTextEntry: proxy.isSecureTextEntry ?? false
        )
    }
}
