// SPIKE G0.7 ONLY (docs/plans/ios-direction.md §4.3 b). Not for merge.
//
// Asks whether Apple's on-device recognizer runs inside the keyboard extension, fed by the
// WebKit capture G0.6 proved. The app's Parakeet model can't load in the keyboard's budget.
// Engines: SpeechAnalyzer + SpeechTranscriber and SpeechAnalyzer + DictationTranscriber. Neither
// asks for speech authorization, so the results show whether they need it. SFSpeechRecognizer is
// gone: asking for speech authorization from the keyboard is a TCC privacy violation that kills
// the extension (see `TranscribeSpike.sfSpeechNote`).

import AVFoundation
import Speech
import UIKit
import os

enum SpikeReference {
    static let sentence = "Schedule the quarterly review with Priya for 3:30 on Thursday and send the deck to the team."

    /// Word error rate against the reference: lower-cased, punctuation dropped, "3:30" -> "3 30".
    static func wordErrorRate(_ hypothesis: String) -> Double {
        let reference = words(sentence)
        let hypothesis = words(hypothesis)
        guard !reference.isEmpty else { return 0 }
        var previous = Array(0...hypothesis.count)
        for (i, r) in reference.enumerated() {
            var current = [i + 1] + Array(repeating: 0, count: hypothesis.count)
            for (j, h) in hypothesis.enumerated() {
                current[j + 1] = min(previous[j + 1] + 1, current[j] + 1, previous[j] + (r == h ? 0 : 1))
            }
            previous = current
        }
        return (Double(previous[hypothesis.count]) / Double(reference.count) * 1000).rounded() / 1000
    }

    private static func words(_ text: String) -> [String] {
        text.lowercased()
            .map { $0.isLetter || $0.isNumber ? $0 : " " }
            .reduce(into: "") { $0.append($1) }
            .split(separator: " ")
            .map(String.init)
    }
}

func describe(_ error: any Error) -> [String: Any] {
    let ns = error as NSError
    return ["domain": ns.domain, "code": ns.code, "message": ns.localizedDescription, "debug": String(describing: error)]
}

private func msBetween(_ from: CFAbsoluteTime?, _ to: CFAbsoluteTime?) -> Any {
    guard let from, let to else { return NSNull() }
    return ((to - from) * 10_000).rounded() / 10
}

/// One-shot wait with a timeout, all on the main actor.
@MainActor
final class Gate {
    private var waiter: CheckedContinuation<Bool, Never>?
    private(set) var isOpen = false

    func open() {
        isOpen = true
        waiter?.resume(returning: true)
        waiter = nil
    }

    func wait(timeout seconds: Double) async -> Bool {
        if isOpen { return true }
        return await withCheckedContinuation { continuation in
            waiter = continuation
            Task { @MainActor [weak self] in
                try? await Task.sleep(for: .seconds(seconds))
                guard let self, let waiter = self.waiter else { return }
                self.waiter = nil
                waiter.resume(returning: false)
            }
        }
    }
}

/// Resumes once, from whichever comes first: the callback or the timeout.
private final class CallbackOnce<T: Sendable>: @unchecked Sendable {
    private let lock = OSAllocatedUnfairLock()
    private var continuation: CheckedContinuation<T?, Never>?

    func set(_ continuation: CheckedContinuation<T?, Never>) { lock.withLock { self.continuation = continuation } }

    func resume(_ value: T?) {
        let continuation = lock.withLock {
            let continuation = self.continuation
            self.continuation = nil
            return continuation
        }
        continuation?.resume(returning: value)
    }
}

func awaitCallback<T: Sendable>(
    timeout seconds: Double, _ start: @escaping @Sendable (@escaping @Sendable (T) -> Void) -> Void
) async -> T? {
    let once = CallbackOnce<T>()
    return await withCheckedContinuation { continuation in
        once.set(continuation)
        start { once.resume($0) }
        Task {
            try? await Task.sleep(for: .seconds(seconds))
            once.resume(nil)
        }
    }
}

// MARK: Audio plumbing

