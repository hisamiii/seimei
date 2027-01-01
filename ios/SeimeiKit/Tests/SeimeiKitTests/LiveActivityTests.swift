import Foundation
import XCTest

@testable import SeimeiKit

final class LiveActivityTests: XCTestCase {
    private let baseNow = Date(timeIntervalSince1970: 1_700_000_500)

    private func makeWorker(
        id: String, name: String, state: String, doing: String = "", task: String = "",
        question: String = "", project: String = "", updated: Double = 100, archived: Bool = false
    ) -> WorkerInfo {
        WorkerInfo(json: ["id": id, "name": name, "state": state, "doing": doing, "task": task, "question": question, "project": project, "updated": updated, "archived": archived])!
    }

    private func makeSession(
        pid: Int64, name: String, status: String, project: String = "", via: String = "",
        kind: String = "", model: String = "", doing: Any? = nil, line: String = "",
        waitingFor: String = "", waitingText: String = "", ask: String = "",
        question: Bool = false, updated: Double = 100, archived: Bool = false
    ) -> SessionInfo {
        var json: [String: Any] = [
            "pid": pid, "name": name, "status": status, "project": project, "via": via,
            "kind": kind, "model": model, "line": line, "waiting_for": waitingFor,
            "waiting_text": waitingText, "ask": ask, "question": question, "updated": updated, "archived": archived,
        ]
        if let doing { json["doing"] = doing }
        return SessionInfo(json: json)!
    }

    private func makeThread(
        id: String, name: String, busy: Bool = true, doing: String = "",
        model: String = "", updated: Double = 100, archived: Bool = false
    ) -> ThreadInfo {
        ThreadInfo(json: ["id": id, "name": name, "state": busy ? "running" : "idle", "busy": busy, "doing": doing, "model": model, "updated": updated, "archived": archived])!
    }

    private func makeTask(id: String, title: String, state: String = "running", worker: String? = nil, steps: [(String, String)] = []) -> TaskItem {
        var json: [String: Any] = ["id": id, "title": title, "state": state, "steps": steps.map { ["title": $0.0, "state": $0.1] }]
        if let worker { json["worker"] = worker }
        return TaskItem(json: json)!
    }

