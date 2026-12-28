import CryptoKit
import Foundation
import Testing
@testable import YapCore

/// The desktop's defaults, exported to `Fixtures/dictation-slots.json` (see `Fixtures/README.md`).
struct DictationSlotTests {
    struct Fixture: Decodable {
        struct Slot: Decodable {
            let id: String
            let name: String
            let enabled: Bool
            let style: DictationStyle
            let model: SlotModelChoice
            let outputAction: DictationOutputAction
            let defaultBinding: String?
            let promptSHA256: String
        }

        let slots: [Slot]

        static let shared: Fixture = {
            let url = URL(filePath: #filePath)
                .deletingLastPathComponent()
                .deletingLastPathComponent()
                .appending(path: "Fixtures/dictation-slots.json")
            return try! JSONDecoder().decode(Fixture.self, from: Data(contentsOf: url))
        }()
    }

    @Test func defaultsMatchTheDesktop() {
        let expected = Fixture.shared.slots
        let actual = DictationSlot.defaults
        #expect(actual.map(\.id) == expected.map(\.id))
        for (slot, desktop) in zip(actual, expected) {
            #expect(slot.name == desktop.name)
            #expect(slot.enabled == desktop.enabled)
            #expect(slot.style == desktop.style)
            #expect(slot.model == desktop.model)
            #expect(slot.outputAction == desktop.outputAction)
            #expect(slot.defaultBinding == desktop.defaultBinding)
            #expect(sha256(slot.prompt) == desktop.promptSHA256, "\(slot.name)'s prompt differs from the desktop's")
        }
    }

    @Test func theShippedDictateSlotIsTheUntouchedDefault() throws {
        let shipped = try #require(DictationSlot.defaults.first { $0.id == DictationSlot.defaultID })
        #expect(shipped.isUntouchedDefault)
        #expect(!DictationSlot.defaults[1].isUntouchedDefault)
    }

    @Test func aRenamedDefaultSlotIsNoLongerUntouched() throws {
        var slot = try #require(DictationSlot.defaults.first { $0.id == DictationSlot.defaultID })
        slot.name = "Notes"
        #expect(!slot.isUntouchedDefault)
    }

    @Test func aDefaultSlotWithAnAIRewriteIsNoLongerUntouched() throws {
        var slot = try #require(DictationSlot.defaults.first { $0.id == DictationSlot.defaultID })
        slot.model = .inherit
        #expect(!slot.isUntouchedDefault)
        slot.model = .off
        slot.style = .formal
        #expect(!slot.isUntouchedDefault)
    }

    /// The Engineer prompt every iPhone build shipped until the rule 11 change.
    static let retiredEngineerPrompt: String = {
        let url = URL(filePath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appending(path: "Fixtures/retired-prompts/engineer-eb405597.txt")
        return try! String(contentsOf: url, encoding: .utf8)
    }()

    @Test func theRetiredEngineerPromptIsOnTheUpgradeList() {
        #expect(sha256(Self.retiredEngineerPrompt) == "eb40559713fd7873c000ef3f4d3a6c87ff67e64671e72601c2f19d1cb7b45c55")
        #expect(DictationSlot.retiredPromptSHA256["3"]?.contains(sha256(Self.retiredEngineerPrompt)) == true)
    }

    @Test func noCurrentPromptIsOnTheUpgradeList() {
        for slot in DictationSlot.defaults {
            #expect(DictationSlot.retiredPromptSHA256[slot.id]?.contains(sha256(slot.prompt)) != true)
        }
    }

    private func sha256(_ text: String) -> String {
        SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}

struct DictationSlotRewriteTests {
    @Test func aSlotRewritesOnlyWithAModelAndInstructions() {
        var slot = DictationSlot.defaults[1]
        slot.model = .inherit
        #expect(slot.rewritesText)
        slot.prompt = " \n"
        #expect(!slot.rewritesText)
        slot.prompt = "Clean it."
        slot.model = .off
        #expect(!slot.rewritesText)
    }
}
