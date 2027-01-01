import Foundation
import XCTest

@testable import SeimeiKit

#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

final class WireStore: @unchecked Sendable {
    struct Reply {
        let status: Int
        let body: String
        let headers: [String: String]
    }

    private let lock = NSLock()
    private var _reply: (URLRequest, Data) -> Reply?
    private var _sent: [(request: URLRequest, body: Data)] = []

    init() { _reply = { _, _ in nil } }

    func reset(_ reply: @escaping (URLRequest, Data) -> Reply?) {
        lock.lock()
        _reply = reply
        _sent = []
        lock.unlock()
    }

    func handle(_ request: URLRequest, body: Data) -> Reply? {
        lock.lock()
        defer { lock.unlock() }
        _sent.append((request: request, body: body))
        return _reply(request, body)
    }

    var sent: [(request: URLRequest, body: Data)] {
        lock.lock()
        defer { lock.unlock() }
        return _sent
    }
}

/// URLProtocol stub with status and response headers for v1.0 wire tests.
final class WireStub: URLProtocol {
    private static let store = WireStore()
    static var sent: [(request: URLRequest, body: Data)] { store.sent }

    static func session(_ reply: @escaping (URLRequest, Data) -> WireStore.Reply?) -> URLSession {
        store.reset(reply)
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        config.protocolClasses = [WireStub.self]
        return URLSession(configuration: config)
    }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        let body = Stub.body(of: request)
        guard let url = request.url, let reply = WireStub.store.handle(request, body: body) else {
            client?.urlProtocol(self, didFailWithError: URLError(.cannotConnectToHost))
            return
        }
        var headers = ["Content-Type": "application/json"]
        headers.merge(reply.headers) { _, new in new }
        guard let response = HTTPURLResponse(url: url, statusCode: reply.status, httpVersion: "HTTP/1.1", headerFields: headers) else {
            client?.urlProtocol(self, didFailWithError: URLError(.badServerResponse))
            return
        }
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        if !reply.body.isEmpty { client?.urlProtocol(self, didLoad: Data(reply.body.utf8)) }
        client?.urlProtocolDidFinishLoading(self)
    }

    override func stopLoading() {}
}

final class V10WireTests: XCTestCase {
    private let server = "https://seimei.example.org"

    private func reply(_ status: Int, _ body: String, _ headers: [String: String] = [:]) -> WireStore.Reply {
        WireStore.Reply(status: status, body: body, headers: headers)
    }

    func testHarnessRegistryParsesOrderedItemsAndCapabilities() throws {
        let json: [String: Any] = [
            "harnesses": [
                "default": "codex",
                "thread": "acp:dsh",
                "items": [
                    [
                        "id": "claude", "label": "Claude", "models": ["opus", "sonnet", "haiku", "fable"],
                        "default_model": "sonnet", "effort": true, "efforts": ["low", "medium", "high", "xhigh", "max"],
                        "default_effort": "high",
                        "capabilities": ["effort": true, "steer": true, "compact": true, "usage": true, "account": false, "resume": true],
                    ],
                    [
                        "id": "codex", "label": "Codex", "models": ["gpt-5.3-codex"], "default_model": "gpt-5.3-codex",
                        "effort": false, "efforts": [], "default_effort": "",
                        "capabilities": ["effort": false, "steer": false, "compact": false, "usage": false, "account": false, "resume": false],
                    ],
                    [
                        "id": "acp:agy", "label": "Agy", "models": ["agy-1"], "default_model": "agy-1",
                        "effort": true, "efforts": ["high"], "default_effort": "high",
                        "capabilities": ["effort": true, "steer": true, "compact": true, "usage": true, "account": true, "resume": true],
                    ],
                ],
            ],
        ]
        let reg = HarnessRegistry(json: json)
        XCTAssertEqual(reg.items.map(\.id), ["claude", "codex", "agy"])
        XCTAssertEqual(reg.defaultHarness, "codex")
        XCTAssertEqual(reg.threadHarness, "dsh")
        let claude = try XCTUnwrap(reg.items.first)
        XCTAssertEqual(claude.label, "Claude")
        XCTAssertEqual(claude.defaultModel, "sonnet")
        XCTAssertEqual(claude.defaultEffort, "high")
        XCTAssertTrue(claude.capabilities.effort)
        XCTAssertTrue(claude.capabilities.compact)
        XCTAssertEqual(claude.capabilities.steer, true)
        let codex = try XCTUnwrap(reg.map["codex"])
        XCTAssertFalse(codex.capabilities.steer)
        XCTAssertFalse(codex.capabilities.usage)
        XCTAssertFalse(codex.capabilities.resume)
        let agy = try XCTUnwrap(reg.map["agy"])
        XCTAssertEqual(agy.label, "Agy")
        XCTAssertTrue(agy.capabilities.account)
        XCTAssertEqual(reg.modelsFor(harness: "claude", model: "sonnet"), ["opus", "sonnet", "haiku", "fable"])
        XCTAssertEqual(reg.effortsFor(harness: "claude", model: "sonnet"), ["low", "medium", "high", "xhigh", "max"])
        XCTAssertEqual(reg.effortsFor(harness: "codex", model: "gpt-5.3-codex"), [])
        XCTAssertEqual(reg.modelsFor(harness: "acp:agy", model: "agy-1"), ["agy-1"])
        XCTAssertEqual(reg.label(for: "acp:codex"), "Codex")
    }

