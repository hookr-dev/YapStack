import AVFoundation
import UIKit
import YapCore
import YapKeyboardUI

/// One dictation recorded and transcribed inside the keyboard. Every block of audio reaches the
/// App Group before the recognizer sees it, and the file is sealed before the final text is
/// asked for, so if the keyboard dies the app still finds the audio and transcribes it. A
/// dictation in a private field has no inbox: its audio is never written.
@MainActor
final class InKeyboardDictation {
    var onStarted: () -> Void = {}
    var onLevel: (Double) -> Void = { _ in }
    var onText: (LiveText) -> Void = { _ in }
    /// Runs once the microphone is closed and the recognizer is finishing.
    var onFinishing: () -> Void = {}

    private let inbox: SealedAudioInbox?
    private let microphone = WebMicrophone()
    /// Names this dictation's hold on other audio.
    private let holdID = UUID()
    private let transcriber = KeyboardTranscriber()
    private var writer: SealedAudioWriter?
    private var converter: StreamingAudioConverter?
    private var envelope = LevelEnvelope()
    private var peak: Float = 0
    /// How long the captured audio is, once it is sealed.
    private var duration: TimeInterval = 0
    /// Audio that arrives before the recognizer is ready, fed to it once it is.
    private var backlog: [AVAudioPCMBuffer] = []
    private var transcriberReady = false
    private var transcriberFailed = false
    private var stopRequested = false
    private var discarded = false
    private var finishing = false
    private var completion: CheckedContinuation<InKeyboardOutcome, Never>?

    init(inbox: SealedAudioInbox?) {
        self.inbox = inbox
    }

    /// Opens the microphone and the recognizer together and returns when the dictation ends.
    func run(in host: UIView) async -> InKeyboardOutcome {
        do {
            writer = try inbox?.begin(SealedAudio(startedAt: Date(), sampleRate: Int(StreamingAudioConverter.speechFormat.sampleRate)))
        } catch {
            return .failed(.microphone)
        }
        transcriber.onText = { [weak self] in self?.onText($0) }
        microphone.onEvent = { [weak self] in self?.handle($0) }
        // Before capture, so other audio pauses for this keyboard rather than for WebKit, which
        // never tells it to resume.
        await OtherAudioPause.shared.begin(holdID, for: .keyboard)
        if stopRequested {
            // Stopped or discarded while other audio was pausing: nothing was recorded.
            if !discarded {
                try? writer?.seal()
                discardCapture()
            }
            await OtherAudioPause.shared.release(holdID, "stopped before capture")
            return discarded ? .discarded : .noSpeech
        }
        microphone.start(in: host)
        Task { await prepareTranscriber() }
        return await withCheckedContinuation { completion = $0 }
    }

    /// The user's Stop: the page closes the microphone, then the text is finalized.
    func stop() {
        stopRequested = true
        microphone.stop()
    }

    /// The user's Discard: nothing is kept.
    func discard() {
        discarded = true
        stopRequested = true
        microphone.tearDown()
        transcriber.cancel()
        if let id = writer?.audio.id {
            try? writer?.seal()
            inbox?.discard(id)
        }
        complete(.discarded)
    }

    /// The keyboard is going away, as when the screen locks: close the microphone at once, without
    /// waiting for the page, and finish with the audio captured so far.
    func stopNow() {
        // Set first: during the hold's activation there is no completion yet, and this keeps
        // `run` from opening the microphone once the keyboard has gone.
        stopRequested = true
        guard completion != nil, !discarded else { return }
        microphone.tearDown()
        Task { await finish(stoppedBy: "user") }
    }

    private func prepareTranscriber() async {
        do {
            try await transcriber.prepare()
        } catch {
            transcriberFailed = true
            // Recognition can't run; keep what was captured for the app.
            guard completion != nil, !discarded else { return }
            microphone.tearDown()
            try? sealTail()
            complete(.failed(.recognition))
            return
        }
        transcriberReady = true
        for buffer in backlog { transcriber.feed(buffer) }
        backlog = []
    }

