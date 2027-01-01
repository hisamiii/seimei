import Foundation
import XCTest

@testable import SeimeiKit

#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

private final class StubStore: @unchecked Sendable {
    private let lock = NSLock()
    private var _answers: [String: (Int, String)] = [:]
    private var _sent: [(request: URLRequest, body: Data)] = []

    func reset(answers: [String: (Int, String)]) {
        lock.lock()
        _answers = answers
        _sent = []
        lock.unlock()
    }

    func record(request: URLRequest, body: Data) -> (Int, String)? {
        lock.lock()
        defer { lock.unlock() }
        _sent.append((request: request, body: body))
        guard let path = request.url?.path else { return nil }
        return _answers[path]
    }

    var sent: [(request: URLRequest, body: Data)] {
        lock.lock()
        defer { lock.unlock() }
        return _sent
    }
}

/// A server that answers from the test's table, by path, and keeps what each request sent.
/// A path not in the table fails as an unreachable host.
final class Stub: URLProtocol {
    private static let store = StubStore()
    static var sent: [(request: URLRequest, body: Data)] { store.sent }

    static func session(_ answers: [String: (Int, String)]) -> URLSession {
        store.reset(answers: answers)
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [Stub.self]
        return URLSession(configuration: config)
    }

    override class func canInit(with request: URLRequest) -> Bool {
        true
    }

    override class func canonicalRequest(for request: URLRequest) -> URLRequest {
        request
    }

    override func startLoading() {
        let answer = Stub.store.record(request: request, body: Stub.body(of: request))
        guard let url = request.url, let answer else {
            client?.urlProtocol(self, didFailWithError: URLError(.cannotConnectToHost))
            return
        }
        let headers = ["Content-Type": "application/json"]
        guard let response = HTTPURLResponse(url: url, statusCode: answer.0, httpVersion: "HTTP/1.1", headerFields: headers) else {
            client?.urlProtocol(self, didFailWithError: URLError(.badServerResponse))
            return
        }
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(answer.1.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }

    override func stopLoading() {}

    /// A request's body: URLSession may hand it to the protocol as a stream.
    static func body(of request: URLRequest) -> Data {
        if let body = request.httpBody {
            return body
        }
        guard let stream = request.httpBodyStream else { return Data() }
        stream.open()
        defer { stream.close() }
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 4096)
        while true {
            let n = stream.read(&buffer, maxLength: buffer.count)
            if n <= 0 {
                break
            }
            data.append(contentsOf: buffer[0..<n])
        }
        return data
    }
}

/// A key that answers with a fixed signature and keeps what it signed.
final class FakeKey: DeviceKey {
    let publicKeyDER = Data([0x30, 0x59, 0x30, 0x13])
    var signed: [Data] = []

    func sign(_ message: Data) throws -> Data {
        signed.append(message)
        return Data([0x30, 0x44, 0xfb, 0xff])
    }
}

func json(_ data: Data) throws -> [String: Any] {
    let object = try JSONSerialization.jsonObject(with: data)
    return try XCTUnwrap(object as? [String: Any])
}

final class PairingTests: XCTestCase {
    let server = "https://seimei.example.org"

