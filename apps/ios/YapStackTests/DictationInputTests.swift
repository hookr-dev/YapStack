import AVFoundation
import Testing
@testable import YapStack

/// The real input with its engine rendering offline, so no microphone opens. iOS posts the same
/// notification when the hardware's format changes.
@MainActor
struct DictationInputTests {
    private func hardwareChanged(_ engine: AVAudioEngine) async throws {
        NotificationCenter.default.post(name: .AVAudioEngineConfigurationChange, object: engine)
        try await Task.sleep(for: .milliseconds(50))
    }

    @Test func onlyAHardwareChangeThatStoppedTheMicrophoneInterrupts() async throws {
        let input = DictationInput()
        var interruptions = 0
        input.onInterrupted = { interruptions += 1 }
        let format = try #require(AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1))
        try input.engine.enableManualRenderingMode(.offline, format: format, maximumFrameCount: 512)
        _ = input.engine.mainMixerNode
        try input.engine.start()
        input.observeSession()

        try await hardwareChanged(input.engine)
        #expect(interruptions == 0)

        input.engine.stop()
        try await hardwareChanged(AVAudioEngine())
        #expect(interruptions == 0)

        try await hardwareChanged(input.engine)
        #expect(interruptions == 1)
    }
}
