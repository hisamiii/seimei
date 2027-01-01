import Foundation

#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

public enum ApiError: Error, Equatable {
    /// 401: no session, or an expired one.
    case unauthorized
    /// 421: the server's config names another origin.
    case wrongHost
    /// The server no longer knows this device.
    case unpaired
    /// A success that is not the JSON the call expects.
    case badAnswer
    /// Any other failure status, with the server's own words.
    case status(Int, String)
    case network(String)

    static func of(status: Int, body: Data) -> ApiError {
        switch status {
        case 401: return .unauthorized
        case 421: return .wrongHost
        default: return .status(status, text(body))
        }
    }

    /// The "error" of a JSON answer, else the start of the text.
    static func text(_ body: Data) -> String {
        let object = try? JSONSerialization.jsonObject(with: body) as? [String: Any]
        if let error = object?["error"] as? String {
            return error
        }
        return String(String(decoding: body, as: UTF8.self).prefix(200)).trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

/// A POST the app sends: a path under the server and its JSON body.
public struct Post {
    public let path: String
    public let body: [String: Any]

    public init(path: String, body: [String: Any] = [:]) {
        self.path = path
        self.body = body
    }
}

/// The server's HTTP API as the app calls it: JSON both ways, with the bearer token or page session cookie once logged in.
public struct Api {
    public let server: String
    public let token: String?
    public let cookie: String?
    let session: URLSession

    public init(server: String, token: String? = nil, cookie: String? = nil, session: URLSession) {
        self.server = server
        self.token = token
        self.cookie = cookie
        self.session = session
    }

    public func get(_ path: String) async throws -> [String: Any] {
        try await call(path, method: "GET", body: nil)
    }

    public func post(_ path: String, _ body: [String: Any] = [:]) async throws -> [String: Any] {
        try await call(path, method: "POST", body: body)
    }

    public func put(_ path: String, _ body: [String: Any] = [:]) async throws -> [String: Any] {
        try await call(path, method: "PUT", body: body)
    }

    /// Fetches the server's registered slash commands (`GET /api/commands`).
    public func commands() async throws -> [SlashCommand] {
        let request = try buildRequest("api/commands", method: "GET", timeout: 30)
        let (data, http) = try await sendRaw(request)
        guard (200..<300).contains(http.statusCode) else { throw ApiError.of(status: http.statusCode, body: data) }
        guard let raw = try? JSONSerialization.jsonObject(with: data) else { throw ApiError.badAnswer }
        return SlashCommand.list(from: raw)
    }

    /// Fetches a UTF-8 text body (such as an HTML/SVG artifact from `api/artifacts/{id}`).
    public func text(_ path: String) async throws -> String {
        let trimmed = path.hasPrefix("/") ? String(path.dropFirst()) : path
        let (data, _) = try await bytes(trimmed)
        return String(decoding: data, as: UTF8.self)
    }

    /// Calls the server as the web page does (for password login and password pairing), returning JSON and any Set-Cookie pair.
    public func postAsPage(_ path: String, _ body: [String: Any] = [:]) async throws -> ([String: Any], String?) {
        var request = try buildRequest(path, method: "POST", timeout: 30)
        request.setValue(server, forHTTPHeaderField: "Origin")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONSerialization.data(withJSONObject: body)
        let (data, http) = try await sendRaw(request)
        guard (200..<300).contains(http.statusCode) else { throw ApiError.of(status: http.statusCode, body: data) }
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw ApiError.badAnswer
        }
        let rawCookie = http.value(forHTTPHeaderField: "Set-Cookie")
        let pair = rawCookie?.split(separator: ";", maxSplits: 1).first.map(String.init)
        return (object, pair)
    }

    /// Fetches raw bytes (an image, an uploaded file, or a host file via `/api/local`), throwing on non-2xx responses.
    public func bytes(_ path: String) async throws -> (Data, HTTPURLResponse) {
        let request = try buildRequest(path, method: "GET", timeout: 60)
        let (data, http) = try await sendRaw(request)
        guard (200..<300).contains(http.statusCode) else { throw ApiError.of(status: http.statusCode, body: data) }
        return (data, http)
    }

    /// Uploads a file's bytes to `api/upload?name=...`, returning its server file metadata.
    public func upload(name: String, data: Data) async throws -> [String: Any] {
        var request = try buildRequest("api/upload?name=" + Api.escape(name), method: "POST", timeout: 120)
        request.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        request.httpBody = data
        let (status, resp) = try await send(request)
        guard (200..<300).contains(status) else { throw ApiError.of(status: status, body: resp) }
        guard let object = try? JSONSerialization.jsonObject(with: resp) as? [String: Any] else {
            throw ApiError.badAnswer
        }
        return object
    }

    /// Reads the server's SSE stream (`api/stream?after=...`) in strict FIFO order until it closes or is cancelled.
    public func stream(
        after: Int64,
        onOpen: @Sendable () async -> Void,
        onPing: (@Sendable () -> Void)? = nil,
        onEvent: @Sendable ([String: Any]) async -> Void
    ) async throws {
        // Server sends a ping every 15s; 45s detects a silent half-open TCP drop quickly.
        var request = try buildRequest("api/stream?after=\(after)", method: "GET", timeout: 45)
        request.setValue("text/event-stream", forHTTPHeaderField: "Accept")
        #if !canImport(FoundationNetworking)
        let (bytes, response) = try await session.bytes(for: request)
        guard let http = response as? HTTPURLResponse else {
            throw ApiError.network("No answer")
        }
        guard (200..<300).contains(http.statusCode) else {
            throw ApiError.of(status: http.statusCode, body: Data())
        }
        await onOpen()
        for try await line in bytes.lines {
            try Task.checkCancellation()
            if line.hasPrefix("data:") {
                let payload = line.dropFirst(5).trimmingCharacters(in: .whitespaces)
                // Drop keepalive pings on the stream task so they never wake the main actor.
                if payload == #"{"type":"ping"}"# {
                    onPing?()
                    continue
                }
                if let data = payload.data(using: .utf8),
                   let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
                    if (obj["type"] as? String) == "ping" {
                        onPing?()
                        continue
                    }
                    await onEvent(obj)
                }
            }
        }
        #else
        throw ApiError.network("SSE streaming requires Apple URLSession")
        #endif
    }

    /// A path segment or query value with all but unreserved characters percent-encoded.
    public static func escape(_ segment: String) -> String {
        segment.addingPercentEncoding(withAllowedCharacters: unreserved) ?? segment
    }

    private static let unreserved = CharacterSet(
        charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")

    private func buildRequest(_ path: String, method: String, timeout: TimeInterval) throws -> URLRequest {
        guard let url = URL(string: server + "/" + path) else {
            throw ApiError.network("Not an address: \(path)")
        }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: timeout)
        request.httpMethod = method
        if let token {
            request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
        }
        if let cookie {
            request.setValue(cookie, forHTTPHeaderField: "Cookie")
            request.setValue(server, forHTTPHeaderField: "Origin")
        }
        return request
    }

    private func call(_ path: String, method: String, body: [String: Any]?) async throws -> [String: Any] {
        var request = try buildRequest(path, method: method, timeout: 30)
        if let body {
            // The server takes only JSON in a POST, an empty body included.
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONSerialization.data(withJSONObject: body)
        }
        let (status, data) = try await send(request)
        guard (200..<300).contains(status) else { throw ApiError.of(status: status, body: data) }
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw ApiError.badAnswer
        }
        return object
    }

    private func send(_ request: URLRequest) async throws -> (Int, Data) {
        let (data, http) = try await sendRaw(request)
        return (http.statusCode, data)
    }

    private func sendRaw(_ request: URLRequest) async throws -> (Data, HTTPURLResponse) {
        #if !canImport(FoundationNetworking)
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch let error as CancellationError {
            throw error
        } catch {
            if Task.isCancelled { throw CancellationError() }
            throw ApiError.network(error.localizedDescription)
        }
        guard let http = response as? HTTPURLResponse else {
            throw ApiError.network("No answer")
        }
        return (data, http)
        #else
        let box = DataTaskBox()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { done in
                let task = session.dataTask(with: request) { data, response, error in
                    if let error {
                        done.resume(throwing: ApiError.network(error.localizedDescription))
                    } else if let http = response as? HTTPURLResponse {
                        done.resume(returning: (data ?? Data(), http))
                    } else {
                        done.resume(throwing: ApiError.network("No answer"))
                    }
                }
                if !box.set(task) {
                    task.cancel()
                }
                task.resume()
            }
        } onCancel: {
            box.cancel()
        }
        #endif
    }
}

#if canImport(FoundationNetworking)
private final class DataTaskBox: @unchecked Sendable {
    private let lock = NSLock()
    private var task: URLSessionDataTask?
    private var cancelled = false

    func set(_ task: URLSessionDataTask) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if cancelled { return false }
        self.task = task
        return true
    }

    func cancel() {
        lock.lock()
        cancelled = true
        let current = task
        lock.unlock()
        current?.cancel()
    }
}
#endif
