import AVFoundation
import Speech
import YapCore
import YapKeyboardUI

/// Apple's on-device dictation model, run inside the keyboard. SpeechAnalyzer needs no speech
/// authorization here; SFSpeechRecognizer does, and asking for it from a keyboard kills the
/// extension, so it is never used. The keyboard never downloads the model: if the locale's
/// asset isn't installed, the keyboard doesn't dictate by itself.
@MainActor
final class KeyboardTranscriber {
    var onText: (LiveText) -> Void = { _ in }
    private var analyzer: SpeechAnalyzer?
    private var input: AsyncStream<AnalyzerInput>.Continuation?
    private var results: Task<Void, Never>?
    private var resultsError: (any Error)?
    private var analyzerFormat: AVAudioFormat?
    /// From the keyboard's 16 kHz Int16 to the analyzer's format, when they differ.
    private var converter: StreamingAudioConverter?
    private var settled = ""
    private var volatile = ""

    struct Availability {
        var recognizerAvailable: Bool
        var assetInstalled: Bool
    }

    private static func makeModule(locale: Locale) -> DictationTranscriber {
        DictationTranscriber(
            locale: locale, contentHints: [.shortForm], transcriptionOptions: [.punctuation],
            reportingOptions: [.volatileResults, .frequentFinalization], attributeOptions: []
        )
    }

    static func availability() async -> Availability {
        guard let locale = await DictationTranscriber.supportedLocale(equivalentTo: Locale.current) else {
            return Availability(recognizerAvailable: false, assetInstalled: false)
        }
        let status = await AssetInventory.status(forModules: [makeModule(locale: locale)])
        return Availability(recognizerAvailable: status != .unsupported, assetInstalled: status == .installed)
    }

    /// Loads the model and starts the analyzer. Throws if the locale or its asset is missing.
    func prepare() async throws {
        guard let locale = await DictationTranscriber.supportedLocale(equivalentTo: Locale.current) else {
            throw TranscriberError.unsupported
        }
        let module = Self.makeModule(locale: locale)
        guard await AssetInventory.status(forModules: [module]) == .installed else { throw TranscriberError.notInstalled }
        let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [module]) ?? StreamingAudioConverter.speechFormat
        // userInitiated: the user is waiting on the text.
        let analyzer = SpeechAnalyzer(modules: [module], options: .init(priority: .userInitiated, modelRetention: .whileInUse))
        try await analyzer.prepareToAnalyze(in: format)
        let (stream, continuation) = AsyncStream.makeStream(of: AnalyzerInput.self)
        // The consumer starts first and lives until the results end, after finalize flushes the last final.
        results = Task { @MainActor [weak self] in
            do {
                for try await result in module.results {
                    self?.handle(String(result.text.characters), isFinal: result.isFinal)
                }
            } catch {
                self?.resultsError = error
            }
        }
        try await analyzer.start(inputSequence: stream)
        self.analyzer = analyzer
        input = continuation
        analyzerFormat = format
        if format != StreamingAudioConverter.speechFormat {
            converter = StreamingAudioConverter(from: StreamingAudioConverter.speechFormat, to: format)
        }
    }

    /// Feeds 16 kHz mono Int16 audio.
    func feed(_ buffer: AVAudioPCMBuffer) {
        guard let input, buffer.frameLength > 0 else { return }
        if let converter {
            guard let converted = try? converter.convert(buffer), converted.frameLength > 0 else { return }
            input.yield(AnalyzerInput(buffer: converted))
        } else {
            input.yield(AnalyzerInput(buffer: buffer))
        }
    }

    /// Ends the input, finalizes everything fed and returns the settled text.
    func finish(timeout: Duration = .seconds(10)) async throws -> String {
        if let input, let converter, let tail = try? converter.flush(), tail.frameLength > 0 {
            input.yield(AnalyzerInput(buffer: tail))
        }
        input?.finish()
        input = nil
        guard let analyzer else { throw TranscriberError.notStarted }
        let results = results
        let finished = await firstOf(timeout: timeout) {
            try? await analyzer.finalizeAndFinishThroughEndOfInput()
            await results?.value
        }
        self.analyzer = nil
        guard finished else { throw TranscriberError.timedOut }
        if let resultsError { throw resultsError }
        return (settled + volatile).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Whether `work` finished before `timeout`. Work that overruns keeps running unobserved.
    private func firstOf(timeout: Duration, _ work: @escaping @MainActor () async -> Void) async -> Bool {
        final class Once {
            var continuation: CheckedContinuation<Bool, Never>?
            func resume(_ value: Bool) {
                continuation?.resume(returning: value)
                continuation = nil
            }
        }
        let once = Once()
        return await withCheckedContinuation { continuation in
            once.continuation = continuation
            Task { @MainActor in
                await work()
                once.resume(true)
            }
            Task { @MainActor in
                try? await Task.sleep(for: timeout)
                once.resume(false)
            }
        }
    }

    func cancel() {
        input?.finish()
        input = nil
        results?.cancel()
        let analyzer = analyzer
        self.analyzer = nil
        Task { await analyzer?.cancelAndFinishNow() }
    }

    private func handle(_ text: String, isFinal: Bool) {
        if isFinal {
            settled += text
            volatile = ""
        } else {
            volatile = text
        }
        onText(LiveText(settled: settled, volatile: volatile))
    }

    enum TranscriberError: Error {
        case unsupported
        case notInstalled
        case notStarted
        case timedOut
    }
}
