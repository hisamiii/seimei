import Foundation

/// Persisted Agents view switcher choice (`Project | Swarm | Status`).
public enum AgentsViewMode: String, CaseIterable, Identifiable, Sendable {
    case project, swarm, status

    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .project: return "Project"
        case .swarm: return "Swarm"
        case .status: return "Status"
        }
    }

    public static func stored(_ raw: String?) -> AgentsViewMode {
        guard let raw, let mode = AgentsViewMode(rawValue: raw) else { return .project }
        return mode
    }
}

public enum AgentKind: String, Sendable {
    case worker, session
}

/// Normalized row for the grouped Agents screen.
public struct AgentSummary: Identifiable, Equatable, Sendable {
    public let kind: AgentKind
    public let id, name, project, groupProject: String
    public let uiState, rawState, line: String
    public let since, updated: Double
    public let archived, quiet: Bool
    public let card, role, parentId, threadId, cohort: String
    public let cwd, summary, question, doing, task, blockedReason: String
    public let workspaceId, workspaceName: String

    public var key: String { "\(kind.rawValue):\(id)" }
    public var isWorker: Bool { kind == .worker }
    public var isSession: Bool { kind == .session }
    public var isAsk: Bool { uiState == "ask" }
    public var isFailed: Bool { kind == .worker && (rawState == "failed" || rawState == "blocked") }
    public var canRetry: Bool { kind == .worker && rawState == "failed" }
    public var isIdle: Bool { uiState == "idle" }
    public var isStoppable: Bool {
        kind == .session || (kind == .worker && (rawState == "running" || rawState == "starting" || rawState == "asking" || rawState == "queued"))
    }
    public var rank: Int {
        if isAsk || !card.isEmpty { return 0 }
        if isFailed { return 1 }
        if uiState == "work" { return 2 }
        if uiState == "idle" { return 3 }
        return 4
    }
    /// Only plain completed workers are capped behind "Show all"; exceptions stay visible.
    public var isNominalDone: Bool {
        kind == .worker && rawState == "done" && !isAsk && !isFailed && card.isEmpty && question.isEmpty
    }

    public init(worker w: WorkerInfo) {
        kind = .worker
        id = w.id
        name = w.name
        project = w.project
        let group = [w.workspaceName, w.project].first { !$0.isEmpty } ?? "General"
        groupProject = group
        let asking = w.state == "asking" || !w.card.isEmpty || !w.question.isEmpty
        let state = asking ? "ask" : (activeWorkerStates.contains(w.state) ? "work" : (w.state == "queued" ? "idle" : "done"))
        uiState = state
        rawState = w.state
        card = w.card
        role = w.role
        parentId = w.parentId
        threadId = w.threadId
        cohort = w.cohort
        cwd = w.cwd
        summary = w.summary
        question = w.question
        doing = w.doing
        task = w.task
        blockedReason = w.blockedReason
        workspaceId = w.workspaceId
        workspaceName = w.workspaceName
        since = w.updated > 0 ? w.updated : w.created
        updated = w.updated
        archived = w.archived
        quiet = w.quiet
        if state == "ask" {
            line = [w.question, w.card, w.summary, w.task].first { !$0.isEmpty } ?? ""
        } else if state == "work" {
            line = [w.doing, w.summary, w.task].first { !$0.isEmpty } ?? ""
        } else if w.state == "failed" || w.state == "blocked" {
            line = [w.blockedReason, w.summary, w.doing, w.task].first { !$0.isEmpty } ?? ""
        } else {
            line = [w.summary, w.task].first { !$0.isEmpty } ?? (state == "idle" ? "Idle" : "Done")
        }
    }