    private func handle(_ event: WebMicrophone.Event) {
        guard completion != nil, !discarded else { return }
        switch event {
        case .started:
            onStarted()
        case let .audio(buffer):
            receive(buffer)
        case let .stopped(reason):
            microphone.tearDown()
            Task { [holdID] in await OtherAudioPause.shared.captureStopped(holdID, "capture stopped") }
            Task { await finish(stoppedBy: reason) }
        case .failed:
            microphone.tearDown()
            let outcome = InKeyboardOutcome.microphoneFailed(framesCaptured: converter?.framesOut ?? 0)
            if outcome.keepsAudio {
                try? sealTail()
                transcriber.cancel()
            } else {
                discardCapture()
            }
            complete(outcome)
        }
    }

    private func receive(_ buffer: AVAudioPCMBuffer) {
        if converter == nil {
            converter = StreamingAudioConverter(from: buffer.format, to: StreamingAudioConverter.speechFormat)
        }
        let seconds = Double(buffer.frameLength) / buffer.format.sampleRate
        onLevel(envelope.feed(rms: PCMData.rms(buffer), seconds: seconds))
        peak = max(peak, PCMData.peak(buffer))
        guard let converter, let converted = try? converter.convert(buffer) else { return }
        deliver(converted)
    }

    /// Disk first, then the recognizer.
    private func deliver(_ buffer: AVAudioPCMBuffer) {
        guard buffer.frameLength > 0 else { return }
        try? writer?.append(PCMData.int16Bytes(buffer))
        if transcriberReady {
            transcriber.feed(buffer)
        } else if !transcriberFailed {
            backlog.append(buffer)
        }
    }

    /// Drains the resampler into the file and seals it.
    private func sealTail() throws {
        if let converter {
            if let tail = try? converter.flush() {
                try writer?.append(PCMData.int16Bytes(tail))
                if transcriberReady { transcriber.feed(tail) }
            }
            duration = converter.secondsOut
        }
        converter = nil
        try writer?.seal()
    }

    /// Runs once, whether the page reported its stop or the keyboard stopped without it.
    private func finish(stoppedBy reason: String) async {
        guard !finishing, completion != nil else { return }
        finishing = true
        do {
            try sealTail()
        } catch {
            transcriber.cancel()
            complete(.failed(.recognition))
            return
        }
        onFinishing()
        guard reason == "user", stopRequested else {
            // The page stopped itself (lost heartbeat, or another app took the microphone).
            transcriber.cancel()
            complete(.failed(.stoppedEarly))
            return
        }
        // The recognizer may still be loading; wait for it so the backlog is fed.
        while !transcriberReady, !transcriberFailed, completion != nil {
            try? await Task.sleep(for: .milliseconds(50))
        }
        guard transcriberReady else { return }
        let text: String
        do {
            text = try await transcriber.finish()
        } catch {
            complete(.failed(.recognition))
            return
        }
        let outcome = InKeyboardOutcome.finished(text: text, peak: peak, duration: duration)
        // Text keeps its audio until the keyboard has placed it, so words it can't place stay
        // saved for the app.
        if outcome == .noSpeech { discardCapture() }
        complete(outcome)
    }

    func discardCapture() {
        if let id = writer?.audio.id { inbox?.discard(id) }
    }

    /// Deletes the sealed audio later, without keeping this dictation alive.
    var captureDiscarder: () -> Void {
        let inbox = inbox, id = writer?.audio.id
        return { if let id { inbox?.discard(id) } }
    }

    private func complete(_ outcome: InKeyboardOutcome) {
        Task { [holdID] in
            if outcome == .discarded {
                await OtherAudioPause.shared.release(holdID, "discarded")
            } else {
                await OtherAudioPause.shared.captureStopped(holdID, "dictation ended")
            }
        }
        guard let completion else { return }
        self.completion = nil
        completion.resume(returning: outcome)
    }
}