enum SpikePCM {
    static func floatBuffer(int16 data: Data, sampleRate: Int) -> AVAudioPCMBuffer? {
        let frames = data.count / 2
        guard
            frames > 0,
            let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: Double(sampleRate), channels: 1, interleaved: false),
            let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)),
            let out = buffer.floatChannelData?[0]
        else { return nil }
        buffer.frameLength = AVAudioFrameCount(frames)
        data.withUnsafeBytes { raw in
            for i in 0..<frames {
                out[i] = Float(Int16(littleEndian: raw.loadUnaligned(fromByteOffset: i * 2, as: Int16.self))) / 32768
            }
        }
        return buffer
    }

    /// Splits a whole capture into 4096-frame buffers, the size the page streams.
    static func chunks(int16 data: Data, sampleRate: Int) -> [AVAudioPCMBuffer] {
        let chunkBytes = 4096 * 2
        return stride(from: 0, to: data.count, by: chunkBytes).compactMap { offset in
            floatBuffer(int16: data.subdata(in: offset..<min(offset + chunkBytes, data.count)), sampleRate: sampleRate)
        }
    }
}

/// Streaming sample-rate / format conversion into the analyzer's format. Counts frames in and out
/// so the results show whether any audio was dropped on the way to the analyzer.
final class BufferConverter {
    private let converter: AVAudioConverter
    let target: AVAudioFormat
    private(set) var framesIn = 0
    private(set) var framesOut = 0
    private(set) var emptyOutputs = 0

    init?(from source: AVAudioFormat, to target: AVAudioFormat) {
        guard let converter = AVAudioConverter(from: source, to: target) else { return nil }
        self.converter = converter
        self.target = target
    }

    /// Converts one buffer. The converter may hold back a few frames for its filter; `flush()`
    /// drains them at the end of input.
    func convert(_ buffer: AVAudioPCMBuffer) throws -> AVAudioPCMBuffer {
        framesIn += Int(buffer.frameLength)
        return try run(buffer, frames: buffer.frameLength, endOfStream: false)
    }

    func flush() throws -> AVAudioPCMBuffer {
        try run(nil, frames: 0, endOfStream: true)
    }

    private func run(_ buffer: AVAudioPCMBuffer?, frames: AVAudioFrameCount, endOfStream: Bool) throws -> AVAudioPCMBuffer {
        let ratio = target.sampleRate / converter.inputFormat.sampleRate
        let capacity = AVAudioFrameCount((Double(frames) * ratio).rounded(.up)) + 1024
        guard let out = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else {
            throw SpikeError("could not allocate converted buffer")
        }
        final class Fed: @unchecked Sendable { var done = false }
        let fed = Fed()
        var error: NSError?
        let status = converter.convert(to: out, error: &error) { _, outStatus in
            if let buffer, !fed.done {
                fed.done = true
                outStatus.pointee = .haveData
                return buffer
            }
            outStatus.pointee = endOfStream ? .endOfStream : .noDataNow
            return nil
        }
        if status == .error { throw error ?? SpikeError("AVAudioConverter error") }
        framesOut += Int(out.frameLength)
        if out.frameLength == 0 { emptyOutputs += 1 }
        return out
    }
}

// MARK: Engines

/// Reads the status only; never asks (asking from the keyboard is a TCC crash).
@MainActor
func speechAuthorizationName(_ status: SFSpeechRecognizerAuthorizationStatus) -> String {
    switch status {
    case .notDetermined: "notDetermined"
    case .denied: "denied"
    case .restricted: "restricted"
    case .authorized: "authorized"
    @unknown default: "unknown(\(status.rawValue))"
    }
}

private func assetStatusName(_ status: AssetInventory.Status) -> String {
    switch status {
    case .unsupported: "unsupported"
    case .supported: "supported (not installed)"
    case .downloading: "downloading"
    case .installed: "installed"
    @unknown default: "unknown"
    }
}

/// What the panel shows: final text in white, the volatile tail in grey.
struct SpikeText {
    var final: String
    var volatile: String
}

@MainActor
final class AnalyzerEngine {
    enum Module: String {
        case speechTranscriber = "speechtranscriber"
        case dictationTranscriber = "dictationtranscriber"
    }