    func testHello() async throws {
        let session = Stub.session(["/api/hello": (200, #"{"seimei": 1}"#)])
        try await Pairing(api: Api(server: server, session: session)).hello()
        XCTAssertEqual(Stub.sent[0].request.url?.absoluteString, "https://seimei.example.org/api/hello")
        XCTAssertEqual(Stub.sent[0].request.httpMethod, "GET")
    }

    func testHelloFromSomethingElse() async {
        let answers: [(Int, String, ApiError)] = [
            (200, #"{"ok": true}"#, .badAnswer),
            (200, "<html></html>", .badAnswer),
            (421, "unknown host", .wrongHost),
            (404, "Not Found", .status(404, "Not Found")),
        ]
        for (status, text, want) in answers {
            let session = Stub.session(["/api/hello": (status, text)])
            do {
                try await Pairing(api: Api(server: server, session: session)).hello()
                XCTFail("\(status) \(text) passed")
            } catch {
                XCTAssertEqual(error as? ApiError, want)
            }
        }
    }

    func testClaim() async throws {
        let session = Stub.session(["/api/devices/claim": (200, #"{"device": "dev1"}"#)])
        let pairing = Pairing(api: Api(server: server, session: session))
        let device = try await pairing.claim(code: "abcd-efgh", name: " An iPhone ", key: FakeKey())
        XCTAssertEqual(device, "dev1")
        let sent = Stub.sent[0]
        XCTAssertEqual(sent.request.url?.absoluteString, "https://seimei.example.org/api/devices/claim")
        XCTAssertEqual(sent.request.httpMethod, "POST")
        XCTAssertEqual(sent.request.value(forHTTPHeaderField: "Content-Type"), "application/json")
        XCTAssertNil(sent.request.value(forHTTPHeaderField: "Authorization"))
        let body = try json(sent.body)
        XCTAssertEqual(body["code"] as? String, "ABCDEFGH")
        XCTAssertEqual(body["name"] as? String, "An iPhone")
        XCTAssertEqual(body["public_key"] as? String, "MFkwEw")
    }

    func testAWrongCode() async {
        let session = Stub.session(["/api/devices/claim": (401, #"{"error": "wrong or expired code"}"#)])
        do {
            _ = try await Pairing(api: Api(server: server, session: session)).claim(code: "x", name: "", key: FakeKey())
            XCTFail("paired")
        } catch {
            XCTAssertEqual(error as? ApiError, .unauthorized)
        }
    }

    func testLogin() async throws {
        let session = Stub.session([
            "/api/devices/challenge": (200, #"{"nonce": "n0nce"}"#),
            "/api/devices/login": (200, #"{"token": "t0k"}"#),
        ])
        let key = FakeKey()
        let token = try await Pairing(api: Api(server: server, session: session)).login(device: "dev1", key: key)
        XCTAssertEqual(token, "t0k")
        XCTAssertEqual(key.signed, [Data("seimei device login\nn0nce".utf8)])
        XCTAssertEqual(Stub.sent.count, 2)
        XCTAssertEqual(try json(Stub.sent[0].body)["device"] as? String, "dev1")
        let login = try json(Stub.sent[1].body)
        XCTAssertEqual(Stub.sent[1].request.url?.path, "/api/devices/login")
        XCTAssertEqual(login["device"] as? String, "dev1")
        XCTAssertEqual(login["nonce"] as? String, "n0nce")
        XCTAssertEqual(login["signature"] as? String, "MET7_w")
    }

    func testAnUnpairedDevice() async {
        let session = Stub.session(["/api/devices/challenge": (401, #"{"error": "unknown device"}"#)])
        let key = FakeKey()
        do {
            _ = try await Pairing(api: Api(server: server, session: session)).login(device: "dev1", key: key)
            XCTFail("logged in")
        } catch {
            XCTAssertEqual(error as? ApiError, .unpaired)
        }
        XCTAssertTrue(key.signed.isEmpty)
    }

    /// A refused signature is a failed login, not an unpaired device.
    func testARefusedSignature() async {
        let session = Stub.session([
            "/api/devices/challenge": (200, #"{"nonce": "n0nce"}"#),
            "/api/devices/login": (401, #"{"error": "login failed"}"#),
        ])
        do {
            _ = try await Pairing(api: Api(server: server, session: session)).login(device: "dev1", key: FakeKey())
            XCTFail("logged in")
        } catch {
            XCTAssertEqual(error as? ApiError, .unauthorized)
        }
    }

    func testCallsCarryTheTokenAndJSON() async throws {
        let session = Stub.session([
            "/api/interrupt": (200, #"{"ok": true}"#),
            "/api/auth/me": (200, #"{"auth": true}"#),
        ])
        let api = Api(server: server, token: "t0k", session: session)
        _ = try await api.post("api/interrupt")
        _ = try await api.get("api/auth/me")
        let post = Stub.sent[0].request
        XCTAssertEqual(post.value(forHTTPHeaderField: "Authorization"), "Bearer t0k")
        XCTAssertEqual(post.value(forHTTPHeaderField: "Content-Type"), "application/json")
        XCTAssertEqual(String(decoding: Stub.sent[0].body, as: UTF8.self), "{}")
        let get = Stub.sent[1].request
        XCTAssertEqual(get.httpMethod, "GET")
        XCTAssertEqual(get.value(forHTTPHeaderField: "Authorization"), "Bearer t0k")
    }

    func testErrors() async {
        let session = Stub.session([
            "/api/a": (401, "log in first"),
            "/api/b": (421, "unknown host"),
            "/api/c": (409, "already answered or expired\n"),
            "/api/d": (403, #"{"error": "only the phone app registers for notifications"}"#),
            "/api/e": (200, "[1]"),
        ])
        let api = Api(server: server, token: "t0k", session: session)
        let cases: [(String, ApiError)] = [
            ("api/a", .unauthorized),
            ("api/b", .wrongHost),
            ("api/c", .status(409, "already answered or expired")),
            ("api/d", .status(403, "only the phone app registers for notifications")),
            ("api/e", .badAnswer),
        ]
        for (path, want) in cases {
            do {
                _ = try await api.post(path)
                XCTFail("\(path) passed")
            } catch {
                XCTAssertEqual(error as? ApiError, want, path)
            }
        }
        do {
            _ = try await api.get("api/elsewhere")
            XCTFail("reached")
        } catch {
            guard let e = error as? ApiError, case .network = e else { return XCTFail("\(error)") }
        }
    }

    func testBytesChecksHTTPStatus() async throws {
        let session = Stub.session([
            "/api/uploads/ok": (200, "hello"),
            "/api/uploads/missing": (404, "404: Not Found"),
        ])
        let api = Api(server: server, token: "t0k", session: session)
        let (data, _) = try await api.bytes("api/uploads/ok")
        XCTAssertEqual(String(decoding: data, as: UTF8.self), "hello")
        do {
            _ = try await api.bytes("api/uploads/missing")
            XCTFail("expected 404 to throw")
        } catch {
            XCTAssertEqual(error as? ApiError, .status(404, "404: Not Found"))
        }
    }

    func testPathSegments() {
        XCTAssertEqual(Api.escape("w1-a_b.c~"), "w1-a_b.c~")
        XCTAssertEqual(Api.escape("a b/c?d#e"), "a%20b%2Fc%3Fd%23e")
    }

    func testHelloParsesBrandHarnessesAndTheme() async throws {
        let helloBody = #"""
        {
          "seimei": 1,
          "name": "Kuro Lab",
          "harnesses": {
            "default": "acp:codex",
            "thread": "builtin",
            "list": {
              "builtin": {
                "models": ["opus", "sonnet", "haiku", "fable"],
                "default_model": "opus",
                "effort": true,
                "efforts": ["low", "medium", "high", "xhigh", "max"]
              },
              "acp:codex": {
                "models": ["gpt-5.3-codex", "gpt-5.3-codex-mini"],
                "default_model": "gpt-5.3-codex",
                "effort": false,
                "efforts": []
              },
              "acp:fixed": {
                "models": [],
                "default_model": "",
                "effort": false,
                "efforts": []
              }
            }
          },
          "theme": {
            "preset": "custom",
            "mode": "dark",
            "custom": {
              "name": "Midnight",
              "dark": { "label": "Night", "surface": "#101218", "primary": "#ff5599", "tints": ["#ff5599"] },
              "light": { "label": "Day", "surface": "#fafbff", "primary": "#cc2266", "tints": ["#cc2266"] }
            }
          }
        }
        """#
        let session = Stub.session(["/api/hello": (200, helloBody)])
        let info = try await Pairing(api: Api(server: server, session: session)).hello()
        XCTAssertEqual(info.brand, "Kuro Lab")
        XCTAssertEqual(info.harnesses.defaultHarness, "acp:codex")
        XCTAssertEqual(info.harnesses.threadHarness, "builtin")
        XCTAssertEqual(
            info.harnesses.modelsFor(harness: "builtin", model: "opus"),
            ["opus", "sonnet", "haiku", "fable"]
        )
        XCTAssertEqual(
            info.harnesses.effortsFor(harness: "builtin", model: "opus"),
            ["low", "medium", "high", "xhigh", "max"]
        )
        XCTAssertEqual(
            info.harnesses.modelsFor(harness: "acp:codex", model: "gpt-5.3-codex"),
            ["gpt-5.3-codex", "gpt-5.3-codex-mini"]
        )
        XCTAssertEqual(info.harnesses.effortsFor(harness: "acp:codex", model: "gpt-5.3-codex"), [])
        // Empty models list means the harness does not allow switching models.
        XCTAssertEqual(info.harnesses.modelsFor(harness: "acp:fixed", model: "acp:fixed"), [])
        // Thread falls back to threadHarness ("builtin") instead of defaultHarness ("acp:codex").
        XCTAssertEqual(
            info.harnesses.modelsFor(harness: "", model: "", thread: true),
            ["opus", "sonnet", "haiku", "fable"]
        )
        XCTAssertEqual(info.theme?.preset, "custom")
        XCTAssertEqual(info.theme?.mode, "dark")
        XCTAssertEqual(info.theme?.custom?.name, "Midnight")
        XCTAssertEqual(info.theme?.custom?.dark.tokens["surface"], "#101218")
        XCTAssertEqual(info.theme?.custom?.light.tokens["primary"], "#cc2266")
    }

    func testPutAndTextCalls() async throws {
        let session = Stub.session([
            "/api/config": (200, #"{"ok": true, "restart_required": false}"#),
            "/api/artifacts/abc123": (200, "<!doctype html><p>hi</p>"),
        ])
        let api = Api(server: server, token: "t0k", session: session)
        let res = try await api.put("api/config", ["theme": ["preset": "nord"]])
        XCTAssertEqual(res["ok"] as? Bool, true)
        XCTAssertEqual(Stub.sent[0].request.httpMethod, "PUT")
        XCTAssertEqual(Stub.sent[0].request.value(forHTTPHeaderField: "Content-Type"), "application/json")

        let html = try await api.text("/api/artifacts/abc123")
        XCTAssertEqual(html, "<!doctype html><p>hi</p>")
    }
}
