import Foundation
import XCTest

@testable import SeimeiKit

final class ChatTests: XCTestCase {
    func testChatLogReducesMessagesAndApprovals() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "hello", "t": 1_700_000_000.0])
        log.add(["id": 2, "type": "assistant", "text": "hi there", "re": 1, "t": 1_700_000_005.0])
        log.add([
            "id": 3, "type": "approval", "aid": "a1", "who": "seimei",
            "action": "run", "target": "run a command", "detail": "ls -la", "t": 1_700_000_010.0,
        ])
        XCTAssertEqual(log.waitingApprovals, 1)
        log.add(["id": 4, "type": "approval_done", "aid": "a1", "outcome": "approved", "t": 1_700_000_012.0])
        XCTAssertEqual(log.waitingApprovals, 0)
        // Day divider + user + assistant + approval card
        XCTAssertEqual(log.items.count, 4)
        if case .approval(_, let aid, _, _, _, _, _, let outcome, _, _, _, _, _) = log.items[3] {
            XCTAssertEqual(aid, "a1")
            XCTAssertEqual(outcome, "approved")
        } else {
            XCTFail("Expected settled approval card")
        }
    }

    func testSecretCardMetadata() {
        let log = ChatLog(lane: "c")
        log.add([
            "id": 10, "type": "approval", "aid": "s1", "who": "seimei",
            "action": "secret", "target": "ask you for a secret",
            "secret": ["name": "ha_token", "label": "Home Assistant token", "reason": "for the plugin", "multiline": false, "replaces": false],
        ])
        guard case .approval(_, _, _, _, _, _, _, _, _, _, _, _, let secret) = log.items.first else {
            return XCTFail("Expected secret card")
        }
        XCTAssertEqual(secret?.name, "ha_token")
        XCTAssertEqual(secret?.label, "Home Assistant token")
        XCTAssertEqual(secret?.multiline, false)
    }

    func testMarkdownParserBlocksAndCharts() {
        let md = """
        # Summary

        Here is a chart:

        ```chart
        {"type":"bar","title":"Builds","x":["Mon","Tue"],"series":[{"name":"Pass","data":[3,5]}]}
        ```

        $$\\alpha + \\beta = \\gamma$$
        """
        let blocks = MarkdownParser.parse(md)
        XCTAssertEqual(blocks.count, 4)
        XCTAssertEqual(blocks[0], .heading(level: 1, text: "Summary"))
        XCTAssertEqual(blocks[1], .paragraph(text: "Here is a chart:"))
        if case .chart(let spec) = blocks[2] {
            XCTAssertEqual(spec.kind, "bar")
            XCTAssertEqual(spec.title, "Builds")
            XCTAssertEqual(spec.x, ["Mon", "Tue"])
            XCTAssertEqual(spec.series.first?.values, [3, 5])
        } else {
            XCTFail("Expected parsed chart block")
        }
        XCTAssertEqual(blocks[3], .math(text: "\u{03B1} + \u{03B2} = \u{03B3}"))
    }

    func testThreadInfoParsesServerStateUnreadCountAndDoing() {
        let running = ThreadInfo(json: [
            "id": "th1",
            "name": "Debug build",
            "state": "running",
            "unread": 2,
            "model": "sonnet",
            "last": "Checking logs",
            "doing": ["name": "Read", "summary": "Reading Package.swift"],
            "archived": false,
        ])
        XCTAssertEqual(running?.id, "th1")
        XCTAssertEqual(running?.state, "running")
        XCTAssertEqual(running?.busy, true)
        XCTAssertEqual(running?.unreadCount, 2)
        XCTAssertEqual(running?.unread, true)
        XCTAssertEqual(running?.last, "Checking logs")
        XCTAssertEqual(running?.doing, "Reading Package.swift")

        let idle = ThreadInfo(json: [
            "id": "th2",
            "name": "Idle thread",
            "state": "idle",
            "unread": 0,
        ])
        XCTAssertEqual(idle?.busy, false)
        XCTAssertEqual(idle?.unreadCount, 0)
        XCTAssertEqual(idle?.unread, false)
    }

    func testSearchHitParsesServerPartsSchema() {
        let hit = SearchHit(json: [
            "in": "chat",
            "log": "",
            "name": "seimei",
            "id": 42,
            "t": 1_700_000_100.0,
            "type": "assistant",
            "lane": "c",
            "parts": ["p95 ", "latency", " peaked at 412 ms"],
            "who": "",
        ])
        XCTAssertEqual(hit?.place, "chat")
        XCTAssertEqual(hit?.eventId, 42)
        XCTAssertEqual(hit?.lane, "c")
        XCTAssertEqual(hit?.parts, ["p95 ", "latency", " peaked at 412 ms"])
        XCTAssertEqual(hit?.isUser, false)
        XCTAssertEqual(hit?.text, "p95 latency peaked at 412 ms")
    }

    func testWatchRuleParsesGroupsAndWebhook() {
        let hook = WatchRule(json: [
            "id": "w-hook",
            "group": "hook",
            "title": "CI deploy webhook",
            "sub": "GitHub Actions",
            "running": false,
            "hook": ["path": "/hooks/ci", "secret": "s3cr3t", "auth": "hmac"],
        ])
        XCTAssertEqual(hook?.id, "w-hook")
        XCTAssertEqual(hook?.group, "hook")
        XCTAssertEqual(hook?.title, "CI deploy webhook")
        XCTAssertEqual(hook?.hookPath, "/hooks/ci")
        XCTAssertEqual(hook?.hookSecret, "s3cr3t")
        XCTAssertEqual(hook?.hookAuth, "hmac")

        let timer = WatchRule(json: [
            "id": "w-time",
            "group": "time",
            "title": "Check bench",
            "sub": "Reminder",
            "at": 1_700_000_500.0,
            "every": "",
            "running": true,
        ])
        XCTAssertEqual(timer?.group, "time")
        XCTAssertEqual(timer?.running, true)
        XCTAssertEqual(timer?.at, 1_700_000_500.0)
    }

    func testSecretEntryAuditAndGalleryModels() {
        let secret = SecretEntry(json: [
            "name": "ha_token",
            "label": "Home Assistant",
            "by": "seimei",
            "t": 1_700_000_000.0,
        ])
        XCTAssertEqual(secret?.name, "ha_token")
        XCTAssertEqual(secret?.by, "seimei")
        XCTAssertEqual(secret?.when, 1_700_000_000.0)

        let audit = AuditEntry(json: [
            "t": 1_700_000_050.0,
            "who": "app-tester",
            "tool": "Bash",
            "input": "{\"command\":\"cargo test\"}",
            "failed": false,
        ], index: 0)
        XCTAssertEqual(audit?.who, "app-tester")
        XCTAssertEqual(audit?.tool, "Bash")
        XCTAssertEqual(audit?.what, "cargo test")
        XCTAssertEqual(audit?.failed, false)

        let img = GalleryItem(json: ["type": "image", "file": "photo.jpg", "t": 1_700_000_000.0])
        XCTAssertEqual(img?.isImage, true)
        let doc = GalleryItem(json: ["type": "file", "file": "r1", "name": "report.md", "bytes": 4100, "kind": "text", "from": "app-tester", "t": 1_700_000_010.0])
        XCTAssertEqual(doc?.isImage, false)
        XCTAssertEqual(doc?.bytes, 4100)
        XCTAssertEqual(doc?.from, "app-tester")
    }

    func testTaskBoardAndSessionParsing() {
        let board = TaskBoard(json: [
            "projects": [["name": "dev", "paused": false]],
            "tasks": [
                [
                    "id": "t1",
                    "project": "dev",
                    "title": "Ship parity",
                    "state": "running",
                    "pos": 1,
                    "steps": [
                        ["title": "Audit", "done": true],
                        ["title": "Verify", "done": false],
                    ],
                ],
                [
                    "id": "t2",
                    "project": "dev",
                    "title": "Answer wallpaper",
                    "state": "asks",
                    "pos": 0,
                    "worker": "w1",
                ],
            ],
            "archived": 2,
        ])
        let now = board.now()
        XCTAssertEqual(now.asks.count, 1)
        XCTAssertEqual(now.running.count, 1)
        XCTAssertEqual(board.projects.count, 1)
        XCTAssertEqual(board.projects[0].live.count, 2)
        XCTAssertEqual(board.archived, 2)

        let session = SessionInfo(json: [
            "pid": 42001,
            "name": "kv-gate",
            "status": "waiting",
            "project": "yah",
            "tokens": 150_000,
            "context_cap": "400k",
            "waitingFor": "AskUserQuestion",
            "question": true,
        ])
        XCTAssertEqual(session?.uiState, "ask")
        XCTAssertEqual(parseContextCap("400k"), 400_000)
        XCTAssertEqual(parseContextCap("1m"), 1_000_000)
    }

    func testActivitySummaryAndAllChartSpecs() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "a.swift"])
        log.add(["id": 2, "type": "tool_result", "tool_id": "t1", "error": false, "text": "ok"])
        log.add(["id": 3, "type": "tool", "tool_id": "t2", "name": "Bash", "summary": "swift test"])
        log.add(["id": 4, "type": "tool_result", "tool_id": "t2", "error": false, "text": "ok"])
        if case .activity(_, let steps) = log.items.first {
            XCTAssertEqual(activitySummary(steps: steps), "Read a file, ran a command")
        } else {
            XCTFail("Expected activity item")
        }

        let meter = ChartSpec.parse(#"{"type":"meter","unit":"GiB","rows":[{"label":"/","value":431,"max":476,"warn":420}]}"#)
        XCTAssertEqual(meter?.kind, "meter")
        XCTAssertEqual(meter?.meters.first?.over, true)

        let scatter = ChartSpec.parse(#"{"type":"scatter","series":[{"name":"Runs","points":[{"x":1,"y":2,"label":"a"}]}]}"#)
        XCTAssertEqual(scatter?.scatter.first?.points.count, 1)

        let range = ChartSpec.parse(#"{"type":"range","rows":[{"label":"p50","low":10,"high":30,"mark":18}]}"#)
        XCTAssertEqual(range?.ranges.first?.mark, 18)

        let matrix = ChartSpec.parse(#"{"type":"matrix","rows":["m1"],"columns":[{"name":"ms","better":"low"}],"values":[[12.5]]}"#)
        XCTAssertEqual(matrix?.matrix?.columns.first?.lowerIsBetter, true)

        let compare = ChartSpec.parse(#"{"type":"compare","columns":["A","B"],"rows":[{"label":"Noise","values":["-110dB","-115dB"],"best":1}]}"#)
        XCTAssertEqual(compare?.compare?.rows.first?.best, 1)

        let cal = ChartSpec.parse(#"{"type":"calendar","days":[{"date":"2026-12-01","value":4}]}"#)
        XCTAssertEqual(cal?.calendar.count, 1)

        let tl = ChartSpec.parse(#"{"type":"timeline","events":[{"date":"10:00","label":"Deploy","lane":"prod"}]}"#)
        XCTAssertEqual(tl?.timeline.first?.lane, "prod")

        let tree = ChartSpec.parse(#"{"type":"treemap","items":[{"label":"models","value":40},{"label":"logs","value":10}]}"#)
        XCTAssertEqual(tree?.treemap.count, 2)

        let badBar = ChartSpec.parse(#"{"type":"bar","x":["Mon","Tue"],"series":[{"name":"Runs","data":[1]}]}"#)
        XCTAssertNotNil(badBar?.error)

        let mathBlocks = MarkdownParser.parse("```math\n\\sum x_i \\leq \\infty\n```")
        XCTAssertEqual(mathBlocks, [.math(text: "\u{2211} x_i \u{2264} \u{221E}")])
    }

    func testChatLogOfferAndTrajectoryFoldIsolation() {
        let asks = AsksTracker()
        let chat = ChatLog(lane: "c", asks: asks)
        let traj = ChatLog(lane: "t", asks: asks)

        let asking: [String: Any] = ["id": 1, "type": "worker", "worker": "w1", "name": "grade", "event": "asking", "text": "q1 or q2?"]
        chat.add(asking)
        XCTAssertEqual(chat.items.count, 1)

        let done: [String: Any] = ["id": 2, "type": "worker", "worker": "w1", "name": "grade", "event": "done", "text": "picked q2", "lane": "t"]
        traj.add(done)
        chat.fold(done)
        // Trajectory holds the done card; chat settles the asking card and adds a compact fold link.
        XCTAssertEqual(traj.items.count, 1)
        XCTAssertEqual(chat.items.count, 2)
        if case .fold(_, let foldText, _) = chat.items[1] {
            XCTAssertTrue(foldText.contains("grade"))
        } else {
            XCTFail("Expected fold pill in chat for trajectory done event")
        }

        chat.add(["id": 3, "type": "assistant", "text": "Try the dawn pro."])
        chat.add(["id": 4, "type": "offer", "re": 3])
        if let last = chat.items.last,
           case .msg(_, _, _, _, _, _, _, _, _, _, _, let offer, _) = last {
            XCTAssertTrue(offer)
        } else {
            XCTFail("Expected offer flag attached to assistant reply")
        }
    }
}
