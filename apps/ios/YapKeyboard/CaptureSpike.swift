// SPIKE G0.6 ONLY (docs/plans/ios-direction.md §12). Not for merge.
//
// Asks whether the keyboard extension can capture audio itself, two ways:
//   1. WebKit: an offscreen WKWebView calls getUserMedia and streams PCM back over a script
//      message handler. Tried with an https://localhost base URL and with a custom scheme handler.
//   2. Native: AVAudioSession + AVAudioEngine inside the extension, expected to fail.
// Every run appends to <App Group>/G06/results.json and logs through os_log (category "G0.6"),
// so the result can be pulled with `devicectl device copy from` without touching the phone.

import AVFoundation
import Darwin
import UIKit
import WebKit
import os
import YapCore

private let spikeLog = Logger(subsystem: "dev.yapstack.app.keyboard", category: "G0.6")

// MARK: Memory

enum SpikeMemory {
    /// The number jetsam judges: the extension process's physical footprint.
    static func footprint() -> UInt64 {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        return result == KERN_SUCCESS ? info.phys_footprint : 0
    }

    /// Headroom before this process hits its jetsam limit.
    static func available() -> UInt64 { UInt64(os_proc_available_memory()) }

    static func snapshot() -> [String: Any] {
        let footprint = footprint()
        let available = available()
        return ["footprintMB": mb(footprint), "availableMB": mb(available), "impliedLimitMB": mb(footprint + available)]
    }

    static func mb(_ bytes: UInt64) -> Double { (Double(bytes) / 1_048_576 * 10).rounded() / 10 }
}

/// Samples footprint every 100 ms while a step runs.
@MainActor
final class MemorySampler {
    private var timer: Timer?
    private(set) var peakFootprint: UInt64 = 0
    private(set) var minAvailable: UInt64 = .max
    private var samples = 0

    func start() {
        sample()
        let timer = Timer(timeInterval: 0.1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.sample() }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    func stop() -> [String: Any] {
        timer?.invalidate()
        timer = nil
        sample()
        return [
            "peakFootprintMB": SpikeMemory.mb(peakFootprint),
            "minAvailableMB": SpikeMemory.mb(minAvailable == .max ? 0 : minAvailable),
            "samples": samples,
        ]
    }

    private func sample() {
        samples += 1
        peakFootprint = max(peakFootprint, SpikeMemory.footprint())
        minAvailable = min(minAvailable, SpikeMemory.available())
    }
}

// MARK: Results store

@MainActor
enum SpikeStore {
    static var directory: URL? {
        AppGroup.containerURL()?.appendingPathComponent("G06", isDirectory: true)
    }

    static var resultsURL: URL? { directory?.appendingPathComponent("results.json") }
    private static var inflightURL: URL? { directory?.appendingPathComponent("inflight.json") }

    /// devicectl can only read the App Group's Library folder, so each open copies the results there.
    static func exportForPull() -> String {
        guard let directory, let container = AppGroup.containerURL() else { return "export: no App Group" }
        let target = container.appendingPathComponent("Library/Caches/G06-export", isDirectory: true)
        let fm = FileManager.default
        try? fm.removeItem(at: target)
        do {
            try fm.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
            try fm.copyItem(at: directory, to: target)
            return "export: copied to Library/Caches/G06-export"
        } catch {
            return "export failed: \(error)"
        }
    }

    static func ensureDirectory() throws {
        guard let directory else { throw SpikeError("App Group unreachable (Full Access off?)") }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    static func load() -> [String: Any] {
        guard
            let url = resultsURL, let data = try? Data(contentsOf: url),
            let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return ["spike": "G0.6", "runs": [Any]()] }
        return object
    }

    static func append(run: [String: Any]) {
        var results = load()
        var runs = results["runs"] as? [Any] ?? []
        runs.append(run)
        results["runs"] = runs
        results["updatedAt"] = ISO8601DateFormatter().string(from: Date())
        write(results, to: resultsURL)
        if let data = try? JSONSerialization.data(withJSONObject: run, options: [.sortedKeys]),
           let text = String(data: data, encoding: .utf8) {
            spikeLog.notice("G0.6 run: \(text, privacy: .public)")
        }
    }

    /// Marks a step as running, so a jetsam kill shows up on the next launch.
    static func markInflight(_ step: String?) {
        var body: [String: Any] = ["step": step ?? NSNull()]
        if step != nil {
            body["startedAt"] = ISO8601DateFormatter().string(from: Date())
            body["memory"] = SpikeMemory.snapshot()
        }
        write(body, to: inflightURL)
    }