    func testHarnessRegistryFallsBackToLegacyListAndStripsACPPrefixes() throws {
        let listArray: [String: Any] = [
            "harnesses": [
                "default": "claude",
                "list": [
                    ["id": "claude", "label": "Claude", "builtin": true, "models": ["opus", "sonnet"], "efforts": ["low", "high"], "default_model": "sonnet"],
                    ["id": "codex", "label": "Codex", "builtin": false, "models": ["gpt-5"], "efforts": [], "default_model": "gpt-5"],
                ],
            ],
        ]
        let reg = HarnessRegistry(json: listArray)
        XCTAssertEqual(reg.items.map(\.id), ["claude", "codex"])
        XCTAssertEqual(reg.items.map(\.label), ["Claude", "Codex"])
        XCTAssertTrue(try XCTUnwrap(reg.map["claude"]).capabilities.effort)
        XCTAssertFalse(try XCTUnwrap(reg.map["codex"]).capabilities.effort)
        XCTAssertEqual(reg.defaultHarness, "claude")

        let listMap: [String: Any] = [
            "harnesses": [
                "default": "acp:codex",
                "list": [
                    "acp:codex": ["models": ["gpt-5"], "default_model": "gpt-5", "effort": false, "efforts": []],
                    "acp:fixed": ["models": [], "default_model": "", "effort": false, "efforts": []],
                ],
            ],
        ]
        let mapReg = HarnessRegistry(json: listMap)
        XCTAssertEqual(Set(mapReg.items.map(\.id)), ["codex", "fixed"])
        XCTAssertEqual(mapReg.defaultHarness, "codex")
        XCTAssertEqual(mapReg.modelsFor(harness: "acp:fixed", model: "acp:fixed"), [])
        XCTAssertEqual(mapReg.modelsFor(harness: "acp:codex", model: "gpt-5"), ["gpt-5"])
    }

