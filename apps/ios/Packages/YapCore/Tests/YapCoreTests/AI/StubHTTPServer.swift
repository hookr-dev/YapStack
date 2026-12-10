import Foundation
import Network

/// A real HTTP server on 127.0.0.1 that answers each path with a canned response and records
/// every request it gets. One connection carries one request (`Connection: close`).
final class StubHTTPServer: @unchecked Sendable {
    struct Request: Sendable {
        let method: String
        let path: String
        let headers: [String: String]
        let body: Data
    }

    struct Response: Sendable {
        var status: Int
        var body: String
        /// Server-sent events, sent one at a time. Events after the first wait for `release()`
        /// when the server was told to hold them.
        var events: [String]? = nil

        static func json(_ body: String, status: Int = 200) -> Response {
            Response(status: status, body: body)
        }

        static func eventStream(_ events: [String]) -> Response {
            Response(status: 200, body: "", events: events)
        }
    }

    /// When set, a streamed response sends its first event, then waits for `release()`.
    var holdsAfterFirstEvent = false
    private let held = DispatchSemaphore(value: 0)

    func release() {
        held.signal()
    }

    private let listener: NWListener
    private let queue = DispatchQueue(label: "StubHTTPServer")
    private let lock = NSLock()
    private var routes: [String: Response] = [:]
    private var received: [Request] = []

    private(set) var port: UInt16 = 0
    var baseURL: String { "http://127.0.0.1:\(port)/v1" }

    var requests: [Request] { lock.withLock { received } }

    init() throws {
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = NWEndpoint.hostPort(host: "127.0.0.1", port: .any)
        listener = try NWListener(using: parameters)
    }

    func route(_ path: String, _ response: Response) {
        lock.withLock { routes[path] = response }
    }

    /// Resumed once, from the listener's queue, when it is ready or has failed.
    private var starting: CheckedContinuation<Void, any Error>?

    func start() async throws {
        listener.newConnectionHandler = { [weak self] connection in self?.serve(connection) }
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            starting = continuation
            listener.stateUpdateHandler = { [weak self] state in
                guard let self, let starting = self.starting else { return }
                switch state {
                case .ready:
                    self.starting = nil
                    self.port = self.listener.port?.rawValue ?? 0
                    starting.resume()
                case let .failed(error):
                    self.starting = nil
                    starting.resume(throwing: error)
                default:
                    break
                }
            }
            listener.start(queue: queue)
        }
    }

    func stop() {
        listener.cancel()
    }

    private func serve(_ connection: NWConnection) {
        connection.start(queue: queue)
        read(connection, buffer: Data())
    }

    private func read(_ connection: NWConnection, buffer: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65_536) { [weak self] data, _, isComplete, error in
            guard let self else { return }
            var buffer = buffer
            if let data { buffer.append(data) }
            if let request = Self.parse(buffer) {
                self.respond(to: request, on: connection)
            } else if isComplete || error != nil {
                connection.cancel()
            } else {
                self.read(connection, buffer: buffer)
            }
        }
    }

    private func respond(to request: Request, on connection: NWConnection) {
        let response = lock.withLock {
            received.append(request)
            return routes[request.path] ?? Response(status: 404, body: #"{"error":"not found"}"#)
        }
        if let events = response.events {
            stream(events, on: connection)
            return
        }
        let body = Data(response.body.utf8)
        var head = "HTTP/1.1 \(response.status) Stub\r\n"
        head += "Content-Type: application/json\r\nContent-Length: \(body.count)\r\nConnection: close\r\n\r\n"
        connection.send(content: Data(head.utf8) + body, completion: .contentProcessed { _ in connection.cancel() })
    }

    private func stream(_ events: [String], on connection: NWConnection) {
        let head = "HTTP/1.1 200 Stub\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
        let frames = events.map { Data("data: \($0)\n\n".utf8) }
        connection.send(content: Data(head.utf8) + (frames.first ?? Data()), completion: .contentProcessed { _ in })
        let hold = holdsAfterFirstEvent
        DispatchQueue.global().async { [held] in
            if hold { held.wait() }
            let rest = frames.dropFirst().reduce(Data(), +)
            connection.send(content: rest, completion: .contentProcessed { _ in connection.cancel() })
        }
    }

    /// A whole request once the head and `Content-Length` bytes of body have arrived.
    private static func parse(_ data: Data) -> Request? {
        guard let split = data.firstRange(of: Data("\r\n\r\n".utf8)) else { return nil }
        let head = String(decoding: data[..<split.lowerBound], as: UTF8.self)
        var lines = head.components(separatedBy: "\r\n")
        let requestLine = lines.removeFirst().split(separator: " ")
        guard requestLine.count >= 2 else { return nil }
        var headers: [String: String] = [:]
        for line in lines {
            guard let colon = line.firstIndex(of: ":") else { continue }
            headers[line[..<colon].lowercased()] = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
        }
        let body = data[split.upperBound...]
        let length = Int(headers["content-length"] ?? "0") ?? 0
        guard body.count >= length else { return nil }
        return Request(
            method: String(requestLine[0]), path: String(requestLine[1]), headers: headers, body: Data(body.prefix(length))
        )
    }
}
