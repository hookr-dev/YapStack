import AVFoundation
import Foundation
import os
import YapCore

/// Pauses other apps' audio for a dictation from the keyboard's own process, and lets it resume
/// afterwards. The keyboard runs in the foreground host app, where iOS lets it activate a session
/// that doesn't mix; YapStack, recording in the background, may not. One per keyboard process,
/// since iOS builds a new controller for each appearance.
///
/// It must never leave music paused, so every way a dictation can end releases it: Stop, Discard,
/// a failure, the keyboard hiding, the host app resigning, a media services reset, and a
/// watchdog. For YapStack's recorder an interruption releases it too. For in-keyboard capture
/// WebKit's own session interrupts the hold right after it pauses the music, and WebKit never
/// tells the music to resume, so the hold is kept through that and released at the capture's end
/// by activating again and deactivating with the notice.
@MainActor
final class OtherAudioPause {
    static let shared = OtherAudioPause()

    /// Which hold the device test settles on: `.pause` unless pausing from the keyboard also
    /// interrupts YapStack's background recorder, in which case `.duck`.
    static let style: OtherAudioHold.Style = .pause

    /// When an in-keyboard capture whose hold WebKit interrupted releases it.
    enum ResumeTrigger {
        /// The first of the page's stop, the dictation's completion, and the interruption ending.
        case captureStopped
        /// Only the interruption ending, which comes once WebKit lets go of its session, or
        /// `interruptionEndFallback` after the capture stops if it never comes.
        case interruptionEnded
    }

    static let resumeTrigger: ResumeTrigger = .captureStopped
    static let interruptionEndFallback: Duration = .seconds(3)

    enum Recorder {
        /// YapStack records in the background; the keyboard needs no input.
        case app
        /// WebKit records inside the keyboard, in the category its capture uses.
        case keyboard
    }

    /// Longer than any dictation should run, so a lost Stop can't keep music paused for long.
    static let watchdog: Duration = .seconds(10 * 60)

    private let log = Logger(subsystem: "dev.yapstack.app.keyboard", category: "microphone")
    private var hold = OtherAudioHold()
    private var recorder: Recorder = .app
    private var watchdog: Task<Void, Never>?
    /// The release in flight, which can take over a second when it reactivates. A new hold waits
    /// for it, so the old release never deactivates under the new one.
    private var pendingRelease: Task<Void, Never>?
    private var observers: [NSObjectProtocol] = []