    let module: Module
    let live: Bool
    var name: String { "analyzer-\(module.rawValue)" }
    var result: [String: Any] = [:]
    var onText: (SpikeText) -> Void = { _ in }
    private(set) var firstTextAt: CFAbsoluteTime?
    private(set) var firstVolatileAt: CFAbsoluteTime?
    private(set) var firstFinalAt: CFAbsoluteTime?
    /// When the last final result arrived: the end-of-speech -> final latency ends here.
    private(set) var finalTextAt: CFAbsoluteTime?
    private(set) var firstFedAt: CFAbsoluteTime?
    private(set) var inputEndedAt: CFAbsoluteTime?
    private(set) var finalizeDoneAt: CFAbsoluteTime?
    private(set) var resultsEndedAt: CFAbsoluteTime?
    private var finals: [String] = []
    private var volatile = ""
    private var analyzer: SpeechAnalyzer?
    private var input: AsyncStream<AnalyzerInput>.Continuation?
    private var targetFormat: AVAudioFormat?
    private var converter: BufferConverter?
    private var resultsTask: Task<Void, Never>?
    private var resultLog: [[String: Any]] = []
    private var feedErrors = 0
    private var buffersFed = 0
    private var framesFedSource = 0
    private var framesFedAnalyzer = 0
    private var volatileCount = 0
    private var finalCount = 0
    private var lastResultEnd: Double = 0

    var transcript: String { (finals + [volatile]).joined().trimmingCharacters(in: .whitespacesAndNewlines) }
    var finalTranscript: String { finals.joined().trimmingCharacters(in: .whitespacesAndNewlines) }

    init(module: Module, live: Bool) {
        self.module = module
        self.live = live
    }

    /// Asset check, model load and analyzer start. False means it can't run; `result` says why.
    func prepare(progress: @escaping (String) -> Void) async -> Bool {
        result["speechAuthorizationAtStart"] = speechAuthorizationName(SFSpeechRecognizer.authorizationStatus())
        result["deviceLocale"] = Locale.current.identifier
        let locale: Locale
        let speechModule: any SpeechModule
        let readResults: () -> Task<Void, Never>
        switch module {
        case .speechTranscriber:
            result["isAvailable"] = SpeechTranscriber.isAvailable
            let supported = await SpeechTranscriber.supportedLocales
            let installed = await SpeechTranscriber.installedLocales
            result["supportedLocaleCount"] = supported.count
            result["installedLocales"] = installed.map(\.identifier)
            locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale.current) ?? Locale(identifier: "en_US")
            // Live: volatile results as words arrive, plus fastResults for lower latency.
            let reporting: Set<SpeechTranscriber.ReportingOption> = live ? [.volatileResults, .fastResults] : []
            result["options"] = "reporting \(reporting.map { "\($0)" }.sorted()), attributes [audioTimeRange]"
            let transcriber = SpeechTranscriber(
                locale: locale, transcriptionOptions: [], reportingOptions: reporting, attributeOptions: [.audioTimeRange]
            )
            speechModule = transcriber
            readResults = { [weak self] in
                Task { @MainActor in
                    do {
                        for try await item in transcriber.results {
                            self?.handle(String(item.text.characters), final: item.isFinal, range: item.range)
                        }
                    } catch { self?.result["resultsError"] = describe(error) }
                    self?.resultsEndedAt = CFAbsoluteTimeGetCurrent()
                }
            }
        case .dictationTranscriber:
            let supported = await DictationTranscriber.supportedLocales
            let installed = await DictationTranscriber.installedLocales
            result["supportedLocaleCount"] = supported.count
            result["installedLocales"] = installed.map(\.identifier)
            locale = await DictationTranscriber.supportedLocale(equivalentTo: Locale.current) ?? Locale(identifier: "en_US")
            // The dictation-tuned model: short-form hint, punctuation, and frequent finalization so
            // finals land soon after each phrase.
            let reporting: Set<DictationTranscriber.ReportingOption> = live ? [.volatileResults, .frequentFinalization] : []
            result["options"] = "hints [shortForm], transcription [punctuation], reporting \(reporting.map { "\($0)" }.sorted()), attributes [audioTimeRange]"
            let transcriber = DictationTranscriber(
                locale: locale, contentHints: [.shortForm], transcriptionOptions: [.punctuation],
                reportingOptions: reporting, attributeOptions: [.audioTimeRange]
            )
            speechModule = transcriber
            readResults = { [weak self] in
                Task { @MainActor in
                    do {
                        for try await item in transcriber.results {
                            self?.handle(String(item.text.characters), final: item.isFinal, range: item.range)
                        }
                    } catch { self?.result["resultsError"] = describe(error) }
                    self?.resultsEndedAt = CFAbsoluteTimeGetCurrent()
                }
            }
        }
        result["locale"] = locale.identifier
        result["reservedLocalesBefore"] = await AssetInventory.reservedLocales.map(\.identifier)
        result["maximumReservedLocales"] = AssetInventory.maximumReservedLocales

