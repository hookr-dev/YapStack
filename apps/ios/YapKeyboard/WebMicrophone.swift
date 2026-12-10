import AVFoundation
import UIKit
import WebKit
import os
import YapCore

/// Records the microphone through an offscreen web view, because a keyboard extension can't open
/// an audio session itself. The page (`MicrophonePage`) streams Float32 blocks back and stops on
/// its own if this side stops beating, so a suspended or killed keyboard can't leave it recording.
@MainActor
final class WebMicrophone: NSObject, WKScriptMessageHandler, WKUIDelegate, WKNavigationDelegate {
    enum Event {
        case started
        case audio(AVAudioPCMBuffer)
        /// The page closed the microphone: "user", "heartbeat", "ended" or "error".
        case stopped(reason: String)
        case failed(String)
    }

    var onEvent: (Event) -> Void = { _ in }
    private let log = Logger(subsystem: "dev.yapstack.app.keyboard", category: "microphone")
    private var webView: WKWebView?
    private var heartbeat: Task<Void, Never>?
    private var sampleRate: Double = 0
    private var isDone = false

    func start(in host: UIView) {
        let configuration = WKWebViewConfiguration()
        configuration.allowsInlineMediaPlayback = true
        configuration.mediaTypesRequiringUserActionForPlayback = []
        configuration.userContentController.add(WeakMessageHandler(self), name: MicrophonePage.handlerName)
        // It must sit in the view hierarchy, where WebKit doesn't throttle it, but out of sight.
        let webView = WKWebView(frame: CGRect(x: 0, y: 0, width: 2, height: 2), configuration: configuration)
        webView.alpha = 0.01
        webView.isUserInteractionEnabled = false
        webView.isAccessibilityElement = false
        webView.uiDelegate = self
        webView.navigationDelegate = self
        host.addSubview(webView)
        self.webView = webView
        webView.loadHTMLString(MicrophonePage.html, baseURL: MicrophonePage.baseURL)
    }

    /// Asks the page to close the microphone; `.stopped` follows after the last audio.
    func stop() {
        webView?.evaluateJavaScript("stop('user')") { _, _ in }
    }

    /// Drops the web view, which ends its capture even if the page never answered.
    func tearDown() {
        heartbeat?.cancel()
        heartbeat = nil
        webView?.configuration.userContentController.removeScriptMessageHandler(forName: MicrophonePage.handlerName)
        webView?.stopLoading()
        webView?.removeFromSuperview()
        webView = nil
    }

    /// WebKit's capture stops other apps' audio and, from its source, never deactivates with
    /// `notifyOthersOnDeactivation`, so paused music may stay paused. That capture runs outside
    /// this process, so the keyboard's own session is probably not the one holding it. The
    /// deactivation below is harmless either way; the log says whether other audio came back.
    private func releaseAudioSession() {
        let log = log
        Task.detached(priority: .userInitiated) {
            let session = AVAudioSession.sharedInstance()
            log.notice("before release: other audio playing \(session.isOtherAudioPlaying, privacy: .public)")
            do {
                try session.setActive(false, options: .notifyOthersOnDeactivation)
                log.notice("audio session released")
            } catch {
                log.error("audio session release failed: \((error as NSError).code, privacy: .public)")
            }
            try? await Task.sleep(for: .milliseconds(500))
            log.notice("after release: other audio playing \(session.isOtherAudioPlaying, privacy: .public)")
        }
    }

    private func finish(_ event: Event) {
        guard !isDone else { return }
        isDone = true
        heartbeat?.cancel()
        heartbeat = nil
        onEvent(event)
    }

    private func startHeartbeat() {
        heartbeat = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: MicrophonePage.beatInterval)
                guard !Task.isCancelled, let webView = self?.webView else { return }
                _ = try? await webView.evaluateJavaScript("beat()")
            }
        }
    }

    // MARK: WKScriptMessageHandler

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard !isDone, let body = message.body as? [String: Any], let type = body["type"] as? String else { return }
        switch type {
        case "pcm":
            guard sampleRate > 0, let b64 = body["b64"] as? String, let data = Data(base64Encoded: b64),
                  let buffer = PCMData.floatBuffer(float32: data, sampleRate: sampleRate)
            else { return }
            onEvent(.audio(buffer))
        case "started":
            sampleRate = (body["sampleRate"] as? NSNumber)?.doubleValue ?? 0
            onEvent(sampleRate > 0 ? .started : .failed("no sample rate"))
        case "stopped":
            releaseAudioSession()
            finish(.stopped(reason: body["reason"] as? String ?? "?"))
        case "wakeLock":
            let state = body["state"] as? String ?? "?"
            let reason = body["reason"] as? String ?? ""
            log.notice("screen wake lock \(state, privacy: .public) \(reason, privacy: .public)")
        case "error":
            finish(.failed("\(body["stage"] ?? "?"): \(body["name"] ?? "") \(body["message"] ?? "")"))
        default:
            break
        }
    }

    // MARK: WKUIDelegate

    /// The user's microphone permission for YapStack still applies; this only lets the page ask.
    func webView(
        _ webView: WKWebView,
        requestMediaCapturePermissionFor origin: WKSecurityOrigin,
        initiatedByFrame frame: WKFrameInfo,
        type: WKMediaCaptureType,
        decisionHandler: @escaping @MainActor (WKPermissionDecision) -> Void
    ) {
        decisionHandler(type == .microphone ? .grant : .deny)
    }

    // MARK: WKNavigationDelegate

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        startHeartbeat()
        webView.evaluateJavaScript("start()") { _, _ in }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: any Error) {
        finish(.failed("navigation: \(error.localizedDescription)"))
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: any Error) {
        finish(.failed("navigation: \(error.localizedDescription)"))
    }

    /// Nothing is fetched: the page is a loaded string, and every request it might make is refused.
    func webView(
        _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
        decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
    ) {
        let url = navigationAction.request.url
        decisionHandler(url?.host == MicrophonePage.baseURL.host || url?.scheme == "about" ? .allow : .cancel)
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        finish(.failed("web content process ended"))
    }
}

/// Breaks the user content controller's strong hold on its handler.
private final class WeakMessageHandler: NSObject, WKScriptMessageHandler {
    weak var target: (any WKScriptMessageHandler)?
    init(_ target: any WKScriptMessageHandler) { self.target = target }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        target?.userContentController(controller, didReceive: message)
    }
}
