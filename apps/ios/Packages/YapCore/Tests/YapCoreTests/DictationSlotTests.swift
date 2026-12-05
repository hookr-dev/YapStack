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

    @Test func styleTitlesAreTheDesktopsLabels() {
        #expect(DictationStyle.allCases.map(\.title) == ["Verbatim", "Standard", "Formal", "Casual"])
    }

    @Test func outputActionsUseTheDesktopsRawValues() throws {
        let decoded = try JSONDecoder().decode([DictationOutputAction].self, from: Data(#"["paste","clipboard","new-note"]"#.utf8))
        #expect(decoded == [.paste, .clipboard, .newNote])
    }

    private func sha256(_ text: String) -> String {
        SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}
