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

/// The v1.0 `POST /api/send` payload: text, images, files, cid, and optional reply only.
public enum SendPayload {
    public static let path = "api/send"

    public static func body(
        text: String, images: [[String: String]] = [], files: [String] = [], cid: String, reply: Int64? = nil
    ) -> [String: Any] {
        var out: [String: Any] = ["text": text, "images": images, "files": files, "cid": cid]
        if let reply, reply > 0 { out["reply"] = reply }
        return out
    }
}

/// Conditional GET cache keyed by server, credentials, and path; stores weak ETags and bodies.
/// Bounded like Android's Api: 64-entry LRU and no bodies larger than 512 KB.
public final class ETagStore: @unchecked Sendable {
    public static let shared = ETagStore()
    public static let maxEntries = 64
    public static let maxEntryBytes = 512 * 1024

    private struct Entry {
        let etag: String
        let data: Data
    }

    private let lock = NSLock()
    private var entries: [String: Entry] = [:]
    private var lru: [String] = []

    public init() {}

    private func touch(_ key: String) {
        if let idx = lru.firstIndex(of: key) { lru.remove(at: idx) }
        lru.append(key)
    }

    var count: Int {
        lock.lock()
        defer { lock.unlock() }
        return entries.count
    }

    func etag(for key: String) -> String? {
        lock.lock()
        defer { lock.unlock() }
        guard let entry = entries[key] else { return nil }
        touch(key)
        return entry.etag
    }

    func data(for key: String) -> Data? {
        lock.lock()
        defer { lock.unlock() }
        guard let entry = entries[key] else { return nil }
        touch(key)
        return entry.data
    }

    func store(key: String, etag: String, data: Data) {
        lock.lock()
        defer { lock.unlock() }
        if data.count > Self.maxEntryBytes {
            if let idx = lru.firstIndex(of: key) { lru.remove(at: idx) }
            entries.removeValue(forKey: key)
            return
        }
        entries[key] = Entry(etag: etag, data: data)
        touch(key)
        while entries.count > Self.maxEntries, let oldest = lru.first {
            lru.removeFirst()
            entries.removeValue(forKey: oldest)
        }
    }

    func remove(key: String) {
        lock.lock()
        defer { lock.unlock() }
        entries.removeValue(forKey: key)
        if let idx = lru.firstIndex(of: key) { lru.remove(at: idx) }
    }

    public func clear() {
        lock.lock()
        defer { lock.unlock() }
        entries.removeAll()
        lru.removeAll()
    }
}

/// The server's HTTP API as the app calls it: JSON both ways, with the bearer token or page session cookie once logged in.
public struct Api {
    /// SSE read timeout: longer than the 45s server ping so a quiet stream never reconnects in a loop.
    public static let streamReadTimeout: TimeInterval = 75

    public let server: String
    public let token: String?
    public let cookie: String?
    let session: URLSession
    let etags: ETagStore

    public init(
        server: String, token: String? = nil, cookie: String? = nil,
        session: URLSession, etags: ETagStore = .shared
    ) {
        self.server = server
        self.token = token
        self.cookie = cookie
        self.session = session
        self.etags = etags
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

    /// Fetches declarative plugin panels (`GET /api/panels`).
    public func panels() async throws -> [Panel] {
        Panel.list(from: try await get("api/panels"))
    }

    /// Fetches the v1.0 state snapshot (`GET /api/state`).
    public func state() async throws -> [String: Any] {
        try await get("api/state")
    }

    /// Invokes a declarative panel action (`POST /api/panels/{panel}/{action}`) with `{"id": ...}`.
    public func panelAction(
        panel: String, action: String, id: String, body: [String: Any] = [:]
    ) async throws -> [String: Any] {
        var payload = body
        if payload["id"] == nil { payload["id"] = id }
        return try await post("api/panels/\(Api.escape(panel))/\(Api.escape(action))", payload)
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

    /// Fetches raw bytes (an image, an uploaded file, or a host file via `/api/local`).
    /// Sends `If-None-Match` when a weak ETag is cached and serves the cached bytes on `304`.
    public func bytes(_ path: String) async throws -> (Data, HTTPURLResponse) {
        var request = try buildRequest(path, method: "GET", timeout: 60)
        let key = cacheKey(path, method: "GET")
        if let etag = etags.etag(for: key) {
            request.setValue(etag, forHTTPHeaderField: "If-None-Match")
        }
        let (data, http) = try await sendRaw(request)
        if http.statusCode == 304, let cached = etags.data(for: key) {
            return (cached, http)
        }
        guard (200..<300).contains(http.statusCode) else { throw ApiError.of(status: http.statusCode, body: data) }
        if let etag = http.value(forHTTPHeaderField: "ETag"), !etag.isEmpty {
            etags.store(key: key, etag: etag, data: data)
        }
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
        // Server sends a ping every 45s; 75s read timeout matches Android and detects a silent TCP drop.
        var request = try buildRequest(Api.streamPath(after: after), method: "GET", timeout: Api.streamReadTimeout)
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

    /// SSE stream path with the v1.0 `cap=250` replay cap and 45s server ping.
    public static func streamPath(after: Int64) -> String {
        "api/stream?after=\(after)&ping=45&cap=250"
    }

    /// Relative `/api/local` path; raw image thumbnails request `w=thumb` like `/api/files/{f}`.
    public static func localPath(_ path: String, raw: Bool = true, thumb: Bool = false, download: Bool = false) -> String {
        var out = "api/local?path=" + Api.escape(path)
        if raw { out += "&raw=1" }
        if thumb && raw && !download { out += "&w=thumb" }
        if download { out += "&download=1" }
        return out
    }

    /// Relative image path for `/api/files/{f}`, optionally a thumbnail.
    public static func filePath(_ file: String, thumb: Bool = false) -> String {
        "api/files/" + Api.escape(file) + (thumb ? "?w=thumb" : "")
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
        let isGet = method == "GET"
        let key = cacheKey(path, method: method)
        if isGet, let etag = etags.etag(for: key) {
            request.setValue(etag, forHTTPHeaderField: "If-None-Match")
        }
        if let body {
            // The server takes only JSON in a POST, an empty body included.
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONSerialization.data(withJSONObject: body)
        }
        let (data, http) = try await sendRaw(request)
        let status = http.statusCode
        if isGet, status == 304, let cached = etags.data(for: key) {
            guard let object = try? JSONSerialization.jsonObject(with: cached) as? [String: Any] else {
                throw ApiError.badAnswer
            }
            return object
        }
        guard (200..<300).contains(status) else { throw ApiError.of(status: status, body: data) }
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw ApiError.badAnswer
        }
        if isGet {
            if let etag = http.value(forHTTPHeaderField: "ETag"), !etag.isEmpty {
                etags.store(key: key, etag: etag, data: data)
            } else {
                etags.remove(key: key)
            }
        }
        return object
    }

    private func cacheKey(_ path: String, method: String) -> String {
        "\(method)|\(server)|\(token ?? "")|\(cookie ?? "")|\(path)"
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
