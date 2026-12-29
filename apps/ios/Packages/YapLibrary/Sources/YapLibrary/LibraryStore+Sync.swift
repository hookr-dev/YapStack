import Foundation

extension LibraryStore {
    /// Turns the library into a synced database (docs/SYNC_SPEC.md §6.1). It takes seconds for a
    /// large library, which stays usable meanwhile. Cancelling the task stops it at the next step,
    /// with the library as it was.
    public func convertForSync() async throws -> ConversionOutcome {
        let database = database
        let folder = databaseURL.deletingLastPathComponent()
        let free = try folder.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
            .volumeAvailableCapacityForImportantUsage ?? 0
        let stop = ConversionStop()
        let outcome = try await withTaskCancellationHandler {
            try await Task.detached(priority: .utility) {
                try database.convertForSync(freeBytes: UInt64(max(free, 0)), stop: stop)
            }.value
        } onCancel: {
            stop.stop()
        }
        keepEarlierCopyOutOfBackups()
        return outcome
    }

    /// The library as it was before it synced, which the conversion leaves beside it.
    var earlierCopyURL: URL {
        databaseURL.deletingLastPathComponent().appending(path: databaseURL.lastPathComponent + ".before-sync")
    }

    /// iCloud needs only the library itself. Done at each launch too, in case the app was stopped
    /// right after a conversion.
    func keepEarlierCopyOutOfBackups() {
        var url = earlierCopyURL
        guard FileManager.default.fileExists(atPath: url.path) else { return }
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? url.setResourceValues(values)
    }
}
