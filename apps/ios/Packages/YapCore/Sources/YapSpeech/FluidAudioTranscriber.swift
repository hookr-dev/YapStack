import FluidAudio
import Foundation
import YapCore

/// Parakeet TDT v3 on CoreML through FluidAudio, the desktop's Mac engine (ADR 0008).
/// The model loads at the start of each transcription and is released at its end, so its
/// memory is held only while a recording is being transcribed.
public struct FluidAudioTranscriber: Transcriber {
    let installer: ModelInstaller

    public init(installer: ModelInstaller) {
        self.installer = installer
    }

    @concurrent
    public func transcribe(audioAt url: URL) async throws(TranscriptionFailure) -> String {
        guard installer.isInstalled else { throw .speechModelMissing }
        let manager = AsrManager(config: .default)
        do {
            // Always the int8 per-channel `Encoder_v2`: the original palettized encoder corrupts
            // tokens under some right-context (FluidAudio #760).
            let models = try AsrModels.loadLocal(from: installer.directory, version: .v3, encoderPrecision: .int8V2)
            try await manager.loadModels(models)
        } catch {
            await manager.cleanup()
            throw .speechModelUnusable
        }
        let result: Result<ASRResult, TranscriptionFailure>
        do {
            var state = try TdtDecoderState()
            result = .success(try await manager.transcribe(url, decoderState: &state))
        } catch ASRError.invalidAudioData {
            result = .failure(.noSpeech)
        } catch {
            result = .failure(.recognitionFailed)
        }
        await manager.cleanup()
        let text = try result.get().text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { throw .noSpeech }
        return text
    }
}
