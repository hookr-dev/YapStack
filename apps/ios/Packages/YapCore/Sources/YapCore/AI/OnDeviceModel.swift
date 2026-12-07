import Foundation
#if canImport(FoundationModels)
import FoundationModels
#endif

/// Apple's on-device language model, through the Foundation Models framework. Text sent to it
/// never leaves this iPhone. It has one model, so its catalogue is that one id.
public enum OnDeviceModel {
    public static let modelID = "apple-on-device"

    /// Nil when the model can run now, otherwise why not, in plain words.
    public static func unavailableReason() -> String? {
        #if canImport(FoundationModels)
        if #available(iOS 26, macOS 26, *) {
            switch SystemLanguageModel.default.availability {
            case .available:
                return nil
            case .unavailable(.deviceNotEligible):
                return "This iPhone can't run Apple Intelligence."
            case .unavailable(.appleIntelligenceNotEnabled):
                return "Apple Intelligence is off. Turn it on in iOS Settings."
            case .unavailable(.modelNotReady):
                return "Apple Intelligence is still getting ready. Try again later."
            case .unavailable:
                return "Apple Intelligence isn't available right now."
            }
        }
        #endif
        return "This iPhone can't run Apple Intelligence."
    }

    #if canImport(FoundationModels)
    /// A session on the model, or why it can't run now. Every request starts here.
    @available(iOS 26, macOS 26, *)
    static func session(instructions: String) throws(AIRequestFailure) -> LanguageModelSession {
        if let reason = unavailableReason() { throw .onDeviceUnavailable(reason) }
        return LanguageModelSession(instructions: instructions)
    }
    #endif

    public static func complete(instructions: String, text: String) async throws(AIRequestFailure) -> String {
        #if canImport(FoundationModels)
        if #available(iOS 26, macOS 26, *) {
            let session = try session(instructions: instructions)
            let content: String
            do {
                content = try await session.respond(to: text).content
            } catch {
                throw .other(error.localizedDescription)
            }
            let trimmed = content.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { throw .emptyResponse }
            return trimmed
        }
        #endif
        throw .onDeviceUnavailable(unavailableReason() ?? "This iPhone can't run Apple Intelligence.")
    }
}
