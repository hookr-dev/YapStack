import Foundation

/// Loads a speech model into memory. A failure says why; nothing falls back to another recognizer.
public protocol SpeechModelLoader: Sendable {
    func load() async throws(TranscriptionFailure) -> any LoadedSpeechModel
}

/// A speech model held in memory, which transcribes one file at a time until it is unloaded.
public protocol LoadedSpeechModel: Sendable {
    func transcribe(audioAt url: URL) async throws(TranscriptionFailure) -> String
    func unload() async
}

/// The app's one speech model and the jobs waiting for it. Jobs run one at a time, urgent ones
/// before the backlog, and a running job always finishes. The model loads for the first job and
/// unloads when the queues empty, unless a caller keeps it loaded.
@MainActor
public final class TranscriptionScheduler {
    /// Lanes in the order they drain.
    public enum Lane: CaseIterable, Sendable {
        case urgent
        case backlog
    }

    /// The speech model refuses anything shorter, however often it is tried.
    public static let shortestAudio: TimeInterval = 0.3

    private struct Job {
        let url: URL
        let finish: CheckedContinuation<Result<String, TranscriptionFailure>, Never>
    }

    private let loader: any SpeechModelLoader
    private var model: (any LoadedSpeechModel)?
    private var queues: [Lane: [Job]] = [:]
    /// True while the drain loop or an unload owns the model, so only one ever touches it.
    private var isBusy = false
    private var keepsModelLoaded = false

    public init(loader: any SpeechModelLoader) {
        self.loader = loader
    }

    var queuedJobCount: Int { queues.values.reduce(0) { $0 + $1.count } }

    public func transcribe(audioAt url: URL, lane: Lane) async throws(TranscriptionFailure) -> String {
        let result = await withCheckedContinuation { finish in
            queues[lane, default: []].append(Job(url: url, finish: finish))
            drainIfIdle()
        }
        return try result.get()
    }

    /// While kept, the model stays loaded between jobs, and keeping it loads it ahead of the
    /// first job. A failed load surfaces with that job.
    public func keepModelLoaded(_ keep: Bool) {
        keepsModelLoaded = keep
        drainIfIdle(loadingAhead: keep && model == nil)
    }

    /// Unloads the model if no job is running or queued, even one kept loaded. Returns whether
    /// a model was unloaded.
    public func unloadIfIdle() async -> Bool {
        guard !isBusy, let model else { return false }
        isBusy = true
        self.model = nil
        await model.unload()
        isBusy = false
        drainIfIdle()
        return true
    }

    private func drainIfIdle(loadingAhead: Bool = false) {
        guard !isBusy else { return }
        isBusy = true
        Task { await drain(loadingAhead: loadingAhead) }
    }

    private func drain(loadingAhead: Bool) async {
        if loadingAhead { _ = try? await loadedModel() }
        while true {
            if let job = nextJob() {
                job.finish.resume(returning: await run(job))
            } else if !keepsModelLoaded, let model {
                self.model = nil
                await model.unload()
            } else {
                break
            }
        }
        isBusy = false
    }

    private func nextJob() -> Job? {
        guard let lane = Lane.allCases.first(where: { queues[$0]?.isEmpty == false }) else { return nil }
        return queues[lane]?.removeFirst()
    }

    private func run(_ job: Job) async -> Result<String, TranscriptionFailure> {
        do throws(TranscriptionFailure) {
            return .success(try await loadedModel().transcribe(audioAt: job.url))
        } catch {
            return .failure(error)
        }
    }

    private func loadedModel() async throws(TranscriptionFailure) -> any LoadedSpeechModel {
        if let model { return model }
        let loaded = try await loader.load()
        model = loaded
        return loaded
    }
}