        let status = await AssetInventory.status(forModules: [speechModule])
        result["assetStatusBefore"] = assetStatusName(status)
        progress("\(name): assets \(assetStatusName(status)), locale \(locale.identifier)")
        if status == .unsupported {
            result["outcome"] = "unsupported locale/device"
            return false
        }
        if status != .installed {
            let start = CFAbsoluteTimeGetCurrent()
            do {
                if let request = try await AssetInventory.assetInstallationRequest(supporting: [speechModule]) {
                    result["installRequest"] = "created"
                    progress("\(name): downloading model from the keyboard…")
                    let watcher = Task { @MainActor in
                        while !Task.isCancelled {
                            try? await Task.sleep(for: .seconds(2))
                            progress("  download \(Int(request.progress.fractionCompleted * 100))%")
                        }
                    }
                    let finished = await awaitCallback(timeout: 180) { (done: @escaping @Sendable (String) -> Void) in
                        Task {
                            do {
                                try await request.downloadAndInstall()
                                done("installed")
                            } catch {
                                let ns = error as NSError
                                done("failed: \(ns.domain) \(ns.code) \(ns.localizedDescription)")
                            }
                        }
                    }
                    watcher.cancel()
                    result["installOutcome"] = finished ?? "timeout after 180 s"
                } else {
                    result["installRequest"] = "nil (nothing to install)"
                }
            } catch {
                result["installRequest"] = "threw"
                result["installError"] = describe(error)
            }
            result["installMs"] = msBetween(start, CFAbsoluteTimeGetCurrent())
            let after = await AssetInventory.status(forModules: [speechModule])
            result["assetStatusAfterInstall"] = assetStatusName(after)
            result["reservedLocalesAfter"] = await AssetInventory.reservedLocales.map(\.identifier)
            if after != .installed {
                result["outcome"] = "model not installed"
                return false
            }
        }

