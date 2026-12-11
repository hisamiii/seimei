import Foundation
import XCTest

@testable import SeimeiKit

final class LiveActivityTests: XCTestCase {
    private let baseNow = Date(timeIntervalSince1970: 1_700_000_500)

    private func makeWorker(
        id: String,
        name: String,
        state: String,
        doing: String = "",
        task: String = "",
        question: String = "",
        project: String = "",
        updated: Double = 100,
        archived: Bool = false
    ) -> WorkerInfo {
        WorkerInfo(json: [
            "id": id,
            "name": name,
            "state": state,
            "doing": doing,
            "task": task,
            "question": question,
            "project": project,
            "updated": updated,
            "archived": archived,
        ])!
    }

    private func makeSession(
        pid: Int64,
        name: String,
        status: String,
        project: String = "",
        via: String = "",
        kind: String = "",
        model: String = "",
        doing: Any? = nil,
        line: String = "",
        waitingFor: String = "",
        waitingText: String = "",
        ask: String = "",
        question: Bool = false,
        updated: Double = 100,
        archived: Bool = false
    ) -> SessionInfo {
        var json: [String: Any] = [
            "pid": pid,
            "name": name,
            "status": status,
            "project": project,
            "via": via,
            "kind": kind,
            "model": model,
            "line": line,
            "waiting_for": waitingFor,
            "waiting_text": waitingText,
            "ask": ask,
            "question": question,
            "updated": updated,
            "archived": archived,
        ]
        if let doing {
            json["doing"] = doing
        }
        return SessionInfo(json: json)!
    }

    private func makeThread(
        id: String,
        name: String,
        busy: Bool = true,
        doing: String = "",
        model: String = "",
        updated: Double = 100,
        archived: Bool = false
    ) -> ThreadInfo {
        ThreadInfo(json: [
            "id": id,
            "name": name,
            "state": busy ? "running" : "idle",
            "busy": busy,
            "doing": doing,
            "model": model,
            "updated": updated,
            "archived": archived,
        ])!
    }

    private func makeTask(
        id: String,
        title: String,
        state: String = "running",
        worker: String? = nil,
        steps: [(title: String, state: String)] = []
    ) -> TaskItem {
        var json: [String: Any] = [
            "id": id,
            "title": title,
            "state": state,
            "steps": steps.map { ["title": $0.title, "state": $0.state] },
        ]
        if let worker {
            json["worker"] = worker
        }
        return TaskItem(json: json)!
    }

    func testIdleReturnsNilWithoutPrevious() {
        let input = LiveActivityInput()
        XCTAssertNil(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
    }

    func testSingleDispatcherTurnWithDetail() throws {
        let input = LiveActivityInput(
            dispatcherBusy: true,
            chatToolDetail: "Running cargo test\nsecond line ignored"
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.title, "seimei")
        XCTAssertEqual(snap.detail, "Running cargo test")
        XCTAssertEqual(snap.runningCount, 1)
        XCTAssertFalse(snap.needsApproval)
        XCTAssertEqual(snap.approvalCount, 0)
        XCTAssertEqual(snap.startedAt, baseNow)
        XCTAssertEqual(snap.route, .chat)
        XCTAssertEqual(snap.routeURL, "seimei://chat")
        XCTAssertEqual(snap.items, [
            LiveActivityTaskItem(id: "chat:main", name: "seimei", detail: "Running cargo test", phase: .running),
        ])
        XCTAssertEqual(snap.extraCount, 0)
    }

    func testSingleDispatcherTurnDefaultsDetailWhenEmpty() throws {
        let input = LiveActivityInput(dispatcherBusy: true)
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.detail, "Working\u{2026}")
        XCTAssertEqual(snap.startedAt, baseNow)
        XCTAssertEqual(snap.route, .chat)
    }