    /// Records a step that never finished: the extension died (likely jetsam) mid-run.
    static func reportUnfinishedStep() -> String? {
        guard
            let url = inflightURL, let data = try? Data(contentsOf: url),
            let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            let step = object["step"] as? String
        else { return nil }
        append(run: [
            "step": step,
            "outcome": "process died mid-step (jetsam or crash); see device crash logs (JetsamEvent-*.ips)",
            "inflight": object,
        ])
        markInflight(nil)
        return step
    }

    static func write(_ object: [String: Any], to url: URL?) {
        guard let url else { return }
        do {
            try ensureDirectory()
            let data = try JSONSerialization.data(withJSONObject: object, options: [.prettyPrinted, .sortedKeys])
            try data.write(to: url, options: .atomic)
        } catch {
            spikeLog.error("G0.6 write failed: \(String(describing: error), privacy: .public)")
        }
    }

    static func save(_ data: Data, name: String) -> String? {
        guard let url = directory?.appendingPathComponent(name) else { return nil }
        do {
            try ensureDirectory()
            try data.write(to: url, options: .atomic)
            return "G06/\(name)"
        } catch {
            return nil
        }
    }
}

struct SpikeError: Error, CustomStringConvertible {
    let description: String
    init(_ description: String) { self.description = description }
}

func wav(int16 pcm: Data, sampleRate: Int, channels: Int = 1) -> Data {
    var data = Data()
    func u32(_ v: UInt32) { withUnsafeBytes(of: v.littleEndian) { data.append(contentsOf: $0) } }
    func u16(_ v: UInt16) { withUnsafeBytes(of: v.littleEndian) { data.append(contentsOf: $0) } }
    data.append(contentsOf: Array("RIFF".utf8)); u32(UInt32(36 + pcm.count))
    data.append(contentsOf: Array("WAVE".utf8))
    data.append(contentsOf: Array("fmt ".utf8)); u32(16); u16(1); u16(UInt16(channels))
    u32(UInt32(sampleRate)); u32(UInt32(sampleRate * channels * 2)); u16(UInt16(channels * 2)); u16(16)
    data.append(contentsOf: Array("data".utf8)); u32(UInt32(pcm.count))
    data.append(pcm)
    return data
}

private func ms(since start: CFAbsoluteTime) -> Double {
    ((CFAbsoluteTimeGetCurrent() - start) * 10_000).rounded() / 10
}

// MARK: WebKit capture

enum WebOrigin: String {
    /// loadHTMLString with baseURL https://localhost/.
    case httpsBaseURL = "web-https-baseurl"
    /// A WKURLSchemeHandler serving yapspike://local/index.html.
    case customScheme = "web-custom-scheme"
}

@MainActor
final class WebCaptureRun: NSObject, WKScriptMessageHandler, WKUIDelegate, WKNavigationDelegate, WKURLSchemeHandler {
    static let scheme = "yapspike"
    /// A block whose peak clears this counts as voiced, for end-of-speech timing.
    static let voicedPeak = 0.02

    private let origin: WebOrigin
    private let host: UIView
    private let seconds: Int
    private let withRecorder: Bool
    private let filePrefix: String
    private let progress: (String) -> Void
    /// Every PCM block (mono Int16 LE) as it arrives, for live recognition.
    var onPCM: ((Data, Int) -> Void)?
    /// Called once getUserMedia resolves and audio is flowing.
    var onRecording: (() -> Void)?
    /// Stops the capture this long after the last voiced block, once speech has started. Nil runs
    /// the full `seconds`.
    var stopAfterSilence: Double?
    private(set) var stopReason: String?
    private(set) var firstVoicedAt: CFAbsoluteTime?
    private var stopRequested = false
    private var receivedFrames = 0
    /// The whole capture as mono Int16 LE, kept after the run for batch recognition.
    private(set) var captured = Data()
    private(set) var capturedSampleRate = 0
    private(set) var firstPCMAt: CFAbsoluteTime?
    private(set) var lastVoicedAt: CFAbsoluteTime?
    private(set) var recordingStoppedAt: CFAbsoluteTime?
    private var webView: WKWebView?
    private var start: CFAbsoluteTime = 0
    private var result: [String: Any] = [:]
    private var events: [String] = []
    private var pcm = Data()
    private var sampleRate = 0
    private var firstPCMMs: Double?
    private var firstNonZeroMs: Double?
    private var peak = 0.0
    private let memory = MemorySampler()
    private var continuation: CheckedContinuation<Void, Never>?
    private var timeout: Task<Void, Never>?

    init(
        origin: WebOrigin, host: UIView, seconds: Int = 5, withRecorder: Bool = true, filePrefix: String = "",
        progress: @escaping (String) -> Void
    ) {
        self.origin = origin
        self.host = host
        self.seconds = seconds
        self.withRecorder = withRecorder
        self.filePrefix = filePrefix
        self.progress = progress
    }

