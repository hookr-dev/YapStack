import CryptoKit
import Foundation

public enum ModelInstallFailure: Error, Sendable, Equatable {
    case unreachable
    case notEnoughSpace
    case damaged
    case couldNotSave
}

/// Downloads a manifest's files into one folder. Each file is checked against its SHA-256 before
/// it moves to its final path, so a file there with the right size is a verified file, and
/// installing again downloads only what's missing.
public struct ModelInstaller: Sendable {
    public let manifest: ModelManifest
    public let directory: URL

    public init(manifest: ModelManifest, parentDirectory: URL) {
        self.manifest = manifest
        directory = parentDirectory.appending(path: manifest.directoryName, directoryHint: .isDirectory)
    }

    public var isInstalled: Bool { manifest.files.allSatisfy(isInPlace) }

    /// Reports the fraction of the manifest's bytes on this device, from 0 to 1.
    @concurrent
    public func install(progress: @escaping @Sendable (Double) -> Void) async throws(ModelInstallFailure) {
        let missing = manifest.files.filter { !isInPlace($0) }
        let total = Double(manifest.totalBytes)
        var done = manifest.totalBytes - missing.reduce(0) { $0 + $1.bytes }
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            var url = directory
            try url.setResourceValues(values)
        } catch {
            throw .couldNotSave
        }
        let available = try? directory.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
            .volumeAvailableCapacityForImportantUsage
        if let available, available < manifest.totalBytes - done {
            throw .notEnoughSpace
        }
        progress(Double(done) / total)

        for file in missing {
            let base = done
            let relay = ProgressRelay { received in progress(Double(base + received) / total) }
            let downloaded: URL
            do {
                let (url, response) = try await URLSession.shared.download(from: manifest.url(for: file), delegate: relay)
                downloaded = url
                if let http = response as? HTTPURLResponse, http.statusCode != 200 { throw URLError(.badServerResponse) }
            } catch {
                throw .unreachable
            }
            guard (try? Self.sha256(of: downloaded)) == file.sha256 else {
                try? FileManager.default.removeItem(at: downloaded)
                throw .damaged
            }
            let destination = directory.appending(path: file.path, directoryHint: .notDirectory)
            do {
                try FileManager.default.createDirectory(at: destination.deletingLastPathComponent(), withIntermediateDirectories: true)
                if FileManager.default.fileExists(atPath: destination.path) {
                    _ = try FileManager.default.replaceItemAt(destination, withItemAt: downloaded)
                } else {
                    try FileManager.default.moveItem(at: downloaded, to: destination)
                }
            } catch CocoaError.fileWriteOutOfSpace {
                throw .notEnoughSpace
            } catch {
                throw .couldNotSave
            }
            done += file.bytes
            progress(Double(done) / total)
        }
    }

    private func isInPlace(_ file: ModelManifest.File) -> Bool {
        let path = directory.appending(path: file.path, directoryHint: .notDirectory).path
        let size = (try? FileManager.default.attributesOfItem(atPath: path))?[.size] as? Int64
        return size == file.bytes
    }

    static func sha256(of url: URL) throws -> String {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        var hasher = SHA256()
        while let chunk = try handle.read(upToCount: 4 << 20), !chunk.isEmpty {
            hasher.update(data: chunk)
        }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

/// Forwards a download's received bytes, at most once per megabyte so the UI isn't flooded.
private final class ProgressRelay: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    private let report: @Sendable (Int64) -> Void
    private var observation: NSKeyValueObservation?
    private var lastReported: Int64 = 0

    init(report: @escaping @Sendable (Int64) -> Void) {
        self.report = report
    }

    func urlSession(_ session: URLSession, didCreateTask task: URLSessionTask) {
        observation = task.progress.observe(\.completedUnitCount) { [weak self] progress, _ in
            guard let self, progress.completedUnitCount - self.lastReported >= 1 << 20 else { return }
            self.lastReported = progress.completedUnitCount
            self.report(progress.completedUnitCount)
        }
    }
}
