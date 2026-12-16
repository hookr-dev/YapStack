import FluidAudio
import Foundation
import Testing
import YapCore
@testable import YapSpeech

struct ModelManifestTests {
    /// The phone runs the same files at the same revision as the desktop's CoreML engine.
    @Test func parakeetMatchesTheDesktopPin() throws {
        let repo = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../../../../..").standardized
        let source = try String(contentsOf: repo.appending(path: "crates/yapstack-transcription/src/model.rs"), encoding: .utf8)
        let entry = /coreml_file!\(\s*"([^"]+)",\s*([0-9_]+),\s*"([0-9a-f]{64})"\s*\)/
        let desktop = source.matches(of: entry).map {
            ModelManifest.File(path: String($0.1), bytes: Int64($0.2.replacingOccurrences(of: "_", with: ""))!, sha256: String($0.3))
        }
        let revision = try #require(source.firstMatch(of: /v3-coreml\/resolve\/",\s*"([0-9a-f]{40})\//)?.1)

        #expect(ModelManifest.parakeetTdtV3CoreML.files == desktop)
        #expect(ModelManifest.parakeetTdtV3CoreML.baseURL.absoluteString.contains(String(revision)))
        #expect(ModelManifest.parakeetTdtV3CoreML.host == "huggingface.co")
    }
}

struct ModelInstallerTests {
    let root = FileManager.default.temporaryDirectory.appending(path: "speech-\(UUID().uuidString)", directoryHint: .isDirectory)

    /// Serves `contents` from a local folder and pins `pinned` as their hashes.
    private func manifest(_ contents: [String: Data], pinned: [String: Data]? = nil) throws -> ModelManifest {
        let source = root.appending(path: "source", directoryHint: .isDirectory)
        var files: [ModelManifest.File] = []
        for (path, data) in contents.sorted(by: { $0.key < $1.key }) {
            let url = source.appending(path: path)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try data.write(to: url)
            let pinnedData = pinned?[path] ?? data
            let pinnedURL = root.appending(path: "pin-\(UUID().uuidString)")
            try pinnedData.write(to: pinnedURL)
            files.append(.init(path: path, bytes: Int64(data.count), sha256: try ModelInstaller.sha256(of: pinnedURL)))
        }
        return ModelManifest(name: "Test", directoryName: "model", baseURL: source, files: files)
    }

    @Test func installsEveryFileAndReportsCompletion() async throws {
        let manifest = try manifest(["Encoder.mlmodelc/weights/weight.bin": Data(repeating: 7, count: 4096), "vocab.json": Data("{}".utf8)])
        let installer = ModelInstaller(manifest: manifest, parentDirectory: root)
        #expect(!installer.isInstalled)

        let reported = Reported()
        try await installer.install { reported.append($0) }

        #expect(installer.isInstalled)
        #expect(reported.values.last == 1)
        let weights = try Data(contentsOf: installer.directory.appending(path: "Encoder.mlmodelc/weights/weight.bin"))
        #expect(weights == Data(repeating: 7, count: 4096))
        #expect(try installer.directory.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup == true)
    }

    @Test func installingAgainFetchesNothing() async throws {
        let installed = try manifest(["vocab.json": Data("{}".utf8)])
        try await ModelInstaller(manifest: installed, parentDirectory: root).install { _ in }

        let unreachable = ModelManifest(name: "Test", directoryName: "model", baseURL: URL(string: "https://invalid.example/")!, files: installed.files)
        try await ModelInstaller(manifest: unreachable, parentDirectory: root).install { _ in }
    }

    @Test func aFileThatDoesNotMatchItsHashIsNotInstalled() async throws {
        let manifest = try manifest(["vocab.json": Data("{}".utf8)], pinned: ["vocab.json": Data("[]".utf8)])
        let installer = ModelInstaller(manifest: manifest, parentDirectory: root)

        await #expect(throws: ModelInstallFailure.damaged) { try await installer.install { _ in } }
        #expect(!installer.isInstalled)
        #expect(!FileManager.default.fileExists(atPath: installer.directory.appending(path: "vocab.json").path))
    }

    @Test func anUnreachableHostSaysSo() async throws {
        let manifest = ModelManifest(name: "Test", directoryName: "model", baseURL: root.appending(path: "missing/"), files: [
            .init(path: "vocab.json", bytes: 2, sha256: String(repeating: "0", count: 64)),
        ])

        await #expect(throws: ModelInstallFailure.unreachable) {
            try await ModelInstaller(manifest: manifest, parentDirectory: root).install { _ in }
        }
    }

    /// A suspended app's download fails with a dropped connection; that isn't an unreachable host.
    @Test func aDownloadCutOffPartwayIsNotAnUnreachableHost() {
        #expect(ModelInstaller.failure(for: URLError(.networkConnectionLost)) == .connectionLost)
        #expect(ModelInstaller.failure(for: URLError(.backgroundSessionWasDisconnected)) == .connectionLost)
        #expect(ModelInstaller.failure(for: URLError(.notConnectedToInternet)) == .unreachable)
        #expect(ModelInstaller.failure(for: URLError(.cannotFindHost)) == .unreachable)
    }
}

struct FluidAudioModelLoaderTests {
    @Test @MainActor func theShortestAudioWorthKeepingIsTheModelsMinimum() {
        #expect(TranscriptionScheduler.shortestAudio == ASRConstants.minimumAudioDurationSeconds)
    }

    @Test func withoutTheModelItAsksForTheDownload() async {
        let installer = ModelInstaller(manifest: .parakeetTdtV3CoreML, parentDirectory: FileManager.default.temporaryDirectory.appending(path: UUID().uuidString))

        await #expect(throws: TranscriptionFailure.speechModelMissing) {
            try await FluidAudioModelLoader(installer: installer).load()
        }
    }

    /// Runs the real model when it is already on this Mac: set YAPSTACK_SPEECH_MODELS to the folder
    /// holding `parakeet-tdt-v3-coreml` and YAPSTACK_SPEECH_FIXTURE to a 16 kHz recording of
    /// "the quick brown fox jumps over the lazy dog".
    @Test(.enabled(if: ProcessInfo.processInfo.environment["YAPSTACK_SPEECH_MODELS"] != nil))
    func transcribesARecordingOnDevice() async throws {
        let environment = ProcessInfo.processInfo.environment
        let installer = ModelInstaller(manifest: .parakeetTdtV3CoreML, parentDirectory: URL(filePath: try #require(environment["YAPSTACK_SPEECH_MODELS"])))
        let model = try await FluidAudioModelLoader(installer: installer).load()
        let text = try await model.transcribe(audioAt: URL(filePath: try #require(environment["YAPSTACK_SPEECH_FIXTURE"])))
        await model.unload()

        #expect(text.lowercased().contains("quick brown fox"))
    }
}

private final class Reported: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: [Double] = []

    func append(_ value: Double) { lock.withLock { stored.append(value) } }
    var values: [Double] { lock.withLock { stored } }
}