        let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [speechModule])
        result["analyzerFormat"] = format.map { "\($0.sampleRate) Hz, \($0.channelCount) ch, \(formatName($0.commonFormat))" } ?? "nil"
        // userInitiated: the keyboard is in the foreground and the user is waiting on the text.
        let analyzer = SpeechAnalyzer(modules: [speechModule], options: .init(priority: .userInitiated, modelRetention: .whileInUse))
        let start = CFAbsoluteTimeGetCurrent()
        do {
            try await analyzer.prepareToAnalyze(in: format)
            result["prepareMs"] = msBetween(start, CFAbsoluteTimeGetCurrent())
            result["memoryAfterPrepare"] = SpikeMemory.snapshot()
            let (stream, continuation) = AsyncStream.makeStream(of: AnalyzerInput.self)
            // The consumer starts before the analyzer and lives until the results sequence ends,
            // which is after finalizeAndFinishThroughEndOfInput() has flushed the last final.
            resultsTask = readResults()
            try await analyzer.start(inputSequence: stream)
            self.analyzer = analyzer
            self.input = continuation
            targetFormat = format
            return true
        } catch {
            resultsTask?.cancel()
            result["outcome"] = "prepare/start failed"
            result["error"] = describe(error)
            return false
        }
    }

    func feed(_ buffer: AVAudioPCMBuffer) {
        guard let input else { return }
        if firstFedAt == nil { firstFedAt = CFAbsoluteTimeGetCurrent() }
        buffersFed += 1
        framesFedSource += Int(buffer.frameLength)
        do {
            if let targetFormat, targetFormat != buffer.format {
                if converter == nil { converter = BufferConverter(from: buffer.format, to: targetFormat) }
                guard let converter else { throw SpikeError("no converter \(buffer.format) -> \(targetFormat)") }
                yield(try converter.convert(buffer), to: input)
            } else {
                yield(buffer, to: input)
            }
        } catch {
            feedErrors += 1
            result["feedError"] = describe(error)
        }
    }

    private func yield(_ buffer: AVAudioPCMBuffer, to input: AsyncStream<AnalyzerInput>.Continuation) {
        guard buffer.frameLength > 0 else { return }
        framesFedAnalyzer += Int(buffer.frameLength)
        if case .terminated = input.yield(AnalyzerInput(buffer: buffer)) { feedErrors += 1 }
    }

    /// Ends the input, finalizes everything fed, and waits for the results sequence to end.
    func finish() async {
        if let input, let converter {
            do { yield(try converter.flush(), to: input) } catch { result["flushError"] = describe(error) }
        }
        input?.finish()
        input = nil
        inputEndedAt = CFAbsoluteTimeGetCurrent()
        let done = Gate()
        let analyzer = analyzer
        let resultsTask = resultsTask
        Task { @MainActor [weak self] in
            do { try await analyzer?.finalizeAndFinishThroughEndOfInput() }
            catch { self?.result["finalizeError"] = describe(error) }
            self?.finalizeDoneAt = CFAbsoluteTimeGetCurrent()
            await resultsTask?.value
            done.open()
        }
        let completed = await done.wait(timeout: 30)
        if !completed { result["finishTimeout"] = "results did not end within 30 s of end of input" }
        if !volatile.isEmpty { result["volatileLeftAtEnd"] = volatile }
        result["volatileCount"] = volatileCount
        result["finalCount"] = finalCount
        result["feedErrors"] = feedErrors
        result["buffersFed"] = buffersFed
        result["framesFedSource"] = framesFedSource
        result["framesFedAnalyzer"] = framesFedAnalyzer
        if let converter {
            result["converterFramesIn"] = converter.framesIn
            result["converterFramesOut"] = converter.framesOut
            result["converterEmptyOutputs"] = converter.emptyOutputs
        }
        if let targetFormat {
            let seconds = Double(framesFedAnalyzer) / targetFormat.sampleRate
            result["audioSecondsFedToAnalyzer"] = (seconds * 1000).rounded() / 1000
            // How much of the fed audio the last result covered: well under 1.0 means the tail was lost.
            if seconds > 0 { result["lastResultEndSeconds"] = (lastResultEnd * 1000).rounded() / 1000 }
        }
        result["inputEndToFinalizeDoneMs"] = msBetween(inputEndedAt, finalizeDoneAt)
        result["inputEndToResultsEndMs"] = msBetween(inputEndedAt, resultsEndedAt)
        result["resultLog"] = resultLog
        result["outcome"] = result["outcome"] ?? (transcript.isEmpty ? "ran, empty transcript" : "transcribed")
        self.analyzer = nil
    }

    private func handle(_ text: String, final: Bool, range: CMTimeRange) {
        let now = CFAbsoluteTimeGetCurrent()
        if firstTextAt == nil { firstTextAt = now }
        let end = range.end.seconds
        if end.isFinite { lastResultEnd = max(lastResultEnd, end) }
        if final {
            if firstFinalAt == nil { firstFinalAt = now }
            finals.append(text)
            volatile = ""
            finalTextAt = now
            finalCount += 1
        } else {
            if firstVolatileAt == nil { firstVolatileAt = now }
            volatile = text
            volatileCount += 1
        }
        if resultLog.count < 120 {
            resultLog.append([
                "ms": msBetween(firstFedAt, now),
                "final": final,
                "range": "\(Self.seconds(range.start))-\(Self.seconds(range.end))",
                "text": String(text.prefix(160)),
            ])
        }
        onText(SpikeText(final: finals.joined(), volatile: volatile))
    }

    private static func seconds(_ time: CMTime) -> Double {
        time.seconds.isFinite ? (time.seconds * 1000).rounded() / 1000 : -1
    }
}

private func formatName(_ format: AVAudioCommonFormat) -> String {
    switch format {
    case .pcmFormatFloat32: "float32"
    case .pcmFormatFloat64: "float64"
    case .pcmFormatInt16: "int16"
    case .pcmFormatInt32: "int32"
    default: "other(\(format.rawValue))"
    }
}

