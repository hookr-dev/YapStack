import Foundation
import OSLog

extension LibraryStore {
    /// Turns the library into a synced database (docs/SYNC_SPEC.md §6.1). It takes seconds for a
    /// large library, which stays usable meanwhile. Cancelling the task stops it at the next step,
    /// with the library as it was.
    public func convertForSync() async throws -> ConversionOutcome {
        let database = database
        let folder = databaseURL.deletingLastPathComponent()
        let free = try folder.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
            .volumeAvailableCapacityForImportantUsage ?? 0
        // Made here, so that it is out of backups before anything is in it. If it can't be made, the
        // conversion reports why.
        try? FileManager.default.createDirectory(at: convertingFolderURL, withIntermediateDirectories: true)
        keepCopiesOutOfBackups()
        let stop = ConversionStop()
        let outcome = try await withTaskCancellationHandler {
            try await Task.detached(priority: .utility) {
                try database.convertForSync(freeBytes: UInt64(max(free, 0)), stop: stop)
            }.value
        } onCancel: {
            stop.stop()
        }
        keepCopiesOutOfBackups()
        return outcome
    }

    /// The library as it was before it synced, which the conversion leaves beside it.
    var earlierCopyURL: URL {
        databaseURL.deletingLastPathComponent().appending(path: databaseURL.lastPathComponent + ".before-sync")
    }

    /// Where the copy is converted. The folder stays out of backups, not the copy: that becomes
    /// the library, and would take the mark along.
    var convertingFolderURL: URL {
        databaseURL.deletingLastPathComponent()
            .appending(path: databaseURL.lastPathComponent + ".converting", directoryHint: .isDirectory)
    }

    /// iCloud needs only the library itself. Done at each launch too, in case the app was stopped
    /// during a conversion or right after it.
    func keepCopiesOutOfBackups() {
        for var url in [earlierCopyURL, convertingFolderURL] where FileManager.default.fileExists(atPath: url.path) {
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            do {
                try url.setResourceValues(values)
            } catch {
                Logger(subsystem: "dev.yapstack.app", category: "library").error(
                    "Couldn't keep \(url.lastPathComponent, privacy: .public) out of backups: \(error, privacy: .public)"
                )
            }
        }
    }
}