    /// Per-run file names, so a later run never overwrites an earlier one.
    private lazy var stamp: String = {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyyMMdd-HHmmss"
        return formatter.string(from: Date()) + (filePrefix.isEmpty ? "" : "-\(filePrefix)")
    }()

    func run() async -> [String: Any] {
        start = CFAbsoluteTimeGetCurrent()
        result["step"] = origin.rawValue
        result["memoryBefore"] = SpikeMemory.snapshot()
        memory.start()
        await withCheckedContinuation { continuation in
            self.continuation = continuation
            load()
            timeout = Task { @MainActor [weak self] in
                try? await Task.sleep(for: .seconds((self?.seconds ?? 5) + 15))
                guard !Task.isCancelled else { return }
                self?.finish(outcome: "timeout: no 'done' from the page within the run + 15 s")
            }
        }
        return result
    }

    private func load() {
        let configuration = WKWebViewConfiguration()
        configuration.allowsInlineMediaPlayback = true
        configuration.mediaTypesRequiringUserActionForPlayback = []
        configuration.userContentController.add(WeakMessageHandler(self), name: "spike")
        if origin == .customScheme {
            configuration.setURLSchemeHandler(self, forURLScheme: Self.scheme)
        }
        // Must sit in the hierarchy (WebKit throttles detached views) but stay out of sight.
        let webView = WKWebView(frame: CGRect(x: 0, y: 0, width: 2, height: 2), configuration: configuration)
        webView.alpha = 0.01
        webView.isUserInteractionEnabled = false
        webView.uiDelegate = self
        webView.navigationDelegate = self
        host.addSubview(webView)
        self.webView = webView
        note("webview created")
        switch origin {
        case .httpsBaseURL:
            webView.loadHTMLString(Self.page, baseURL: URL(string: "https://localhost/"))
        case .customScheme:
            webView.load(URLRequest(url: URL(string: "\(Self.scheme)://local/index.html")!))
        }
    }

    private func note(_ event: String) {
        let line = "\(ms(since: start)) ms: \(event)"
        events.append(line)
        spikeLog.notice("G0.6 \(self.origin.rawValue, privacy: .public) \(line, privacy: .public)")
    }

    private func finish(outcome: String) {
        guard let continuation else { return }
        self.continuation = nil
        timeout?.cancel()
        result["outcome"] = outcome
        result["events"] = events
        result["memoryDuring"] = memory.stop()
        result["pcmBytes"] = pcm.count
        result["sampleRate"] = sampleRate
        result["receivedFrames"] = receivedFrames
        if let pageFrames = (result["page"] as? [String: Any])?["frames"] as? NSNumber {
            // Frames the page processed minus frames that reached Swift: anything above 0 was dropped.
            result["droppedFrames"] = pageFrames.intValue - receivedFrames
        }
        if let stopAfterSilence { result["stopAfterSilenceS"] = stopAfterSilence }
        result["stopReason"] = stopReason ?? NSNull()
        if let firstVoicedAt { result["firstVoicedBlockMs"] = ((firstVoicedAt - start) * 10_000).rounded() / 10 }
        result["peakLevel"] = (peak * 1000).rounded() / 1000
        result["tapToFirstPCMms"] = firstPCMMs ?? NSNull()
        result["tapToFirstNonZeroPCMms"] = firstNonZeroMs ?? NSNull()
        if recordingStoppedAt == nil { recordingStoppedAt = CFAbsoluteTimeGetCurrent() }
        if !pcm.isEmpty, sampleRate > 0 {
            result["pcmFile"] = SpikeStore.save(wav(int16: pcm, sampleRate: sampleRate), name: "\(stamp)-\(origin.rawValue).wav") ?? NSNull()
            // Checks the saved samples themselves, not the page's float peak.
            let int16Peak = Self.int16Peak(pcm)
            result["wavInt16Peak"] = int16Peak
            result["wavPeakLevel"] = (Double(int16Peak) / 32767 * 1000).rounded() / 1000
        }
        if let lastVoicedAt { result["lastVoicedBlockMs"] = ((lastVoicedAt - start) * 10_000).rounded() / 10 }
        captured = pcm
        capturedSampleRate = sampleRate
        webView?.configuration.userContentController.removeScriptMessageHandler(forName: "spike")
        webView?.stopLoading()
        webView?.removeFromSuperview()
        webView = nil
        pcm = Data()
        result["memoryAfter"] = SpikeMemory.snapshot()
        continuation.resume()
    }