    public init(session s: SessionInfo) {
        kind = .session
        id = "\(s.pid)"
        name = s.name
        project = s.project
        groupProject = s.project.isEmpty ? "General" : s.project
        uiState = s.uiState
        rawState = s.status
        card = ""
        role = ""
        parentId = ""
        threadId = ""
        cohort = ""
        cwd = s.cwd
        summary = s.line
        question = s.uiState == "ask" ? s.ask : ""
        doing = s.doing
        task = ""
        blockedReason = ""
        workspaceId = ""
        workspaceName = ""
        since = s.updated
        updated = s.updated
        archived = s.archived
        quiet = false
        if s.uiState == "ask" {
            line = [s.ask, s.waitingText, s.waitingFor.isEmpty ? "" : "Waiting for \(s.waitingFor)"].first { !$0.isEmpty } ?? "Waiting on the server"
        } else if s.uiState == "work" {
            line = [s.doing, s.line, "Working"].first { !$0.isEmpty } ?? "Working"
        } else {
            line = s.line.isEmpty ? "Idle in terminal" : s.line
        }
    }
}

/// Static counts for the 0fps group health pills and 4pt proportional strip.
public struct AgentHealth: Equatable, Sendable {
    public let ask, failed, run, idle, done, total: Int

    public init(ask: Int = 0, failed: Int = 0, run: Int = 0, idle: Int = 0, done: Int = 0, total: Int? = nil) {
        self.ask = ask
        self.failed = failed
        self.run = run
        self.idle = idle
        self.done = done
        self.total = total ?? (ask + failed + run + idle + done)
    }

    public init(rows: [AgentSummary]) {
        var ask = 0, failed = 0, run = 0, idle = 0, done = 0
        for row in rows {
            if row.isAsk || !row.card.isEmpty {
                ask += 1
            } else if row.isFailed {
                failed += 1
            } else if row.uiState == "work" {
                run += 1
            } else if row.uiState == "idle" {
                idle += 1
            } else {
                done += 1
            }
        }
        self.init(ask: ask, failed: failed, run: run, idle: idle, done: done, total: rows.count)
    }

    public var rank: Int {
        if ask > 0 { return 0 }
        if failed > 0 { return 1 }
        if run > 0 { return 2 }
        if idle > 0 { return 3 }
        return 4
    }
}

public struct AgentTreeRow: Identifiable, Equatable, Sendable {
    public let row: AgentSummary
    public let isChild: Bool
    public var id: String { row.key }
}

/// One-sub-level `Lead -> Children` hierarchy: deeper descendants roll up under the root.
public struct AgentTree: Equatable, Sendable {
    public let roots: [AgentSummary]
    public let children: [String: [AgentSummary]]

    public init(rows: [AgentSummary]) {
        let byId = Dictionary(rows.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var parentOf: [String: String] = [:]
        for row in rows where !row.parentId.isEmpty {
            guard var parent = byId[row.parentId], parent.id != row.id else { continue }
            var seen: Set<String> = [row.id]
            while !parent.parentId.isEmpty, let above = byId[parent.parentId], above.id != parent.id {
                guard above.id != row.id, seen.insert(above.id).inserted else {
                    parent = row
                    break
                }
                parent = above
            }
            if parent.id != row.id { parentOf[row.id] = parent.id }
        }
        var childRows: [String: [AgentSummary]] = [:]
        for row in rows {
            if let pid = parentOf[row.id] {
                childRows[pid, default: []].append(row)
            }
        }
        children = childRows
        roots = rows.filter { parentOf[$0.id] == nil }
    }

    public func childCount(of row: AgentSummary) -> Int { children[row.id]?.count ?? 0 }
    public func isLead(_ row: AgentSummary) -> Bool { row.role == "lead" || childCount(of: row) > 0 }

    /// Flat display order: each root followed by its indented direct children.
    public var flattened: [AgentTreeRow] {
        roots.flatMap { root in
            [AgentTreeRow(row: root, isChild: false)] + (children[root.id] ?? []).map { AgentTreeRow(row: $0, isChild: true) }
        }
    }
}

public struct AgentGroup: Identifiable, Equatable, Sendable {
    public let key, title, subtitle: String
    public let rows: [AgentSummary]
    public let health: AgentHealth
    public let rank: Int
    public let order: Double
    public let isGeneral: Bool

