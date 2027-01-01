import Foundation
import XCTest

@testable import SeimeiKit

final class AgentsTests: XCTestCase {
    private func worker(
        _ id: String, _ state: String, updated: Double = 100, extra: [String: Any] = [:]
    ) -> WorkerInfo {
        var json: [String: Any] = ["id": id, "name": id, "state": state, "updated": updated]
        json.merge(extra) { _, new in new }
        return WorkerInfo(json: json)!
    }

    private func session(
        _ pid: Int64, _ status: String, updated: Double = 100, extra: [String: Any] = [:]
    ) -> SessionInfo {
        var json: [String: Any] = ["pid": pid, "name": "s\(pid)", "status": status, "updated": updated]
        json.merge(extra) { _, new in new }
        return SessionInfo(json: json)!
    }

    func testAgentsViewModeDefaultsAndPersists() {
        XCTAssertEqual(AgentsViewMode.allCases.map(\.label), ["Project", "Swarm", "Status"])
        XCTAssertEqual(AgentsViewMode.stored(nil), .project)
        XCTAssertEqual(AgentsViewMode.stored("swarm"), .swarm)
        XCTAssertEqual(AgentsViewMode.stored("status"), .status)
        XCTAssertEqual(AgentsViewMode.stored("other"), .project)
    }

    func testAgentSummaryEffectiveStateRankAndOrder() {
        let oldAsk = AgentSummary(worker: worker("oldAsk", "asking", updated: 100, extra: ["question": "Pick one"]))
        let cardAsk = AgentSummary(worker: worker("cardAsk", "running", updated: 50, extra: ["card": "Approve deploy"]))
        let failed = AgentSummary(worker: worker("failed", "failed", updated: 200, extra: ["summary": "Failed: boom"]))
        let running = AgentSummary(worker: worker("running", "running", updated: 300, extra: ["doing": "Reading"]))
        let idle = AgentSummary(worker: worker("idle", "queued", updated: 400))
        let done = AgentSummary(worker: worker("done", "done", updated: 500))
        let blocked = AgentSummary(worker: worker("blocked", "blocked", updated: 250, extra: ["blocked_reason": "lock failed"]))

        XCTAssertEqual(oldAsk.uiState, "ask")
        XCTAssertEqual(oldAsk.rank, 0)
        XCTAssertTrue(oldAsk.isAsk)
        XCTAssertFalse(oldAsk.canRetry)
        XCTAssertEqual(cardAsk.uiState, "ask")
        XCTAssertEqual(cardAsk.rank, 0)
        XCTAssertEqual(cardAsk.line, "Approve deploy")
        XCTAssertEqual(failed.uiState, "done")
        XCTAssertEqual(failed.rank, 1)
        XCTAssertTrue(failed.isFailed)
        XCTAssertTrue(failed.canRetry)
        XCTAssertEqual(running.rank, 2)
        XCTAssertEqual(idle.uiState, "idle")
        XCTAssertEqual(idle.rank, 3)
        XCTAssertEqual(done.rank, 4)
        XCTAssertTrue(blocked.isFailed)
        XCTAssertFalse(blocked.canRetry)

        let ordered = AgentGrouping.ordered([done, running, oldAsk, failed, idle, cardAsk])
        XCTAssertEqual(ordered.map(\.key), [
            "worker:cardAsk", "worker:oldAsk", "worker:failed", "worker:running", "worker:idle", "worker:done",
        ])
    }

    func testGroupedAgentsProjectSwarmAndStatusRankOrder() {
        let lead = worker("lead", "running", updated: 100, extra: ["workspace_name": "Project One"])
        let child = worker("child", "done", updated: 90, extra: [
            "workspace_name": "Project One", "parent_id": "lead",
        ])
        let idle = worker("idle", "queued", updated: 80, extra: ["workspace_name": "Project Three"])
        let done = worker("done", "done", updated: 70, extra: ["workspace_name": "Project Two"])
        let ask = worker("ask", "asking", updated: 60, extra: ["question": "Need input"])
        let cohortA = worker("cohortA", "running", updated: 110, extra: ["cohort": "alpha"])
        let rows = [lead, child, idle, done, ask, cohortA].map { AgentSummary(worker: $0) }

        XCTAssertTrue(AgentGrouping.groups(rows, view: .status).isEmpty)
        let project = AgentGrouping.groups(rows, view: .project)
        XCTAssertEqual(project.map(\.title), ["General", "Project One", "Project Three", "Project Two"])
        XCTAssertTrue(project[0].autoExpand)
        XCTAssertEqual(project[0].health.ask, 1)
        XCTAssertEqual(project[1].health.run, 1)
        XCTAssertEqual(project[1].health.done, 1)
        XCTAssertFalse(project[1].autoExpand)
        XCTAssertEqual(project[1].rows.map(\.id), ["lead", "child"])

        let swarm = AgentGrouping.groups(rows, view: .swarm)
        XCTAssertTrue(swarm.contains { $0.title == "#alpha" && $0.subtitle == "1 agent" })
        XCTAssertTrue(swarm.contains { $0.title == "#Project One" && $0.subtitle == "2 agents" })
        XCTAssertTrue(swarm.contains { $0.title == "#General" && $0.isGeneral })
    }

