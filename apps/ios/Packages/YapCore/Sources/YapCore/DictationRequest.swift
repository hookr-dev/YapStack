import Foundation

/// What the keyboard asks the app to do when it opens `yapstack://dictate`.
public struct DictationRequest: Equatable, Sendable {
    public static let scheme = "yapstack"
    static let host = "dictate"

    public let id: UUID

    public init(id: UUID = UUID()) {
        self.id = id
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
    }

    public var url: URL {
        var components = URLComponents()
        components.scheme = Self.scheme
        components.host = Self.host
        components.queryItems = [URLQueryItem(name: "id", value: id.uuidString)]
        return components.url!
    }
}

/// What the keyboard asks for when it opens YapStack by URL.
public enum KeyboardLink: Equatable, Sendable {
    /// Make Keyboard dictation Ready if needed, then dictate (`yapstack://dictate?id=…`).
    case dictate(DictationRequest)
    /// Make Keyboard dictation Ready without dictating, from the menu's Start (`yapstack://ready`).
    case ready

    static let readyHost = "ready"

    public init?(url: URL) {
        if let request = DictationRequest(url: url) {
            self = .dictate(request)
            return
        }
        let components = URLComponents(url: url, resolvingAgainstBaseURL: false)
        guard components?.scheme == DictationRequest.scheme, components?.host == Self.readyHost else { return nil }
        self = .ready
    }

    public var url: URL {
        switch self {
        case let .dictate(request): request.url
        case .ready: URL(string: "\(DictationRequest.scheme)://\(Self.readyHost)")!
        }
    }
}
