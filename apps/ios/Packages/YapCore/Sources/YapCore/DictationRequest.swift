import Foundation

/// What the keyboard asks the app to do when it opens `yapstack://dictate`.
public struct DictationRequest: Equatable, Sendable {
    public static let scheme = "yapstack"
    static let host = "dictate"

    public let id: UUID
    public let slotID: String?

    public init(id: UUID = UUID(), slotID: String?) {
        self.id = id
        self.slotID = slotID
    }

    public init?(url: URL) {
        guard
            let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
            components.scheme == Self.scheme,
            components.host == Self.host,
            let idValue = components.queryItems?.first(where: { $0.name == "id" })?.value,
            let id = UUID(uuidString: idValue)
        else { return nil }
        self.id = id
        self.slotID = components.queryItems?.first(where: { $0.name == "slot" })?.value
    }

    public var url: URL {
        var components = URLComponents()
        components.scheme = Self.scheme
        components.host = Self.host
        components.queryItems = [URLQueryItem(name: "id", value: id.uuidString)]
        if let slotID {
            components.queryItems?.append(URLQueryItem(name: "slot", value: slotID))
        }
        return components.url!
    }
}