    // MARK: WKScriptMessageHandler

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let body = message.body as? [String: Any], let type = body["type"] as? String else { return }
        switch type {
        case "pcm":
            if let b64 = body["b64"] as? String, let data = Data(base64Encoded: b64) {
                if firstPCMMs == nil {
                    firstPCMMs = ms(since: start)
                    note("first PCM block")
                    progress("recording… first audio at \(Int(firstPCMMs ?? 0)) ms")
                }
                pcm.append(data)
                receivedFrames += data.count / 2
                if firstPCMAt == nil { firstPCMAt = CFAbsoluteTimeGetCurrent() }
                if sampleRate > 0 { onPCM?(data, sampleRate) }
            }
            if let blockPeak = body["peak"] as? Double {
                peak = max(peak, blockPeak)
                if blockPeak > 0, firstNonZeroMs == nil { firstNonZeroMs = ms(since: start) }
                let now = CFAbsoluteTimeGetCurrent()
                if blockPeak >= Self.voicedPeak {
                    if firstVoicedAt == nil { firstVoicedAt = now }
                    lastVoicedAt = now
                } else if let stopAfterSilence, let lastVoicedAt, !stopRequested, now - lastVoicedAt >= stopAfterSilence {
                    stopRequested = true
                    note("\(stopAfterSilence) s of silence after speech: stopping")
                    webView?.evaluateJavaScript("stopNow()") { _, _ in }
                }
            }
        case "recording":
            let mime = body["mime"] as? String ?? "?"
            result["mediaRecorderMime"] = mime
            if let b64 = body["b64"] as? String, let data = Data(base64Encoded: b64) {
                let ext = mime.contains("webm") ? "webm" : mime.contains("mp4") ? "m4a" : "bin"
                result["mediaRecorderBytes"] = data.count
                result["mediaRecorderFile"] = SpikeStore.save(data, name: "\(stamp)-\(origin.rawValue)-mediarecorder.\(ext)") ?? NSNull()
            }
        case "done":
            var page = body
            page.removeValue(forKey: "type")
            result["page"] = page
            note("done")
            finish(outcome: (body["ok"] as? Bool) == true ? "recorded" : "page reported failure")
        case "error":
            note("error \(body)")
            var errors = result["pageErrors"] as? [Any] ?? []
            var entry = body
            entry.removeValue(forKey: "type")
            errors.append(entry)
            result["pageErrors"] = errors
            if body["fatal"] as? Bool == true { finish(outcome: "failed at \(body["stage"] ?? "?")") }
        default:
            var entry = body
            entry.removeValue(forKey: "type")
            entry["swiftMs"] = ms(since: start)
            result[type] = entry
            note(type)
            if type == "ctx" { sampleRate = (body["sampleRate"] as? NSNumber)?.intValue ?? 0 }
            if type == "gum" {
                progress(stopAfterSilence.map { "recording: up to \(seconds) s, stops after \($0) s of silence…" } ?? "recording \(seconds) s…")
                onRecording?()
            }
            if type == "stopped" {
                recordingStoppedAt = CFAbsoluteTimeGetCurrent()
                stopReason = body["reason"] as? String
            }
        }
    }

    // MARK: WKUIDelegate

    func webView(
        _ webView: WKWebView,
        requestMediaCapturePermissionFor origin: WKSecurityOrigin,
        initiatedByFrame frame: WKFrameInfo,
        type: WKMediaCaptureType,
        decisionHandler: @escaping @MainActor (WKPermissionDecision) -> Void
    ) {
        note("requestMediaCapturePermission origin=\(origin.protocol)://\(origin.host) type=\(type.rawValue) -> grant")
        result["permissionDelegateCalled"] = true
        decisionHandler(.grant)
    }