    private func derive(_ input: LiveActivityInput, prev: LiveActivitySnapshot? = nil, at dt: TimeInterval = 0) throws -> LiveActivitySnapshot {
        try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: prev, now: baseNow.addingTimeInterval(dt)))
    }

    func testIdleReturnsNilWithoutPrevious() {
        XCTAssertNil(LiveActivitySnapshot.derive(from: LiveActivityInput(), previous: nil, now: baseNow))
    }

    func testSingleDispatcherTurnWithDetail() throws {
        let snap = try derive(LiveActivityInput(dispatcherBusy: true, chatToolDetail: "Running cargo test\nsecond line ignored"))
        XCTAssertEqual(snap.phase, .running); XCTAssertEqual(snap.title, "seimei"); XCTAssertEqual(snap.detail, "Running cargo test")
        XCTAssertEqual(snap.runningCount, 1); XCTAssertFalse(snap.needsApproval); XCTAssertEqual(snap.approvalCount, 0)
        XCTAssertEqual(snap.startedAt, baseNow); XCTAssertEqual(snap.route, .chat); XCTAssertEqual(snap.routeURL, "seimei://chat")
        XCTAssertEqual(snap.items, [LiveActivityTaskItem(id: "chat:main", name: "seimei", detail: "Running cargo test", phase: .running)])
        XCTAssertEqual(snap.extraCount, 0)
    }

    func testSingleDispatcherTurnDefaultsDetailWhenEmpty() throws {
        let snap = try derive(LiveActivityInput(dispatcherBusy: true))
        XCTAssertEqual(snap.phase, .running); XCTAssertEqual(snap.detail, "Working\u{2026}")
        XCTAssertEqual(snap.startedAt, baseNow); XCTAssertEqual(snap.route, .chat)
    }

    func testSingleRunningWorkerRoutesToAgents() throws {
        let snap = try derive(LiveActivityInput(workers: [makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling workspace")]))
        XCTAssertEqual(snap.phase, .running); XCTAssertEqual(snap.title, "builder"); XCTAssertEqual(snap.detail, "Compiling workspace")
        XCTAssertEqual(snap.runningCount, 1); XCTAssertFalse(snap.needsApproval)
        XCTAssertEqual(snap.route, .agents); XCTAssertEqual(snap.routeURL, "seimei://agents")
    }

    func testSingleRunningSessionRoutesToAgents() throws {
        let snap = try derive(LiveActivityInput(sessions: [makeSession(pid: 9001, name: "Fix auth race", status: "busy", project: "seimei", via: "terminal")]))
        XCTAssertEqual(snap.phase, .running); XCTAssertEqual(snap.title, "Fix auth race")
        XCTAssertEqual(snap.detail, "seimei"); XCTAssertEqual(snap.runningCount, 1); XCTAssertEqual(snap.route, .agents)
    }

    func testMultipleRunningAgentsAndSessions() throws {
        let w1 = makeWorker(id: "w1", name: "alpha", state: "running", doing: "Testing", updated: 200)
        let w2 = makeWorker(id: "w2", name: "beta", state: "starting", updated: 150)
        let s1 = makeSession(pid: 101, name: "ios-island", status: "busy", via: "terminal", updated: 300)
        let archived = makeWorker(id: "w3", name: "old", state: "running", archived: true)
        let idle = makeSession(pid: 102, name: "idle-shell", status: "idle")
        let snap = try derive(LiveActivityInput(workers: [w1, w2, archived], sessions: [s1, idle]))
        XCTAssertEqual(snap.phase, .running); XCTAssertEqual(snap.runningCount, 3)
        XCTAssertEqual(snap.title, "3 agents running"); XCTAssertEqual(snap.detail, "alpha, beta +1")
        XCTAssertEqual(snap.route, .agents); XCTAssertEqual(snap.items.map(\.name), ["alpha", "beta", "ios-island"]); XCTAssertEqual(snap.extraCount, 0)
    }

    func testDispatcherPlusRunningAgentsCombinesCountsAndRoutesToChat() throws {
        let snap = try derive(LiveActivityInput(
            dispatcherBusy: true,
            workers: [makeWorker(id: "w1", name: "alpha", state: "running")],
            sessions: [makeSession(pid: 202, name: "dev-shell", status: "running", via: "terminal")],
            chatToolDetail: "Checking CI status"
        ))
        XCTAssertEqual(snap.phase, .running); XCTAssertEqual(snap.runningCount, 3)
        XCTAssertEqual(snap.title, "3 tasks running"); XCTAssertEqual(snap.detail, "Checking CI status"); XCTAssertEqual(snap.route, .chat)
    }

    func testPendingApprovalTakesPriorityOverRunningWork() throws {
        let snap = try derive(LiveActivityInput(
            dispatcherBusy: true,
            workers: [makeWorker(id: "w1", name: "alpha", state: "running", doing: "Building")],
            pendingApprovals: [PendingApprovalInfo(aid: "a1", title: "seimei wants to run git push", detail: "git push origin main")],
            pendingApprovalCount: 1
        ))
        XCTAssertEqual(snap.phase, .waiting); XCTAssertTrue(snap.needsApproval); XCTAssertEqual(snap.approvalCount, 1)
        XCTAssertEqual(snap.runningCount, 2); XCTAssertEqual(snap.title, "seimei wants to run git push")
        XCTAssertEqual(snap.detail, "git push origin main"); XCTAssertEqual(snap.route, .chat)
    }

    func testMultiplePendingApprovalsSummarizeCount() throws {
        let snap = try derive(LiveActivityInput(
            pendingApprovals: [
                PendingApprovalInfo(aid: "a1", title: "seimei asks for a secret", detail: "API token"),
                PendingApprovalInfo(aid: "a2", title: "seimei asks you", detail: "Ship now?"),
            ],
            pendingApprovalCount: 2
        ))
        XCTAssertEqual(snap.phase, .waiting); XCTAssertTrue(snap.needsApproval); XCTAssertEqual(snap.approvalCount, 2)
        XCTAssertEqual(snap.title, "2 items need attention"); XCTAssertEqual(snap.detail, "seimei asks for a secret"); XCTAssertEqual(snap.route, .chat)
    }

    func testAskingAgentTakesPriorityOverRunningAgentsAndRoutesToAgents() throws {
        let snap = try derive(LiveActivityInput(workers: [
            makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling"),
            makeWorker(id: "w2", name: "reviewer", state: "asking", question: "Merge to main?"),
        ]))
        XCTAssertEqual(snap.phase, .waiting); XCTAssertTrue(snap.needsApproval); XCTAssertEqual(snap.approvalCount, 1)
        XCTAssertEqual(snap.runningCount, 1); XCTAssertEqual(snap.title, "reviewer asks you")
        XCTAssertEqual(snap.detail, "Merge to main?"); XCTAssertEqual(snap.route, .agents)
    }

    func testAskingSessionSetsWaitingPhase() throws {
        let snap = try derive(LiveActivityInput(sessions: [
            makeSession(pid: 55, name: "Deploy session", status: "waiting", via: "terminal", waitingFor: "approval"),
        ]))
        XCTAssertEqual(snap.phase, .waiting); XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.title, "Deploy session needs input"); XCTAssertEqual(snap.detail, "Waiting for approval"); XCTAssertEqual(snap.route, .agents)
    }

    func testTransitionToIdleEmitsDoneOnceThenNil() throws {
        let running = try derive(LiveActivityInput(dispatcherBusy: true, chatToolDetail: "Editing"))
        XCTAssertEqual(running.phase, .running)

        let updated = try derive(LiveActivityInput(dispatcherBusy: true, chatToolDetail: "Testing"), prev: running, at: 30)
        XCTAssertEqual(updated.startedAt, baseNow)

        let done = try derive(LiveActivityInput(), prev: updated, at: 40)
        XCTAssertEqual(done.phase, .done); XCTAssertEqual(done.title, "seimei"); XCTAssertEqual(done.detail, "Done")
        XCTAssertEqual(done.runningCount, 0); XCTAssertFalse(done.needsApproval); XCTAssertEqual(done.startedAt, baseNow); XCTAssertEqual(done.route, .chat)

        XCTAssertNil(LiveActivitySnapshot.derive(from: LiveActivityInput(), previous: done, now: baseNow.addingTimeInterval(45)))

        let fresh = try derive(LiveActivityInput(workers: [makeWorker(id: "w9", name: "runner", state: "running")]), prev: done, at: 90)
        XCTAssertEqual(fresh.phase, .running); XCTAssertEqual(fresh.startedAt, baseNow.addingTimeInterval(90)); XCTAssertEqual(fresh.route, .agents)
    }

    func testMultiTaskTransitionToIdleUsesAllDoneTitle() throws {
        let running = try derive(LiveActivityInput(workers: [
            makeWorker(id: "w1", name: "a", state: "running"),
            makeWorker(id: "w2", name: "b", state: "running"),
        ]))
        let done = try derive(LiveActivityInput(), prev: running, at: 20)
        XCTAssertEqual(done.phase, .done); XCTAssertEqual(done.title, "All done"); XCTAssertEqual(done.route, .agents)
    }

    func testPendingApprovalExtractionFromChatLog() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "approval", "aid": "a1", "who": "seimei", "action": "bash", "target": "run tests", "detail": "cargo test"])
        log.add(["id": 2, "type": "approval_done", "aid": "a1", "outcome": "approved"])
        log.add(["id": 3, "type": "approval", "aid": "a2", "who": "builder", "action": "question", "target": "Use release build?", "detail": ""])
        log.add(["id": 4, "type": "approval", "aid": "a3", "who": "seimei", "action": "secret", "target": "", "detail": "",
                 "secret": ["name": "GH_TOKEN", "label": "GitHub token", "reason": "Push branch"]])

        let pending = PendingApprovalInfo.fromChatItems(log.items)
        XCTAssertEqual(pending.count, 2)
        XCTAssertEqual(pending[0].aid, "a2"); XCTAssertEqual(pending[0].title, "builder asks you"); XCTAssertEqual(pending[0].detail, "Use release build?")
        XCTAssertEqual(pending[1].aid, "a3"); XCTAssertEqual(pending[1].title, "seimei asks for a secret"); XCTAssertEqual(pending[1].detail, "GitHub token")
    }

    func testFromHistoryJSONParsesLiveStateAndApprovals() throws {
        let json: [String: Any] = [
            "state": ["busy": true],
            "workers": [["id": "w1", "name": "worker-1", "state": "running", "doing": "Linting"]],
            "sessions": [["pid": 42, "name": "dev-shell", "status": "busy", "via": "terminal"]],
            "events": [["id": 10, "type": "approval", "aid": "a10", "who": "seimei", "action": "edit", "target": "edit Info.plist", "detail": "Add live activities"]],
        ]
        let snap = try derive(LiveActivityInput.fromHistoryJSON(json))
        XCTAssertEqual(snap.phase, .waiting); XCTAssertTrue(snap.needsApproval); XCTAssertEqual(snap.runningCount, 3)
        XCTAssertEqual(snap.title, "seimei wants to edit Info.plist"); XCTAssertEqual(snap.detail, "Add live activities"); XCTAssertEqual(snap.route, .chat)
    }

    func testDeepLinkRouteParsingAndCodableRoundTrip() throws {
        XCTAssertEqual(LiveActivityRoute.parse(URL(string: "seimei://chat")!), .chat)
        XCTAssertEqual(LiveActivityRoute.parse(URL(string: "SEIMEI://AGENTS")!), .agents)
        XCTAssertNil(LiveActivityRoute.parse(URL(string: "https://example.com/chat")!))
        XCTAssertNil(LiveActivityRoute.parse(URL(string: "seimei://unknown")!))
        XCTAssertEqual(DeepLinkRoute.parse(URL(string: "seimei://")!), .chat(threadId: nil))
        XCTAssertEqual(DeepLinkRoute.parse(URL(string: "seimei://chat")!), .chat(threadId: nil))
        XCTAssertEqual(DeepLinkRoute.parse(URL(string: "seimei://chat?thread=338b0d0c")!), .chat(threadId: "338b0d0c"))
        XCTAssertEqual(DeepLinkRoute.parse(URL(string: "seimei://chat#thread=cba03419")!), .chat(threadId: "cba03419"))
        XCTAssertEqual(DeepLinkRoute.parse(URL(string: "seimei://thread/338b0d0c")!), .chat(threadId: "338b0d0c"))
        XCTAssertEqual(DeepLinkRoute.parse(URL(string: "SEIMEI://AGENTS")!), .agents)
        XCTAssertEqual(DeepLinkRoute.parse(URL(string: "seimei://tasks")!), .tasks)
        XCTAssertEqual(DeepLinkRoute.parse(URL(string: "seimei://watches")!), .watches)
        XCTAssertNil(DeepLinkRoute.parse(URL(string: "https://example.com/chat")!))
        XCTAssertNil(DeepLinkRoute.parse(URL(string: "seimei://unknown")!))

        let snap = LiveActivitySnapshot(
            title: "seimei", detail: "Running tests", runningCount: 2, needsApproval: false, approvalCount: 0,
            startedAt: baseNow, phase: .running, route: .chat,
            items: [
                LiveActivityTaskItem(id: "chat:main", name: "seimei", detail: "Running: swift test", phase: .running, completedSteps: 3, totalSteps: 0),
                LiveActivityTaskItem(id: "worker:w1", name: "builder", detail: "Compiling", phase: .running, completedSteps: 2, totalSteps: 5),
            ],
            extraCount: 1, completedSteps: 2, totalSteps: 5, completedTasks: 1, totalTasks: 3,
            finishedAt: baseNow.addingTimeInterval(45)
        )
        let decoded = try JSONDecoder().decode(LiveActivitySnapshot.self, from: try JSONEncoder().encode(snap))
        XCTAssertEqual(decoded, snap)
    }

    func testBackwardsCompatibleDecodingDefaultsItemsAndExtraCount() throws {
        let legacyJSON = #"{"title":"seimei","detail":"Working","runningCount":1,"needsApproval":false,"startedAt":1700000500,"phase":"running","route":"seimei://chat"}"#.data(using: .utf8)!
        let d = try JSONDecoder().decode(LiveActivitySnapshot.self, from: legacyJSON)
        XCTAssertEqual(d.title, "seimei"); XCTAssertEqual(d.approvalCount, 0); XCTAssertTrue(d.items.isEmpty)
        XCTAssertEqual(d.extraCount, 0); XCTAssertEqual(d.completedSteps, 0); XCTAssertEqual(d.totalSteps, 0)
        XCTAssertEqual(d.completedTasks, 0); XCTAssertEqual(d.totalTasks, 0); XCTAssertNil(d.finishedAt)
    }

    func testTwoTasksProduceTwoStructuredItemsWithZeroExtraCount() throws {
        let snap = try derive(LiveActivityInput(
            dispatcherBusy: true,
            workers: [makeWorker(id: "w1", name: "builder", state: "running", doing: "Running swift test", updated: 200)],
            chatToolDetail: "Reading LiveActivity.swift"
        ))
        XCTAssertEqual(snap.phase, .running); XCTAssertEqual(snap.runningCount, 2); XCTAssertEqual(snap.extraCount, 0)
        XCTAssertEqual(snap.items, [
            LiveActivityTaskItem(id: "chat:main", name: "seimei", detail: "Reading LiveActivity.swift", phase: .running),
            LiveActivityTaskItem(id: "worker:w1", name: "builder", detail: "Running swift test", phase: .running),
        ])
    }

    func testFiveActiveTasksCapItemsAtThreeAndReportExtraCount() throws {
        let snap = try derive(LiveActivityInput(
            dispatcherBusy: true,
            workers: [
                makeWorker(id: "w1", name: "alpha", state: "running", doing: "Building", updated: 400),
                makeWorker(id: "w2", name: "beta", state: "running", doing: "Testing", updated: 300),
            ],
            sessions: [makeSession(pid: 101, name: "Fix island", status: "busy", project: "seimei", kind: "terminal", model: "agent-sonnet-4", updated: 250)],
            threads: [makeThread(id: "t1", name: "Docs cleanup", doing: "Editing README.md", updated: 200)]
        ))
        XCTAssertEqual(snap.runningCount, 5); XCTAssertEqual(snap.items.count, LiveActivitySnapshot.maxItems)
        XCTAssertEqual(snap.extraCount, 2); XCTAssertEqual(snap.totalItemCount, 5)
        XCTAssertEqual(snap.items.map(\.name), ["seimei", "alpha", "beta"])
    }

    func testApprovalWaitingItemsSortAheadOfRunningTasks() throws {
        let snap = try derive(LiveActivityInput(
            dispatcherBusy: true,
            workers: [
                makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling", updated: 500),
                makeWorker(id: "w2", name: "reviewer", state: "asking", question: "Approve PR?", updated: 400),
            ],
            sessions: [makeSession(pid: 88, name: "Deploy session", status: "waiting", ask: "Run migration?", updated: 300)],
            pendingApprovals: [PendingApprovalInfo(aid: "a1", title: "seimei wants to push", detail: "git push")],
            pendingApprovalCount: 1
        ))
        XCTAssertEqual(snap.phase, .waiting); XCTAssertTrue(snap.needsApproval); XCTAssertEqual(snap.approvalCount, 3)
        XCTAssertEqual(snap.items.count, 3); XCTAssertEqual(snap.extraCount, 2)
        XCTAssertEqual(snap.items.map(\.phase), [.waiting, .waiting, .waiting])
        XCTAssertEqual(snap.items.map(\.name), ["seimei wants to push", "reviewer", "Deploy session"])
        XCTAssertEqual(snap.items[1].detail, "Approve PR?"); XCTAssertEqual(snap.items[2].detail, "Run migration?")
    }

    func testSpecificToolDetailExtraction() throws {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "Fix the island"])
        log.add(["id": 2, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "/repo/ios/SeimeiKit/Sources/SeimeiKit/LiveActivity.swift"])
        log.add(["id": 3, "type": "tool_result", "tool_id": "t1", "text": "ok"])
        log.add(["id": 4, "type": "tool", "tool_id": "t2", "name": "Bash", "summary": "swift test --package-path ios/SeimeiKit"])

        let extracted = LiveActivityInput.extractChatDetail(from: log.items)
        XCTAssertEqual(extracted, "Running: swift test --package-path ios/SeimeiKit")
        let snap = try derive(LiveActivityInput(dispatcherBusy: true, chatToolDetail: extracted))
        XCTAssertEqual(snap.title, "seimei"); XCTAssertEqual(snap.detail, extracted); XCTAssertEqual(snap.items.first?.detail, extracted)
    }

    func testToolDetailFormattingHandlesFilesSearchWebAndIgnoresRawJSON() {
        let cases: [(String, String, String, String)] = [
            ("Read", "/opt/work/ios/SeimeiWidgets/SeimeiLiveActivity.swift", "", "Reading SeimeiLiveActivity.swift"),
            ("Edit", "/opt/work/ios/Seimei/Model.swift", "", "Editing Model.swift"),
            ("Grep", "ExpandedTrailingView", "", "Searching ExpandedTrailingView"),
            ("WebFetch", "https://www.apple.com/ios", "", "Opening apple.com/ios"),
            ("Bash", "{\"raw\":true}", "", "Running a command"),
            ("Bash", "", "git status", "Running: git status"),
        ]
        for (name, summary, cmd, expected) in cases {
            XCTAssertEqual(liveToolDetail(name: name, summary: summary, command: cmd), expected)
        }
    }

    func testExtractChatDetailIgnoresPreviousTurnAndDetectsThinking() {
        let finishedLog = ChatLog(lane: "c")
        finishedLog.add(["id": 1, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "/a/Old.swift"])
        finishedLog.add(["id": 2, "type": "assistant", "text": "Done"])
        XCTAssertEqual(LiveActivityInput.extractChatDetail(from: finishedLog.items), "")

        let thinkingLog = ChatLog(lane: "c")
        thinkingLog.add(["id": 1, "type": "user", "text": "Plan it"])
        thinkingLog.add(["id": 2, "type": "reasoning", "text": "Checking layout constraints"])
        XCTAssertEqual(LiveActivityInput.extractChatDetail(from: thinkingLog.items), "Thinking")
    }

    func testSessionDetailUsesLiveDoingAndProjectWithModel() throws {
        let s1 = makeSession(pid: 501, name: "Refactor", status: "busy", project: "seimei", doing: ["tool": "Bash", "what": "cargo test"])
        let snap1 = try derive(LiveActivityInput(sessions: [s1]))
        XCTAssertEqual(snap1.detail, "Running: cargo test"); XCTAssertEqual(snap1.items.first?.detail, "Running: cargo test")

        let s2 = makeSession(pid: 502, name: "Fix island", status: "busy", project: "seimei", kind: "terminal", model: "agent-sonnet-4-6")
        let snap2 = try derive(LiveActivityInput(sessions: [s2]))
        XCTAssertEqual(snap2.detail, "seimei, sonnet-4-6")
    }

    func testFromHistoryJSONExtractsActiveChatToolDetail() throws {
        let json: [String: Any] = [
            "state": ["busy": true],
            "events": [
                ["id": 1, "type": "user", "text": "Check LiveActivity"],
                ["id": 2, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "/repo/ios/LiveActivity.swift"],
            ],
        ]
        let snap = try derive(LiveActivityInput.fromHistoryJSON(json))
        XCTAssertEqual(snap.detail, "Reading LiveActivity.swift"); XCTAssertEqual(snap.items.first?.detail, "Reading LiveActivity.swift")
    }

    func testEncodedPayloadStaysWellUnderActivityKit4KBLimit() throws {
        let longText = String(repeating: "very-long-description-", count: 20)
        let workers = (1...6).map { makeWorker(id: "worker-long-id-\($0)-\(longText)", name: "worker-\($0)-\(longText)", state: "running", doing: longText, updated: Double($0)) }
        let snap = try derive(LiveActivityInput(dispatcherBusy: true, workers: workers, chatToolDetail: longText))
        XCTAssertEqual(snap.items.count, LiveActivitySnapshot.maxItems); XCTAssertEqual(snap.extraCount, 4)
        XCTAssertLessThan(try JSONEncoder().encode(snap).count, 2048)
    }

    func testWorkerPlanStepsDriveProgressFractionBadgeAndCurrentStepFallback() throws {
        let worker = makeWorker(id: "w1", name: "builder", state: "running", doing: "", task: "Build app")
        let task = makeTask(id: "t1", title: "Build app", worker: "w1", steps: [
            ("Inspect code", "completed"), ("Edit views", "completed"), ("Run swift test", "in_progress"), ("Commit branch", "pending"),
        ])
        let snap = try derive(LiveActivityInput(workers: [worker], tasks: [task]))
        XCTAssertEqual(snap.phase, .running); XCTAssertEqual(snap.detail, "Run swift test")
        XCTAssertEqual(snap.completedSteps, 2); XCTAssertEqual(snap.totalSteps, 4); XCTAssertEqual(snap.progressFraction, 0.5)
        XCTAssertEqual(snap.progressLabel, "2/4 steps"); XCTAssertEqual(snap.compactProgressBadge, "2/4")
        XCTAssertEqual(snap.items.first?.stepBadge, "2/4"); XCTAssertEqual(snap.items.first?.progressFraction, 0.5)

        let done = try derive(LiveActivityInput(), prev: snap, at: 42)
        XCTAssertEqual(done.phase, .done); XCTAssertEqual(done.title, "builder"); XCTAssertEqual(done.detail, "4 steps done")
        XCTAssertEqual(done.completedSteps, 4); XCTAssertEqual(done.totalSteps, 4); XCTAssertEqual(done.progressFraction, 1.0)
        XCTAssertEqual(done.progressLabel, "4/4 steps"); XCTAssertEqual(done.finishedAt, baseNow.addingTimeInterval(42))
        XCTAssertEqual(done.finishedDurationText, "42s")
    }

    func testMultiTaskBatchTracksIncrementalCompletionAndUsesAllDone() throws {
        let w1 = makeWorker(id: "w1", name: "alpha", state: "running", updated: 300)
        let w2 = makeWorker(id: "w2", name: "beta", state: "running", updated: 200)
        let w3 = makeWorker(id: "w3", name: "gamma", state: "running", updated: 100)

        let s1 = try derive(LiveActivityInput(workers: [w1, w2, w3]))
        XCTAssertEqual(s1.completedTasks, 0); XCTAssertEqual(s1.totalTasks, 3)
        XCTAssertEqual(s1.progressFraction, 0.0); XCTAssertEqual(s1.progressLabel, "0/3 done"); XCTAssertNil(s1.compactProgressBadge)

        let s2 = try derive(LiveActivityInput(workers: [w1, w2]), prev: s1, at: 15)
        XCTAssertEqual(s2.completedTasks, 1); XCTAssertEqual(s2.totalTasks, 3)
        XCTAssertEqual(s2.progressFraction ?? -1, 1.0 / 3.0, accuracy: 0.001)
        XCTAssertEqual(s2.progressLabel, "1/3 done"); XCTAssertEqual(s2.compactProgressBadge, "1/3")

        let s3 = try derive(LiveActivityInput(workers: [w1]), prev: s2, at: 35)
        XCTAssertEqual(s3.completedTasks, 2); XCTAssertEqual(s3.totalTasks, 3)
        XCTAssertEqual(s3.progressFraction ?? -1, 2.0 / 3.0, accuracy: 0.001)
        XCTAssertEqual(s3.progressLabel, "2/3 done"); XCTAssertEqual(s3.compactProgressBadge, "2/3")

        let done = try derive(LiveActivityInput(), prev: s3, at: 75)
        XCTAssertEqual(done.phase, .done); XCTAssertEqual(done.title, "All done"); XCTAssertEqual(done.detail, "3 tasks done")
        XCTAssertEqual(done.completedTasks, 3); XCTAssertEqual(done.totalTasks, 3); XCTAssertEqual(done.progressFraction, 1.0)
        XCTAssertEqual(done.progressLabel, "3/3 tasks"); XCTAssertEqual(done.finishedDurationText, "1m 15s")
    }

    func testDispatcherTurnStepsAndHistoryJSONParsing() throws {
        let json: [String: Any] = [
            "state": ["busy": true],
            "events": [
                ["id": 1, "type": "user", "text": "Run checks"],
                ["id": 2, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "/repo/A.swift"],
                ["id": 3, "type": "tool_result", "tool_id": "t1", "text": "ok"],
                ["id": 4, "type": "tool", "tool_id": "t2", "name": "Bash", "summary": "swift test"],
            ],
        ]
        let input = LiveActivityInput.fromHistoryJSON(json)
        XCTAssertEqual(input.turnSteps, 2)
        let snap = try derive(input)
        XCTAssertEqual(snap.completedSteps, 2); XCTAssertEqual(snap.totalSteps, 0); XCTAssertNil(snap.progressFraction); XCTAssertEqual(snap.progressLabel, "2 steps")

        let done = try derive(LiveActivityInput(), prev: snap, at: 20)
        XCTAssertEqual(done.phase, .done); XCTAssertEqual(done.detail, "2 steps done")
        XCTAssertEqual(done.progressLabel, "2 steps"); XCTAssertEqual(done.finishedDurationText, "20s")
    }

    func testFailedWorkerTransitionsToFailedPhasePreservingPartialSteps() throws {
        let active = try derive(LiveActivityInput(
            workers: [makeWorker(id: "w1", name: "deployer", state: "running", doing: "Building", updated: 500)],
            tasks: [makeTask(id: "t1", title: "Deploy", worker: "w1", steps: [("Build", "completed"), ("Test", "in_progress"), ("Ship", "pending")])]
        ))
        let failedWorker = WorkerInfo(json: ["id": "w1", "name": "deployer", "state": "failed", "summary": "Unit tests exited with status 1", "updated": baseNow.addingTimeInterval(25).timeIntervalSince1970])!
        let failed = try derive(LiveActivityInput(workers: [failedWorker]), prev: active, at: 25)
        XCTAssertEqual(failed.phase, .failed); XCTAssertTrue(failed.phase.isTerminal); XCTAssertFalse(failed.isActive)
        XCTAssertEqual(failed.title, "deployer"); XCTAssertEqual(failed.detail, "Unit tests exited with status 1")
        XCTAssertEqual(failed.completedSteps, 1); XCTAssertEqual(failed.totalSteps, 3)
        XCTAssertEqual(failed.progressFraction ?? -1, 1.0 / 3.0, accuracy: 0.001)
        XCTAssertEqual(failed.progressLabel, "1/3 steps"); XCTAssertEqual(failed.finishedDurationText, "25s"); XCTAssertEqual(failed.route, .agents)
    }

    func testChatErrorNoteTransitionsDispatcherTurnToFailed() throws {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "Run deploy"])
        log.add(["id": 2, "type": "system", "level": "error", "text": "Connection reset by peer"])
        XCTAssertEqual(LiveActivityInput.extractChatError(from: log.items), "Connection reset by peer")

        let running = try derive(LiveActivityInput(dispatcherBusy: true, chatToolDetail: "Deploying"))
        let failed = try derive(LiveActivityInput(chatError: LiveActivityInput.extractChatError(from: log.items)), prev: running, at: 12)
        XCTAssertEqual(failed.phase, .failed); XCTAssertEqual(failed.title, "seimei")
        XCTAssertEqual(failed.detail, "Connection reset by peer"); XCTAssertEqual(failed.finishedDurationText, "12s")

        log.add(["id": 3, "type": "assistant", "text": "Recovered and finished."])
        XCTAssertEqual(LiveActivityInput.extractChatError(from: log.items), "")
    }

    func testCoordinatorHoldsCompletionForTenSecondsAndIgnoresIdlePolls() throws {
        var c = LiveActivityCoordinator()
        guard case .start(let runningSnap) = c.sync(input: LiveActivityInput(dispatcherBusy: true, chatToolDetail: "Testing"), hasActiveActivity: false, canStartActivity: true, now: baseNow) else {
            return XCTFail("Expected .start")
        }
        XCTAssertEqual(runningSnap.phase, .running)

        let finishTime = baseNow.addingTimeInterval(30)
        guard case .holdCompletion(let doneSnap, let dismissAt, let gen) = c.sync(input: LiveActivityInput(), hasActiveActivity: true, canStartActivity: true, allowDeferredDismissal: true, now: finishTime) else {
            return XCTFail("Expected .holdCompletion")
        }
        XCTAssertEqual(doneSnap.phase, .done); XCTAssertEqual(doneSnap.finishedDurationText, "30s")
        XCTAssertEqual(dismissAt, finishTime.addingTimeInterval(LiveActivitySnapshot.completionDisplayDuration))
        XCTAssertEqual(LiveActivitySnapshot.completionDisplayDuration, 10)
        XCTAssertTrue(c.hasPendingCompletion); XCTAssertFalse(c.isWorking)

        XCTAssertEqual(c.sync(input: LiveActivityInput(), hasActiveActivity: true, canStartActivity: true, now: finishTime.addingTimeInterval(3)), .none)
        XCTAssertTrue(c.hasPendingCompletion)

        XCTAssertEqual(c.completionTimerFired(generation: gen), .endImmediately(doneSnap))
        XCTAssertFalse(c.hasPendingCompletion); XCTAssertNil(c.lastSnapshot)
    }

    func testCoordinatorReactivationDuringCompletionHoldCancelsStaleTimer() throws {
        var c = LiveActivityCoordinator()
        _ = c.sync(input: LiveActivityInput(dispatcherBusy: true, chatToolDetail: "First task"), hasActiveActivity: false, canStartActivity: true, now: baseNow)
        let finishTime = baseNow.addingTimeInterval(20)
        guard case .holdCompletion(_, _, let staleGen) = c.sync(input: LiveActivityInput(), hasActiveActivity: true, canStartActivity: true, now: finishTime) else {
            return XCTFail("Expected .holdCompletion")
        }

        let restartTime = finishTime.addingTimeInterval(4)
        let second = LiveActivityInput(workers: [makeWorker(id: "w2", name: "runner", state: "running", doing: "Linting")])
        guard case .update(let freshSnap) = c.sync(input: second, hasActiveActivity: true, canStartActivity: false, now: restartTime) else {
            return XCTFail("Expected .update")
        }
        XCTAssertEqual(freshSnap.phase, .running); XCTAssertEqual(freshSnap.title, "runner")
        XCTAssertEqual(freshSnap.startedAt, restartTime); XCTAssertEqual(freshSnap.completedTasks, 0); XCTAssertEqual(freshSnap.totalTasks, 1)
        XCTAssertFalse(c.hasPendingCompletion); XCTAssertTrue(c.isWorking)

        XCTAssertEqual(c.completionTimerFired(generation: staleGen), .none)
        XCTAssertTrue(c.isWorking); XCTAssertEqual(c.lastSnapshot?.title, "runner")
    }

    func testCoordinatorBackgroundRefreshAndSuspensionHandoffUseAfterPolicy() throws {
        let finishTime = baseNow.addingTimeInterval(50)
        var bg = LiveActivityCoordinator()
        _ = bg.sync(input: LiveActivityInput(dispatcherBusy: true), hasActiveActivity: false, canStartActivity: true, now: baseNow)
        guard case .endAfter(let bgDone, let bgAt) = bg.sync(input: LiveActivityInput(), hasActiveActivity: true, canStartActivity: false, allowDeferredDismissal: false, now: finishTime) else {
            return XCTFail("Expected .endAfter")
        }
        XCTAssertEqual(bgDone.phase, .done); XCTAssertEqual(bgAt, finishTime.addingTimeInterval(10)); XCTAssertFalse(bg.hasPendingCompletion)

        var fg = LiveActivityCoordinator()
        _ = fg.sync(input: LiveActivityInput(dispatcherBusy: true), hasActiveActivity: false, canStartActivity: true, now: baseNow)
        _ = fg.sync(input: LiveActivityInput(), hasActiveActivity: true, canStartActivity: true, allowDeferredDismissal: true, now: finishTime)
        guard case .endAfter(let handoffSnap, let handoffAt) = fg.handOffCompletionToSystem(now: finishTime.addingTimeInterval(3)) else {
            return XCTFail("Expected .endAfter on handoff")
        }
        XCTAssertEqual(handoffSnap.phase, .done); XCTAssertEqual(handoffAt, finishTime.addingTimeInterval(10)); XCTAssertFalse(fg.hasPendingCompletion)
    }

    func testCoordinatorRestoreHandlesActiveAndExpiredTerminalActivities() {
        let doneSnap = LiveActivitySnapshot(title: "seimei", detail: "Done", runningCount: 0, needsApproval: false, startedAt: baseNow, phase: .done, route: .chat, finishedAt: baseNow.addingTimeInterval(20))

        var fresh = LiveActivityCoordinator()
        guard case .holdCompletion(_, let dismissAt, _) = fresh.restore(snapshot: doneSnap, staleDate: baseNow.addingTimeInterval(30), now: baseNow.addingTimeInterval(24)) else {
            return XCTFail("Expected .holdCompletion")
        }
        XCTAssertEqual(dismissAt, baseNow.addingTimeInterval(30)); XCTAssertTrue(fresh.hasPendingCompletion)

        var stale = LiveActivityCoordinator()
        XCTAssertEqual(stale.restore(snapshot: doneSnap, staleDate: baseNow.addingTimeInterval(30), now: baseNow.addingTimeInterval(45)), .endImmediately(doneSnap))
        XCTAssertFalse(stale.hasPendingCompletion)
    }

    func testCoordinatorRefreshesUnchangedActivityBeforeStaleExpiryAndRecoversStaleActivity() throws {
        var c = LiveActivityCoordinator()
        let input = LiveActivityInput(workers: [makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling")])
        guard case .start(let initialSnap) = c.sync(input: input, hasActiveActivity: false, canStartActivity: true, now: baseNow) else {
            return XCTFail("Expected .start")
        }
        XCTAssertEqual(c.lastPushAt, baseNow)
        XCTAssertEqual(c.sync(input: input, hasActiveActivity: true, canStartActivity: false, now: baseNow.addingTimeInterval(LiveActivityCoordinator.staleRefreshInterval - 1)), .none)

        let refreshTime = baseNow.addingTimeInterval(LiveActivityCoordinator.staleRefreshInterval)
        XCTAssertEqual(c.sync(input: input, hasActiveActivity: true, canStartActivity: false, now: refreshTime), .update(initialSnap))
        XCTAssertEqual(c.lastPushAt, refreshTime)
        XCTAssertEqual(c.sync(input: input, hasActiveActivity: true, canStartActivity: false, now: refreshTime.addingTimeInterval(30)), .none)

        let staleTime = refreshTime.addingTimeInterval(60)
        XCTAssertEqual(c.sync(input: input, hasActiveActivity: true, canStartActivity: false, activityIsStale: true, now: staleTime), .update(initialSnap))
        XCTAssertEqual(c.lastPushAt, staleTime)
    }

    func testCoordinatorRestoreActiveWithNearOrPastStaleDateRefreshesOnNextSync() throws {
        let input = LiveActivityInput(workers: [makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling")])
        let activeSnap = try derive(input)
        var c = LiveActivityCoordinator()
        XCTAssertEqual(c.restore(snapshot: activeSnap, staleDate: baseNow.addingTimeInterval(-60), now: baseNow), .none)
        XCTAssertEqual(c.sync(input: input, hasActiveActivity: true, canStartActivity: false, now: baseNow.addingTimeInterval(5)), .update(activeSnap))
    }

    func testBackgroundRefreshIdentifierPrefersPermittedPlistEntryOverResignedBundleId() {
        let cases: [([String], String?, String)] = [
            (["com.hisamiowo.seimei.refresh"], "com.hisamiowo.seimei.ABC123TEAM", "com.hisamiowo.seimei.refresh"),
            (["com.example.other", "com.example.app.refresh"], "com.example.rewritten", "com.example.app.refresh"),
            ([], "com.example.custom", "com.example.custom.refresh"),
            ([], nil, "com.hisamiowo.seimei.refresh"),
        ]
        for (permitted, bundle, expected) in cases {
            XCTAssertEqual(LiveActivityCoordinator.resolveBackgroundRefreshIdentifier(permittedIdentifiers: permitted, bundleIdentifier: bundle), expected)
        }
    }

    func testPendingOutgoingStartsOptimisticallyAndHandsOffWithoutFalseDone() throws {
        var c = LiveActivityCoordinator()
        guard case .start(let sending) = c.sync(input: LiveActivityInput(hasPendingOutgoing: true), hasActiveActivity: false, canStartActivity: true, now: baseNow) else {
            return XCTFail("Expected .start")
        }
        XCTAssertEqual(sending.phase, .running); XCTAssertEqual(sending.title, "seimei")
        XCTAssertEqual(sending.detail, "Sending\u{2026}"); XCTAssertEqual(sending.items.map(\.id), ["chat:sending"])

        guard case .update(let busy) = c.sync(input: LiveActivityInput(dispatcherBusy: true, chatToolDetail: "Reading files"), hasActiveActivity: true, canStartActivity: false, now: baseNow.addingTimeInterval(1)) else {
            return XCTFail("Expected .update")
        }
        XCTAssertEqual(busy.phase, .running); XCTAssertEqual(busy.detail, "Reading files")
        XCTAssertEqual(busy.completedTasks, 0); XCTAssertEqual(busy.totalTasks, 1)

        var failed = LiveActivityCoordinator()
        _ = failed.sync(input: LiveActivityInput(hasPendingOutgoing: true), hasActiveActivity: false, canStartActivity: true, now: baseNow)
        XCTAssertEqual(failed.sync(input: LiveActivityInput(hasPendingOutgoing: false), hasActiveActivity: true, canStartActivity: true, now: baseNow.addingTimeInterval(2)), .endImmediately(nil))
        XCTAssertFalse(failed.hasPendingCompletion)
    }

    func testFromHistoryJSONUsesFallbackSessionsWhenSessionsKeyAbsent() throws {
        let runningSession = makeSession(pid: 77, name: "Build fix", status: "busy", project: "seimei")
        let base: [String: Any] = ["name": "seimei", "state": ["busy": false], "workers": [], "events": []]
        let snap = try derive(LiveActivityInput.fromHistoryJSON(base, fallbackSessions: [runningSession]))
        XCTAssertEqual(snap.phase, .running); XCTAssertEqual(snap.title, "Build fix"); XCTAssertEqual(snap.route, .agents)

        var withEmpty = base; withEmpty["sessions"] = []
        XCTAssertTrue(LiveActivityInput.fromHistoryJSON(withEmpty, fallbackSessions: [runningSession]).sessions.isEmpty)
    }
}
