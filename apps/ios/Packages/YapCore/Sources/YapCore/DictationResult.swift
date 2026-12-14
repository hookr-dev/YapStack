import Foundation

public struct DictationResult: Codable, Equatable, Sendable {
    public let requestID: UUID
    public let rawText: String
    public let cleanedText: String?
    /// Set when AI cleanup was attempted and failed. The keyboard must show it,
    /// never silently insert `rawText` in its place.
    public let cleanupFailure: String?
    public let createdAt: Date

    public init(
        requestID: UUID,
        rawText: String,
        cleanedText: String?,
        cleanupFailure: String?,
        createdAt: Date = Date()
    ) {
        self.requestID = requestID
        self.rawText = rawText
        self.cleanedText = cleanedText
        self.cleanupFailure = cleanupFailure
        self.createdAt = createdAt
    }
}
