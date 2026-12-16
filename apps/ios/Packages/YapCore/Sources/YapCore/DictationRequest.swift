import Foundation

/// What the keyboard asks the app to do when it opens `yapstack://dictate`.
public struct DictationRequest: Equatable, Sendable {
    public static let scheme = "yapstack"

    public let id: UUID

    public init(id: UUID = UUID()) {
        self.id = id
    }

    public init?(url: URL) {
        guard case let .dictate(request) = KeyboardLink(url: url) else { return nil }
        self = request
    }

    public var url: URL { KeyboardLink.dictate(self).url }
}

/// What the keyboard asks for when it opens YapStack by URL. Each carries the keyboard's request,
/// so a failure comes back to the keyboard as that request's result.
public enum KeyboardLink: Equatable, Sendable {
    /// Make Keyboard dictation Ready if needed, then dictate (`yapstack://dictate?id=…`).
    case dictate(DictationRequest)
    /// Make Keyboard dictation Ready without dictating, from the menu's Start (`yapstack://ready?id=…`).
    case ready(DictationRequest)

    public init?(url: URL) {
        guard
            let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
            components.scheme == DictationRequest.scheme,
            let idValue = components.queryItems?.first(where: { $0.name == "id" })?.value,
            let id = UUID(uuidString: idValue)
        else { return nil }
        switch components.host {
        case "dictate": self = .dictate(DictationRequest(id: id))
        case "ready": self = .ready(DictationRequest(id: id))
        default: return nil
        }
    }

    public var request: DictationRequest {
        switch self {
        case let .dictate(request), let .ready(request): request
        }
    }

    public var url: URL {
        var components = URLComponents()
        components.scheme = DictationRequest.scheme
        components.host = switch self {
        case .dictate: "dictate"
        case .ready: "ready"
        }
        components.queryItems = [URLQueryItem(name: "id", value: request.id.uuidString)]
        return components.url!
    }
}