    func testGeneralGroupSortsLastAmongEqualRank() {
        let general = AgentSummary(worker: worker("g", "running", updated: 500))
        let project = AgentSummary(worker: worker("p", "running", updated: 300, extra: ["workspace_name": "Project A"]))
        let groups = AgentGrouping.groups([general, project], view: .project)
        XCTAssertEqual(groups.map(\.title), ["Project A", "General"])
        XCTAssertTrue(groups.last?.isGeneral == true)
    }

    func testGroupHealthCountsAndRanking() {
        let rows = [
            AgentSummary(worker: worker("ask", "asking")),
            AgentSummary(worker: worker("card", "running", extra: ["card": "Question"])),
            AgentSummary(worker: worker("fail", "failed")),
            AgentSummary(worker: worker("run", "running")),
            AgentSummary(worker: worker("idle", "queued")),
            AgentSummary(worker: worker("done", "done")),
            AgentSummary(session: session(7, "idle")),
        ]
        let health = AgentHealth(rows: rows)
        XCTAssertEqual(health, AgentHealth(ask: 2, failed: 1, run: 1, idle: 2, done: 1, total: 7))
        XCTAssertEqual(health.rank, 0)
        let nominal = AgentHealth(rows: [AgentSummary(worker: worker("d", "done"))])
        XCTAssertEqual(nominal.rank, 4)
        XCTAssertEqual(nominal.total, 1)
    }

    func testLeadToChildrenHierarchyRollsDeepDescendantsToOneSubLevel() {
        let lead = AgentSummary(worker: worker("lead", "running", extra: ["role": "lead"]))
        let child = AgentSummary(worker: worker("child", "done", extra: ["parent_id": "lead"]))
        let grandchild = AgentSummary(worker: worker("grandchild", "done", extra: ["parent_id": "child"]))
        let great = AgentSummary(worker: worker("great", "done", extra: ["parent_id": "grandchild"]))
        let otherLead = AgentSummary(worker: worker("other", "running", extra: ["role": "lead"]))
        let tree = AgentTree(rows: [lead, child, grandchild, great, otherLead])

        XCTAssertEqual(tree.roots.map(\.id), ["lead", "other"])
        XCTAssertEqual(Set(tree.children["lead"]?.map(\.id) ?? []), ["child", "grandchild", "great"])
        XCTAssertEqual(tree.childCount(of: lead), 3)
        XCTAssertTrue(tree.isLead(lead))
        XCTAssertTrue(tree.isLead(otherLead))
        XCTAssertFalse(tree.isLead(child))

        let flat = tree.flattened
        XCTAssertEqual(flat.map(\.row.id), ["lead", "child", "grandchild", "great", "other"])
        XCTAssertEqual(flat.map(\.isChild), [false, true, true, true, false])
    }

    func testFailedRetryEligibilityAndWorkerPayloads() {
        let failed = AgentSummary(worker: worker("w1", "failed"))
        let asking = AgentSummary(worker: worker("w2", "asking"))
        let running = AgentSummary(worker: worker("w3", "running"))
        let done = AgentSummary(worker: worker("w4", "done"))
        XCTAssertTrue(failed.canRetry)
        XCTAssertFalse(asking.canRetry)
        XCTAssertFalse(running.canRetry)
        XCTAssertFalse(done.canRetry)

        XCTAssertEqual(WorkerActions.retryPath("w 1"), "api/workers/w%201/send")
        XCTAssertEqual(WorkerActions.tunePath("w1"), "api/workers/w1/tune")
        XCTAssertEqual(WorkerActions.stopPath(kind: .worker, id: "w1"), "api/workers/w1/stop")
        XCTAssertEqual(WorkerActions.stopPath(kind: .session, id: "42"), "api/sessions/42/stop")
        let retry = WorkerActions.retryBody()
        XCTAssertEqual(Set(retry.keys), ["text", "files"])
        XCTAssertEqual(retry["text"] as? String, "Please retry.")
        XCTAssertEqual((retry["files"] as? [Any])?.count, 0)
        XCTAssertEqual(WorkerActions.quietBody(true)["quiet"] as? Bool, true)
        XCTAssertEqual(WorkerActions.quietBody(false)["quiet"] as? Bool, false)
    }

