import Foundation

/// One JSON value in a file that a single process writes atomically and other processes read.
/// Any process may clear it: the keyboard clears the app's session file when the user taps End,
/// so a clear can race the writer, and the next write simply wins.
public struct SharedFile<Value: Codable & Sendable>: Sendable {
    public let url: URL

    public init(url: URL) {
        self.url = url
    }

    public enum Contents {
        case absent
        case value(Value)
        /// The file is there but couldn't be read or decoded. A writer must not save over it.
        case unreadable(any Error)
    }

    public func load() -> Contents {
        let data: Data
        do {
            data = try Data(contentsOf: url)
        } catch CocoaError.fileReadNoSuchFile {
            return .absent
        } catch {
            return .unreadable(error)
        }
        do {
            return .value(try JSONDecoder.shared.decode(Value.self, from: data))
        } catch {
            return .unreadable(error)
        }
    }

    /// The value, or nil when the file is missing or unreadable.
    public func read() -> Value? {
        if case let .value(value) = load() { value } else { nil }
    }

    public func write(_ value: Value) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try JSONEncoder.shared.encode(value).write(to: url, options: .atomic)
    }

    public func clear() {
        try? FileManager.default.removeItem(at: url)
    }
}

extension JSONEncoder {
    static var shared: JSONEncoder {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        return encoder
    }
}

extension JSONDecoder {
    static var shared: JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }
}