// MARK: Runs

@MainActor
enum TranscribeSpike {
    /// Capture runs up to this long, or stops on `silenceToStop` of silence after speech.
    static let maxSeconds = 10
    static let silenceToStop = 1.2

    /// Kept in the results in place of the SFSpeechRecognizer engine, which can't run here.
    static let sfSpeechNote: [String: Any] = [
        "spike": "G0.7",
        "step": "g07-sfspeechrecognizer-removed",
        "outcome": "not run: SFSpeechRecognizer.requestAuthorization from the keyboard extension kills it with "
            + "__TCC_CRASHING_DUE_TO_PRIVACY_VIOLATION__ (YapKeyboard-2026-12-04-143610.ips). The extension can't ask "
            + "for speech authorization, so SFSpeechRecognizer is out; SpeechAnalyzer needs none.",
    ]

    /// Captures through WebKit, then feeds the whole capture to each engine in turn. Saves each
    /// engine's run as soon as it finishes, so a later crash can't lose it.
    static func batch(
        host: UIView, progress: @escaping (String) -> Void, show: @escaping (String) -> Void,
        save: @escaping ([String: Any]) -> Void
    ) async {
        save(sfSpeechNote)
        show("Recording starts in a moment. Read the sentence above, then stop talking.")
        let capture = makeCapture(host: host, prefix: "transcribe", progress: progress)
        var captureResult = await capture.run()
        captureResult["step"] = "g07-batch-capture"
        save(captureResult)
        let pcm = capture.captured
        let sampleRate = capture.capturedSampleRate
        guard !pcm.isEmpty, sampleRate > 0 else {
            progress("no audio captured; skipping recognition")
            return
        }
        let buffers = SpikePCM.chunks(int16: pcm, sampleRate: sampleRate)
        var transcripts: [String] = []
        for engine in [AnalyzerEngine(module: .speechTranscriber, live: false), AnalyzerEngine(module: .dictationTranscriber, live: false)] {
            progress("▶ \(engine.name) (batch)…")
            SpikeStore.markInflight("g07-batch-\(engine.name)")
            let memory = MemorySampler()
            memory.start()
            engine.result["memoryBefore"] = SpikeMemory.snapshot()
            if await engine.prepare(progress: progress) {
                let feedStart = CFAbsoluteTimeGetCurrent()
                for buffer in buffers { engine.feed(buffer) }
                await engine.finish()
                engine.result["feedStartToFinalMs"] = msBetween(feedStart, engine.finalTextAt)
            }
            engine.result["memoryDuring"] = memory.stop()
            var run = finalize(engine: engine, mode: "batch", capture: capture)
            run["audioSeconds"] = (Double(pcm.count / 2) / Double(sampleRate) * 10).rounded() / 10
            save(run)
            SpikeStore.markInflight(nil)
            transcripts.append("\(engine.module.rawValue): \(engine.transcript.isEmpty ? "(\(engine.result["outcome"] ?? "no text"))" : engine.transcript)")
            show(transcripts.joined(separator: "\n"))
            progress(summary(run))
        }
    }