    func testAgentRosterKeepsExceptionsAboveDoneCap() {
        let failed = AgentSummary(worker: worker("failed", "failed", updated: 10))
        let blocked = AgentSummary(worker: worker("blocked", "blocked", updated: 9, extra: ["blocked_reason": "lock"]))
        let queued = AgentSummary(worker: worker("queued", "queued", updated: 8))
        let cardDone = AgentSummary(worker: worker("cardDone", "done", updated: 7, extra: ["card": "Question?"]))
        let done = (0..<20).map {
            AgentSummary(worker: worker("done\($0)", "done", updated: 1000 + Double($0)))
        }.sorted { $0.updated > $1.updated }
        let roster = AgentRoster.visible(
            active: [], finished: [failed, blocked, queued, cardDone] + done, showAllDone: false
        )
        XCTAssertEqual(roster.hiddenDone, 5)
        let ids = roster.rows.map(\.id)
        for id in ["failed", "blocked", "queued", "cardDone"] {
            XCTAssertTrue(ids.contains(id), "expected \(id) to remain visible")
        }
        let firstDone = ids.firstIndex { $0.hasPrefix("done") } ?? ids.count
        XCTAssertLessThan(ids.firstIndex(of: "failed") ?? ids.count, firstDone)
        XCTAssertLessThan(ids.firstIndex(of: "blocked") ?? ids.count, firstDone)
        XCTAssertEqual(roster.rows.count, 19)
        let expanded = AgentRoster.visible(
            active: [], finished: [failed, blocked, queued, cardDone] + done, showAllDone: true
        )
        XCTAssertEqual(expanded.hiddenDone, 0)
        XCTAssertEqual(expanded.rows.count, 24)
    }

    func testHarnessPickerCascadeCapabilitiesAndSpawnPayload() {
        let reg = HarnessRegistry(json: [
            "harnesses": [
                "default": "claude",
                "items": [
                    [
                        "id": "claude", "label": "Claude", "models": ["opus", "sonnet", "haiku", "fable"],
                        "default_model": "sonnet", "effort": true, "efforts": ["low", "medium", "high", "xhigh", "max"],
                        "default_effort": "", "capabilities": ["effort": true, "account": false],
                    ],
                    [
                        "id": "codex", "label": "Codex", "models": ["gpt-5.3-codex"], "default_model": "gpt-5.3-codex",
                        "effort": false, "efforts": [], "default_effort": "",
                        "capabilities": ["effort": false, "account": false],
                    ],
                    [
                        "id": "acp:agy", "label": "Agy", "models": ["agy-1", "agy-2"], "default_model": "agy-2",
                        "effort": true, "efforts": ["high", "max"], "default_effort": "high",
                        "capabilities": ["effort": true, "account": true],
                    ],
                ],
            ],
        ])
        var state = HarnessPickerState(registry: reg, selected: "claude", model: "haiku", effort: "medium")
        XCTAssertEqual(state.selectedId, "claude")
        XCTAssertEqual(state.models, ["opus", "sonnet", "haiku", "fable"])
        XCTAssertEqual(state.efforts, ["low", "medium", "high", "xhigh", "max"])
        XCTAssertEqual(state.model, "haiku")
        XCTAssertEqual(state.effort, "medium")
        XCTAssertFalse(state.supportsAccount)
        XCTAssertNil(state.accountPath)
        let claudeBody = state.spawnBody(name: "n", cwd: "/p", task: "t")
        XCTAssertEqual(Set(claudeBody.keys), ["name", "cwd", "task", "harness", "model", "effort"])
        XCTAssertEqual(claudeBody["harness"] as? String, "claude")
        XCTAssertEqual(claudeBody["model"] as? String, "haiku")
        XCTAssertEqual(claudeBody["effort"] as? String, "medium")

        state.select(harness: "codex")
        XCTAssertEqual(state.selectedId, "codex")
        XCTAssertEqual(state.models, ["gpt-5.3-codex"])
        XCTAssertEqual(state.efforts, [])
        XCTAssertEqual(state.model, "gpt-5.3-codex")
        XCTAssertEqual(state.effort, "")
        XCTAssertFalse(state.supportsAccount)
        state.selectEffort("high")
        XCTAssertEqual(state.effort, "")
        let codexBody = state.spawnBody(name: "", cwd: "", task: "")
        XCTAssertEqual(codexBody["harness"] as? String, "codex")
        XCTAssertNil(codexBody["effort"])
        XCTAssertNil(codexBody["account"])

        state.select(harness: "acp:agy")
        XCTAssertEqual(state.selectedId, "agy")
        XCTAssertEqual(state.models, ["agy-1", "agy-2"])
        XCTAssertEqual(state.efforts, ["high", "max"])
        XCTAssertEqual(state.model, "agy-2")
        XCTAssertEqual(state.effort, "high")
        XCTAssertTrue(state.supportsAccount)
        XCTAssertEqual(state.accountPath, "api/harnesses/agy/accounts")
        state.selectAccount("work")
        XCTAssertEqual(state.account, "work")
        state.selectEffort("low")
        XCTAssertEqual(state.effort, "high")
        let agyBody = state.spawnBody(name: "a", cwd: "/w", task: "do")
        XCTAssertEqual(agyBody["harness"] as? String, "agy")
        XCTAssertEqual(agyBody["model"] as? String, "agy-2")
        XCTAssertEqual(agyBody["effort"] as? String, "high")
        XCTAssertEqual(agyBody["account"] as? String, "work")
        let leadBody = state.spawnBody(
            name: "lead", cwd: "/w", task: "lead", parentId: "p1", threadId: "t1", project: "Proj", role: "lead"
        )
        XCTAssertEqual(leadBody["parent_id"] as? String, "p1")
        XCTAssertEqual(leadBody["thread_id"] as? String, "t1")
        XCTAssertEqual(leadBody["project"] as? String, "Proj")
        XCTAssertEqual(leadBody["role"] as? String, "lead")
        XCTAssertEqual(state.selection, HarnessSelection(harness: "acp:agy", model: "agy-2", effort: "high", account: "work"))

        let optionState = HarnessPickerState(
            registry: reg,
            options: [HarnessOption(id: "acp:agy", label: "Agy"), HarnessOption(id: "other", label: "Other")],
            selected: "agy"
        )
        XCTAssertEqual(optionState.options.map(\.id), ["agy", "other"])
        XCTAssertEqual(optionState.selectedId, "agy")
        var other = optionState
        other.select(harness: "other")
        XCTAssertEqual(other.selectedId, "other")
        XCTAssertEqual(other.models, [])
        XCTAssertEqual(other.efforts, [])
        XCTAssertNil(other.spawnBody(name: "", cwd: "", task: "")["effort"])
        XCTAssertEqual(harnessMonogram("Claude Code"), "CC")
        XCTAssertEqual(harnessMonogram("codex"), "CO")
        XCTAssertEqual(harnessEffortLabel("medium"), "Med")
        XCTAssertEqual(harnessEffortLabel("xhigh"), "XHigh")
        XCTAssertEqual(harnessEffortLabel("high"), "High")
        XCTAssertTrue(state.usesSegmentedControl)
        let fourItems = ["a", "b", "c", "d"].map {
            HarnessItem(id: $0, label: $0.uppercased(), models: ["m"], defaultModel: "m")
        }
        XCTAssertTrue(HarnessPickerState(registry: HarnessRegistry(items: Array(fourItems.prefix(3)), defaultHarness: "a")).usesSegmentedControl)
        XCTAssertFalse(HarnessPickerState(registry: HarnessRegistry(items: fourItems, defaultHarness: "a")).usesSegmentedControl)
    }

