import Foundation
import Testing
@testable import YapCore

/// A speech model that records what happens to it. A file named in `held` waits in
/// `transcribe` until the test calls `release`.
@MainActor
final class FakeEngine: SpeechModelLoader {
    enum Event: Equatable {
        case load
        case transcribe(String)
        case unload
    }

    private(set) var events: [Event] = []
    var loadFailure: TranscriptionFailure?
    var held: Set<String> = []
    private var waiting: [String: CheckedContinuation<Void, Never>] = [:]

    nonisolated func load() async throws(TranscriptionFailure) -> any LoadedSpeechModel {
        try await loadOnMain()
    }

    private func loadOnMain() throws(TranscriptionFailure) -> any LoadedSpeechModel {
        events.append(.load)
        if let loadFailure { throw loadFailure }
        return Model(engine: self)
    }

    func transcribe(_ name: String) async -> String {
        events.append(.transcribe(name))
        if held.contains(name) {
            await withCheckedContinuation { waiting[name] = $0 }
        }
        return "text of \(name)"
    }

    func unload() {
        events.append(.unload)
    }

    func isWaiting(in name: String) -> Bool { waiting[name] != nil }

    func release(_ name: String) {
        held.remove(name)
        waiting.removeValue(forKey: name)?.resume()
    }

    private struct Model: LoadedSpeechModel {
        let engine: FakeEngine

        func transcribe(audioAt url: URL) async throws(TranscriptionFailure) -> String {
            await engine.transcribe(url.lastPathComponent)
        }

        func unload() async {
            await engine.unload()
        }
    }
}

@MainActor
private func until(_ condition: () -> Bool) async {
    for _ in 0..<10_000 where !condition() {
        await Task.yield()
    }
    #expect(condition())
}

private func audio(_ name: String) -> URL {
    URL(filePath: "/audio/\(name)")
}

@MainActor
struct TranscriptionSchedulerTests {
    let engine = FakeEngine()
    let scheduler: TranscriptionScheduler

    init() {
        scheduler = TranscriptionScheduler(loader: engine)
    }

    @Test func urgentJobsRunBeforeTheBacklogWithoutInterruptingTheRunningJob() async throws {
        engine.held = ["meeting-1"]
        let meeting1 = Task { try await scheduler.transcribe(audioAt: audio("meeting-1"), lane: .backlog) }
        await until { engine.isWaiting(in: "meeting-1") }
        let meeting2 = Task { try await scheduler.transcribe(audioAt: audio("meeting-2"), lane: .backlog) }
        await until { scheduler.queuedJobCount == 1 }
        let dictation = Task { try await scheduler.transcribe(audioAt: audio("dictation"), lane: .urgent) }
        await until { scheduler.queuedJobCount == 2 }

        engine.release("meeting-1")

        #expect(try await meeting1.value == "text of meeting-1")
        #expect(try await dictation.value == "text of dictation")
        #expect(try await meeting2.value == "text of meeting-2")
        await until { engine.events.last == .unload }
        #expect(engine.events == [.load, .transcribe("meeting-1"), .transcribe("dictation"), .transcribe("meeting-2"), .unload])
    }

    @Test func theModelUnloadsOnceTheQueuesEmpty() async throws {
        _ = try await scheduler.transcribe(audioAt: audio("note"), lane: .backlog)
        await until { engine.events.last == .unload }
        _ = try await scheduler.transcribe(audioAt: audio("dictation"), lane: .urgent)
        await until { engine.events.count == 6 }
        #expect(engine.events == [.load, .transcribe("note"), .unload, .load, .transcribe("dictation"), .unload])
    }

    @Test func keepingTheModelLoadedLoadsItAheadAndHoldsItBetweenJobs() async throws {
        scheduler.keepModelLoaded(true)
        await until { engine.events == [.load] }

        _ = try await scheduler.transcribe(audioAt: audio("first"), lane: .urgent)
        _ = try await scheduler.transcribe(audioAt: audio("second"), lane: .urgent)
        #expect(engine.events == [.load, .transcribe("first"), .transcribe("second")])

        scheduler.keepModelLoaded(false)
        await until { engine.events.last == .unload }
        #expect(engine.events == [.load, .transcribe("first"), .transcribe("second"), .unload])
    }

    @Test func releasingTheKeepDuringAJobUnloadsAfterIt() async throws {
        scheduler.keepModelLoaded(true)
        engine.held = ["dictation"]
        let dictation = Task { try await scheduler.transcribe(audioAt: audio("dictation"), lane: .urgent) }
        await until { engine.isWaiting(in: "dictation") }

        scheduler.keepModelLoaded(false)
        #expect(!engine.events.contains(.unload))
        engine.release("dictation")

        _ = try await dictation.value
        await until { engine.events.last == .unload }
        #expect(engine.events == [.load, .transcribe("dictation"), .unload])
    }

    @Test func unloadIfIdleDropsAKeptModelButNeverARunningOne() async throws {
        #expect(await scheduler.unloadIfIdle() == false)

        scheduler.keepModelLoaded(true)
        engine.held = ["meeting"]
        let meeting = Task { try await scheduler.transcribe(audioAt: audio("meeting"), lane: .backlog) }
        await until { engine.isWaiting(in: "meeting") }
        #expect(await scheduler.unloadIfIdle() == false)

        engine.release("meeting")
        _ = try await meeting.value
        await until { scheduler.queuedJobCount == 0 && engine.events.count == 2 }
        #expect(await scheduler.unloadIfIdle() == true)
        #expect(engine.events == [.load, .transcribe("meeting"), .unload])
    }

    @Test func aFailedLoadFailsTheJobAndTheNextJobLoadsAgain() async throws {
        engine.loadFailure = .speechModelMissing
        await #expect(throws: TranscriptionFailure.speechModelMissing) {
            try await scheduler.transcribe(audioAt: audio("first"), lane: .urgent)
        }

        engine.loadFailure = nil
        #expect(try await scheduler.transcribe(audioAt: audio("second"), lane: .urgent) == "text of second")
        await until { engine.events.last == .unload }
        #expect(engine.events == [.load, .load, .transcribe("second"), .unload])
    }
}