    public var id: String { key }
    public var autoExpand: Bool { health.ask > 0 || health.failed > 0 }
    public var tree: AgentTree { AgentTree(rows: rows) }
}

public enum AgentGrouping {
    public static func ordered(_ rows: [AgentSummary]) -> [AgentSummary] {
        rows.sorted { a, b in
            if a.rank != b.rank { return a.rank < b.rank }
            if a.rank == 0 {
                if a.since != b.since { return a.since < b.since }
            } else if a.since != b.since {
                return a.since > b.since
            }
            return a.key < b.key
        }
    }

    public static func groups(_ rows: [AgentSummary], view: AgentsViewMode) -> [AgentGroup] {
        guard view != .status else { return [] }
        let sorted = ordered(rows)
        var order: [String] = []
        var map: [String: [AgentSummary]] = [:]
        for row in sorted {
            let key = groupKey(row, view: view)
            if map[key] == nil { order.append(key) }
            map[key, default: []].append(row)
        }
        let groups = order.map { key -> AgentGroup in
            let list = map[key] ?? []
            let health = AgentHealth(rows: list)
            let asks = list.filter { $0.isAsk || !$0.card.isEmpty }
            let orderValue = health.rank == 0
                ? (asks.map(\.since).min() ?? 0)
                : (list.map(\.since).max() ?? 0)
            let title = view == .swarm && !key.hasPrefix("#") ? "#\(key)" : key
            let subtitle = view == .swarm
                ? "\(list.count) \(list.count == 1 ? "agent" : "agents")"
                : ""
            return AgentGroup(
                key: key, title: title, subtitle: subtitle, rows: list, health: health,
                rank: health.rank, order: orderValue, isGeneral: key == "General"
            )
        }
        return groups.sorted { a, b in
            if a.rank != b.rank { return a.rank < b.rank }
            if a.isGeneral != b.isGeneral { return !a.isGeneral }
            if a.order != b.order { return a.rank == 0 ? a.order < b.order : a.order > b.order }
            return a.key < b.key
        }
    }

    public static func groupKey(_ row: AgentSummary, view: AgentsViewMode) -> String {
        if view == .swarm {
            return [row.cohort, row.workspaceName, row.workspaceId, row.groupProject].first { !$0.isEmpty } ?? "General"
        }
        return row.groupProject
    }
}

public struct AgentRoster: Equatable, Sendable {
    public let rows: [AgentSummary]
    public let hiddenDone: Int

    public static let doneLimit = 15

    public static func visible(
        active: [AgentSummary], finished: [AgentSummary], showAllDone: Bool, doneLimit: Int = doneLimit
    ) -> AgentRoster {
        let exceptions = finished.filter { !$0.isNominalDone }
        let done = finished.filter(\.isNominalDone)
        let shownDone = showAllDone ? done : Array(done.prefix(doneLimit))
        let rows = AgentGrouping.ordered((active + exceptions + shownDone).filter { !$0.archived })
        return AgentRoster(rows: rows, hiddenDone: max(0, done.count - shownDone.count))
    }
}

public enum AgentPeek {
    /// Extract the latest assistant/tool output text from a worker history page.
    public static func latestOutput(from events: [[String: Any]]) -> String {
        for ev in events.reversed() {
            let type = jsonStr(ev, "type")
            guard type == "assistant" || type == "update" || type == "tool_result" else { continue }
            let text = jsonStr(ev, "text").trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { return String(text.prefix(600)) }
        }
        for ev in events.reversed() where jsonStr(ev, "type") == "system" {
            let text = jsonStr(ev, "text").trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { return String(text.prefix(600)) }
        }
        return ""
    }
}

public enum WorkerActions {
    public static func retryPath(_ id: String) -> String { "api/workers/\(Api.escape(id))/send" }
    public static func tunePath(_ id: String) -> String { "api/workers/\(Api.escape(id))/tune" }
    public static func stopPath(kind: AgentKind, id: String) -> String {
        "\(kind == .worker ? "api/workers" : "api/sessions")/\(Api.escape(id))/stop"
    }
    public static func retryBody() -> [String: Any] { ["text": "Please retry.", "files": []] }
    public static func quietBody(_ quiet: Bool) -> [String: Any] { ["quiet": quiet] }
}