    func testHarnessPickerPreservesExistingTuneSelection() {
        let reg = HarnessRegistry(json: [
            "harnesses": [
                "default": "alpha",
                "items": [[
                    "id": "alpha", "label": "Alpha", "models": ["small", "large"], "default_model": "large",
                    "effort": true, "efforts": ["low", "high"], "default_effort": "high",
                    "capabilities": ["effort": true, "account": false],
                ]],
            ],
        ])
        let spawn = HarnessPickerState(registry: reg, selected: "alpha", model: "custom-model", effort: "")
        XCTAssertEqual(spawn.model, "large")
        XCTAssertEqual(spawn.effort, "high")

        let tune = HarnessPickerState(
            registry: reg, selected: "alpha", model: "custom-model", effort: "", preserveExisting: true
        )
        XCTAssertEqual(tune.model, "custom-model")
        XCTAssertEqual(tune.effort, "")
        XCTAssertEqual(tune.efforts, ["low", "high"])

        let withEffort = HarnessPickerState(
            registry: reg, selected: "alpha", model: "custom-model", effort: "custom-effort", preserveExisting: true
        )
        XCTAssertEqual(withEffort.model, "custom-model")
        XCTAssertEqual(withEffort.effort, "custom-effort")
    }

    func testAgentPeekLatestOutput() {
        let events: [[String: Any]] = [
            ["type": "user", "text": "do it"],
            ["type": "assistant", "text": "First line"],
            ["type": "tool_result", "text": "ok"],
            ["type": "user", "text": "ignored"],
        ]
        XCTAssertEqual(AgentPeek.latestOutput(from: events), "ok")
        XCTAssertEqual(AgentPeek.latestOutput(from: [["type": "system", "text": "Done."]]), "Done.")
        XCTAssertEqual(AgentPeek.latestOutput(from: [["type": "user", "text": "only"] ]), "")
        let long = String(repeating: "x", count: 800)
        XCTAssertEqual(AgentPeek.latestOutput(from: [["type": "assistant", "text": long]]).count, 600)
    }
}
