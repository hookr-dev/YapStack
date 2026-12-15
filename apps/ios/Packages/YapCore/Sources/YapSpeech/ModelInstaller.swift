import CryptoKit
import Foundation

public enum ModelInstallFailure: Error, Sendable, Equatable {
    case unreachable
    /// The connection dropped partway, most often because iOS suspended the app after the user
    /// left it. What arrived is kept, and trying again continues from there.
    case interrupted
    /// The connection dropped partway and nothing of the file in progress could be kept; files
    /// already finished stay.
    case connectionLost
    case notEnoughSpace
    case damaged
    case couldNotSave
}

/// Downloads a manifest's files into one folder. Each file is checked against its SHA-256 before
/// it moves to its final path, so a file there with the right size is a verified file, and
/// installing again downloads only what's missing. A file cut off partway leaves resume data
/// beside the folder, and the next install continues it.
public struct ModelInstaller: Sendable {
    public let manifest: ModelManifest
    public let directory: URL
    /// Resume data for files cut off partway, one per file, named by its hash.
    let resumeDirectory: URL

    public init(manifest: ModelManifest, parentDirectory: URL) {
        self.manifest = manifest
        directory = parentDirectory.appending(path: manifest.directoryName, directoryHint: .isDirectory)
        resumeDirectory = parentDirectory.appending(path: "\(manifest.directoryName).partial", directoryHint: .isDirectory)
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
            let downloaded = try await download(file, relay: relay)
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
        try? FileManager.default.removeItem(at: resumeDirectory)
    }

    /// Downloads one file, continuing from its resume data when there is some. Resume data that
    /// no longer works is dropped and the file starts over.
    private func download(_ file: ModelManifest.File, relay: ProgressRelay) async throws(ModelInstallFailure) -> URL {
        let resumeURL = resumeDirectory.appending(path: "\(file.sha256).resume", directoryHint: .notDirectory)
        var resumeData = try? Data(contentsOf: resumeURL)
        while true {
            do {
                let (url, response) = if let resumeData {
                    try await URLSession.shared.download(resumeFrom: resumeData, delegate: relay)
                } else {
                    try await URLSession.shared.download(from: manifest.url(for: file), delegate: relay)
                }
                try? FileManager.default.removeItem(at: resumeURL)
                if let http = response as? HTTPURLResponse, !(200..<300).contains(http.statusCode) { throw ModelInstallFailure.unreachable }
                return url
            } catch {
                if let data = (error as? URLError)?.downloadTaskResumeData {
                    try? FileManager.default.createDirectory(at: resumeDirectory, withIntermediateDirectories: true)
                    try? data.write(to: resumeURL)
                    throw .interrupted
                }
                try? FileManager.default.removeItem(at: resumeURL)
                if resumeData != nil, (error as? URLError)?.code != .networkConnectionLost {
                    resumeData = nil
                    continue
                }
                throw Self.failure(for: error)
            }
        }
    }

    /// What a failed download means for the user.
    static func failure(for error: any Error) -> ModelInstallFailure {
        switch (error as? URLError)?.code {
        case .networkConnectionLost?, .cancelled?, .backgroundSessionWasDisconnected?: .connectionLost
        default: .unreachable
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

    /// A retry after a failed resume is a new task counting from zero.
    func urlSession(_ session: URLSession, didCreateTask task: URLSessionTask) {
        lastReported = 0
        observation = task.progress.observe(\.completedUnitCount) { [weak self] progress, _ in
            guard let self, progress.completedUnitCount - self.lastReported >= 1 << 20 else { return }
            self.lastReported = progress.completedUnitCount
            self.report(progress.completedUnitCount)
        }
    }
}