    // MARK: WKNavigationDelegate

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        note("page loaded")
        webView.evaluateJavaScript("run(\(seconds), \(withRecorder))") { [weak self] _, error in
            if let error { MainActor.assumeIsolated { self?.note("evaluate run() error: \(error)") } }
        }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: any Error) {
        finish(outcome: "navigation failed: \(error)")
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: any Error) {
        finish(outcome: "provisional navigation failed: \(error)")
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        note("web content process terminated")
        finish(outcome: "web content process terminated")
    }

    // MARK: WKURLSchemeHandler

    func webView(_ webView: WKWebView, start urlSchemeTask: any WKURLSchemeTask) {
        let data = Data(Self.page.utf8)
        let response = HTTPURLResponse(
            url: urlSchemeTask.request.url!, statusCode: 200, httpVersion: "HTTP/1.1",
            headerFields: ["Content-Type": "text/html; charset=utf-8", "Content-Length": "\(data.count)"]
        )!
        urlSchemeTask.didReceive(response)
        urlSchemeTask.didReceive(data)
        urlSchemeTask.didFinish()
    }

    func webView(_ webView: WKWebView, stop urlSchemeTask: any WKURLSchemeTask) {}

    static func int16Peak(_ pcm: Data) -> Int {
        pcm.withUnsafeBytes { raw in
            var peak = 0
            for offset in stride(from: 0, to: raw.count - 1, by: 2) {
                peak = max(peak, abs(Int(raw.loadUnaligned(fromByteOffset: offset, as: Int16.self))))
            }
            return peak
        }
    }

    // MARK: Page

    static let page = #"""
    <!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width"></head>
    <body><script>
    const post = (o) => window.webkit.messageHandlers.spike.postMessage(o);
    function b64(buf) {
      const bytes = new Uint8Array(buf); let s = '';
      for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
      return btoa(s);
    }
    let stopResolve = null;
    function stopNow() { if (stopResolve) stopResolve('silence'); }
    async function run(seconds, withRecorder) {
      const t0 = performance.now();
      const at = () => Math.round(performance.now() - t0);
      post({type: 'env', secure: window.isSecureContext, origin: location.origin,
            hasMediaDevices: !!navigator.mediaDevices,
            hasGetUserMedia: !!(navigator.mediaDevices && navigator.mediaDevices.getUserMedia),
            hasMediaRecorder: typeof MediaRecorder !== 'undefined', ua: navigator.userAgent});
      if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
        post({type: 'error', fatal: true, stage: 'mediaDevices', message: 'navigator.mediaDevices.getUserMedia unavailable'});
        return;
      }
      let stream;
      try { stream = await navigator.mediaDevices.getUserMedia({audio: true}); }
      catch (e) { post({type: 'error', fatal: true, stage: 'getUserMedia', name: e.name, message: e.message, ms: at()}); return; }
      const track = stream.getAudioTracks()[0];
      post({type: 'gum', ms: at(), trackCount: stream.getAudioTracks().length,
            label: track && track.label, readyState: track && track.readyState, muted: track && track.muted,
            settings: track ? JSON.stringify(track.getSettings()) : null});
      if (track) { track.onended = () => post({type: 'error', stage: 'track', message: 'track ended', ms: at()});
                   track.onmute = () => post({type: 'error', stage: 'track', message: 'track muted', ms: at()}); }

      let recorder = null, chunks = [], firstChunkMs = null, recorded = null;
      if (withRecorder) try {
        recorder = new MediaRecorder(stream);
        recorder.ondataavailable = (e) => { if (e.data && e.data.size > 0) { if (firstChunkMs === null) firstChunkMs = at(); chunks.push(e.data); } };
        recorded = new Promise((resolve) => { recorder.onstop = resolve; });
        recorder.start(250);
      } catch (e) { post({type: 'error', stage: 'MediaRecorder', name: e.name, message: e.message}); recorder = null; }

      let ctx = null, firstBlockMs = null, frames = 0, peak = 0;
      try {
        ctx = new AudioContext();
        try { await ctx.resume(); } catch (e) { post({type: 'error', stage: 'AudioContext.resume', name: e.name, message: e.message}); }
        post({type: 'ctx', state: ctx.state, sampleRate: ctx.sampleRate, ms: at()});
        const source = ctx.createMediaStreamSource(stream);
        const proc = ctx.createScriptProcessor(4096, 1, 1);
        proc.onaudioprocess = (ev) => {
          const d = ev.inputBuffer.getChannelData(0);
          if (firstBlockMs === null) firstBlockMs = at();
          let p = 0; const out = new Int16Array(d.length);
          for (let i = 0; i < d.length; i++) {
            const v = Math.max(-1, Math.min(1, d[i])); const a = Math.abs(v); if (a > p) p = a;
            const s = Math.round(v * 32767);
            out[i] = s > 32767 ? 32767 : (s < -32768 ? -32768 : s);
          }
          if (p > peak) peak = p;
          frames += d.length;
          post({type: 'pcm', b64: b64(out.buffer), peak: p});
        };
        source.connect(proc); proc.connect(ctx.destination);
      } catch (e) { post({type: 'error', stage: 'AudioContext', name: e.name, message: e.message}); }

      const reason = await Promise.race([
        new Promise((r) => setTimeout(() => r('timeout'), seconds * 1000)),
        new Promise((r) => { stopResolve = r; }),
      ]);
      stopResolve = null;
      const ctxStateAtEnd = ctx ? ctx.state : null;
      post({type: 'stopped', ms: at(), reason});
      if (recorder && recorder.state !== 'inactive') {
        recorder.stop();
        await Promise.race([recorded, new Promise((r) => setTimeout(r, 2000))]);
        const blob = new Blob(chunks, {type: recorder.mimeType});
        post({type: 'recording', mime: recorder.mimeType || blob.type, b64: b64(await blob.arrayBuffer())});
      }
      stream.getTracks().forEach((t) => t.stop());
      if (ctx) { try { await ctx.close(); } catch (e) {} }
      post({type: 'done', ok: frames > 0 || chunks.length > 0, frames, peak, firstBlockMs, firstChunkMs,
            chunkCount: chunks.length, ctxStateAtEnd, trackStateAtEnd: track && track.readyState, totalMs: at()});
    }
    </script></body></html>
    """#
}

/// Breaks the user content controller's strong hold on its handler.
private final class WeakMessageHandler: NSObject, WKScriptMessageHandler {
    weak var target: (any WKScriptMessageHandler)?
    init(_ target: any WKScriptMessageHandler) { self.target = target }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        target?.userContentController(controller, didReceive: message)
    }
}

// MARK: Native capture

private final class TapStats: @unchecked Sendable {
    private let lock = OSAllocatedUnfairLock()
    private var frames = 0
    private var peak: Float = 0
    private var firstAt: CFAbsoluteTime?

    func add(_ buffer: AVAudioPCMBuffer) {
        var bufferPeak: Float = 0
        if let channel = buffer.floatChannelData?[0] {
            for i in 0..<Int(buffer.frameLength) { bufferPeak = max(bufferPeak, abs(channel[i])) }
        }
        let count = Int(buffer.frameLength)
        let blockPeak = bufferPeak
        lock.withLock {
            if firstAt == nil { firstAt = CFAbsoluteTimeGetCurrent() }
            frames += count
            peak = max(peak, blockPeak)
        }
    }

    func snapshot() -> (frames: Int, peak: Float, firstAt: CFAbsoluteTime?) {
        lock.withLock { (frames, peak, firstAt) }
    }
}

@MainActor
enum NativeCaptureRun {
    static func run() async -> [String: Any] {
        let start = CFAbsoluteTimeGetCurrent()
        var result: [String: Any] = ["step": "native-avaudioengine", "memoryBefore": SpikeMemory.snapshot()]
        var errors: [String] = []
        func describe(_ error: any Error) -> String {
            let ns = error as NSError
            return "\(ns.domain) \(ns.code) (\(fourCC(ns.code))): \(ns.localizedDescription)"
        }

        let permission = AVAudioApplication.shared.recordPermission
        let permissionName = switch permission {
        case .granted: "granted"
        case .denied: "denied"
        case .undetermined: "undetermined"
        @unknown default: "unknown"
        }
        result["recordPermission"] = permissionName
        if permission == .undetermined {
            let granted = await withCheckedContinuation { continuation in
                AVAudioApplication.requestRecordPermission { continuation.resume(returning: $0) }
            }
            result["requestRecordPermission"] = granted
        }

        let session = AVAudioSession.sharedInstance()
        do { try session.setCategory(.playAndRecord, mode: .default, options: [.mixWithOthers]) }
        catch { errors.append("setCategory: \(describe(error))") }
        do { try session.setActive(true) }
        catch { errors.append("setActive: \(describe(error))") }
        result["isInputAvailable"] = session.isInputAvailable
        result["category"] = session.category.rawValue
        result["inputRoute"] = session.currentRoute.inputs.map { "\($0.portType.rawValue): \($0.portName)" }

        let engine = AVAudioEngine()
        let stats = TapStats()
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        result["inputFormat"] = "\(format.sampleRate) Hz, \(format.channelCount) ch"
        var started = false
        if format.sampleRate > 0, format.channelCount > 0 {
            input.installTap(onBus: 0, bufferSize: 4096, format: format) { buffer, _ in stats.add(buffer) }
            do {
                try engine.start()
                started = true
            } catch { errors.append("engine.start: \(describe(error))") }
        } else {
            errors.append("input node has no format (0 Hz / 0 ch): no input available to this process")
        }
        if started { try? await Task.sleep(for: .seconds(3)) }
        if format.sampleRate > 0, format.channelCount > 0 { input.removeTap(onBus: 0) }
        engine.stop()
        do { try session.setActive(false, options: .notifyOthersOnDeactivation) }
        catch { errors.append("setActive(false): \(describe(error))") }

        let snapshot = stats.snapshot()
        result["frames"] = snapshot.frames
        result["peakLevel"] = (Double(snapshot.peak) * 1000).rounded() / 1000
        result["tapToFirstBufferMs"] = snapshot.firstAt.map { (($0 - start) * 10_000).rounded() / 10 } ?? NSNull()
        result["errors"] = errors
        result["outcome"] = snapshot.frames > 0
            ? (snapshot.peak > 0 ? "recorded (non-silent)" : "buffers arrived but all silent")
            : "no audio"
        result["memoryAfter"] = SpikeMemory.snapshot()
        return result
    }

    private static func fourCC(_ code: Int) -> String {
        let value = UInt32(truncatingIfNeeded: code)
        let bytes = [24, 16, 8, 0].map { UInt8((value >> UInt32($0)) & 0xFF) }
        guard bytes.allSatisfy({ $0 >= 32 && $0 < 127 }) else { return "-" }
        return String(decoding: bytes, as: UTF8.self)
    }
}

// MARK: Panel

/// Covers the keyboard while open. Two fixed rows of buttons, the sentence to read, the live
/// transcript (final text white, volatile text grey), and the log, which shrinks first.
@MainActor
final class CaptureSpikePanel: UIView {
    private let output = UITextView()
    private let referenceLabel = UILabel()
    private let transcriptLabel = UILabel()
    private var running = false
    weak var controller: UIInputViewController?
    var onClose: () -> Void = {}

    private static let rowHeight: CGFloat = 30

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .black
        let captureRow = row([
            button("Run all", #selector(runAll)),
            button("https", #selector(runHTTPS)),
            button("scheme", #selector(runScheme)),
            button("native", #selector(runNative)),
            button("Close", #selector(close)),
        ])
        let transcribeRow = row([
            button("Transcribe", #selector(runTranscribe)),
            button("Live Speech", #selector(runLiveSpeech)),
            button("Live Dictation", #selector(runLiveDictation)),
        ])
        referenceLabel.numberOfLines = 2
        referenceLabel.textColor = .systemYellow
        referenceLabel.font = .systemFont(ofSize: 12, weight: .semibold)
        referenceLabel.adjustsFontSizeToFitWidth = true
        referenceLabel.minimumScaleFactor = 0.7
        referenceLabel.text = "Read: \"\(SpikeReference.sentence)\""
        transcriptLabel.numberOfLines = 0
        transcriptLabel.font = .systemFont(ofSize: 13, weight: .medium)
        transcriptLabel.adjustsFontSizeToFitWidth = true
        transcriptLabel.minimumScaleFactor = 0.6
        setStatus("Transcript appears here.")
        output.isEditable = false
        output.backgroundColor = .black
        output.textColor = .green
        output.font = .monospacedSystemFont(ofSize: 10, weight: .regular)
        output.setContentCompressionResistancePriority(.defaultLow, for: .vertical)
        output.setContentHuggingPriority(.defaultLow, for: .vertical)
        let stack = UIStackView(arrangedSubviews: [captureRow, transcribeRow, referenceLabel, transcriptLabel, output])
        stack.axis = .vertical
        stack.spacing = 3
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 4),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -4),
            stack.topAnchor.constraint(equalTo: topAnchor, constant: 4),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -4),
            referenceLabel.heightAnchor.constraint(equalToConstant: 30),
            transcriptLabel.heightAnchor.constraint(equalToConstant: 56),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func opened() {
        output.text = ""
        print("G0.6/G0.7 spike. Full Access: \(controller?.hasFullAccess == true)")
        print("memory: \(SpikeMemory.snapshot())")
        if let step = SpikeStore.reportUnfinishedStep() {
            print("PREVIOUS RUN DIED during \(step) (likely jetsam). Recorded.")
        }
        print("results: \(SpikeStore.resultsURL?.path ?? "App Group unreachable")")
        print(SpikeStore.exportForPull())
        print("Transcribe / Live: read the yellow sentence when it says Recording; it stops "
            + "\(TranscribeSpike.silenceToStop) s after you stop talking (max \(TranscribeSpike.maxSeconds) s).")
    }

    private func row(_ buttons: [UIButton]) -> UIStackView {
        let row = UIStackView(arrangedSubviews: buttons)
        row.axis = .horizontal
        row.distribution = .fillEqually
        row.spacing = 4
        let height = row.heightAnchor.constraint(equalToConstant: Self.rowHeight)
        height.priority = .required
        height.isActive = true
        row.setContentCompressionResistancePriority(.required, for: .vertical)
        return row
    }

    private func button(_ title: String, _ action: Selector) -> UIButton {
        var configuration = UIButton.Configuration.filled()
        configuration.title = title
        configuration.baseBackgroundColor = .darkGray
        configuration.contentInsets = .init(top: 2, leading: 2, bottom: 2, trailing: 2)
        configuration.titleLineBreakMode = .byTruncatingTail
        configuration.titleTextAttributesTransformer = .init { attributes in
            var attributes = attributes
            attributes.font = .systemFont(ofSize: 12, weight: .semibold)
            return attributes
        }
        let button = UIButton(configuration: configuration)
        button.titleLabel?.adjustsFontSizeToFitWidth = true
        button.titleLabel?.minimumScaleFactor = 0.7
        button.addTarget(self, action: action, for: .touchUpInside)
        return button
    }

    private func print(_ line: String) {
        output.text += line + "\n"
        output.scrollRangeToVisible(NSRange(location: output.text.utf16.count, length: 0))
    }

    private func setStatus(_ text: String) {
        transcriptLabel.attributedText = NSAttributedString(string: text, attributes: [.foregroundColor: UIColor.lightGray])
    }

    /// Final text in white, the volatile tail in grey.
    private func setTranscript(_ text: SpikeText) {
        let font = transcriptLabel.font ?? .systemFont(ofSize: 13)
        let shown = NSMutableAttributedString(string: text.final, attributes: [.foregroundColor: UIColor.white, .font: font])
        shown.append(NSAttributedString(string: text.volatile, attributes: [.foregroundColor: UIColor.gray, .font: font]))
        transcriptLabel.attributedText = shown
    }

    @objc private func close() { onClose() }
    @objc private func runAll() { go([.web(.httpsBaseURL), .web(.customScheme), .native]) }
    @objc private func runHTTPS() { go([.web(.httpsBaseURL)]) }
    @objc private func runScheme() { go([.web(.customScheme)]) }
    @objc private func runNative() { go([.native]) }
    @objc private func runTranscribe() { go([.transcribe]) }
    @objc private func runLiveSpeech() { go([.live(.speechTranscriber)]) }
    @objc private func runLiveDictation() { go([.live(.dictationTranscriber)]) }

    private enum Step {
        case web(WebOrigin)
        case native
        case transcribe
        case live(AnalyzerEngine.Module)

        var name: String {
            switch self {
            case let .web(origin): origin.rawValue
            case .native: "native-avaudioengine"
            case .transcribe: "g07-batch"
            case let .live(module): "g07-live-\(module.rawValue)"
            }
        }
    }

    /// Stamps a run and saves it right away, then refreshes the export devicectl pulls.
    private func save(_ run: [String: Any]) {
        var run = run
        run["at"] = ISO8601DateFormatter().string(from: Date())
        run["hasFullAccess"] = controller?.hasFullAccess ?? false
        run["system"] = "\(UIDevice.current.systemName) \(UIDevice.current.systemVersion)"
        run["device"] = Self.machine
        SpikeStore.append(run: run)
        _ = SpikeStore.exportForPull()
    }

    private func go(_ steps: [Step]) {
        guard !running else { return }
        running = true
        Task { @MainActor in
            for step in steps {
                print("▶ \(step.name)…")
                SpikeStore.markInflight(step.name)
                let progress: (String) -> Void = { [weak self] in self?.print("  \($0)") }
                let show: (String) -> Void = { [weak self] in self?.setStatus($0) }
                let showText: (SpikeText) -> Void = { [weak self] in self?.setTranscript($0) }
                let save: ([String: Any]) -> Void = { [weak self] in self?.save($0) }
                switch step {
                case let .web(origin):
                    let result = await WebCaptureRun(origin: origin, host: self, progress: progress).run()
                    save(result)
                    print(Self.summary(result))
                case .native:
                    let result = await NativeCaptureRun.run()
                    save(result)
                    print(Self.summary(result))
                case .transcribe:
                    await TranscribeSpike.batch(host: self, progress: progress, show: show, save: save)
                case let .live(module):
                    let engine = AnalyzerEngine(module: module, live: true)
                    await TranscribeSpike.live(engine: engine, host: self, progress: progress, show: show, showText: showText, save: save)
                }
                SpikeStore.markInflight(nil)
                try? await Task.sleep(for: .milliseconds(500))
            }
            print("Done. Saved to App Group G06/results.json")
            print(SpikeStore.exportForPull())
            running = false
        }
    }

    private static var machine: String {
        var info = utsname()
        uname(&info)
        return withUnsafeBytes(of: &info.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
    }

    private static func summary(_ r: [String: Any]) -> String {
        var lines = ["  outcome: \(r["outcome"] ?? "?")"]
        if let bytes = r["pcmBytes"] { lines.append("  pcm bytes: \(bytes) @ \(r["sampleRate"] ?? "?") Hz, peak \(r["peakLevel"] ?? "?"), wav peak \(r["wavPeakLevel"] ?? "?")") }
        if let first = r["tapToFirstPCMms"], !(first is NSNull) { lines.append("  tap→first audio: \(first) ms") }
        if let bytes = r["mediaRecorderBytes"] { lines.append("  MediaRecorder: \(bytes) B \(r["mediaRecorderMime"] ?? "")") }
        if let frames = r["frames"] { lines.append("  native frames: \(frames), peak \(r["peakLevel"] ?? "?")") }
        if let errors = r["errors"] as? [String], !errors.isEmpty { lines.append("  errors: \(errors.joined(separator: " | "))") }
        if let errors = r["pageErrors"] { lines.append("  page errors: \(errors)") }
        if let memory = r["memoryDuring"] as? [String: Any] { lines.append("  mem peak \(memory["peakFootprintMB"] ?? "?") MB, min avail \(memory["minAvailableMB"] ?? "?") MB") }
        return lines.joined(separator: "\n")
    }
}
