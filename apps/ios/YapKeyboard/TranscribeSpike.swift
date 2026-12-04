// SPIKE G0.7 ONLY (docs/plans/ios-direction.md §4.3 b). Not for merge.
//
// Asks whether Apple's on-device recognizer runs inside the keyboard extension, fed by the
// WebKit capture G0.6 proved. The app's Parakeet model can't load in the keyboard's budget.
// Engines, in order: SpeechAnalyzer + SpeechTranscriber, SpeechAnalyzer + DictationTranscriber,
// then SFSpeechRecognizer with requiresOnDeviceRecognition. The analyzer engines run before
// anything asks for speech authorization, so the results show whether they need it.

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

/// Streaming sample-rate / format conversion into the analyzer's format.
final class BufferConverter {
    private let converter: AVAudioConverter
    let target: AVAudioFormat

    init?(from source: AVAudioFormat, to target: AVAudioFormat) {
        guard let converter = AVAudioConverter(from: source, to: target) else { return nil }
        self.converter = converter
        self.target = target
    }

    func convert(_ buffer: AVAudioPCMBuffer) throws -> AVAudioPCMBuffer {
        let ratio = target.sampleRate / buffer.format.sampleRate
        let capacity = AVAudioFrameCount((Double(buffer.frameLength) * ratio).rounded(.up)) + 64
        guard let out = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else {
            throw SpikeError("could not allocate converted buffer")
        }
        final class Fed: @unchecked Sendable { var done = false }
        let fed = Fed()
        var error: NSError?
        let status = converter.convert(to: out, error: &error) { _, outStatus in
            if fed.done {
                outStatus.pointee = .noDataNow
                return nil
            }
            fed.done = true
            outStatus.pointee = .haveData
            return buffer
        }
        if status == .error { throw error ?? SpikeError("AVAudioConverter error") }
        return out
    }
}

// MARK: Engines

@MainActor
protocol SpikeEngine: AnyObject {
    var name: String { get }
    var result: [String: Any] { get set }
    var transcript: String { get }
    var firstTextAt: CFAbsoluteTime? { get }
    var finalTextAt: CFAbsoluteTime? { get }
    var onText: (String) -> Void { get set }
    /// Probes, authorization, assets, model load. False means it can't run; `result` says why.
    func prepare(progress: @escaping (String) -> Void) async -> Bool
    func feed(_ buffer: AVAudioPCMBuffer)
    /// Ends the input and waits for the final text.
    func finish() async
}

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

@MainActor
final class AnalyzerEngine: SpikeEngine {
    enum Module: String {
        case speechTranscriber = "speechtranscriber"
        case dictationTranscriber = "dictationtranscriber"
    }

    let module: Module
    let live: Bool
    var name: String { "analyzer-\(module.rawValue)" }
    var result: [String: Any] = [:]
    var onText: (String) -> Void = { _ in }
    private(set) var firstTextAt: CFAbsoluteTime?
    private(set) var finalTextAt: CFAbsoluteTime?
    private var finals: [String] = []
    private var volatile = ""
    private var analyzer: SpeechAnalyzer?
    private var input: AsyncStream<AnalyzerInput>.Continuation?
    private var targetFormat: AVAudioFormat?
    private var converter: BufferConverter?
    private var resultsTask: Task<Void, Never>?
    private var feedErrors = 0
    private var partials = 0

    var transcript: String { (finals + [volatile]).joined().trimmingCharacters(in: .whitespacesAndNewlines) }