    /// Streams each PCM block into the engine while recording, showing volatile and final text.
    static func live(
        engine: AnalyzerEngine, host: UIView, progress: @escaping (String) -> Void, show: @escaping (String) -> Void,
        showText: @escaping (SpikeText) -> Void, save: @escaping ([String: Any]) -> Void
    ) async {
        let memory = MemorySampler()
        memory.start()
        engine.result["memoryBefore"] = SpikeMemory.snapshot()
        show("Preparing \(engine.module.rawValue)…")
        guard await engine.prepare(progress: progress) else {
            engine.result["memoryDuring"] = memory.stop()
            save(finalize(engine: engine, mode: "live", capture: nil))
            show("\(engine.name) can't run: \(engine.result["outcome"] ?? "?")")
            return
        }
        show("Recording starts in a moment. Read the sentence above, then stop talking.")
        engine.onText = showText
        let capture = makeCapture(host: host, prefix: "live-\(engine.name)", progress: progress)
        capture.onPCM = { data, sampleRate in
            if let buffer = SpikePCM.floatBuffer(int16: data, sampleRate: sampleRate) { engine.feed(buffer) }
        }
        capture.onRecording = { show("Recording. Read the sentence above now.") }
        var captureResult = await capture.run()
        captureResult["step"] = "g07-live-capture-\(engine.name)"
        save(captureResult)
        await engine.finish()
        engine.result["memoryDuring"] = memory.stop()
        engine.result["firstAudioToFirstTextMs"] = msBetween(capture.firstPCMAt, engine.firstTextAt)
        engine.result["firstAudioToFirstVolatileMs"] = msBetween(capture.firstPCMAt, engine.firstVolatileAt)
        engine.result["speechStartToFirstTextMs"] = msBetween(capture.firstVoicedAt, engine.firstTextAt)
        engine.result["speechStartToFirstVolatileMs"] = msBetween(capture.firstVoicedAt, engine.firstVolatileAt)
        engine.result["speechStartToFirstFinalMs"] = msBetween(capture.firstVoicedAt, engine.firstFinalAt)
        engine.result["endOfSpeechToFinalMs"] = msBetween(capture.lastVoicedAt, engine.finalTextAt)
        engine.result["recordingStopToFinalMs"] = msBetween(capture.recordingStoppedAt, engine.finalTextAt)
        engine.result["recordingStopToResultsEndMs"] = msBetween(capture.recordingStoppedAt, engine.resultsEndedAt)
        let run = finalize(engine: engine, mode: "live", capture: capture)
        save(run)
        showText(SpikeText(final: engine.finalTranscript.isEmpty ? "(\(engine.result["outcome"] ?? "no text"))" : engine.finalTranscript, volatile: ""))
        progress(summary(run))
    }

    private static func makeCapture(host: UIView, prefix: String, progress: @escaping (String) -> Void) -> WebCaptureRun {
        let capture = WebCaptureRun(
            origin: .httpsBaseURL, host: host, seconds: maxSeconds, withRecorder: false, filePrefix: prefix, progress: progress
        )
        capture.stopAfterSilence = silenceToStop
        return capture
    }

    private static func finalize(engine: AnalyzerEngine, mode: String, capture: WebCaptureRun?) -> [String: Any] {
        var run = engine.result
        run["spike"] = "G0.7"
        run["step"] = "g07-\(mode)-\(engine.name)"
        run["transcript"] = engine.transcript
        run["reference"] = SpikeReference.sentence
        if !engine.transcript.isEmpty { run["wer"] = SpikeReference.wordErrorRate(engine.transcript) }
        run["speechAuthorizationAtEnd"] = speechAuthorizationName(SFSpeechRecognizer.authorizationStatus())
        run["memoryAfter"] = SpikeMemory.snapshot()
        if let capture {
            run["capturePeakInt16"] = WebCaptureRun.int16Peak(capture.captured)
            run["captureSeconds"] = capture.capturedSampleRate > 0
                ? (Double(capture.captured.count / 2) / Double(capture.capturedSampleRate) * 1000).rounded() / 1000 : 0
            run["captureStopReason"] = capture.stopReason ?? "?"
        }
        return run
    }

    static func summary(_ r: [String: Any]) -> String {
        var lines = ["  \(r["step"] ?? "?"): \(r["outcome"] ?? "?")"]
        for key in ["assetStatusBefore", "installOutcome", "prepareMs", "captureStopReason", "captureSeconds",
                    "audioSecondsFedToAnalyzer", "lastResultEndSeconds", "feedErrors",
                    "speechStartToFirstVolatileMs", "speechStartToFirstFinalMs", "endOfSpeechToFinalMs",
                    "recordingStopToResultsEndMs", "feedStartToFinalMs", "wer"] {
            if let value = r[key], !(value is NSNull) { lines.append("  \(key): \(value)") }
        }
        if let error = r["error"] ?? r["installError"] ?? r["resultsError"] ?? r["finalizeError"] { lines.append("  error: \(error)") }
        if let memory = r["memoryDuring"] as? [String: Any] { lines.append("  mem peak \(memory["peakFootprintMB"] ?? "?") MB, min avail \(memory["minAvailableMB"] ?? "?") MB") }
        return lines.joined(separator: "\n")
    }
}
