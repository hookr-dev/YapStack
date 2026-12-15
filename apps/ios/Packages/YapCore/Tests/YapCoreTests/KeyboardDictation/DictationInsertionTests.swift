import Foundation
import Testing
@testable import YapCore

struct DictationInsertionTests {
    @Test func aSecondDictationDoesNotRunIntoTheFirst() {
        #expect(DictationInsertion("See you.", before: "I'll be there soon.").inserted == " See you.")
        #expect(DictationInsertion("I'm on my way.", before: "Thanks").inserted == " I'm on my way.")
    }

    @Test(arguments: ["", "Hi ", "Line\n", "(", "[", "Said \u{201C}", "\"", "He said \""])
    func noSpaceAtTheStartAfterWhitespaceOrInsideAnOpener(_ before: String) {
        #expect(DictationInsertion("hello", before: before).inserted == "hello")
    }

    @Test func chineseAndJapaneseDictationsJoinWithoutASpace() {
        #expect(DictationInsertion("明日も晴れ。", before: "今日は晴れです。").inserted == "明日も晴れ。")
        #expect(DictationInsertion("カメラを持ってきて", before: "ありがとう").inserted == "カメラを持ってきて")
        #expect(DictationInsertion("明天也是晴天。", before: "今天天气很好，").inserted == "明天也是晴天。")
        #expect(DictationInsertion("明天见", before: "OK").inserted == "明天见")
        #expect(DictationInsertion("OK", before: "好的！").inserted == "OK")
    }

    @Test(arguments: ["Quote \u{201E}", "\u{300C}"])
    func moreOpenersTakeNoSpace(_ before: String) {
        #expect(DictationInsertion("hello", before: before).inserted == "hello")
    }

    @Test func urlEmailAndUsernameFieldsGetNoSpace() {
        #expect(DictationInsertion("gmail.com", before: "john@", separatesWords: false).inserted == "gmail.com")
        #expect(DictationInsertion("smith", before: "john", separatesWords: false).inserted == "smith")
    }

    @Test(arguments: ["john@", "#", "notes/"])
    func noSpaceAfterAnAtHashOrSlash(_ before: String) {
        #expect(DictationInsertion("word", before: before).inserted == "word")
    }

    @Test func aClosingStraightQuoteStillGetsASpace() {
        #expect(DictationInsertion("Then", before: "He said \"hi\"").inserted == " Then")
    }

    @Test func textThatStartsWithPunctuationOrSpaceAttachesAsIs() {
        #expect(DictationInsertion(", then", before: "Hi").inserted == ", then")
        #expect(DictationInsertion(" then", before: "Hi").inserted == " then")
    }

    @Test func undoTakesTheAddedSpaceToo() {
        let doc = UUID()
        let inserted = InsertedDictation(DictationInsertion("See you.", before: "soon."), document: doc, edits: 3)
        #expect(inserted.insertion.text == "See you.")
        #expect(inserted.mayUndo(before: "soon. See you.", document: doc, edits: 3))
    }

    @Test func undoWorksWhenTheHostHandsOverOnlyTheTailOfItsText() {
        let doc = UUID()
        let inserted = InsertedDictation(DictationInsertion("This is a long dictation.", before: "Hi."), document: doc, edits: 0)
        #expect(inserted.mayUndo(before: "long dictation.", document: doc, edits: 0))
    }

    @Test func anEditAMoveOrAnotherFieldKeepsTheText() {
        let doc = UUID()
        let inserted = InsertedDictation(DictationInsertion("See you.", before: "soon."), document: doc, edits: 3)
        #expect(!inserted.mayUndo(before: "soon. See you.", document: doc, edits: 4))
        #expect(!inserted.mayUndo(before: "soon. See you.!", document: doc, edits: 3))
        #expect(!inserted.mayUndo(before: "soon. See you.", document: UUID(), edits: 3))
        #expect(!inserted.mayUndo(before: nil, document: doc, edits: 3))
    }
}

struct UnansweredSessionTests {
    let ready = DictationSessionState.ready(until: nil)

    @Test func theStateTheAppLeftUnansweredReadsAsNoSession() {
        var unanswered = UnansweredSession()
        #expect(unanswered.live(ready) == ready)
        unanswered.markUnanswered(ready)
        #expect(unanswered.live(ready) == nil)
        #expect(DictationAvailability(unanswered.live(ready)) == .cold)
    }

    @Test func aNewStateOrAnySignalFromTheAppIsTrustedAgain() {
        var unanswered = UnansweredSession()
        unanswered.markUnanswered(ready)
        let later = DictationSessionState.ready(until: Date(timeIntervalSince1970: 1_800_000_000))
        #expect(unanswered.live(later) == later)
        unanswered.appAnswered()
        #expect(unanswered.live(ready) == ready)
    }
}

struct UnfinishedRunMarkerTests {
    let defaults = UserDefaults(suiteName: "marker-\(UUID().uuidString)")!
    let started = Date(timeIntervalSince1970: 1_800_000_000)

    @Test func aMarkAnotherProcessLeftIsStaleAndCountedOnce() throws {
        UnfinishedRunMarker(defaults: defaults, key: "run", processID: 10).begin(at: started)
        let next = UnfinishedRunMarker(defaults: defaults, key: "run", processID: 11)
        #expect(next.takeStale()?.startedAt == started)
        #expect(next.takeStale() == nil)
    }

    @Test func aMarkThatWasEndedOrIsThisProcessesIsNotStale() {
        let marker = UnfinishedRunMarker(defaults: defaults, key: "run", processID: 10)
        marker.begin(at: started)
        #expect(marker.takeStale() == nil)
        marker.end()
        #expect(UnfinishedRunMarker(defaults: defaults, key: "run", processID: 11).takeStale() == nil)
    }

    @Test func endingLeavesAnotherProcesssMarkAlone() {
        UnfinishedRunMarker(defaults: defaults, key: "run", processID: 10).begin(at: started)
        UnfinishedRunMarker(defaults: defaults, key: "run", processID: 11).end()
        #expect(UnfinishedRunMarker(defaults: defaults, key: "run", processID: 12).takeStale()?.processID == 10)
    }

    @Test func aCrashedDictationAndOneMoreFailureHoldOff() throws {
        UnfinishedRunMarker(defaults: defaults, key: "run", processID: 10).begin(at: started)
        var holdOff = FailureHoldOff()
        let stale = try #require(UnfinishedRunMarker(defaults: defaults, key: "run", processID: 11).takeStale())
        holdOff.recordFailure(at: stale.startedAt)
        holdOff.record(.failed(.microphone), at: started.addingTimeInterval(60))
        #expect(holdOff.isHeldOff(now: started.addingTimeInterval(60)))
    }
}

struct ConsecutiveFailuresTests {
    @Test func saysSoOnceWhenFailuresLastAndAgainOnlyAfterAClearRun() {
        var failures = ConsecutiveFailures(threshold: 2)
        let said = [true, true, true, false, true, true].map { failures.record(failed: $0) }
        #expect(said == [false, true, false, false, false, true])
    }
}