    func testSingleRunningWorkerRoutesToAgents() throws {
        let worker = makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling workspace")
        let input = LiveActivityInput(workers: [worker])
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.title, "builder")
        XCTAssertEqual(snap.detail, "Compiling workspace")
        XCTAssertEqual(snap.runningCount, 1)
        XCTAssertFalse(snap.needsApproval)
        XCTAssertEqual(snap.route, .agents)
        XCTAssertEqual(snap.routeURL, "seimei://agents")
    }

    func testSingleRunningSessionRoutesToAgents() throws {
        let session = makeSession(pid: 9001, name: "Fix auth race", status: "busy", project: "seimei", via: "terminal")
        let input = LiveActivityInput(sessions: [session])
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.title, "Fix auth race")
        XCTAssertEqual(snap.detail, "seimei")
        XCTAssertEqual(snap.runningCount, 1)
        XCTAssertEqual(snap.route, .agents)
    }

    func testMultipleRunningAgentsAndSessions() throws {
        let w1 = makeWorker(id: "w1", name: "alpha", state: "running", doing: "Testing", updated: 200)
        let w2 = makeWorker(id: "w2", name: "beta", state: "starting", updated: 150)
        let s1 = makeSession(pid: 101, name: "ios-island", status: "busy", via: "terminal", updated: 300)
        let archived = makeWorker(id: "w3", name: "old", state: "running", archived: true)
        let idle = makeSession(pid: 102, name: "idle-shell", status: "idle")

        let input = LiveActivityInput(workers: [w1, w2, archived], sessions: [s1, idle])
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.runningCount, 3)
        XCTAssertEqual(snap.title, "3 agents running")
        XCTAssertEqual(snap.detail, "alpha, beta +1")
        XCTAssertEqual(snap.route, .agents)
        XCTAssertEqual(snap.items.map(\.name), ["alpha", "beta", "ios-island"])
        XCTAssertEqual(snap.extraCount, 0)
    }

    func testDispatcherPlusRunningAgentsCombinesCountsAndRoutesToChat() throws {
        let w1 = makeWorker(id: "w1", name: "alpha", state: "running")
        let s1 = makeSession(pid: 202, name: "dev-shell", status: "running", via: "terminal")
        let input = LiveActivityInput(
            dispatcherBusy: true,
            workers: [w1],
            sessions: [s1],
            chatToolDetail: "Checking CI status"
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.runningCount, 3)
        XCTAssertEqual(snap.title, "3 tasks running")
        XCTAssertEqual(snap.detail, "Checking CI status")
        XCTAssertEqual(snap.route, .chat)
    }

    func testPendingApprovalTakesPriorityOverRunningWork() throws {
        let w1 = makeWorker(id: "w1", name: "alpha", state: "running", doing: "Building")
        let card = PendingApprovalInfo(aid: "a1", title: "seimei wants to run git push", detail: "git push origin main")
        let input = LiveActivityInput(
            dispatcherBusy: true,
            workers: [w1],
            pendingApprovals: [card],
            pendingApprovalCount: 1
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .waiting)
        XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.approvalCount, 1)
        XCTAssertEqual(snap.runningCount, 2)
        XCTAssertEqual(snap.title, "seimei wants to run git push")
        XCTAssertEqual(snap.detail, "git push origin main")
        XCTAssertEqual(snap.route, .chat)
    }

    func testMultiplePendingApprovalsSummarizeCount() throws {
        let c1 = PendingApprovalInfo(aid: "a1", title: "seimei asks for a secret", detail: "API token")
        let c2 = PendingApprovalInfo(aid: "a2", title: "seimei asks you", detail: "Ship now?")
        let input = LiveActivityInput(pendingApprovals: [c1, c2], pendingApprovalCount: 2)
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .waiting)
        XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.approvalCount, 2)
        XCTAssertEqual(snap.title, "2 items need attention")
        XCTAssertEqual(snap.detail, "seimei asks for a secret")
        XCTAssertEqual(snap.route, .chat)
    }

    func testAskingAgentTakesPriorityOverRunningAgentsAndRoutesToAgents() throws {
        let running = makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling")
        let asking = makeWorker(id: "w2", name: "reviewer", state: "asking", question: "Merge to main?")
        let input = LiveActivityInput(workers: [running, asking])
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .waiting)
        XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.approvalCount, 1)
        XCTAssertEqual(snap.runningCount, 1)
        XCTAssertEqual(snap.title, "reviewer asks you")
        XCTAssertEqual(snap.detail, "Merge to main?")
        XCTAssertEqual(snap.route, .agents)
    }

    func testAskingSessionSetsWaitingPhase() throws {
        let asking = makeSession(pid: 55, name: "Deploy session", status: "waiting", via: "terminal", waitingFor: "approval")
        let input = LiveActivityInput(sessions: [asking])
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .waiting)
        XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.title, "Deploy session needs input")
        XCTAssertEqual(snap.detail, "Waiting for approval")
        XCTAssertEqual(snap.route, .agents)
    }

    func testTransitionToIdleEmitsDoneOnceThenNil() throws {
        let running = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(dispatcherBusy: true, chatToolDetail: "Editing"),
            previous: nil,
            now: baseNow
        ))
        XCTAssertEqual(running.phase, .running)

        // Preserves startedAt across active updates.
        let later = baseNow.addingTimeInterval(30)
        let updated = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(dispatcherBusy: true, chatToolDetail: "Testing"),
            previous: running,
            now: later
        ))
        XCTAssertEqual(updated.startedAt, baseNow)

        // Transition to idle emits .done preserving startedAt and route.
        let done = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(),
            previous: updated,
            now: later.addingTimeInterval(10)
        ))
        XCTAssertEqual(done.phase, .done)
        XCTAssertEqual(done.title, "seimei")
        XCTAssertEqual(done.detail, "Done")
        XCTAssertEqual(done.runningCount, 0)
        XCTAssertFalse(done.needsApproval)
        XCTAssertEqual(done.startedAt, baseNow)
        XCTAssertEqual(done.route, .chat)

        // Subsequent idle after .done returns nil.
        XCTAssertNil(LiveActivitySnapshot.derive(
            from: LiveActivityInput(),
            previous: done,
            now: later.addingTimeInterval(15)
        ))

        // New work after .done starts fresh with a new startedAt.
        let freshNow = later.addingTimeInterval(60)
        let fresh = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(workers: [makeWorker(id: "w9", name: "runner", state: "running")]),
            previous: done,
            now: freshNow
        ))
        XCTAssertEqual(fresh.phase, .running)
        XCTAssertEqual(fresh.startedAt, freshNow)
        XCTAssertEqual(fresh.route, .agents)
    }

    func testMultiTaskTransitionToIdleUsesAllDoneTitle() throws {
        let w1 = makeWorker(id: "w1", name: "a", state: "running")
        let w2 = makeWorker(id: "w2", name: "b", state: "running")
        let running = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(workers: [w1, w2]),
            previous: nil,
            now: baseNow
        ))
        let done = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(),
            previous: running,
            now: baseNow.addingTimeInterval(20)
        ))
        XCTAssertEqual(done.phase, .done)
        XCTAssertEqual(done.title, "All done")
        XCTAssertEqual(done.route, .agents)
    }

    func testPendingApprovalExtractionFromChatLog() {
        let log = ChatLog(lane: "c")
        log.add([
            "id": 1, "type": "approval", "aid": "a1", "who": "seimei",
            "action": "bash", "target": "run tests", "detail": "cargo test",
        ])
        log.add([
            "id": 2, "type": "approval_done", "aid": "a1", "outcome": "approved",
        ])
        log.add([
            "id": 3, "type": "approval", "aid": "a2", "who": "builder",
            "action": "question", "target": "Use release build?", "detail": "",
        ])
        log.add([
            "id": 4, "type": "approval", "aid": "a3", "who": "seimei",
            "action": "secret", "target": "", "detail": "",
            "secret": ["name": "GH_TOKEN", "label": "GitHub token", "reason": "Push branch"],
        ])

        let pending = PendingApprovalInfo.fromChatItems(log.items)
        XCTAssertEqual(pending.count, 2)
        XCTAssertEqual(pending[0].aid, "a2")
        XCTAssertEqual(pending[0].title, "builder asks you")
        XCTAssertEqual(pending[0].detail, "Use release build?")
        XCTAssertEqual(pending[1].aid, "a3")
        XCTAssertEqual(pending[1].title, "seimei asks for a secret")
        XCTAssertEqual(pending[1].detail, "GitHub token")
    }

    func testFromHistoryJSONParsesLiveStateAndApprovals() throws {
        let json: [String: Any] = [
            "state": [
                "busy": true,
            ],
            "workers": [
                ["id": "w1", "name": "worker-1", "state": "running", "doing": "Linting"],
            ],
            "sessions": [
                ["pid": 42, "name": "dev-shell", "status": "busy", "via": "terminal"],
            ],
            "events": [
                [
                    "id": 10, "type": "approval", "aid": "a10", "who": "seimei",
                    "action": "edit", "target": "edit Info.plist", "detail": "Add live activities",
                ],
            ],
        ]
        let input = LiveActivityInput.fromHistoryJSON(json)
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .waiting)
        XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.runningCount, 3)
        XCTAssertEqual(snap.title, "seimei wants to edit Info.plist")
        XCTAssertEqual(snap.detail, "Add live activities")
        XCTAssertEqual(snap.route, .chat)
    }

    func testDeepLinkRouteParsingAndCodableRoundTrip() throws {
        XCTAssertEqual(LiveActivityRoute.parse(URL(string: "seimei://chat")!), .chat)
        XCTAssertEqual(LiveActivityRoute.parse(URL(string: "SEIMEI://AGENTS")!), .agents)
        XCTAssertNil(LiveActivityRoute.parse(URL(string: "https://example.com/chat")!))
        XCTAssertNil(LiveActivityRoute.parse(URL(string: "seimei://unknown")!))

        let snap = LiveActivitySnapshot(
            title: "seimei",
            detail: "Running tests",
            runningCount: 2,
            needsApproval: false,
            approvalCount: 0,
            startedAt: baseNow,
            phase: .running,
            route: .chat,
            items: [
                LiveActivityTaskItem(id: "chat:main", name: "seimei", detail: "Running: swift test", phase: .running, completedSteps: 3, totalSteps: 0),
                LiveActivityTaskItem(id: "worker:w1", name: "builder", detail: "Compiling", phase: .running, completedSteps: 2, totalSteps: 5),
            ],
            extraCount: 1,
            completedSteps: 2,
            totalSteps: 5,
            completedTasks: 1,
            totalTasks: 3,
            finishedAt: baseNow.addingTimeInterval(45)
        )
        let encoded = try JSONEncoder().encode(snap)
        let decoded = try JSONDecoder().decode(LiveActivitySnapshot.self, from: encoded)
        XCTAssertEqual(decoded, snap)
    }

    func testBackwardsCompatibleDecodingDefaultsItemsAndExtraCount() throws {
        let legacyJSON = """
        {
            "title": "seimei",
            "detail": "Working",
            "runningCount": 1,
            "needsApproval": false,
            "startedAt": 1700000500,
            "phase": "running",
            "route": "seimei://chat"
        }
        """.data(using: .utf8)!
        let decoded = try JSONDecoder().decode(LiveActivitySnapshot.self, from: legacyJSON)
        XCTAssertEqual(decoded.title, "seimei")
        XCTAssertEqual(decoded.approvalCount, 0)
        XCTAssertTrue(decoded.items.isEmpty)
        XCTAssertEqual(decoded.extraCount, 0)
        XCTAssertEqual(decoded.completedSteps, 0)
        XCTAssertEqual(decoded.totalSteps, 0)
        XCTAssertEqual(decoded.completedTasks, 0)
        XCTAssertEqual(decoded.totalTasks, 0)
        XCTAssertNil(decoded.finishedAt)
    }

    func testTwoTasksProduceTwoStructuredItemsWithZeroExtraCount() throws {
        let worker = makeWorker(id: "w1", name: "builder", state: "running", doing: "Running swift test", updated: 200)
        let input = LiveActivityInput(
            dispatcherBusy: true,
            workers: [worker],
            chatToolDetail: "Reading LiveActivity.swift"
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.runningCount, 2)
        XCTAssertEqual(snap.extraCount, 0)
        XCTAssertEqual(snap.items, [
            LiveActivityTaskItem(id: "chat:main", name: "seimei", detail: "Reading LiveActivity.swift", phase: .running),
            LiveActivityTaskItem(id: "worker:w1", name: "builder", detail: "Running swift test", phase: .running),
        ])
    }

    func testFiveActiveTasksCapItemsAtThreeAndReportExtraCount() throws {
        let w1 = makeWorker(id: "w1", name: "alpha", state: "running", doing: "Building", updated: 400)
        let w2 = makeWorker(id: "w2", name: "beta", state: "running", doing: "Testing", updated: 300)
        let s1 = makeSession(pid: 101, name: "Fix island", status: "busy", project: "seimei", kind: "terminal", model: "agent-sonnet-4", updated: 250)
        let t1 = makeThread(id: "t1", name: "Docs cleanup", doing: "Editing README.md", updated: 200)
        let input = LiveActivityInput(
            dispatcherBusy: true,
            workers: [w1, w2],
            sessions: [s1],
            threads: [t1]
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.runningCount, 5)
        XCTAssertEqual(snap.items.count, LiveActivitySnapshot.maxItems)
        XCTAssertEqual(snap.extraCount, 2)
        XCTAssertEqual(snap.totalItemCount, 5)
        XCTAssertEqual(snap.items.map(\.name), ["seimei", "alpha", "beta"])
    }

    func testApprovalWaitingItemsSortAheadOfRunningTasks() throws {
        let runningWorker = makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling", updated: 500)
        let askingWorker = makeWorker(id: "w2", name: "reviewer", state: "asking", question: "Approve PR?", updated: 400)
        let askingSession = makeSession(pid: 88, name: "Deploy session", status: "waiting", ask: "Run migration?", updated: 300)
        let card = PendingApprovalInfo(aid: "a1", title: "seimei wants to push", detail: "git push")
        let input = LiveActivityInput(
            dispatcherBusy: true,
            workers: [runningWorker, askingWorker],
            sessions: [askingSession],
            pendingApprovals: [card],
            pendingApprovalCount: 1
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .waiting)
        XCTAssertTrue(snap.needsApproval)
        XCTAssertEqual(snap.approvalCount, 3)
        XCTAssertEqual(snap.items.count, 3)
        XCTAssertEqual(snap.extraCount, 2)
        XCTAssertEqual(snap.items[0].phase, .waiting)
        XCTAssertEqual(snap.items[0].name, "seimei wants to push")
        XCTAssertEqual(snap.items[1].phase, .waiting)
        XCTAssertEqual(snap.items[1].name, "reviewer")
        XCTAssertEqual(snap.items[1].detail, "Approve PR?")
        XCTAssertEqual(snap.items[2].phase, .waiting)
        XCTAssertEqual(snap.items[2].name, "Deploy session")
        XCTAssertEqual(snap.items[2].detail, "Run migration?")
    }

    func testSpecificToolDetailExtraction() throws {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "Fix the island"])
        log.add([
            "id": 2, "type": "tool", "tool_id": "t1", "name": "Read",
            "summary": "/repo/ios/SeimeiKit/Sources/SeimeiKit/LiveActivity.swift",
        ])
        log.add(["id": 3, "type": "tool_result", "tool_id": "t1", "text": "ok"])
        log.add([
            "id": 4, "type": "tool", "tool_id": "t2", "name": "Bash",
            "summary": "swift test --package-path ios/SeimeiKit",
        ])

        let extracted = LiveActivityInput.extractChatDetail(from: log.items)
        XCTAssertEqual(extracted, "Running: swift test --package-path ios/SeimeiKit")

        let input = LiveActivityInput(
            dispatcherBusy: true,
            chatToolDetail: extracted
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.title, "seimei")
        XCTAssertEqual(snap.detail, "Running: swift test --package-path ios/SeimeiKit")
        XCTAssertEqual(snap.items.first?.detail, "Running: swift test --package-path ios/SeimeiKit")
    }

    func testToolDetailFormattingHandlesFilesSearchWebAndIgnoresRawJSON() {
        XCTAssertEqual(
            liveToolDetail(name: "Read", summary: "/opt/work/ios/SeimeiWidgets/SeimeiLiveActivity.swift"),
            "Reading SeimeiLiveActivity.swift"
        )
        XCTAssertEqual(
            liveToolDetail(name: "Edit", summary: "/opt/work/ios/Seimei/Model.swift"),
            "Editing Model.swift"
        )
        XCTAssertEqual(
            liveToolDetail(name: "Grep", summary: "ExpandedTrailingView"),
            "Searching ExpandedTrailingView"
        )
        XCTAssertEqual(
            liveToolDetail(name: "WebFetch", summary: "https://www.apple.com/ios"),
            "Opening apple.com/ios"
        )
        XCTAssertEqual(
            liveToolDetail(name: "Bash", summary: "{\"raw\":true}"),
            "Running a command"
        )
        XCTAssertEqual(
            liveToolDetail(name: "Bash", summary: "", command: "git status"),
            "Running: git status"
        )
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
        let withDoing = makeSession(
            pid: 501,
            name: "Refactor",
            status: "busy",
            project: "seimei",
            doing: ["tool": "Bash", "what": "cargo test"]
        )
        let snap1 = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(sessions: [withDoing]),
            previous: nil,
            now: baseNow
        ))
        XCTAssertEqual(snap1.detail, "Running: cargo test")
        XCTAssertEqual(snap1.items.first?.detail, "Running: cargo test")

        let withModel = makeSession(
            pid: 502,
            name: "Fix island",
            status: "busy",
            project: "seimei",
            kind: "terminal",
            model: "agent-sonnet-4-6"
        )
        let snap2 = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(sessions: [withModel]),
            previous: nil,
            now: baseNow
        ))
        XCTAssertEqual(snap2.detail, "seimei \u{00B7} sonnet-4-6")
    }

    func testFromHistoryJSONExtractsActiveChatToolDetail() throws {
        let json: [String: Any] = [
            "state": [
                "busy": true,
            ],
            "events": [
                ["id": 1, "type": "user", "text": "Check LiveActivity"],
                ["id": 2, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "/repo/ios/LiveActivity.swift"],
            ],
        ]
        let input = LiveActivityInput.fromHistoryJSON(json)
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.detail, "Reading LiveActivity.swift")
        XCTAssertEqual(snap.items.first?.detail, "Reading LiveActivity.swift")
    }

    func testEncodedPayloadStaysWellUnderActivityKit4KBLimit() throws {
        let longText = String(repeating: "very-long-description-", count: 20)
        let workers = (1...6).map { i in
            makeWorker(id: "worker-long-id-\(i)-\(longText)", name: "worker-\(i)-\(longText)", state: "running", doing: longText, updated: Double(i))
        }
        let input = LiveActivityInput(
            dispatcherBusy: true,
            workers: workers,
            chatToolDetail: longText
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        let data = try JSONEncoder().encode(snap)
        XCTAssertEqual(snap.items.count, LiveActivitySnapshot.maxItems)
        XCTAssertEqual(snap.extraCount, 4)
        XCTAssertLessThan(data.count, 2048)
    }

    func testWorkerPlanStepsDriveProgressFractionBadgeAndCurrentStepFallback() throws {
        let worker = makeWorker(id: "w1", name: "builder", state: "running", doing: "", task: "Build app")
        let task = makeTask(
            id: "t1",
            title: "Build app",
            worker: "w1",
            steps: [
                ("Inspect code", "completed"),
                ("Edit views", "completed"),
                ("Run swift test", "in_progress"),
                ("Commit branch", "pending"),
            ]
        )
        let input = LiveActivityInput(workers: [worker], tasks: [task])
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))

        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.detail, "Run swift test")
        XCTAssertEqual(snap.completedSteps, 2)
        XCTAssertEqual(snap.totalSteps, 4)
        XCTAssertEqual(snap.progressFraction, 0.5)
        XCTAssertEqual(snap.progressLabel, "2/4 steps")
        XCTAssertEqual(snap.compactProgressBadge, "2/4")
        XCTAssertEqual(snap.items.first?.stepBadge, "2/4")
        XCTAssertEqual(snap.items.first?.progressFraction, 0.5)

        let doneNow = baseNow.addingTimeInterval(42)
        let done = try XCTUnwrap(LiveActivitySnapshot.derive(from: LiveActivityInput(), previous: snap, now: doneNow))
        XCTAssertEqual(done.phase, .done)
        XCTAssertEqual(done.title, "builder")
        XCTAssertEqual(done.detail, "4 steps done")
        XCTAssertEqual(done.completedSteps, 4)
        XCTAssertEqual(done.totalSteps, 4)
        XCTAssertEqual(done.progressFraction, 1.0)
        XCTAssertEqual(done.progressLabel, "4/4 steps")
        XCTAssertEqual(done.finishedAt, doneNow)
        XCTAssertEqual(done.finishedDurationText, "42s")
    }

    func testMultiTaskBatchTracksIncrementalCompletionAndUsesAllDone() throws {
        let w1 = makeWorker(id: "w1", name: "alpha", state: "running", updated: 300)
        let w2 = makeWorker(id: "w2", name: "beta", state: "running", updated: 200)
        let w3 = makeWorker(id: "w3", name: "gamma", state: "running", updated: 100)

        let s1 = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(workers: [w1, w2, w3]),
            previous: nil,
            now: baseNow
        ))
        XCTAssertEqual(s1.completedTasks, 0)
        XCTAssertEqual(s1.totalTasks, 3)
        XCTAssertEqual(s1.progressFraction, 0.0)
        XCTAssertEqual(s1.progressLabel, "0/3 done")
        XCTAssertNil(s1.compactProgressBadge)

        // One worker finishes while two continue.
        let s2 = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(workers: [w1, w2]),
            previous: s1,
            now: baseNow.addingTimeInterval(15)
        ))
        XCTAssertEqual(s2.completedTasks, 1)
        XCTAssertEqual(s2.totalTasks, 3)
        XCTAssertEqual(s2.progressFraction ?? -1, 1.0 / 3.0, accuracy: 0.001)
        XCTAssertEqual(s2.progressLabel, "1/3 done")
        XCTAssertEqual(s2.compactProgressBadge, "1/3")

        // Second worker finishes while last one continues.
        let s3 = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(workers: [w1]),
            previous: s2,
            now: baseNow.addingTimeInterval(35)
        ))
        XCTAssertEqual(s3.completedTasks, 2)
        XCTAssertEqual(s3.totalTasks, 3)
        XCTAssertEqual(s3.progressFraction ?? -1, 2.0 / 3.0, accuracy: 0.001)
        XCTAssertEqual(s3.compactProgressBadge, "2/3")

        // Final worker finishes -> All done with 3/3 tasks and frozen duration.
        let doneNow = baseNow.addingTimeInterval(75)
        let done = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(),
            previous: s3,
            now: doneNow
        ))
        XCTAssertEqual(done.phase, .done)
        XCTAssertEqual(done.title, "All done")
        XCTAssertEqual(done.detail, "3 tasks done")
        XCTAssertEqual(done.completedTasks, 3)
        XCTAssertEqual(done.totalTasks, 3)
        XCTAssertEqual(done.progressFraction, 1.0)
        XCTAssertEqual(done.progressLabel, "3/3 tasks")
        XCTAssertEqual(done.finishedDurationText, "1m 15s")
    }

    func testDispatcherTurnStepsAndHistoryJSONParsing() throws {
        let json: [String: Any] = [
            "state": [
                "busy": true,
            ],
            "events": [
                ["id": 1, "type": "user", "text": "Run checks"],
                ["id": 2, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "/repo/A.swift"],
                ["id": 3, "type": "tool_result", "tool_id": "t1", "text": "ok"],
                ["id": 4, "type": "tool", "tool_id": "t2", "name": "Bash", "summary": "swift test"],
            ],
        ]
        let input = LiveActivityInput.fromHistoryJSON(json)
        XCTAssertEqual(input.turnSteps, 2)

        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.completedSteps, 2)
        XCTAssertEqual(snap.totalSteps, 0)
        XCTAssertNil(snap.progressFraction)
        XCTAssertEqual(snap.progressLabel, "2 steps")

        let done = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(),
            previous: snap,
            now: baseNow.addingTimeInterval(20)
        ))
        XCTAssertEqual(done.phase, .done)
        XCTAssertEqual(done.detail, "2 steps done")
        XCTAssertEqual(done.progressLabel, "2 steps")
        XCTAssertEqual(done.finishedDurationText, "20s")
    }

    func testFailedWorkerTransitionsToFailedPhasePreservingPartialSteps() throws {
        let runningWorker = makeWorker(id: "w1", name: "deployer", state: "running", doing: "Building", updated: 500)
        let task = makeTask(
            id: "t1",
            title: "Deploy",
            worker: "w1",
            steps: [
                ("Build", "completed"),
                ("Test", "in_progress"),
                ("Ship", "pending"),
            ]
        )
        let active = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(workers: [runningWorker], tasks: [task]),
            previous: nil,
            now: baseNow
        ))

        let failedWorker = WorkerInfo(json: [
            "id": "w1",
            "name": "deployer",
            "state": "failed",
            "summary": "Unit tests exited with status 1",
            "updated": baseNow.addingTimeInterval(25).timeIntervalSince1970,
        ])!
        let failed = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(workers: [failedWorker]),
            previous: active,
            now: baseNow.addingTimeInterval(25)
        ))
        XCTAssertEqual(failed.phase, .failed)
        XCTAssertTrue(failed.phase.isTerminal)
        XCTAssertFalse(failed.isActive)
        XCTAssertEqual(failed.title, "deployer")
        XCTAssertEqual(failed.detail, "Unit tests exited with status 1")
        XCTAssertEqual(failed.completedSteps, 1)
        XCTAssertEqual(failed.totalSteps, 3)
        XCTAssertEqual(failed.progressFraction ?? -1, 1.0 / 3.0, accuracy: 0.001)
        XCTAssertEqual(failed.progressLabel, "1/3 steps")
        XCTAssertEqual(failed.finishedDurationText, "25s")
        XCTAssertEqual(failed.route, .agents)
    }

    func testChatErrorNoteTransitionsDispatcherTurnToFailed() throws {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "Run deploy"])
        log.add(["id": 2, "type": "system", "level": "error", "text": "Connection reset by peer"])
        XCTAssertEqual(LiveActivityInput.extractChatError(from: log.items), "Connection reset by peer")

        let running = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(dispatcherBusy: true, chatToolDetail: "Deploying"),
            previous: nil,
            now: baseNow
        ))
        let failed = try XCTUnwrap(LiveActivitySnapshot.derive(
            from: LiveActivityInput(chatError: LiveActivityInput.extractChatError(from: log.items)),
            previous: running,
            now: baseNow.addingTimeInterval(12)
        ))
        XCTAssertEqual(failed.phase, .failed)
        XCTAssertEqual(failed.title, "seimei")
        XCTAssertEqual(failed.detail, "Connection reset by peer")
        XCTAssertEqual(failed.finishedDurationText, "12s")

        // A later assistant reply clears trailing error extraction.
        log.add(["id": 3, "type": "assistant", "text": "Recovered and finished."])
        XCTAssertEqual(LiveActivityInput.extractChatError(from: log.items), "")
    }

    func testCoordinatorHoldsCompletionForTenSecondsAndIgnoresIdlePolls() throws {
        var coordinator = LiveActivityCoordinator()
        let activeInput = LiveActivityInput(dispatcherBusy: true, chatToolDetail: "Testing")

        // Start while foregrounded.
        let startEffect = coordinator.sync(
            input: activeInput,
            hasActiveActivity: false,
            canStartActivity: true,
            now: baseNow
        )
        guard case .start(let runningSnap) = startEffect else {
            return XCTFail("Expected .start, got \(startEffect)")
        }
        XCTAssertEqual(runningSnap.phase, .running)

        // Transition to idle holds completion for exactly 10 seconds instead of immediate dismissal.
        let finishTime = baseNow.addingTimeInterval(30)
        let holdEffect = coordinator.sync(
            input: LiveActivityInput(),
            hasActiveActivity: true,
            canStartActivity: true,
            allowDeferredDismissal: true,
            now: finishTime
        )
        guard case .holdCompletion(let doneSnap, let dismissAt, let gen) = holdEffect else {
            return XCTFail("Expected .holdCompletion, got \(holdEffect)")
        }
        XCTAssertEqual(doneSnap.phase, .done)
        XCTAssertEqual(doneSnap.finishedDurationText, "30s")
        XCTAssertEqual(dismissAt, finishTime.addingTimeInterval(LiveActivitySnapshot.completionDisplayDuration))
        XCTAssertEqual(LiveActivitySnapshot.completionDisplayDuration, 10)
        XCTAssertTrue(coordinator.hasPendingCompletion)
        XCTAssertFalse(coordinator.isWorking)

        // Repeated idle syncs during the 10-second hold must not prematurely dismiss the Live Activity.
        let idleDuringHold = coordinator.sync(
            input: LiveActivityInput(),
            hasActiveActivity: true,
            canStartActivity: true,
            now: finishTime.addingTimeInterval(3)
        )
        XCTAssertEqual(idleDuringHold, .none)
        XCTAssertTrue(coordinator.hasPendingCompletion)

        // When the 10-second timer fires, the Live Activity ends cleanly.
        let endEffect = coordinator.completionTimerFired(generation: gen)
        XCTAssertEqual(endEffect, .endImmediately(doneSnap))
        XCTAssertFalse(coordinator.hasPendingCompletion)
        XCTAssertNil(coordinator.lastSnapshot)
    }

    func testCoordinatorReactivationDuringCompletionHoldCancelsStaleTimer() throws {
        var coordinator = LiveActivityCoordinator()
        let firstInput = LiveActivityInput(dispatcherBusy: true, chatToolDetail: "First task")
        _ = coordinator.sync(input: firstInput, hasActiveActivity: false, canStartActivity: true, now: baseNow)

        let finishTime = baseNow.addingTimeInterval(20)
        let holdEffect = coordinator.sync(
            input: LiveActivityInput(),
            hasActiveActivity: true,
            canStartActivity: true,
            now: finishTime
        )
        guard case .holdCompletion(_, _, let staleGen) = holdEffect else {
            return XCTFail("Expected .holdCompletion, got \(holdEffect)")
        }

        // A new task starts 4 seconds into the 10-second done indicator.
        let restartTime = finishTime.addingTimeInterval(4)
        let secondInput = LiveActivityInput(
            workers: [makeWorker(id: "w2", name: "runner", state: "running", doing: "Linting")]
        )
        let reactivateEffect = coordinator.sync(
            input: secondInput,
            hasActiveActivity: true,
            canStartActivity: false, // Even if backgrounded, existing active activity updates in place.
            now: restartTime
        )
        guard case .update(let freshSnap) = reactivateEffect else {
            return XCTFail("Expected in-place .update, got \(reactivateEffect)")
        }
        XCTAssertEqual(freshSnap.phase, .running)
        XCTAssertEqual(freshSnap.title, "runner")
        XCTAssertEqual(freshSnap.startedAt, restartTime)
        XCTAssertEqual(freshSnap.completedTasks, 0)
        XCTAssertEqual(freshSnap.totalTasks, 1)
        XCTAssertFalse(coordinator.hasPendingCompletion)
        XCTAssertTrue(coordinator.isWorking)

        // A stale timer callback from the cancelled completion hold must be ignored.
        XCTAssertEqual(coordinator.completionTimerFired(generation: staleGen), .none)
        XCTAssertTrue(coordinator.isWorking)
        XCTAssertEqual(coordinator.lastSnapshot?.title, "runner")
    }

    func testCoordinatorBackgroundRefreshAndSuspensionHandoffUseAfterPolicy() throws {
        // Non-deferred sync (BGAppRefreshTask) uses ActivityKit's .after(10s) dismissal policy directly.
        var bgCoordinator = LiveActivityCoordinator()
        _ = bgCoordinator.sync(
            input: LiveActivityInput(dispatcherBusy: true),
            hasActiveActivity: false,
            canStartActivity: true,
            now: baseNow
        )
        let finishTime = baseNow.addingTimeInterval(50)
        let bgEffect = bgCoordinator.sync(
            input: LiveActivityInput(),
            hasActiveActivity: true,
            canStartActivity: false,
            allowDeferredDismissal: false,
            now: finishTime
        )
        guard case .endAfter(let bgDone, let bgDismissAt) = bgEffect else {
            return XCTFail("Expected .endAfter, got \(bgEffect)")
        }
        XCTAssertEqual(bgDone.phase, .done)
        XCTAssertEqual(bgDismissAt, finishTime.addingTimeInterval(10))
        XCTAssertFalse(bgCoordinator.hasPendingCompletion)

        // Deferred completion hold handed off before background task expiration transfers remaining time.
        var fgCoordinator = LiveActivityCoordinator()
        _ = fgCoordinator.sync(
            input: LiveActivityInput(dispatcherBusy: true),
            hasActiveActivity: false,
            canStartActivity: true,
            now: baseNow
        )
        _ = fgCoordinator.sync(
            input: LiveActivityInput(),
            hasActiveActivity: true,
            canStartActivity: true,
            allowDeferredDismissal: true,
            now: finishTime
        )
        let handoff = fgCoordinator.handOffCompletionToSystem(now: finishTime.addingTimeInterval(3))
        guard case .endAfter(let handoffSnap, let handoffAt) = handoff else {
            return XCTFail("Expected .endAfter on handoff, got \(handoff)")
        }
        XCTAssertEqual(handoffSnap.phase, .done)
        XCTAssertEqual(handoffAt, finishTime.addingTimeInterval(10))
        XCTAssertFalse(fgCoordinator.hasPendingCompletion)
    }

    func testCoordinatorRestoreHandlesActiveAndExpiredTerminalActivities() {
        let doneSnap = LiveActivitySnapshot(
            title: "seimei",
            detail: "Done",
            runningCount: 0,
            needsApproval: false,
            startedAt: baseNow,
            phase: .done,
            route: .chat,
            finishedAt: baseNow.addingTimeInterval(20)
        )

        // Remaining window after relaunch resumes the hold clamped to remaining time.
        var freshCoordinator = LiveActivityCoordinator()
        let resumeTime = baseNow.addingTimeInterval(24)
        let resumeEffect = freshCoordinator.restore(
            snapshot: doneSnap,
            staleDate: baseNow.addingTimeInterval(30),
            now: resumeTime
        )
        guard case .holdCompletion(_, let dismissAt, _) = resumeEffect else {
            return XCTFail("Expected .holdCompletion, got \(resumeEffect)")
        }
        XCTAssertEqual(dismissAt, baseNow.addingTimeInterval(30))
        XCTAssertTrue(freshCoordinator.hasPendingCompletion)

        // Expired terminal activity on relaunch ends immediately instead of sticking in "Done".
        var staleCoordinator = LiveActivityCoordinator()
        let expiredEffect = staleCoordinator.restore(
            snapshot: doneSnap,
            staleDate: baseNow.addingTimeInterval(30),
            now: baseNow.addingTimeInterval(45)
        )
        XCTAssertEqual(expiredEffect, .endImmediately(doneSnap))
        XCTAssertFalse(staleCoordinator.hasPendingCompletion)
    }

    func testCoordinatorRefreshesUnchangedActivityBeforeStaleExpiryAndRecoversStaleActivity() throws {
        var coordinator = LiveActivityCoordinator()
        let input = LiveActivityInput(
            workers: [makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling")]
        )

        let start = coordinator.sync(
            input: input,
            hasActiveActivity: false,
            canStartActivity: true,
            now: baseNow
        )
        guard case .start(let initialSnap) = start else {
            return XCTFail("Expected .start, got \(start)")
        }
        XCTAssertEqual(coordinator.lastPushAt, baseNow)

        // Unchanged snapshot within the refresh interval produces no redundant update.
        let beforeRefresh = coordinator.sync(
            input: input,
            hasActiveActivity: true,
            canStartActivity: false,
            now: baseNow.addingTimeInterval(LiveActivityCoordinator.staleRefreshInterval - 1)
        )
        XCTAssertEqual(beforeRefresh, .none)

        // Unchanged snapshot at or past staleRefreshInterval pushes an update to extend staleDate.
        let refreshTime = baseNow.addingTimeInterval(LiveActivityCoordinator.staleRefreshInterval)
        let refresh = coordinator.sync(
            input: input,
            hasActiveActivity: true,
            canStartActivity: false,
            now: refreshTime
        )
        XCTAssertEqual(refresh, .update(initialSnap))
        XCTAssertEqual(coordinator.lastPushAt, refreshTime)

        // Immediately afterward, unchanged state is quiet again.
        let quietAfterRefresh = coordinator.sync(
            input: input,
            hasActiveActivity: true,
            canStartActivity: false,
            now: refreshTime.addingTimeInterval(30)
        )
        XCTAssertEqual(quietAfterRefresh, .none)

        // If iOS already marked the Live Activity .stale, sync forces an immediate recovery update.
        let staleRecoveryTime = refreshTime.addingTimeInterval(60)
        let staleRecovery = coordinator.sync(
            input: input,
            hasActiveActivity: true,
            canStartActivity: false,
            activityIsStale: true,
            now: staleRecoveryTime
        )
        XCTAssertEqual(staleRecovery, .update(initialSnap))
        XCTAssertEqual(coordinator.lastPushAt, staleRecoveryTime)
    }

    func testCoordinatorRestoreActiveWithNearOrPastStaleDateRefreshesOnNextSync() throws {
        let input = LiveActivityInput(
            workers: [makeWorker(id: "w1", name: "builder", state: "running", doing: "Compiling")]
        )
        let activeSnap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))

        var coordinator = LiveActivityCoordinator()
        // Activity whose staleDate already passed 1 minute ago.
        let restoreEffect = coordinator.restore(
            snapshot: activeSnap,
            staleDate: baseNow.addingTimeInterval(-60),
            now: baseNow
        )
        XCTAssertEqual(restoreEffect, .none)

        let syncEffect = coordinator.sync(
            input: input,
            hasActiveActivity: true,
            canStartActivity: false,
            now: baseNow.addingTimeInterval(5)
        )
        XCTAssertEqual(syncEffect, .update(activeSnap))
    }

    func testBackgroundRefreshIdentifierPrefersPermittedPlistEntryOverResignedBundleId() {
        XCTAssertEqual(
            LiveActivityCoordinator.resolveBackgroundRefreshIdentifier(
                permittedIdentifiers: ["com.hisamiowo.seimei.refresh"],
                bundleIdentifier: "com.hisamiowo.seimei.ABC123TEAM"
            ),
            "com.hisamiowo.seimei.refresh"
        )
        XCTAssertEqual(
            LiveActivityCoordinator.resolveBackgroundRefreshIdentifier(
                permittedIdentifiers: ["com.example.other", "com.example.app.refresh"],
                bundleIdentifier: "com.example.rewritten"
            ),
            "com.example.app.refresh"
        )
        XCTAssertEqual(
            LiveActivityCoordinator.resolveBackgroundRefreshIdentifier(
                permittedIdentifiers: [],
                bundleIdentifier: "com.example.custom"
            ),
            "com.example.custom.refresh"
        )
        XCTAssertEqual(
            LiveActivityCoordinator.resolveBackgroundRefreshIdentifier(
                permittedIdentifiers: [],
                bundleIdentifier: nil
            ),
            "com.hisamiowo.seimei.refresh"
        )
    }

    func testPendingOutgoingStartsOptimisticallyAndHandsOffWithoutFalseDone() throws {
        // Sending a message while foregrounded starts a placeholder activity before the user switches apps.
        var coordinator = LiveActivityCoordinator()
        let start = coordinator.sync(
            input: LiveActivityInput(hasPendingOutgoing: true),
            hasActiveActivity: false,
            canStartActivity: true,
            now: baseNow
        )
        guard case .start(let sendingSnap) = start else {
            return XCTFail("Expected .start for pending send, got \(start)")
        }
        XCTAssertEqual(sendingSnap.phase, .running)
        XCTAssertEqual(sendingSnap.title, "seimei")
        XCTAssertEqual(sendingSnap.detail, "Sending\u{2026}")
        XCTAssertEqual(sendingSnap.items.map(\.id), ["chat:sending"])

        // Once the server reports busy in the background, the existing activity updates in place with clean task counts.
        let busyUpdate = coordinator.sync(
            input: LiveActivityInput(dispatcherBusy: true, chatToolDetail: "Reading files"),
            hasActiveActivity: true,
            canStartActivity: false,
            now: baseNow.addingTimeInterval(1)
        )
        guard case .update(let busySnap) = busyUpdate else {
            return XCTFail("Expected in-place .update when server goes busy, got \(busyUpdate)")
        }
        XCTAssertEqual(busySnap.phase, .running)
        XCTAssertEqual(busySnap.detail, "Reading files")
        XCTAssertEqual(busySnap.completedTasks, 0)
        XCTAssertEqual(busySnap.totalTasks, 1)

        // If a pending send fails or finishes without starting real work, dismiss immediately with no fake Done hold.
        var failedSendCoordinator = LiveActivityCoordinator()
        _ = failedSendCoordinator.sync(
            input: LiveActivityInput(hasPendingOutgoing: true),
            hasActiveActivity: false,
            canStartActivity: true,
            now: baseNow
        )
        let aborted = failedSendCoordinator.sync(
            input: LiveActivityInput(hasPendingOutgoing: false),
            hasActiveActivity: true,
            canStartActivity: true,
            now: baseNow.addingTimeInterval(2)
        )
        XCTAssertEqual(aborted, .endImmediately(nil))
        XCTAssertFalse(failedSendCoordinator.hasPendingCompletion)
    }

    func testFromHistoryJSONUsesFallbackSessionsWhenSessionsKeyAbsent() throws {
        let runningSession = makeSession(pid: 77, name: "Build fix", status: "busy", project: "seimei")
        let historyWithoutSessions: [String: Any] = [
            "name": "seimei",
            "state": ["busy": false],
            "workers": [],
            "events": [],
        ]
        let input = LiveActivityInput.fromHistoryJSON(
            historyWithoutSessions,
            fallbackSessions: [runningSession]
        )
        let snap = try XCTUnwrap(LiveActivitySnapshot.derive(from: input, previous: nil, now: baseNow))
        XCTAssertEqual(snap.phase, .running)
        XCTAssertEqual(snap.title, "Build fix")
        XCTAssertEqual(snap.route, .agents)

        var historyWithEmptySessions = historyWithoutSessions
        historyWithEmptySessions["sessions"] = []
        let cleared = LiveActivityInput.fromHistoryJSON(
            historyWithEmptySessions,
            fallbackSessions: [runningSession]
        )
        XCTAssertTrue(cleared.sessions.isEmpty)
    }
}