    init(module: Module, live: Bool) {
        self.module = module
        self.live = live
    }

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
            let transcriber = SpeechTranscriber(locale: locale, preset: live ? .progressiveTranscription : .transcription)
            speechModule = transcriber
            readResults = { [weak self] in
                Task { @MainActor in
                    do {
                        for try await item in transcriber.results { self?.handle(String(item.text.characters), final: item.isFinal) }
                    } catch { self?.result["resultsError"] = describe(error) }
                }
            }
        case .dictationTranscriber:
            let supported = await DictationTranscriber.supportedLocales
            let installed = await DictationTranscriber.installedLocales
            result["supportedLocaleCount"] = supported.count
            result["installedLocales"] = installed.map(\.identifier)
            locale = await DictationTranscriber.supportedLocale(equivalentTo: Locale.current) ?? Locale(identifier: "en_US")
            let transcriber = DictationTranscriber(locale: locale, preset: live ? .progressiveShortDictation : .shortDictation)
            speechModule = transcriber
            readResults = { [weak self] in
                Task { @MainActor in
                    do {
                        for try await item in transcriber.results { self?.handle(String(item.text.characters), final: item.isFinal) }
                    } catch { self?.result["resultsError"] = describe(error) }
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
        result["analyzerFormat"] = format.map { "\($0.sampleRate) Hz, \($0.channelCount) ch, \($0.commonFormat.rawValue)" } ?? "nil"
        let analyzer = SpeechAnalyzer(modules: [speechModule])
        let start = CFAbsoluteTimeGetCurrent()
        do {
            try await analyzer.prepareToAnalyze(in: format)
            result["prepareMs"] = msBetween(start, CFAbsoluteTimeGetCurrent())
            result["memoryAfterPrepare"] = SpikeMemory.snapshot()
            let (stream, continuation) = AsyncStream.makeStream(of: AnalyzerInput.self)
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
        do {
            if let targetFormat, targetFormat != buffer.format {
                if converter == nil { converter = BufferConverter(from: buffer.format, to: targetFormat) }
                guard let converter else { throw SpikeError("no converter \(buffer.format) -> \(targetFormat)") }
                input.yield(AnalyzerInput(buffer: try converter.convert(buffer)))
            } else {
                input.yield(AnalyzerInput(buffer: buffer))
            }
        } catch {
            feedErrors += 1
            result["feedError"] = describe(error)
        }
    }

    func finish() async {
        input?.finish()
        input = nil
        let done = Gate()
        let analyzer = analyzer
        let resultsTask = resultsTask
        Task { @MainActor [weak self] in
            do { try await analyzer?.finalizeAndFinishThroughEndOfInput() }
            catch { self?.result["finalizeError"] = describe(error) }
            await resultsTask?.value
            done.open()
        }
        let completed = await done.wait(timeout: 30)
        if !completed { result["finishTimeout"] = "no end of results within 30 s" }
        if finalTextAt == nil, !transcript.isEmpty { finalTextAt = CFAbsoluteTimeGetCurrent() }
        result["partialCount"] = partials
        result["feedErrors"] = feedErrors
        result["outcome"] = result["outcome"] ?? (transcript.isEmpty ? "ran, empty transcript" : "transcribed")
        self.analyzer = nil
    }

    private func handle(_ text: String, final: Bool) {
        if firstTextAt == nil { firstTextAt = CFAbsoluteTimeGetCurrent() }
        if final {
            finals.append(text)
            volatile = ""
            finalTextAt = CFAbsoluteTimeGetCurrent()
        } else {
            volatile = text
            partials += 1
        }
        onText(transcript)
    }
}

@MainActor
final class SFSpeechEngine: SpikeEngine {
    let live: Bool
    let name = "sfspeechrecognizer-ondevice"
    var result: [String: Any] = [:]
    var onText: (String) -> Void = { _ in }
    private(set) var transcript = ""
    private(set) var firstTextAt: CFAbsoluteTime?
    private(set) var finalTextAt: CFAbsoluteTime?
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?
    private var recognizer: SFSpeechRecognizer?
    private let ended = Gate()
    private var partials = 0

    init(live: Bool) { self.live = live }

    func prepare(progress: @escaping (String) -> Void) async -> Bool {
        let before = SFSpeechRecognizer.authorizationStatus()
        result["authorizationBefore"] = speechAuthorizationName(before)
        if before == .notDetermined {
            progress("\(name): requesting speech authorization (watch for a prompt)…")
            let start = CFAbsoluteTimeGetCurrent()
            let status = await awaitCallback(timeout: 30) { (done: @escaping @Sendable (SFSpeechRecognizerAuthorizationStatus) -> Void) in
                SFSpeechRecognizer.requestAuthorization { done($0) }
            }
            result["requestAuthorization"] = status.map(speechAuthorizationName) ?? "no callback within 30 s"
            result["requestAuthorizationMs"] = msBetween(start, CFAbsoluteTimeGetCurrent())
        }
        let after = SFSpeechRecognizer.authorizationStatus()
        result["authorizationAfter"] = speechAuthorizationName(after)

        let locale = Locale.current
        guard let recognizer = SFSpeechRecognizer(locale: locale) ?? SFSpeechRecognizer(locale: Locale(identifier: "en-US")) else {
            result["outcome"] = "SFSpeechRecognizer(locale:) returned nil"
            return false
        }
        self.recognizer = recognizer
        result["locale"] = recognizer.locale.identifier
        result["isAvailable"] = recognizer.isAvailable
        result["supportsOnDeviceRecognition"] = recognizer.supportsOnDeviceRecognition
        progress("\(name): auth \(speechAuthorizationName(after)), available \(recognizer.isAvailable), on-device \(recognizer.supportsOnDeviceRecognition)")
        guard after == .authorized else {
            result["outcome"] = "not authorized (\(speechAuthorizationName(after)))"
            return false
        }

        let request = SFSpeechAudioBufferRecognitionRequest()
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = live
        request.addsPunctuation = true
        request.taskHint = .dictation
        self.request = request
        task = Self.startTask(recognizer: recognizer, request: request) { [weak self] text, isFinal, error in
            Task { @MainActor in self?.handle(text: text, isFinal: isFinal, error: error) }
        }
        result["memoryAfterPrepare"] = SpikeMemory.snapshot()
        return true
    }

    /// Nonisolated so the result handler isn't inferred main-actor (it's called on a private queue).
    nonisolated private static func startTask(
        recognizer: SFSpeechRecognizer, request: SFSpeechAudioBufferRecognitionRequest,
        handler: @escaping @Sendable (String?, Bool, [String: String]?) -> Void
    ) -> SFSpeechRecognitionTask {
        recognizer.recognitionTask(with: request) { result, error in
            let text = result?.bestTranscription.formattedString
            let isFinal = result?.isFinal ?? false
            let failure = error.map { error -> [String: String] in
                let ns = error as NSError
                return ["domain": ns.domain, "code": "\(ns.code)", "message": ns.localizedDescription]
            }
            handler(text, isFinal, failure)
        }
    }

    func feed(_ buffer: AVAudioPCMBuffer) { request?.append(buffer) }

    func finish() async {
        request?.endAudio()
        if request != nil, !(await ended.wait(timeout: 20)) { result["finishTimeout"] = "no final result within 20 s" }
        if finalTextAt == nil, !transcript.isEmpty { finalTextAt = CFAbsoluteTimeGetCurrent() }
        result["partialCount"] = partials
        result["outcome"] = result["outcome"] ?? (transcript.isEmpty ? "ran, empty transcript" : "transcribed")
        task = nil
        request = nil
    }

    private func handle(text: String?, isFinal: Bool, error: [String: String]?) {
        if let text {
            if firstTextAt == nil { firstTextAt = CFAbsoluteTimeGetCurrent() }
            transcript = text
            if !isFinal { partials += 1 }
            onText(text)
        }
        if isFinal {
            finalTextAt = CFAbsoluteTimeGetCurrent()
            ended.open()
        }
        if let error {
            result["error"] = error
            result["outcome"] = "recognition error"
            ended.open()
        }
    }
}

// MARK: Runs

@MainActor
enum TranscribeSpike {
    static let seconds = 7

    /// Captures through WebKit, then feeds the whole capture to each engine in turn.
    static func batch(host: UIView, progress: @escaping (String) -> Void, show: @escaping (String) -> Void) async -> [[String: Any]] {
        show("Read aloud when recording starts:\n\"\(SpikeReference.sentence)\"")
        let capture = WebCaptureRun(origin: .httpsBaseURL, host: host, seconds: seconds, withRecorder: false, filePrefix: "transcribe", progress: progress)
        var captureResult = await capture.run()
        captureResult["step"] = "g07-batch-capture"
        let pcm = capture.captured
        let sampleRate = capture.capturedSampleRate
        var runs = [captureResult]
        guard !pcm.isEmpty, sampleRate > 0 else {
            progress("no audio captured; skipping recognition")
            return runs
        }
        let buffers = SpikePCM.chunks(int16: pcm, sampleRate: sampleRate)
        var transcripts: [String] = []
        let engines: [any SpikeEngine] = [
            AnalyzerEngine(module: .speechTranscriber, live: false),
            AnalyzerEngine(module: .dictationTranscriber, live: false),
            SFSpeechEngine(live: false),
        ]
        for engine in engines {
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
                engine.result["recordingStopToFinalMs"] = msBetween(capture.recordingStoppedAt, engine.finalTextAt)
            }
            engine.result["memoryDuring"] = memory.stop()
            var run = finalize(engine: engine, mode: "batch", capture: capture)
            run["audioSeconds"] = (Double(pcm.count / 2) / Double(sampleRate) * 10).rounded() / 10
            runs.append(run)
            SpikeStore.markInflight(nil)
            transcripts.append("\(engine.name): \(engine.transcript.isEmpty ? "(\(engine.result["outcome"] ?? "no text"))" : engine.transcript)")
            show(transcripts.joined(separator: "\n"))
            progress(summary(run))
        }
        return runs
    }

    /// Streams each PCM block into the engine while recording, showing partial text.
    static func live(engine: any SpikeEngine, host: UIView, progress: @escaping (String) -> Void, show: @escaping (String) -> Void) async -> [[String: Any]] {
        let memory = MemorySampler()
        memory.start()
        engine.result["memoryBefore"] = SpikeMemory.snapshot()
        show("Preparing \(engine.name)…")
        guard await engine.prepare(progress: progress) else {
            engine.result["memoryDuring"] = memory.stop()
            let run = finalize(engine: engine, mode: "live", capture: nil)
            show("\(engine.name) can't run: \(engine.result["outcome"] ?? "?")")
            return [run]
        }
        show("Read aloud now:\n\"\(SpikeReference.sentence)\"")
        engine.onText = { text in show("LIVE \(engine.name):\n\(text)") }
        let capture = WebCaptureRun(origin: .httpsBaseURL, host: host, seconds: seconds, withRecorder: false, filePrefix: "live-\(engine.name)", progress: progress)
        capture.onPCM = { data, sampleRate in
            if let buffer = SpikePCM.floatBuffer(int16: data, sampleRate: sampleRate) { engine.feed(buffer) }
        }
        var captureResult = await capture.run()
        captureResult["step"] = "g07-live-capture-\(engine.name)"
        await engine.finish()
        engine.result["memoryDuring"] = memory.stop()
        engine.result["recordingStopToFinalMs"] = msBetween(capture.recordingStoppedAt, engine.finalTextAt)
        engine.result["lastVoicedToFinalMs"] = msBetween(capture.lastVoicedAt, engine.finalTextAt)
        engine.result["firstAudioToFirstTextMs"] = msBetween(capture.firstPCMAt, engine.firstTextAt)
        let run = finalize(engine: engine, mode: "live", capture: capture)
        show("FINAL \(engine.name):\n\(engine.transcript.isEmpty ? "(\(engine.result["outcome"] ?? "no text"))" : engine.transcript)")
        progress(summary(run))
        return [captureResult, run]
    }

    private static func finalize(engine: any SpikeEngine, mode: String, capture: WebCaptureRun?) -> [String: Any] {
        var run = engine.result
        run["spike"] = "G0.7"
        run["step"] = "g07-\(mode)-\(engine.name)"
        run["transcript"] = engine.transcript
        run["reference"] = SpikeReference.sentence
        if !engine.transcript.isEmpty { run["wer"] = SpikeReference.wordErrorRate(engine.transcript) }
        run["speechAuthorizationAtEnd"] = speechAuthorizationName(SFSpeechRecognizer.authorizationStatus())
        run["memoryAfter"] = SpikeMemory.snapshot()
        if let capture { run["capturePeakInt16"] = WebCaptureRun.int16Peak(capture.captured) }
        return run
    }

    static func summary(_ r: [String: Any]) -> String {
        var lines = ["  \(r["step"] ?? "?"): \(r["outcome"] ?? "?")"]
        for key in ["assetStatusBefore", "installOutcome", "authorizationAfter", "requestAuthorization", "prepareMs",
                    "feedStartToFinalMs", "recordingStopToFinalMs", "lastVoicedToFinalMs", "firstAudioToFirstTextMs", "wer"] {
            if let value = r[key], !(value is NSNull) { lines.append("  \(key): \(value)") }
        }
        if let error = r["error"] ?? r["installError"] ?? r["resultsError"] ?? r["finalizeError"] { lines.append("  error: \(error)") }
        if let memory = r["memoryDuring"] as? [String: Any] { lines.append("  mem peak \(memory["peakFootprintMB"] ?? "?") MB, min avail \(memory["minAvailableMB"] ?? "?") MB") }
        return lines.joined(separator: "\n")
    }
}
