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

    func testLocalAttachmentsParsingIncludingDeniedAndMissing() {
        let log = ChatLog(lane: "c")
        log.add([
            "id": 20,
            "type": "user",
            "text": "check these",
            "attachments": [
                ["path": "/home/user/a.jpg", "name": "a.jpg", "size": 2048, "kind": "image"],
                ["name": "key.pem", "kind": "file", "denied": true],
                ["path": "/home/user/gone.txt", "name": "gone.txt", "kind": "text"],
            ],
        ])
        guard case .msg(_, "user", "check these", _, _, _, _, _, _, _, _, _, _, let local) = log.items.last else {
            return XCTFail("Expected user message with local attachments")
        }
        XCTAssertEqual(local, [
            LocalRef(path: "/home/user/a.jpg", name: "a.jpg", size: 2048, kind: "image"),
            LocalRef(path: "", name: "key.pem", size: -1, kind: "file"),
            LocalRef(path: "/home/user/gone.txt", name: "gone.txt", size: -1, kind: "text"),
        ])
        XCTAssertFalse(local[0].isDenied)
        XCTAssertEqual(local[0].sizeText, "2 KB")
        XCTAssertTrue(local[1].isDenied)
        XCTAssertTrue(local[2].isMissing)
    }

    func testMarkdownParserBlocksAndCode() {
        let md = """
        # Summary

        Here is a code block:

        ```chart
        {"type":"bar"}
        ```

        $$\\alpha + \\beta = \\gamma$$
        """
        let blocks = MarkdownParser.parse(md)
        XCTAssertEqual(blocks.count, 4)
        XCTAssertEqual(blocks[0], .heading(level: 1, text: "Summary"))
        XCTAssertEqual(blocks[1], .paragraph(text: "Here is a code block:"))
        XCTAssertEqual(blocks[2], .code(language: "chart", text: "{\"type\":\"bar\"}"))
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

    func testWatchRuleParsesGroups() {
        let timer = WatchRule(json: [
            "id": "w-time",
            "group": "time",
            "title": "Check bench",
            "sub": "Reminder",
            "at": 1_700_000_500.0,
            "every": "1h",
            "running": true,
        ])
        XCTAssertEqual(timer?.id, "w-time")
        XCTAssertEqual(timer?.group, "time")
        XCTAssertEqual(timer?.every, "1h")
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
                        ["title": "Audit", "state": "completed"],
                        ["title": "Verify", "state": "in_progress"],
                    ],
                ],
                [
                    "id": "t2",
                    "project": "dev",
                    "title": "Answer question",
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
        XCTAssertEqual(now.running[0].stepsDone, 1)
        XCTAssertEqual(now.running[0].currentStep, "Verify")
        XCTAssertEqual(board.projects.count, 1)
        XCTAssertEqual(board.projects[0].live.count, 2)
        XCTAssertEqual(board.archived, 2)

        let session = SessionInfo(json: [
            "pid": 42001,
            "name": "kv-gate",
            "status": "waiting",
            "project": "demo",
            "tokens": 150_000,
            "context_cap": "400k",
            "waitingFor": "AskUserQuestion",
            "waiting_text": "Waiting for your answer",
            "question": true,
            "stoppable": true,
        ])
        XCTAssertEqual(session?.uiState, "ask")
        XCTAssertEqual(session?.waitingText, "Waiting for your answer")
        XCTAssertEqual(session?.stoppable, true)
        XCTAssertEqual(parseContextCap("400k"), 400_000)
        XCTAssertEqual(parseContextCap("1m"), 1_000_000)
    }

    func testActivitySummary() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "a.swift"])
        log.add(["id": 2, "type": "tool_result", "tool_id": "t1", "error": false, "text": "ok"])
        log.add(["id": 3, "type": "tool", "tool_id": "t2", "name": "Bash", "summary": "swift test"])
        log.add(["id": 4, "type": "tool_result", "tool_id": "t2", "error": false, "text": "ok"])
        if case .activity(_, let steps) = log.items.first {
            XCTAssertEqual(activitySummary(steps: steps), "2 tools")
        } else {
            XCTFail("Expected activity item")
        }
    }

    func testMathBlocksAndFormatDuration() {
        let mathBlocks = MarkdownParser.parse("```math\n\\sum x_i \\leq \\infty\n```")
        XCTAssertEqual(mathBlocks, [.math(text: "\u{2211} x_i \u{2264} \u{221E}")])

        XCTAssertEqual(formatDuration(0.3), "")
        XCTAssertEqual(formatDuration(4.0), "4s")
        XCTAssertEqual(formatDuration(102.0), "1m 42s")
        XCTAssertEqual(formatDuration(3900.0), "1h 5m")
    }

    func testFormatRatePercent() {
        XCTAssertEqual(formatRatePercent(0), "0%")
        XCTAssertEqual(formatRatePercent(-5), "0%")
        XCTAssertEqual(formatRatePercent(.nan), "0%")
        XCTAssertEqual(formatRatePercent(0.04), "0%")
        XCTAssertEqual(formatRatePercent(0.06), "0.1%")
        XCTAssertEqual(formatRatePercent(94.34), "94.3%")
        XCTAssertEqual(formatRatePercent(99.96), "100%")
        XCTAssertEqual(formatRatePercent(100.0), "100%")
        XCTAssertEqual(formatRatePercent(120.0), "100%")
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
           case .msg(_, _, _, _, _, _, _, _, _, _, _, let offer, _, _) = last {
            XCTAssertTrue(offer)
        } else {
            XCTFail("Expected offer flag attached to assistant reply")
        }
    }

    func testBottomPinStateHydrationDynamicLayoutAndUserScroll() {
        var pin = BottomPinState(pinned: true)
        XCTAssertTrue(pin.pinned)
        pin.beginPin(now: 100.0, settleFor: 0.9)

        XCTAssertTrue(
            pin.updateGeometry(
                oldContentHeight: 180, newContentHeight: 15000,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 6000, loadingOlder: false, now: 100.1
            )
        )
        XCTAssertTrue(pin.pinned)

        XCTAssertTrue(
            pin.updateGeometry(
                oldContentHeight: 15000, newContentHeight: 17400,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 2400, loadingOlder: false, now: 100.2
            )
        )
        XCTAssertTrue(pin.pinned)

        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 17400, newContentHeight: 17400,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 0, loadingOlder: false, now: 100.3
            )
        )

        XCTAssertTrue(
            pin.updateGeometry(
                oldContentHeight: 17400, newContentHeight: 11200,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 320, loadingOlder: false, now: 105.0
            )
        )
        XCTAssertTrue(pin.pinned)

        pin.setUserInteracting(true)
        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 11200, newContentHeight: 11200,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 220, loadingOlder: false, now: 106.0
            )
        )
        XCTAssertFalse(pin.pinned)
        pin.setUserInteracting(false)
        XCTAssertFalse(pin.pinned)

        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 11200, newContentHeight: 11600,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 620, loadingOlder: false, now: 107.0
            )
        )
        XCTAssertFalse(pin.pinned)

        pin.setUserInteracting(true)
        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 11600, newContentHeight: 11600,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 12, loadingOlder: false, now: 108.0
            )
        )
        pin.setUserInteracting(false)
        XCTAssertTrue(pin.pinned)

        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 11600, newContentHeight: 11600,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 8000, loadingOlder: false, now: 112.0
            )
        )
        XCTAssertFalse(pin.pinned)

        pin.beginPin(now: 120.0)
        XCTAssertFalse(
            pin.updateGeometry(
                oldContentHeight: 11600, newContentHeight: 19000,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 7400, loadingOlder: true, now: 120.1
            )
        )

        var ios17 = BottomPinState(pinned: true)
        ios17.setUserInteracting(true)
        ios17.unpin()
        ios17.setUserInteracting(false)
        XCTAssertFalse(ios17.pinned)

        var gentle = BottomPinState(pinned: true)
        gentle.setUserInteracting(true)
        XCTAssertFalse(
            gentle.updateGeometry(
                oldContentHeight: 3000, newContentHeight: 3000,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 32, loadingOlder: false, now: 200.0
            )
        )
        gentle.setUserInteracting(false)
        XCTAssertFalse(gentle.pinned)
        XCTAssertFalse(
            gentle.updateGeometry(
                oldContentHeight: 3000, newContentHeight: 3080,
                oldViewportHeight: 620, newViewportHeight: 620,
                distanceFromBottom: 112, loadingOlder: false, now: 200.5
            )
        )
    }

    func testBottomPinStateDistanceAccountsForContentInsets() {
        let atBottom = BottomPinState.distanceFromBottom(
            contentHeight: 3000, contentInsetTop: 113, contentInsetBottom: 95,
            containerHeight: 852, contentOffsetY: 2243
        )
        XCTAssertEqual(atBottom, 0)

        let scrolledUp = BottomPinState.distanceFromBottom(
            contentHeight: 3000, contentInsetTop: 113, contentInsetBottom: 95,
            containerHeight: 852, contentOffsetY: 2173
        )
        XCTAssertEqual(scrolledUp, 70)

        let keyboardUp = BottomPinState.distanceFromBottom(
            contentHeight: 3000, contentInsetTop: 113, contentInsetBottom: 390,
            containerHeight: 852, contentOffsetY: 2488
        )
        XCTAssertEqual(keyboardUp, 50)

        let shortList = BottomPinState.distanceFromBottom(
            contentHeight: 200, contentInsetTop: 113, contentInsetBottom: 95,
            containerHeight: 852, contentOffsetY: -113
        )
        XCTAssertEqual(shortList, 0)

        XCTAssertEqual(
            BottomPinState.visibleViewportHeight(containerHeight: 852, contentInsetTop: 113, contentInsetBottom: 95),
            644
        )
    }

    func testServerContextQuietAndModeParsing() {
        let w = WorkerInfo(json: [
            "id": "w1", "name": "alpha", "state": "running",
            "context": 67, "mode": "acceptEdits", "quiet": true,
            "channels": ["dev", "ops"], "can_message": ["w2", "w3"],
        ])
        XCTAssertEqual(w?.contextPercent, 67)
        XCTAssertEqual(w?.mode, "acceptEdits")
        XCTAssertEqual(w?.quiet, true)
        XCTAssertEqual(w?.channels, ["dev", "ops"])
        XCTAssertEqual(w?.canMessage, ["w2", "w3"])

        let wZero = WorkerInfo(json: ["id": "w2", "name": "beta", "state": "running", "context": 0])
        XCTAssertEqual(wZero?.contextPercent, 0)
        XCTAssertEqual(wZero?.quiet, false)

        let wBool = WorkerInfo(json: ["id": "w3", "name": "gamma", "state": "running", "context": true])
        XCTAssertNil(wBool?.contextPercent)

        let wWithoutContext = WorkerInfo(json: ["id": "w1", "name": "alpha", "state": "done", "quiet": true])
        XCTAssertNil(wWithoutContext?.contextPercent)
        let preserved = wWithoutContext?.preservingContext(from: w)
        XCTAssertEqual(preserved?.contextPercent, 67)
        XCTAssertEqual(preserved?.quiet, true)

        let s = SessionInfo(json: ["pid": 42, "name": "dev", "status": "busy", "context": 84.4, "waiting_for": "permission"])
        XCTAssertEqual(s?.contextPercent, 84)
        XCTAssertEqual(s?.uiState, "ask")

        let th = ThreadInfo(json: ["id": "t1", "name": "side", "state": "idle", "context": 23])
        XCTAssertEqual(th?.contextPercent, 23)
    }

    func testInlineMathProtectsBacktickCodeSpans() {
        XCTAssertEqual(
            MarkdownParser.replaceInlineMath(#"Use `$HOME` and `$PATH`, where $\alpha + \beta$."#),
            "Use `$HOME` and `$PATH`, where \u{03B1} + \u{03B2}."
        )
        XCTAssertEqual(
            MarkdownParser.replaceInlineMath(#"Double ``$a + $b`` stays literal while \(\pi \times 2\) formats."#),
            "Double ``$a + $b`` stays literal while \u{03C0} \u{00D7} 2 formats."
        )
        XCTAssertEqual(
            MarkdownParser.replaceInlineMath(#"Costs $5 and $10 with `echo $USER`"#),
            #"Costs $5 and $10 with `echo $USER`"#
        )
    }

    func testDeduplicatesRepeatedEventIdWithoutDroppingLowerId() {
        let log = ChatLog(lane: "c")
        let userEv: [String: Any] = ["id": 102, "type": "user", "text": "hello", "cid": "c1", "t": 1_700_000_102.0]
        log.add(userEv)
        log.add(["id": 101, "type": "assistant", "text": "earlier reply", "t": 1_700_000_101.0])
        log.add(userEv)

        let msgs = log.items.filter { if case .msg = $0 { return true }; return false }
        XCTAssertEqual(msgs.map(\.id), ["e102", "e101"])
    }

    func testArtifactEventAndToolPhrasesAndThreadHarness() {
        let log = ChatLog(lane: "c")
        // mcp__seimei__ask is suppressed in activity groups like AskUserQuestion.
        log.add(["id": 1, "type": "tool", "tool_id": "t1", "name": "mcp__seimei__ask", "summary": "question"])
        XCTAssertTrue(log.items.isEmpty)

        log.add([
            "id": 2,
            "t": 1_700_000_200.0,
            "type": "artifact",
            "artifact": "0123456789abcdef0123456789abcdef",
            "title": "CPU Flamegraph",
            "kind": "svg",
            "size": 840,
            "url": "/api/artifacts/0123456789abcdef0123456789abcdef",
            "from": "profiler",
            "worker": "w9",
            "lane": "c",
        ])

        let artifactItems = log.items.compactMap { item -> (ArtifactRef, String, String)? in
            if case .artifact(_, let ref, _, let from, let worker) = item {
                return (ref, from, worker)
            }
            return nil
        }
        XCTAssertEqual(artifactItems.count, 1)
        let (ref, from, worker) = artifactItems[0]
        XCTAssertEqual(ref.id, "0123456789abcdef0123456789abcdef")
        XCTAssertEqual(ref.title, "CPU Flamegraph")
        XCTAssertEqual(ref.badge, "SVG")
        XCTAssertEqual(ref.sizeText, "840 B")
        XCTAssertEqual(ref.fetchPath, "api/artifacts/0123456789abcdef0123456789abcdef")
        XCTAssertEqual(ref.suggestedFilename, "CPU Flamegraph.svg")
        XCTAssertEqual(from, "profiler")
        XCTAssertEqual(worker, "w9")

        XCTAssertEqual(toolPhrase("mcp__seimei__show_artifact", count: 1), "showed you an artifact")
        XCTAssertEqual(toolPhrase("mcp__shikigami__show_artifact", count: 2), "showed you 2 artifacts")
        XCTAssertEqual(toolPhrase("mcp__seimei__archive", count: 1), "archived a shikigami")
        XCTAssertEqual(doingPhrase("mcp__seimei__show_artifact"), "Showing an artifact")

        let th = ThreadInfo(json: ["id": "t7", "name": "side", "state": "idle", "model": "gpt-5.3-codex", "harness": "acp:codex"])
        XCTAssertEqual(th?.harness, "codex")
    }

    // MARK: - v0.3.2 parity

    func testDayKeyUniqueness() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "a", "t": 1_700_000_000.0])
        log.add(["id": 2, "type": "user", "text": "b", "t": 1_700_086_400.0])
        let dayKeys = log.items.compactMap { item -> String? in
            if case .day(let k, _) = item { return k }
            return nil
        }
        XCTAssertEqual(dayKeys.count, 2)
        XCTAssertNotEqual(dayKeys[0], dayKeys[1])
        XCTAssertTrue(dayKeys[0].hasPrefix("d"))
        XCTAssertTrue(dayKeys[0].contains("-"))
    }

    func testPeerMessageCollapsesIntoActivityPill() {
        let log = ChatLog(lane: "c")
        log.add([
            "id": 1, "type": "peer_message", "from_worker": "w1", "from_name": "scout",
            "to_worker": "w2", "to_name": "builder", "text": "go ahead", "t": 1_700_000_000.0,
        ])
        XCTAssertEqual(log.items.count, 2) // day + activity
        guard case .activity(_, let steps) = log.items[1], case .hop(let from, let to, let text, let isChannel) = steps.first else {
            return XCTFail("Expected hop step in activity pill")
        }
        XCTAssertEqual(from, "scout")
        XCTAssertEqual(to, "builder")
        XCTAssertEqual(text, "go ahead")
        XCTAssertFalse(isChannel)
        XCTAssertEqual(activitySummary(steps: steps), "1 handoff")
    }

    func testChannelMessageCollapsesIntoActivityPill() {
        let log = ChatLog(lane: "c")
        log.add([
            "id": 1, "type": "channel_message", "from_worker": "w1", "from_name": "scout",
            "channel": "dev", "text": "standup", "recipients": ["w2", "w3"],
            "hop": 1, "cap": 3, "t": 1_700_000_000.0,
        ])
        guard case .activity(_, let steps) = log.items[1], case .hop(let from, let to, let text, let isChannel) = steps.first else {
            return XCTFail("Expected hop step")
        }
        XCTAssertEqual(from, "scout")
        XCTAssertEqual(to, "#dev")
        XCTAssertEqual(text, "standup")
        XCTAssertTrue(isChannel)
    }

    func testFromWorkerUserMessageCollapsesIntoActivityPill() {
        let log = ChatLog(lane: "c")
        log.add([
            "id": 1, "type": "user", "from_worker": "w1", "from_name": "scout",
            "text": "[from peer scout]\nhello there", "t": 1_700_000_000.0,
        ])
        guard case .activity(_, let steps) = log.items[1], case .hop(let from, _, let text, _) = steps.first else {
            return XCTFail("Expected hop step for from_worker user message")
        }
        XCTAssertEqual(from, "scout")
        XCTAssertEqual(text, "hello there")
    }

    func testCohortSettledDoesNotProduceActivityPill() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "a.swift", "t": 1_700_000_000.0])
        log.add([
            "id": 2, "type": "worker", "event": "cohort_settled", "cohort": "c1",
            "total": 2, "done": 2, "failed": 0, "text": "Cohort \"c1\" settled (2/2 done):", "t": 1_700_000_001.0,
        ])
        let activities = log.items.compactMap { item -> [ActivityStep]? in
            if case .activity(_, let steps) = item { return steps }
            return nil
        }
        XCTAssertEqual(activities.count, 1)
        XCTAssertEqual(activities.first?.count, 1)
        guard case .worker(_, let event, let name, _, let text, _, _, _, _) = log.items.last else {
            return XCTFail("Expected cohort settled worker card")
        }
        XCTAssertEqual(event, "cohort_settled")
        XCTAssertEqual(name, "Cohort c1")
        XCTAssertTrue(text.contains("settled"))

        let lone = ChatLog(lane: "c")
        lone.add(["id": 3, "type": "worker", "event": "cohort_settled", "cohort": "c2", "text": "settled"])
        let loneActivities = lone.items.compactMap { item -> [ActivityStep]? in
            if case .activity(_, let steps) = item { return steps }
            return nil
        }
        XCTAssertTrue(loneActivities.isEmpty)
        XCTAssertTrue(lone.items.contains { if case .worker(_, "cohort_settled", _, _, _, _, _, _, _) = $0 { return true }; return false })
    }

    func testContiguousToolsThoughtsButWorkersAndHopsCollapseIntoOnePill() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "tool", "tool_id": "t1", "name": "Read", "summary": "a.swift", "t": 1_700_000_000.0])
        log.add(["id": 2, "type": "tool_result", "tool_id": "t1", "text": "ok", "error": false, "t": 1_700_000_001.0])
        log.add(["id": 3, "type": "update", "text": "checking", "t": 1_700_000_002.0])
        log.add(["id": 4, "type": "worker", "worker": "w1", "name": "builder", "event": "done", "text": "built", "t": 1_700_000_003.0])
        log.add(["id": 5, "type": "peer_message", "from_worker": "w1", "from_name": "builder", "to_worker": "w2", "to_name": "reviewer", "text": "done", "t": 1_700_000_004.0])
        let activities = log.items.compactMap { item -> [ActivityStep]? in
            if case .activity(_, let steps) = item { return steps }
            return nil
        }
        XCTAssertEqual(activities.count, 1)
        XCTAssertEqual(activities.first?.count, 4)
        XCTAssertEqual(activities.first.map(activitySummary(steps:)), "1 agent finished, 1 tool, 1 handoff")
    }

    func testStripPeerHeader() {
        XCTAssertEqual(stripPeerHeader("[from peer scout]\nhello"), "hello")
        XCTAssertEqual(stripPeerHeader("[from #dev]\nstandup"), "standup")
        XCTAssertEqual(stripPeerHeader("no header here"), "no header here")
        XCTAssertEqual(stripPeerHeader("[from peer x]"), "")
    }

    func testLateReplyHoistsAboveNewerUserMessage() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "first question", "t": 1_700_000_000.0])
        log.add(["id": 2, "type": "user", "text": "second question", "t": 1_700_000_010.0])
        // A late reply to the first question arrives after the second user message.
        log.add(["id": 3, "type": "assistant", "text": "answer to first", "re": 1, "t": 1_700_000_020.0])
        // The reply should be hoisted above the second user message.
        let roles = log.items.compactMap { item -> String? in
            if case .msg(_, let role, _, _, _, _, _, _, _, _, _, _, _, _) = item { return role }
            return nil
        }
        XCTAssertEqual(roles, ["user", "assistant", "user"])
        if case .msg(_, _, let text, _, _, _, _, _, _, _, _, _, _, _) = log.items[2] {
            XCTAssertEqual(text, "answer to first")
        }
    }

    func testMissedSinceCountsByMaxEventId() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "a", "t": 1_700_000_000.0])
        log.add(["id": 2, "type": "assistant", "text": "b", "re": 1, "t": 1_700_000_005.0])
        log.add(["id": 3, "type": "user", "text": "c", "t": 1_700_000_010.0])
        XCTAssertEqual(missedSince(log.items, sinceId: 0), 3)
        XCTAssertEqual(missedSince(log.items, sinceId: 1), 2)
        XCTAssertEqual(missedSince(log.items, sinceId: 3), 0)
    }

    func testQuietSystemNoticesStayOutOfChat() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "system", "text": "cache invalidated: foo", "t": 1_700_000_000.0])
        log.add(["id": 2, "type": "system", "text": "Older context was compacted", "t": 1_700_000_001.0])
        log.add(["id": 3, "type": "system", "text": "quiet notice", "quiet": true, "t": 1_700_000_002.0])
        log.add(["id": 4, "type": "system", "text": "real warning", "level": "warn", "t": 1_700_000_003.0])
        // Only the real warning should appear (plus the day divider).
        let notes = log.items.compactMap { item -> String? in
            if case .note(_, let text, _, _, _) = item { return text }
            return nil
        }
        XCTAssertEqual(notes, ["real warning"])
    }

    func testQuietSystemNoticesStayInTrajectory() {
        let log = ChatLog(lane: "t")
        log.add(["id": 1, "type": "system", "text": "cache invalidated: foo", "t": 1_700_000_000.0])
        let notes = log.items.compactMap { item -> String? in
            if case .note(_, let text, _, _, _) = item { return text }
            return nil
        }
        XCTAssertEqual(notes.count, 1)
    }

    func testPeerToolPhrases() {
        XCTAssertEqual(toolPhrase("mcp__shikigami__message_peer", count: 1), "messaged a peer")
        XCTAssertEqual(toolPhrase("mcp__shikigami__message_peer", count: 3), "sent 3 peer messages")
        XCTAssertEqual(toolPhrase("mcp__shikigami__broadcast_channel", count: 1), "broadcast to a channel")
        XCTAssertEqual(doingPhrase("mcp__shikigami__message_peer"), "Messaging a peer")
        XCTAssertEqual(doingPhrase("mcp__shikigami__broadcast_channel"), "Broadcasting to a channel")
    }

    func testLiveInsertIndexForHoistedReply() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "first", "t": 1_700_000_000.0])
        log.add(["id": 2, "type": "user", "text": "second", "t": 1_700_000_010.0])
        // liveInsertIndex for a reply to event 1 should hoist above the second user message.
        let idx = log.liveInsertIndex(re: 1, hasPending: false)
        XCTAssertEqual(idx, 1)
        // A reply to the latest user message with no pending stays at the bottom.
        XCTAssertEqual(log.liveInsertIndex(re: 2, hasPending: false), -1)
        // A reply to the latest user message with a pending bubble goes above it.
        XCTAssertEqual(log.liveInsertIndex(re: 2, hasPending: true), 0)
    }

    func testSecondHoistedReplyAndLiveInsertIndexAfterHoist() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "first", "t": 1_700_000_000.0])
        // Non-chat lane item between q1 and q2 sets prevBetween on q2's UserMark.
        log.add(["id": 2, "type": "system", "text": "notice", "level": "warn", "t": 1_700_000_005.0])
        log.add(["id": 3, "type": "user", "text": "second", "t": 1_700_000_010.0])
        // First hoisted reply to q1 gets an anchor (prevBetween was true) and clears prevBetween.
        log.add(["id": 4, "type": "assistant", "text": "part 1", "re": 1, "t": 1_700_000_015.0])
        // Streaming another reply to q1 must still hoist above q2 (maxAnsweredRe is 1 < 3).
        XCTAssertEqual(log.liveInsertIndex(re: 1, hasPending: false), 1)
        // Second hoisted reply to q1 must also hoist above q2 without a duplicate anchor.
        log.add(["id": 5, "type": "assistant", "text": "part 2", "re": 1, "t": 1_700_000_020.0])

        let msgs = log.items.compactMap { item -> (String, String, Bool)? in
            if case .msg(_, let role, let text, _, _, _, let anchor, _, _, _, _, _, _, _) = item {
                return (role, text, anchor != nil)
            }
            return nil
        }
        XCTAssertEqual(msgs.map(\.0), ["user", "assistant", "assistant", "user"])
        XCTAssertEqual(msgs.map(\.1), ["first", "part 1", "part 2", "second"])
        XCTAssertEqual(msgs.map(\.2), [false, true, false, false])
    }

    func testLateReplyToQ1DoesNotHoistAfterQ2Answered() {
        let log = ChatLog(lane: "c")
        log.add(["id": 1, "type": "user", "text": "q1", "t": 1_700_000_000.0])
        log.add(["id": 2, "type": "user", "text": "q2", "t": 1_700_000_010.0])
        // Answer q2 first (non-hoisted) -> sets maxAnsweredRe = 2.
        log.add(["id": 3, "type": "assistant", "text": "a2", "re": 2, "t": 1_700_000_020.0])
        // Now a late reply to q1 must NOT hoist above q2; it stays at the bottom with an anchor to q1.
        XCTAssertEqual(log.liveInsertIndex(re: 1, hasPending: false), -1)
        log.add(["id": 4, "type": "assistant", "text": "a1", "re": 1, "t": 1_700_000_030.0])

        let msgs = log.items.compactMap { item -> (String, String, String?)? in
            if case .msg(_, let role, let text, _, _, _, let anchor, _, _, _, _, _, _, _) = item {
                return (role, text, anchor?.goto)
            }
            return nil
        }
        XCTAssertEqual(msgs.map(\.0), ["user", "user", "assistant", "assistant"])
        XCTAssertEqual(msgs.map(\.1), ["q1", "q2", "a2", "a1"])
        XCTAssertNil(msgs[2].2)
        XCTAssertEqual(msgs[3].2, "e1")
    }
}
