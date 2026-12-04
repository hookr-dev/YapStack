import FluidAudio
import Foundation
import YapCore

/// Parakeet TDT v3 on CoreML through FluidAudio, the desktop's Mac engine (ADR 0008).
public struct FluidAudioModelLoader: SpeechModelLoader {
    let installer: ModelInstaller

    public init(installer: ModelInstaller) {
        self.installer = installer
    }

    @concurrent
    public func load() async throws(TranscriptionFailure) -> any LoadedSpeechModel {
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
        return FluidAudioModel(manager: manager)
    }
}

struct FluidAudioModel: LoadedSpeechModel {
    let manager: AsrManager

    @concurrent
    func transcribe(audioAt url: URL) async throws(TranscriptionFailure) -> String {
        let result: ASRResult
        do {
            var state = try TdtDecoderState()
            result = try await manager.transcribe(url, decoderState: &state)
        } catch ASRError.invalidAudioData {
            throw .noSpeech
        } catch {
            throw .recognitionFailed
        }
        let text = result.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { throw .noSpeech }
        return text
    }

    func unload() async {
        await manager.cleanup()
    }
}
