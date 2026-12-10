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
/// a failure, the keyboard hiding, the host app resigning, an interruption, a media services
/// reset, and a watchdog.
@MainActor
final class OtherAudioPause {
    static let shared = OtherAudioPause()

    /// Which hold the device test settles on: `.pause` unless pausing from the keyboard also
    /// interrupts YapStack's background recorder, in which case `.duck`.
    static let style: OtherAudioHold.Style = .pause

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
    private var watchdog: Task<Void, Never>?
    private var observers: [NSObjectProtocol] = []

    private init() {
        let center = NotificationCenter.default
        let releaseAll: (String) -> @Sendable (Notification) -> Void = { reason in
            { _ in Task { @MainActor in await OtherAudioPause.shared.releaseAny(reason) } }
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
                    guard type == AVAudioSession.InterruptionType.began.rawValue else { return }
                    await pause.releaseAny("interruption")
                }
            },
        ]
        if #available(iOS 27, *) {
            observers.append(center.addObserver(forName: AVAudioSession.didBecomeInactiveNotification, object: nil, queue: .main, using: releaseAll("became inactive")))
        }
    }

    /// Pauses other audio when another app's non-mixing audio is playing. Returns once the
    /// session is active, or at once when there's nothing to pause or iOS refused; dictation goes
    /// ahead either way.
    func begin(_ dictation: UUID, for recorder: Recorder) async {
        let session = AVAudioSession.sharedInstance()
        // The hint counts only audio that a session that doesn't mix would pause, which leaves out
        // YapStack's own mixing recorder. `isOtherAudioPlaying` is logged beside it.
        let interruptible = session.secondaryAudioShouldBeSilencedHint
        log.notice("hold: non-mixing audio playing \(interruptible, privacy: .public), other audio playing \(session.isOtherAudioPlaying, privacy: .public), style \(String(describing: Self.style), privacy: .public)")
        guard hold.begin(dictation, interruptibleAudioPlaying: interruptible) else { return }
        let (category, mode, options) = Self.configuration(for: recorder)
        let result = await Task.detached(priority: .userInitiated) { () -> Int? in
            do {
                try session.setCategory(category, mode: mode, options: options)
                try session.setActive(true)
                return nil
            } catch {
                return (error as NSError).code
            }
        }.value
        if let code = result {
            hold.activationFailed(dictation)
            log.error("hold: activation failed \(code, privacy: .public)")
            return
        }
        log.notice("hold: active, non-mixing audio playing \(session.secondaryAudioShouldBeSilencedHint, privacy: .public)")
        guard hold.owner != nil else {
            // The dictation ended while the session was activating, and nothing else holds it.
            await deactivate("ended while activating")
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
        guard hold.end(dictation) else { return }
        watchdog?.cancel()
        watchdog = nil
        await deactivate(reason)
    }

    /// For endings that don't belong to one dictation.
    func releaseAny(_ reason: String) async {
        guard hold.endAny() else { return }
        watchdog?.cancel()
        watchdog = nil
        await deactivate(reason)
    }

    private func deactivate(_ reason: String) async {
        let session = AVAudioSession.sharedInstance()
        log.notice("release (\(reason, privacy: .public)): category \(session.category.rawValue, privacy: .public), other audio playing \(session.isOtherAudioPlaying, privacy: .public), non-mixing audio playing \(session.secondaryAudioShouldBeSilencedHint, privacy: .public)")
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
        for (wait, label) in [(500, "0.5 s"), (1_500, "2 s")] {
            try? await Task.sleep(for: .milliseconds(wait))
            log.notice("release (\(reason, privacy: .public)): after \(label, privacy: .public), other audio playing \(session.isOtherAudioPlaying, privacy: .public), non-mixing audio playing \(session.secondaryAudioShouldBeSilencedHint, privacy: .public)")
        }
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