    private init() {
        let center = NotificationCenter.default
        let releaseAll: (String) -> @Sendable (Notification) -> Void = { reason in
            { _ in Task { @MainActor in await OtherAudioPause.shared.releaseAny(reason) } }
        }
        let interrupted: (String) -> @Sendable (Notification) -> Void = { reason in
            { _ in Task { @MainActor in await OtherAudioPause.shared.interruptionBegan(reason) } }
        }
        observers = [
            center.addObserver(forName: .NSExtensionHostWillResignActive, object: nil, queue: .main, using: releaseAll("host resigned")),
            center.addObserver(forName: AVAudioSession.mediaServicesWereResetNotification, object: nil, queue: .main, using: releaseAll("media services reset")),
            center.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { note in
                let info = note.userInfo ?? [:]
                let type = info[AVAudioSessionInterruptionTypeKey] as? UInt
                let reason = info[AVAudioSessionInterruptionReasonKey] as? UInt ?? 99
                let suspended = info[AVAudioSessionInterruptionWasSuspendedKey] as? Bool ?? false
                Task { @MainActor in
                    let pause = OtherAudioPause.shared
                    pause.log.notice("interruption type \(type ?? 99, privacy: .public) reason \(reason, privacy: .public) was suspended \(suspended, privacy: .public)")
                    switch type {
                    case AVAudioSession.InterruptionType.began.rawValue:
                        // The reason tells a call apart from WebKit's capture.
                        await pause.interruptionBegan("interruption, reason \(reason)")
                    case AVAudioSession.InterruptionType.ended.rawValue:
                        await pause.interruptionEnded()
                    default:
                        break
                    }
                }
            },
        ]
        if #available(iOS 27, *) {
            observers.append(center.addObserver(forName: AVAudioSession.didBecomeInactiveNotification, object: nil, queue: .main, using: interrupted("became inactive")))
        }
    }

    /// Pauses other audio when another app's non-mixing audio is playing. Returns once the
    /// session is active, or at once when there's nothing to pause or iOS refused; dictation goes
    /// ahead either way.
    func begin(_ dictation: UUID, for recorder: Recorder) async {
        await pendingRelease?.value
        let session = AVAudioSession.sharedInstance()
        // The hint counts only audio that a session that doesn't mix would pause, which leaves out
        // YapStack's own mixing recorder. `isOtherAudioPlaying` is logged beside it.
        let interruptible = session.secondaryAudioShouldBeSilencedHint
        log.notice("hold: non-mixing audio playing \(interruptible, privacy: .public), other audio playing \(session.isOtherAudioPlaying, privacy: .public), style \(String(describing: Self.style), privacy: .public)")
        guard hold.begin(dictation, interruptibleAudioPlaying: interruptible, keepsThroughInterruption: recorder == .keyboard) else { return }
        self.recorder = recorder
        let code = await Self.activate(for: recorder)
        if let code {
            hold.activationFailed(dictation)
            log.error("hold: activation failed \(code, privacy: .public)")
            return
        }
        log.notice("hold: active, non-mixing audio playing \(session.secondaryAudioShouldBeSilencedHint, privacy: .public)")
        guard hold.owner != nil else {
            // The dictation ended while the session was activating, and nothing else holds it.
            await deactivate("ended while activating", .deactivate)
            return
        }
        guard hold.owner == dictation else { return }
        watchdog?.cancel()
        watchdog = Task { @MainActor [weak self] in
            try? await Task.sleep(for: Self.watchdog)
            guard !Task.isCancelled else { return }
            await self?.releaseAny("watchdog")
        }
    }

    /// Lets other audio resume after `dictation`. A release for a dictation that no longer holds
    /// it does nothing.
    func release(_ dictation: UUID, _ reason: String) async {
        guard let release = hold.end(dictation) else { return }
        await finish(reason, release)
    }

    /// For endings that don't belong to one dictation.
    func releaseAny(_ reason: String) async {
        guard let release = hold.endAny() else { return }
        await finish(reason, release)
    }

    /// The in-keyboard capture stopped (`reason` says how). Releases now, or with
    /// `.interruptionEnded` waits for WebKit to let go of its session first.
    func captureStopped(_ dictation: UUID, _ reason: String) async {
        guard Self.resumeTrigger == .interruptionEnded, hold.owner == dictation, hold.isInterrupted else {
            await release(dictation, reason)
            return
        }
        log.notice("release (\(reason, privacy: .public)): waiting for the interruption to end")
        try? await Task.sleep(for: Self.interruptionEndFallback)
        await release(dictation, "\(reason), no interruption end")
    }

    private func interruptionBegan(_ reason: String) async {
        if hold.interruptionBegan() {
            await releaseAny(reason)
        } else if hold.isInterrupted {
            log.notice("hold kept through \(reason, privacy: .public)")
        }
    }

    private func interruptionEnded() async {
        guard hold.isInterrupted else {
            await retryResume("interruption ended")
            return
        }
        await releaseAny("interruption ended")
    }

    /// Tries once more to let other audio resume after a release whose reactivation failed, as
    /// when the screen locked. Called when an interruption ends and when the keyboard appears.
    func retryResume(_ reason: String) async {
        await pendingRelease?.value
        guard hold.retryResume() else { return }
        await finish("\(reason), retry", .reactivateThenDeactivate, isRetry: true)
    }

    private func finish(_ reason: String, _ release: OtherAudioHold.Release, isRetry: Bool = false) async {
        watchdog?.cancel()
        watchdog = nil
        let previous = pendingRelease
        let task = Task { @MainActor in
            await previous?.value
            await deactivate(reason, release, isRetry: isRetry)
        }
        pendingRelease = task
        await task.value
    }

    private func deactivate(_ reason: String, _ release: OtherAudioHold.Release, isRetry: Bool = false) async {
        let session = AVAudioSession.sharedInstance()
        log.notice("release (\(reason, privacy: .public)): \(String(describing: release), privacy: .public), category \(session.category.rawValue, privacy: .public), other audio playing \(session.isOtherAudioPlaying, privacy: .public), non-mixing audio playing \(session.secondaryAudioShouldBeSilencedHint, privacy: .public)")
        if release == .reactivateThenDeactivate {
            // This session paused the music, so it is the one whose notice the music app waits for.
            if let code = await Self.activate(for: recorder) {
                // Retried once only, so a phone that keeps refusing doesn't retry forever.
                if !isRetry { hold.reactivationFailed() }
                log.error("release (\(reason, privacy: .public)): reactivation failed \(code, privacy: .public)\(isRetry ? "" : ", retry owed", privacy: .public)")
            } else {
                log.notice("release (\(reason, privacy: .public)): reactivated")
            }
        }
        guard hold.owner == nil else {
            log.notice("release (\(reason, privacy: .public)): skipped, a new hold owns the session")
            return
        }
        let code = await Task.detached(priority: .userInitiated) { () -> Int? in
            do {
                try session.setActive(false, options: .notifyOthersOnDeactivation)
                return nil
            } catch {
                return (error as NSError).code
            }
        }.value
        if let code {
            log.error("release (\(reason, privacy: .public)): deactivation failed \(code, privacy: .public)")
        } else {
            log.notice("release (\(reason, privacy: .public)): released")
        }
        // Not awaited, so a new hold doesn't wait on the readings.
        Task { @MainActor [log] in
            for (wait, label) in [(500, "0.5 s"), (1_500, "2 s")] {
                try? await Task.sleep(for: .milliseconds(wait))
                log.notice("release (\(reason, privacy: .public)): after \(label, privacy: .public), other audio playing \(session.isOtherAudioPlaying, privacy: .public), non-mixing audio playing \(session.secondaryAudioShouldBeSilencedHint, privacy: .public)")
            }
        }
    }

    /// Sets the hold's category and activates it; the error code if iOS refused.
    private static func activate(for recorder: Recorder) async -> Int? {
        let (category, mode, options) = configuration(for: recorder)
        return await Task.detached(priority: .userInitiated) { () -> Int? in
            let session = AVAudioSession.sharedInstance()
            do {
                try session.setCategory(category, mode: mode, options: options)
                try session.setActive(true)
                return nil
            } catch {
                return (error as NSError).code
            }
        }.value
    }

    /// `.playback` with no options pauses other audio without opening an input that could compete
    /// with YapStack's recorder. In-keyboard capture uses what WebKit's capture sets, so WebKit
    /// doesn't change it under the hold. `.duck` mixes, so it never interrupts a recorder.
    private static func configuration(for recorder: Recorder) -> (AVAudioSession.Category, AVAudioSession.Mode, AVAudioSession.CategoryOptions) {
        let category: AVAudioSession.Category = recorder == .app ? .playback : .playAndRecord
        var options: AVAudioSession.CategoryOptions = recorder == .app ? [] : [.defaultToSpeaker, .allowBluetoothA2DP]
        if style == .duck { options.formUnion([.duckOthers, .interruptSpokenAudioAndMixWithOthers]) }
        return (category, .default, options)
    }
}