    func testPanelsGetActionPostAndWatchConversion() async throws {
        let panelsJSON = #"""
        {"panels":[{"id":"watches","title":"Watches","icon":"watch","badge":"1","empty":"Timers appear here.",
          "sections":[{"id":"time","title":"Timers","items":[{"id":"w1","title":"Check deploy","subtitle":"seimei","badge":"Every 1d","active":false,
            "meta":{"group":"time","at":1700000000,"every":"1d","running":false},
            "actions":[{"id":"remove","label":"Remove","confirm":"seimei will be notified.","style":"danger"}]}]}]},
          {"id":"custom","title":"Custom","icon":"star","items":[{"id":"i1","title":"Item","actions":[]}]}]}
        """#
        let session = WireStub.session { req, _ in
            if req.url?.path == "/api/panels" { return self.reply(200, panelsJSON) }
            if req.url?.path == "/api/panels/watches/remove" { return self.reply(200, #"{"ok":true}"#) }
            return nil
        }
        let api = Api(server: server, token: "t0k", session: session, etags: ETagStore())
        let panels = try await api.panels()
        XCTAssertEqual(panels.map(\.id), ["watches", "custom"])
        let watches = panels[0]
        XCTAssertEqual(watches.title, "Watches")
        XCTAssertEqual(watches.icon, "watch")
        XCTAssertEqual(watches.badge, "1")
        XCTAssertEqual(watches.empty, "Timers appear here.")
        XCTAssertTrue(watches.items.isEmpty)
        XCTAssertTrue(watches.actions.isEmpty)
        let section = try XCTUnwrap(watches.sections.first)
        XCTAssertEqual(section.id, "time")
        XCTAssertEqual(section.items.first?.meta["at"], "1700000000")
        XCTAssertEqual(section.items.first?.actions.first?.style, "danger")
        let rules = watches.watchRules
        XCTAssertEqual(rules.first?.id, "w1")
        XCTAssertEqual(rules.first?.group, "time")
        XCTAssertEqual(rules.first?.at, 1_700_000_000)
        XCTAssertEqual(rules.first?.every, "1d")
        XCTAssertFalse(try XCTUnwrap(rules.first).running)

        let res = try await api.panelAction(panel: "watches", action: "remove", id: "w1", body: ["extra": "yes"])
        XCTAssertEqual(res["ok"] as? Bool, true)
        let postIndex = try XCTUnwrap(WireStub.sent.firstIndex { $0.request.url?.path == "/api/panels/watches/remove" })
        let post = WireStub.sent[postIndex].request
        XCTAssertEqual(post.httpMethod, "POST")
        XCTAssertEqual(post.value(forHTTPHeaderField: "Content-Type"), "application/json")
        let body = try json(Stub.body(of: post))
        XCTAssertEqual(body["id"] as? String, "w1")
        XCTAssertEqual(body["extra"] as? String, "yes")
    }

    func testStateEndpointProjectsWorkspacesAndWorkersDecode() async throws {
        let stateJSON = #"""
        {"state":{"connected":true,"busy":true,"harness":"claude"},
         "harnesses":{"default":"claude","thread":"claude","items":[{"id":"claude","label":"Claude","models":["opus"],"default_model":"opus","effort":true,"efforts":["high"],"default_effort":"high","capabilities":{"effort":true,"steer":true,"compact":true,"usage":true,"account":false,"resume":true}}]},
         "panels":[{"id":"watches","title":"Watches","icon":"watch"}],
         "workers":[{"id":"w1","name":"builder","state":"running","workspace_id":"p1","workspace_name":"Project One","harness":"acp:codex"}],
         "threads":{"list":[{"id":"p1","name":"Project One","state":"running","harness":"acp:codex","workspace_id":"p1"}],"archived":0}}
        """#
        let session = WireStub.session { req, _ in
            if req.url?.path == "/api/state" { return self.reply(200, stateJSON) }
            return nil
        }
        let api = Api(server: server, token: "t0k", session: session, etags: ETagStore())
        let state = try await api.state()
        XCTAssertEqual((state["state"] as? [String: Any])?["busy"] as? Bool, true)
        let reg = HarnessRegistry(json: state)
        XCTAssertEqual(reg.items.map(\.id), ["claude"])
        XCTAssertEqual(reg.items.first?.capabilities.compact, true)
        XCTAssertEqual(Panel.list(from: state["panels"]).map(\.id), ["watches"])
        let workers = ((state["workers"] as? [[String: Any]]) ?? []).compactMap(WorkerInfo.init)
        XCTAssertEqual(workers.first?.workspaceId, "p1")
        XCTAssertEqual(workers.first?.workspaceName, "Project One")
        XCTAssertEqual(workers.first?.harness, "codex")
        let threads = ThreadInfo.list(from: (state["threads"] as? [String: Any]) ?? [:])
        XCTAssertEqual(threads.map(\.id), ["p1"])
        XCTAssertEqual(threads.first?.harness, "codex")

        let row = try XCTUnwrap(ThreadInfo.row(from: [
            "workspace": ["id": "p2", "name": "Project Two", "state": "idle", "harness": "claude"],
        ]))
        XCTAssertEqual(row.id, "p2")
        let listFromWorkspaces = ThreadInfo.list(from: [
            "workspaces": [["id": "p3", "name": "Project Three", "state": "idle"]],
        ])
        XCTAssertEqual(listFromWorkspaces.map(\.id), ["p3"])
    }

    func testWorkerRowParsesHierarchyAndViewFields() throws {
        let w = try XCTUnwrap(WorkerInfo(json: [
            "id": "w1", "name": "lead", "state": "asking", "card": "Approve deploy",
            "summary": "Waiting on the server", "question": "Deploy now?", "doing": ["text": "Running a command"],
            "cwd": "/tmp/project", "quiet": true, "role": "lead", "parent_id": "w0",
            "thread_id": "th1", "project": "Project One", "workspace_id": "ws1",
            "workspace_name": "Project One Workspace", "cohort": "cohort-1", "harness": "acp:codex",
        ]))
        XCTAssertEqual(w.card, "Approve deploy")
        XCTAssertEqual(w.role, "lead")
        XCTAssertEqual(w.parentId, "w0")
        XCTAssertEqual(w.threadId, "th1")
        XCTAssertEqual(w.cohort, "cohort-1")
        XCTAssertEqual(w.harness, "codex")
        XCTAssertEqual(w.project, "Project One")
        XCTAssertEqual(w.workspaceName, "Project One Workspace")
        XCTAssertEqual(w.quiet, true)
        let row = AgentSummary(worker: w)
        XCTAssertEqual(row.uiState, "ask")
        XCTAssertEqual(row.role, "lead")
        XCTAssertEqual(row.parentId, "w0")
        XCTAssertEqual(row.threadId, "th1")
        XCTAssertEqual(row.cohort, "cohort-1")
    }

    func testHarnessAccountsEndpointCanonicalizesAndParses() async throws {
        let session = WireStub.session { req, _ in
            if req.url?.path == "/api/harnesses/agy/accounts" {
                return self.reply(200, #"{"accounts":[{"id":"work","label":"Work"},{"id":"personal","label":""}]}"#)
            }
            return nil
        }
        let api = Api(server: server, token: "t0k", session: session, etags: ETagStore())
        let accounts = try await api.harnessAccounts(id: "acp:agy")
        XCTAssertEqual(accounts.map(\.id), ["work", "personal"])
        XCTAssertEqual(accounts.map(\.label), ["Work", "personal"])
        XCTAssertEqual(WireStub.sent.first?.request.url?.path, "/api/harnesses/agy/accounts")
        XCTAssertEqual(Api.harnessAccountsPath("acp:agy"), "api/harnesses/agy/accounts")
        XCTAssertEqual(HarnessAccount.list(from: ["accounts": [["id": " ", "label": "x"], ["id": "a"]]]).map(\.id), ["a"])
    }

    func testConditionalGetWeakETagReturns304CachedJSONAndBytes() async throws {
        let store = ETagStore()
        let session = WireStub.session { req, _ in
            let inm = req.value(forHTTPHeaderField: "If-None-Match")
            let path = req.url?.path ?? ""
            if path == "/api/history" {
                if inm == "W/\"rev1\"" {
                    return self.reply(304, "", ["ETag": "W/\"rev1\"", "Cache-Control": "private, no-cache"])
                }
                return self.reply(200, #"{"ok":true,"last":7}"#, ["ETag": "W/\"rev1\"", "Cache-Control": "private, no-cache"])
            }
            if path == "/api/local" {
                if inm == "W/\"img1\"" {
                    return self.reply(304, "", ["ETag": "W/\"img1\"", "Cache-Control": "private, no-cache"])
                }
                return self.reply(200, "png-bytes", ["ETag": "W/\"img1\"", "Cache-Control": "private, no-cache"])
            }
            return nil
        }
        let api = Api(server: server, token: "t0k", session: session, etags: store)
        let first = try await api.get("api/history")
        XCTAssertEqual(first["last"] as? Int, 7)
        let second = try await api.get("api/history")
        XCTAssertEqual(second["last"] as? Int, 7)
        XCTAssertEqual(WireStub.sent[0].request.value(forHTTPHeaderField: "If-None-Match"), nil)
        XCTAssertEqual(WireStub.sent[1].request.value(forHTTPHeaderField: "If-None-Match"), "W/\"rev1\"")

        let thumbPath = Api.localPath("/tmp/photo.jpg", thumb: true)
        XCTAssertTrue(thumbPath.contains("&w=thumb"))
        let (data1, _) = try await api.bytes(thumbPath)
        XCTAssertEqual(String(decoding: data1, as: UTF8.self), "png-bytes")
        let (data2, _) = try await api.bytes(thumbPath)
        XCTAssertEqual(String(decoding: data2, as: UTF8.self), "png-bytes")
        XCTAssertEqual(WireStub.sent[3].request.value(forHTTPHeaderField: "If-None-Match"), "W/\"img1\"")
        XCTAssertEqual(WireStub.sent[3].request.url?.query?.contains("w=thumb"), true)
    }

    func testLocalThumbPathsAndDownloadKeepFullFile() {
        XCTAssertEqual(
            Api.localPath("/tmp/photo.jpg", raw: true, thumb: true),
            "api/local?path=%2Ftmp%2Fphoto.jpg&raw=1&w=thumb"
        )
        XCTAssertEqual(
            Api.localPath("/tmp/photo.jpg", raw: true, thumb: true, download: true),
            "api/local?path=%2Ftmp%2Fphoto.jpg&raw=1&download=1"
        )
        XCTAssertEqual(Api.filePath("a b.png", thumb: true), "api/files/a%20b.png?w=thumb")
        XCTAssertEqual(Api.streamPath(after: 17), "api/stream?after=17&ping=45&cap=250")
    }

    func testSSEReadTimeoutCoversServerPingInterval() {
        XCTAssertGreaterThanOrEqual(Api.streamReadTimeout, 75)
        XCTAssertEqual(Api.streamPath(after: 17), "api/stream?after=17&ping=45&cap=250")
    }

    func testETagStoreBoundsLRUAndEntrySizeAndClears() {
        let store = ETagStore()
        let small = Data([1, 2, 3])
        for i in 0..<ETagStore.maxEntries {
            store.store(key: "k\(i)", etag: "e\(i)", data: small)
        }
        XCTAssertEqual(store.count, ETagStore.maxEntries)
        // Touch the oldest entry, then insert one more: the next oldest is evicted.
        XCTAssertEqual(store.etag(for: "k0"), "e0")
        store.store(key: "k64", etag: "e64", data: small)
        XCTAssertNil(store.etag(for: "k1"))
        XCTAssertEqual(store.etag(for: "k0"), "e0")
        XCTAssertEqual(store.etag(for: "k64"), "e64")
        XCTAssertEqual(store.count, ETagStore.maxEntries)

        let maxData = Data(count: ETagStore.maxEntryBytes)
        store.store(key: "max", etag: "emax", data: maxData)
        XCTAssertEqual(store.data(for: "max")?.count, ETagStore.maxEntryBytes)
        let tooBig = Data(count: ETagStore.maxEntryBytes + 1)
        store.store(key: "big", etag: "ebig", data: tooBig)
        XCTAssertNil(store.etag(for: "big"))
        XCTAssertNil(store.data(for: "big"))
        // Rewriting an existing key with an oversized body removes the stale entry.
        store.store(key: "max", etag: "emax2", data: tooBig)
        XCTAssertNil(store.etag(for: "max"))

        store.clear()
        XCTAssertEqual(store.count, 0)
        XCTAssertNil(store.data(for: "k0"))
    }

    func testSendPayloadDropsAlongsideMode() async throws {
        let body = SendPayload.body(text: "hello", images: [], files: ["f1"], cid: "c1", reply: 42)
        XCTAssertEqual(Set(body.keys), ["text", "images", "files", "cid", "reply"])
        XCTAssertNil(body["mode"])
        XCTAssertNil(body["parallel"])
        let plain = SendPayload.body(text: "hello", cid: "c2")
        XCTAssertEqual(Set(plain.keys), ["text", "images", "files", "cid"])

        let session = WireStub.session { req, _ in
            if req.url?.path == "/api/send" { return self.reply(200, #"{"ok":true}"#) }
            return nil
        }
        let api = Api(server: server, token: "t0k", session: session, etags: ETagStore())
        _ = try await api.post(SendPayload.path, body)
        let sent = try XCTUnwrap(WireStub.sent.first)
        XCTAssertEqual(sent.request.url?.path, "/api/send")
        XCTAssertEqual(sent.request.httpMethod, "POST")
        let sentBody = try json(sent.body)
        XCTAssertEqual(Set(sentBody.keys), ["text", "images", "files", "cid", "reply"])
        XCTAssertNil(sentBody["mode"])
    }

    func testAuthModeDevicePairingAndBearerTokenRequests() async throws {
        let session = WireStub.session { req, _ in
            switch req.url?.path {
            case "/api/devices/claim": return self.reply(200, #"{"device":"dev1"}"#)
            case "/api/devices/challenge": return self.reply(200, #"{"nonce":"n0nce"}"#)
            case "/api/devices/login": return self.reply(200, #"{"token":"t0k"}"#)
            case "/api/auth/me": return self.reply(200, #"{"auth":true}"#)
            default: return nil
            }
        }
        let base = Api(server: server, session: session, etags: ETagStore())
        let pairing = Pairing(api: base)
        let key = FakeKey()
        let device = try await pairing.claim(code: "abcd-efgh", name: "Phone", key: key)
        XCTAssertEqual(device, "dev1")
        let token = try await pairing.login(device: device, key: key)
        XCTAssertEqual(token, "t0k")
        XCTAssertEqual(key.signed, [Data("seimei device login\nn0nce".utf8)])
        let authed = Api(server: server, token: token, session: session, etags: ETagStore())
        let me = try await authed.get("api/auth/me")
        XCTAssertEqual(me["auth"] as? Bool, true)
        let last = try XCTUnwrap(WireStub.sent.last)
        XCTAssertEqual(last.request.value(forHTTPHeaderField: "Authorization"), "Bearer t0k")
    }
}
