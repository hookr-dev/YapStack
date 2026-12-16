import Foundation
import Testing
@testable import YapCore

/// The slot editor and the personal words list save to the App Group files the keyboard reads.
@MainActor
struct SlotEditingTests {
    func folder() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    @Test func nameStyleAndOnOffReachTheKeyboardsFile() throws {
        let folder = try folder()
        let file = SharedFile<[DictationSlot]>(url: folder.appending(path: "dictation-slots.json"))
        let ai = AISettings(configFile: nil, slotsFile: file, keys: InMemoryKeyStore())

        ai.setSlotName("3", "  Code review ")
        ai.setSlotName("3", "   ")
        ai.setSlotStyle("3", .formal)
        ai.setSlotEnabled("2", false)

        let saved = try #require(file.read())
        #expect(saved.first { $0.id == "3" }?.name == "Code review")
        #expect(saved.first { $0.id == "3" }?.style == .formal)
        #expect(saved.first { $0.id == "2" }?.enabled == false)
        #expect(SlotSelection.offered(saved).map(\.id) == ["1", "3"])
    }

    @Test func theLastSlotThatIsOnStaysOn() {
        let ai = AISettings(configFile: nil, slotsFile: nil, keys: InMemoryKeyStore())
        ai.setSlotEnabled("1", false)
        ai.setSlotEnabled("2", false)
        ai.setSlotEnabled("3", false)
        #expect(ai.slots.filter(\.enabled).map(\.id) == ["3"])
    }

    @Test func personalWordsSaveEditAndRemove() throws {
        let folder = try folder()
        let file = SharedFile<[PersonalWord]>(url: folder.appending(path: "personal-words.json"))
        let words = PersonalWordsSettings(file: file)

        #expect(words.save(PersonalWord(id: "k", spelling: " Kubernetes ", soundsLike: ["cooper netties"])))
        #expect(!words.save(PersonalWord(spelling: "  ")))
        #expect(words.save(PersonalWord(id: "k", spelling: "Kubernetes", soundsLike: ["cube netties"])))
        #expect(file.read() == [PersonalWord(id: "k", spelling: "Kubernetes", soundsLike: ["cube netties"])])

        words.remove(["k"])
        #expect(file.read() == [])
        #expect(PersonalWordsSettings(file: file).words.isEmpty)
    }

    @Test func anUnreadableWordsFileIsNeverSavedOver() throws {
        let folder = try folder()
        let url = folder.appending(path: "personal-words.json")
        try Data("not json".utf8).write(to: url)
        let words = PersonalWordsSettings(file: SharedFile(url: url))

        words.save(PersonalWord(spelling: "YapStack"))

        #expect(try String(contentsOf: url, encoding: .utf8) == "not json")
    }
}
