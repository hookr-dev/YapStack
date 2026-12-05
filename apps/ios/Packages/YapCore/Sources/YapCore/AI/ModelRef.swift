/// A portable model reference: "this provider kind and account, this model". It is a value
/// stored inline wherever a choice lives and never carries a device-local provider id, so a
/// reference that crosses devices means the same thing on both (the desktop's `ModelRef`).
///
/// On each device a reference resolves to the one provider with the same kind and label.
/// Labels are unique per kind, so the match is exact. It never matches on kind alone and
/// never falls back to another provider.
public struct ModelRef: Codable, Hashable, Sendable {
    public var kind: AIProviderKind
    public var label: String
    public var model: String

    public init(kind: AIProviderKind, label: String, model: String) {
        self.kind = kind
        self.label = label
        self.model = model
    }

    public func names(_ provider: AIProvider) -> Bool {
        provider.kind == kind && provider.label == label
    }
}

/// A choice that can follow its parent default instead of naming a model. Encoded as the
/// desktop does: the string `"inherit"` or a reference object.
public enum ModelChoice: Hashable, Sendable {
    case inherit
    case model(ModelRef)
}

/// A dictation slot's AI rewrite choice. `off` is a stored fact: this slot never sends dictated
/// text to a model, whatever the defaults say. Encoded as `"off"`, `"inherit"` or a reference.
public enum SlotModelChoice: Hashable, Sendable {
    case off
    case inherit
    case model(ModelRef)

    public var ref: ModelRef? {
        if case let .model(ref) = self { ref } else { nil }
    }
}

extension ModelChoice: Codable {
    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        if let word = try? container.decode(String.self) {
            guard word == "inherit" else {
                throw DecodingError.dataCorruptedError(in: container, debugDescription: "Unknown choice \(word)")
            }
            self = .inherit
        } else {
            self = .model(try container.decode(ModelRef.self))
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .inherit: try container.encode("inherit")
        case let .model(ref): try container.encode(ref)
        }
    }
}

extension SlotModelChoice: Codable {
    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        if let word = try? container.decode(String.self) {
            switch word {
            case "off": self = .off
            case "inherit": self = .inherit
            default:
                throw DecodingError.dataCorruptedError(in: container, debugDescription: "Unknown choice \(word)")
            }
        } else {
            self = .model(try container.decode(ModelRef.self))
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .off: try container.encode("off")
        case .inherit: try container.encode("inherit")
        case let .model(ref): try container.encode(ref)
        }
    }
}
