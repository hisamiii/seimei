import Foundation

/// Formats a byte count as "4 KB" or "1.4 MB".
public func formatByteSize(_ size: Int64) -> String {
    if size >= (1 << 20) {
        return String(format: "%.1f MB", Double(size) / 1_048_576.0)
    }
    return "\(max(1, Int64((Double(size) / 1024.0).rounded()))) KB"
}

/// A file stored on the server (`uploads.rs`), downloaded only when tapped.
public struct FileRef: Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let size: Int64
    public let kind: String

    public init(id: String, name: String, size: Int64, kind: String) {
        self.id = id
        self.name = name
        self.size = size
        self.kind = kind
    }

    public var sizeText: String { formatByteSize(size) }
}

/// An interactive HTML or SVG artifact stored on the server (`artifacts.rs`), loaded only when opened.
public struct ArtifactRef: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let title: String
    public let kind: String
    public let size: Int64
    public let url: String

    public init(id: String, title: String, kind: String, size: Int64, url: String) {
        self.id = id
        self.title = title
        self.kind = kind
        self.size = size
        self.url = url
    }

    public var isSvg: Bool { kind.lowercased() == "svg" }
    public var badge: String { isSvg ? "SVG" : "HTML" }
    public var displayTitle: String { title.isEmpty ? "Artifact" : title }
    public var sizeText: String { size < 1024 ? "\(max(0, size)) B" : formatByteSize(size) }

    /// Relative API path for fetching the raw artifact bytes (strips any leading `/`).
    public var fetchPath: String {
        let raw = url.isEmpty ? "api/artifacts/\(Api.escape(id))" : url
        return raw.hasPrefix("/") ? String(raw.dropFirst()) : raw
    }

    /// Relative API path for downloading the artifact with an attachment filename.
    public var downloadPath: String {
        var path = fetchPath + "?download=1"
        if !title.isEmpty {
            path += "&name=" + Api.escape(title)
        }
        return path
    }

    public var suggestedFilename: String {
        let ext = isSvg ? ".svg" : ".html"
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "._ -"))
        let cleaned = String(title.trimmingCharacters(in: .whitespacesAndNewlines).unicodeScalars.map {
            allowed.contains($0) ? Character($0) : "_"
        }).trimmingCharacters(in: CharacterSet(charactersIn: "."))
        let base = cleaned.isEmpty ? "artifact" : cleaned
        return base.lowercased().hasSuffix(ext) ? base : base + ext
    }
}

/// A host file attached to an external session prompt, opened through `api/local`.
/// `path` is empty when the server denied the path; `size` is -1 when unknown or missing.
public struct LocalRef: Equatable, Hashable, Sendable {
    public let path: String
    public let name: String
    public let size: Int64
    public let kind: String

    public init(path: String, name: String, size: Int64 = -1, kind: String = "file") {
        self.path = path
        self.name = name
        self.size = size
        self.kind = kind
    }

    public var isDenied: Bool { path.isEmpty }
    public var isMissing: Bool { !path.isEmpty && size < 0 }
    public var sizeText: String { size >= 0 ? formatByteSize(size) : "" }
}

/// A chip quoting another message; a tap jumps to it.
public struct Anchor: Equatable, Sendable {
    public let text: String
    public let goto: String
    public let lane: String
}

/// One choice on a permission card: kind once, rule, dir, mode or deny.
public struct ApprovalOption: Identifiable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let kind: String
    public let rule: String
    public let whereText: String
    public let broad: Bool
}

/// What a secret card asks for: the file name it is saved as, what it is and why.
public struct SecretRequest: Equatable, Sendable {
    public let name: String
    public let label: String
    public let reason: String
    public let multiline: Bool
    public let replaces: Bool
}

/// How an approval card settled.
public struct ApprovalDone: Equatable, Sendable {
    public let outcome: String
    public let chosen: String
    public let note: String
    public let by: String
}

/// One tool call inside a collapsed activity group.
public struct ToolCall: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let summary: String
    public var running: Bool
    public var error: Bool
    public var out: String
    public let command: String
}

/// One step inside an activity group: a tool call or a thinking/update block.
public enum ActivityStep: Equatable, Sendable {
    case tool(ToolCall)
    case thought(String)
}

/// What the next message answers: an event id, its preview text, and its lane.
public struct ReplyTo: Equatable, Sendable {
    public let id: Int64
    public let text: String
    public let lane: String
}

/// One row of the chat or trajectory, built from logged events.
public enum ChatItem: Identifiable, Equatable, Sendable {
    case day(key: String, t: Double)
    case msg(
        key: String, role: String, text: String, images: [String], t: Double,
        files: [FileRef], anchor: Anchor?, reply: Int64,
        thread: String, threadName: String, sender: String, offer: Bool, voiced: Bool,
        local: [LocalRef] = []
    )
    case fold(key: String, text: String, goto: String)
    case trig(key: String, text: String)
    case note(key: String, text: String, level: String, count: Int, t: Double)
    case activity(key: String, steps: [ActivityStep])
    case worker(
        key: String, event: String, name: String, worker: String,
        text: String, model: String, cwd: String, effort: String, settled: String?
    )
    case approval(
        key: String, aid: String, who: String, action: String, target: String,
        detail: String, expires: Double, outcome: String?,
        options: [ApprovalOption], sub: String, subagent: Bool,
        done: ApprovalDone?, secret: SecretRequest?
    )
    case shown(key: String, file: String, caption: String, w: Int, h: Int, from: String, worker: String)
    case sent(key: String, file: FileRef, caption: String, t: Double, from: String, worker: String)
    case artifact(key: String, artifact: ArtifactRef, t: Double, from: String, worker: String)

    public var id: String {
        switch self {
        case .day(let k, _),
             .msg(let k, _, _, _, _, _, _, _, _, _, _, _, _, _),
             .fold(let k, _, _),
             .trig(let k, _),
             .note(let k, _, _, _, _),
             .activity(let k, _),
             .worker(let k, _, _, _, _, _, _, _, _),
             .approval(let k, _, _, _, _, _, _, _, _, _, _, _, _),
             .shown(let k, _, _, _, _, _, _),
             .sent(let k, _, _, _, _, _),
             .artifact(let k, _, _, _, _):
            return k
        }
    }

    public func quote(lane: String) -> ReplyTo? {
        guard id.hasPrefix("e"), let eventId = Int64(id.dropFirst()) else { return nil }
        switch self {
        case .msg(_, let role, let text, _, _, _, _, _, _, _, _, _, _, _) where role == "assistant":
            return ReplyTo(id: eventId, text: text, lane: lane)
        case .worker(_, let event, let name, _, let text, _, _, _, _):
            let verbs = ["done": "finished", "failed": "failed", "asking": "asks"]
            guard let verb = verbs[event] else { return nil }
            let first = text.split(separator: "\n", omittingEmptySubsequences: true).first.map(String.init) ?? ""
            let clean = first.trimmingCharacters(in: CharacterSet(charactersIn: "#>*- \t"))
            return ReplyTo(id: eventId, text: "\(name) \(verb): \(clean)", lane: lane)
        case .approval(_, _, let who, _, let target, _, _, _, _, _, _, _, _):
            return ReplyTo(id: eventId, text: "\(who) wants to \(target)", lane: lane)
        default:
            return nil
        }
    }
}

/// Active states for a shikigami worker.
public let activeWorkerStates: Set<String> = ["running", "starting", "asking"]

/// Parses context cap strings like "200k" or "1m" into a token count.
public func parseContextCap(_ raw: String) -> Int64 {
    let s = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    guard !s.isEmpty else { return 0 }
    if s.hasSuffix("m"), let v = Double(s.dropLast()) { return Int64(v * 1_000_000) }
    if s.hasSuffix("k"), let v = Double(s.dropLast()) { return Int64(v * 1_000) }
    return Int64(s) ?? 0
}

/// Parses a numeric percentage (0...100) from a server `"context"` field, ignoring booleans and strings.
private func jsonContextPercent(_ obj: [String: Any]) -> Int? {
    guard let raw = obj["context"], !(raw is NSNull) else { return nil }
    #if os(macOS) || os(iOS) || os(tvOS) || os(watchOS)
    if let n = raw as? NSNumber, type(of: n) === type(of: NSNumber(value: true)) { return nil }
    #else
    if raw is Bool { return nil }
    #endif
    if let i = raw as? Int { return min(100, max(0, i)) }
    if let i = raw as? Int64 { return min(100, max(0, Int(i))) }
    if let d = raw as? Double { return min(100, max(0, Int(d.rounded()))) }
    if let n = raw as? NSNumber {
        let v = Int(n.doubleValue.rounded())
        return min(100, max(0, v))
    }
    return nil
}

/// Summary of a shikigami worker from `api/workers` or SSE `workers`.
public struct WorkerInfo: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let state: String
    public let model: String
    public let effort: String
    public let mode: String
    public let harness: String
    public let cwd: String
    public let project: String
    public let task: String
    public let summary: String
    public let question: String
    public let doing: String
    public let created: Double
    public let updated: Double
    public let tokens: Int64
    public let contextCap: String
    public let context: Int?
    public let quiet: Bool
    public let archived: Bool

    public var isActive: Bool { activeWorkerStates.contains(state) }

    public var contextPercent: Int? {
        if let context { return context }
        let cap = parseContextCap(contextCap)
        guard cap > 0, tokens > 0 else { return nil }
        return min(100, max(1, Int((Double(tokens) / Double(cap) * 100.0).rounded())))
    }

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String ?? json["worker"] as? String, !id.isEmpty else { return nil }
        self.id = id
        self.name = jsonStr(json, "name").isEmpty ? id : jsonStr(json, "name")
        self.state = jsonStr(json, "state")
        self.model = jsonStr(json, "model")
        self.effort = jsonStr(json, "effort")
        self.mode = jsonStr(json, "mode")
        self.harness = jsonStr(json, "harness")
        let cwd = jsonStr(json, "cwd")
        self.cwd = cwd
        let proj = jsonStr(json, "project")
        self.project = !proj.isEmpty ? proj : (cwd.isEmpty ? "" : URL(fileURLWithPath: cwd).lastPathComponent)
        let rawTask = jsonStr(json, "task")
        if !rawTask.isEmpty {
            self.task = rawTask
        } else if let nowObj = json["now"] as? [String: Any] {
            self.task = jsonStr(nowObj, "title")
        } else {
            self.task = ""
        }
        self.summary = jsonStr(json, "summary")
        self.question = jsonStr(json, "question")
        self.doing = doingText(json["doing"])
        self.created = jsonDouble(json, "created")
        self.updated = jsonDouble(json, "updated")
        self.tokens = jsonInt64(json, "tokens")
        self.contextCap = jsonStr(json, "context_cap")
        self.context = jsonContextPercent(json)
        self.quiet = (json["quiet"] as? Bool) ?? false
        self.archived = (json["archived"] as? Bool) ?? false
    }

    public func preservingContext(from previous: WorkerInfo?) -> WorkerInfo {
        guard context == nil, let prevContext = previous?.context else { return self }
        return WorkerInfo(
            id: id, name: name, state: state, model: model, effort: effort, mode: mode, harness: harness,
            cwd: cwd, project: project, task: task, summary: summary, question: question,
            doing: doing, created: created, updated: updated, tokens: tokens,
            contextCap: contextCap, context: prevContext, quiet: quiet, archived: archived
        )
    }

    private init(
        id: String, name: String, state: String, model: String, effort: String, mode: String, harness: String,
        cwd: String, project: String, task: String, summary: String, question: String,
        doing: String, created: Double, updated: Double, tokens: Int64,
        contextCap: String, context: Int?, quiet: Bool, archived: Bool
    ) {
        self.id = id; self.name = name; self.state = state; self.model = model
        self.effort = effort; self.mode = mode; self.harness = harness; self.cwd = cwd
        self.project = project; self.task = task; self.summary = summary; self.question = question
        self.doing = doing; self.created = created; self.updated = updated; self.tokens = tokens
        self.contextCap = contextCap; self.context = context; self.quiet = quiet; self.archived = archived
    }
}

/// Summary of a user terminal session from SSE `sessions` or `api/sessions/{pid}`.
public struct SessionInfo: Identifiable, Equatable, Hashable, Sendable {
    public let pid: Int64
    public let name: String
    public let status: String
    public let cwd: String
    public let project: String
    public let updated: Double
    public let tokens: Int64
    public let contextCap: String
    public let context: Int?
    public let waitingFor: String
    public let waitingText: String
    public let question: Bool
    public let ask: String
    public let doing: String
    public let model: String
    public let line: String
    public let kind: String
    public let reach: String?
    public let via: String?
    public let stoppable: Bool
    public var archived: Bool

    public func withArchived(_ archived: Bool) -> SessionInfo {
        var copy = self
        copy.archived = archived
        return copy
    }

    public var id: String { "\(pid)" }

    public var uiState: String {
        if question || status == "waiting" || !waitingFor.isEmpty { return "ask" }
        if status == "busy" || status == "running" { return "work" }
        return "idle"
    }

    public var contextPercent: Int? {
        if let context { return context }
        let cap = parseContextCap(contextCap)
        guard cap > 0, tokens > 0 else { return nil }
        return min(100, max(1, Int((Double(tokens) / Double(cap) * 100.0).rounded())))
    }

    public init?(json: [String: Any]) {
        let pid = jsonInt64(json, "pid")
        guard pid > 0 else { return nil }
        self.pid = pid
        let rawName = jsonStr(json, "name")
        self.name = rawName.isEmpty ? "session-\(pid)" : rawName
        self.status = jsonStr(json, "status")
        let cwd = jsonStr(json, "cwd")
        self.cwd = cwd
        let proj = jsonStr(json, "project")
        self.project = !proj.isEmpty ? proj : (cwd.isEmpty ? "" : URL(fileURLWithPath: cwd).lastPathComponent)
        let rawUpd = jsonDouble(json, "updated")
        let upd = rawUpd > 0 ? rawUpd : (jsonDouble(json, "active") > 0 ? jsonDouble(json, "active") : jsonDouble(json, "since"))
        self.updated = upd > 1e12 ? upd / 1000.0 : upd
        self.tokens = jsonInt64(json, "tokens")
        self.contextCap = jsonStr(json, "context_cap")
        self.context = jsonContextPercent(json)
        let wait = jsonStr(json, "waitingFor")
        self.waitingFor = wait.isEmpty ? jsonStr(json, "waiting_for") : wait
        self.waitingText = jsonStr(json, "waiting_text")
        self.question = (json["question"] as? Bool) ?? !self.waitingFor.isEmpty
        self.ask = jsonStr(json, "ask")
        self.doing = doingText(json["doing"])
        self.model = jsonStr(json, "model")
        self.line = jsonStr(json, "line")
        self.kind = jsonStr(json, "kind")
        let r = jsonStr(json, "reach")
        self.reach = r.isEmpty ? nil : r
        let v = jsonStr(json, "via")
        self.via = v.isEmpty ? nil : v
        self.stoppable = (json["stoppable"] as? Bool) ?? false
        self.archived = (json["archived"] as? Bool) ?? false
    }
}

/// Summary of a side thread from `api/threads` or SSE `threads`.
public struct ThreadInfo: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let state: String
    public let busy: Bool
    public let unreadCount: Int
    public let unread: Bool
    public let sent: Int
    public let shikigami: String
    public let archived: Bool
    public let model: String
    public let harness: String
    public let created: Double
    public let updated: Double
    public let tokens: Int64
    public let contextCap: String
    public let context: Int?
    public let last: String
    public let doing: String

    public var contextPercent: Int? {
        if let context { return context }
        let cap = parseContextCap(contextCap)
        guard cap > 0, tokens > 0 else { return nil }
        return min(100, max(1, Int((Double(tokens) / Double(cap) * 100.0).rounded())))
    }

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String, !id.isEmpty else { return nil }
        self.id = id
        self.name = jsonStr(json, "name").isEmpty ? id : jsonStr(json, "name")
        let st = jsonStr(json, "state")
        self.state = st
        if let b = json["busy"] as? Bool {
            self.busy = b
        } else {
            self.busy = st == "running" || st == "starting"
        }
        let count: Int
        if let n = json["unread"] as? Int {
            count = max(0, n)
        } else if let b = json["unread"] as? Bool {
            count = b ? 1 : 0
        } else if let n = json["unread"] as? NSNumber {
            count = max(0, n.intValue)
        } else {
            count = 0
        }
        self.unreadCount = count
        self.unread = count > 0
        self.sent = Int(jsonInt64(json, "sent"))
        self.shikigami = jsonStr(json, "shikigami")
        self.archived = (json["archived"] as? Bool) ?? false
        self.model = jsonStr(json, "model")
        self.harness = jsonStr(json, "harness")
        self.created = jsonDouble(json, "created")
        self.updated = jsonDouble(json, "updated")
        self.tokens = jsonInt64(json, "tokens")
        self.contextCap = jsonStr(json, "context_cap")
        self.context = jsonContextPercent(json)
        self.last = jsonStr(json, "last")
        self.doing = doingText(json["doing"])
    }
}

/// One step of a worker's plan for a task.
public struct TaskStep: Equatable, Hashable, Sendable {
    public let title: String
    public let state: String

    public init(title: String, state: String) {
        self.title = title
        self.state = state
    }
}

/// One task on the task board (`api/tasks`).
public struct TaskItem: Identifiable, Equatable, Sendable {
    public let id: String
    public let title: String
    public let note: String
    public let project: String
    public let owner: String
    public let state: String
    public let worker: String?
    public let pos: Int
    public let steps: [TaskStep]
    public let doneAt: Double
    public let stale: Int

    public var isDone: Bool { state == "done" }
    public var isYou: Bool { owner == "you" }
    public var isMine: Bool { isYou && state == "open" }
    public var stepsDone: Int { steps.filter { $0.state == "completed" }.count }
    public var currentStep: String? { steps.first { $0.state == "in_progress" }?.title }

    public init?(json: [String: Any], heldProjects: Set<String> = [], now: Double = Date().timeIntervalSince1970) {
        guard let id = json["id"] as? String, !id.isEmpty else { return nil }
        self.id = id
        self.title = jsonStr(json, "title")
        self.note = jsonStr(json, "note")
        let proj = jsonStr(json, "project")
        self.project = proj
        self.owner = jsonStr(json, "owner")
        let st = jsonStr(json, "state")
        self.state = st
        let w = jsonStr(json, "worker")
        self.worker = w.isEmpty ? nil : w
        self.pos = Int(jsonInt64(json, "pos"))
        let rawSteps = (json["steps"] as? [[String: Any]]) ?? []
        self.steps = rawSteps.map { TaskStep(title: jsonStr($0, "title"), state: jsonStr($0, "state")) }
        self.doneAt = jsonDouble(json, "done_at")
        let since = max(jsonDouble(json, "since"), jsonDouble(json, "updated"))
        let idle = since > 0 ? (now - since) : 0
        let parked = st != "done" && (st == "paused" || heldProjects.contains(proj))
        self.stale = (parked && idle >= 3 * 86400.0) ? Int(idle / 86400.0) : 0
    }
}

/// A project group on the All tasks view.
public struct TaskProject: Identifiable, Equatable, Sendable {
    public let name: String
    public let paused: Bool
    public let live: [TaskItem]
    public let done: [TaskItem]
    public var id: String { name }

    public var summaryParts: [(text: String, tone: String)] {
        var asks = 0, rev = 0, mine = 0, run = 0, open = 0, maxStale = 0
        for item in live {
            if item.state == "asks" { asks += 1 }
            else if item.state == "review" { rev += 1 }
            else if item.state == "running" { run += 1 }
            else if item.state == "open" && !item.isYou { open += 1 }
            if item.isMine { mine += 1 }
            if item.stale > maxStale { maxStale = item.stale }
        }
        var out: [(String, String)] = []
        if asks > 0 { out.append((asks == 1 ? "1 question" : "\(asks) questions", "warn")) }
        if rev > 0 { out.append(("\(rev) review", "warn")) }
        if mine > 0 { out.append(("\(mine) for you", "warn")) }
        if run > 0 { out.append(("\(run) running", "run")) }
        if open > 0 { out.append(("\(open) open", "")) }
        if maxStale > 0 { out.append(("untouched \(maxStale) days", "warn")) }
        return out
    }
}

/// The Now slice of the task board.
public struct TaskNow: Equatable, Sendable {
    public let asks: [TaskItem]
    public let review: [TaskItem]
    public let mine: [TaskItem]
    public let running: [TaskItem]
    public let next: [TaskItem]

    public var needsCount: Int { asks.count + review.count + mine.count }
}

/// Full parsed task board from `api/tasks` or SSE `tasks`.
public struct TaskBoard: Equatable, Sendable {
    public let tasks: [TaskItem]
    public let projects: [TaskProject]
    public let folded: [String]
    public let archived: Int

    public var done: [TaskItem] { tasks.filter(\.isDone) }
    public var active: [TaskItem] {
        projects.filter { !$0.paused }.flatMap { $0.live.filter { $0.state != "paused" } }
    }
    public var nextIds: Set<String> { Set(TaskBoard.nextOf(active).map(\.id)) }

    public func now() -> TaskNow {
        let ts = active.sorted { $0.pos < $1.pos }
        var asks: [TaskItem] = []
        var review: [TaskItem] = []
        var mine: [TaskItem] = []
        var running: [TaskItem] = []
        var next: [TaskItem] = []
        var seenOwners = Set<String>()
        for t in ts {
            if t.state == "asks" { asks.append(t) }
            if t.state == "review" { review.append(t) }
            if t.isMine { mine.append(t) }
            if t.state == "running" { running.append(t) }
            if t.state == "open" && !t.isYou && seenOwners.insert(t.owner).inserted {
                next.append(t)
            }
        }
        return TaskNow(asks: asks, review: review, mine: mine, running: running, next: next)
    }

    public static func nextOf(_ ts: [TaskItem]) -> [TaskItem] {
        var seen = Set<String>()
        var out: [TaskItem] = []
        for t in ts.sorted(by: { $0.pos < $1.pos }) where t.state == "open" && !t.isYou {
            if seen.insert(t.owner).inserted {
                out.append(t)
            }
        }
        return out
    }

    public init(json: [String: Any], now: Double = Date().timeIntervalSince1970) {
        let rawProjects = (json["projects"] as? [[String: Any]]) ?? []
        var held = Set<String>()
        var projMeta: [(String, Bool)] = []
        for p in rawProjects {
            let name = jsonStr(p, "name")
            guard !name.isEmpty else { continue }
            let paused = (p["paused"] as? Bool) ?? false
            if paused { held.insert(name) }
            projMeta.append((name, paused))
        }
        let rawTasks = (json["tasks"] as? [[String: Any]]) ?? []
        let parsed = rawTasks.compactMap { TaskItem(json: $0, heldProjects: held, now: now) }
        self.tasks = parsed

        var seenNames = Set(projMeta.map(\.0))
        for t in parsed where !t.project.isEmpty && !seenNames.contains(t.project) {
            seenNames.insert(t.project)
            projMeta.append((t.project, false))
        }

        let order = ["review": 0, "asks": 1, "running": 1, "open": 2]
        func rank(_ ts: [TaskItem]) -> Int {
            if ts.isEmpty { return 4 }
            if ts.contains(where: { $0.state == "asks" }) { return 0 }
            if ts.contains(where: { $0.state == "review" }) { return 1 }
            if ts.contains(where: { $0.state == "running" }) { return 2 }
            return 3
        }
        let built: [(Int, TaskProject)] = projMeta.enumerated().compactMap { idx, entry in
            let (name, paused) = entry
            let ts = parsed.filter { $0.project == name }
            if ts.isEmpty { return nil }
            let live = ts.filter { !$0.isDone }.sorted {
                let l = order[$0.state] ?? 3
                let r = order[$1.state] ?? 3
                return l != r ? l < r : $0.pos < $1.pos
            }
            let done = ts.filter(\.isDone).sorted { $0.doneAt > $1.doneAt }
            return (idx, TaskProject(name: name, paused: paused, live: live, done: done))
        }
        let sorted = built.sorted {
            let l = rank($0.1.live)
            let r = rank($1.1.live)
            return l != r ? l < r : $0.0 < $1.0
        }.map(\.1)

        self.projects = sorted.filter { !$0.live.isEmpty }
        self.folded = sorted.filter { $0.live.isEmpty }.map(\.name)
        self.archived = Int(jsonInt64(json, "archived"))
    }
}

/// One search match from `api/search` matching `crates/core/src/search.rs`.
public struct SearchHit: Identifiable, Equatable, Sendable {
    public let id: String
    /// Where the hit came from: "chat", "thread", or "worker".
    public let place: String
    public let log: String
    public let name: String
    public let eventId: Int64
    public let t: Double
    public let type: String
    public let lane: String
    public let who: String
    /// Alternating non-match and match segments; odd indices are highlighted.
    public let parts: [String]

    public var isUser: Bool {
        type == "user" || (type == "voice" && who == "user")
    }

    public var tag: String {
        switch place {
        case "thread": return "Side thread"
        case "worker": return "Shikigami"
        default: return lane == "t" ? "Trajectory" : ""
        }
    }

    public var text: String { parts.joined() }

    public init?(json: [String: Any]) {
        let rawParts: [String]
        if let arr = json["parts"] as? [String], !arr.isEmpty {
            rawParts = arr
        } else {
            let fallback = jsonStr(json, "text")
            if fallback.isEmpty { return nil }
            rawParts = [fallback]
        }
        let place = jsonStr(json, "in").isEmpty ? jsonStr(json, "kind") : jsonStr(json, "in")
        let log = jsonStr(json, "log").isEmpty ? jsonStr(json, "ref") : jsonStr(json, "log")
        let eventId = jsonInt64(json, "id")
        let t = jsonDouble(json, "t")
        let resolvedPlace = place.isEmpty ? "chat" : place
        self.id = "\(resolvedPlace):\(log):\(eventId):\(t)"
        self.place = resolvedPlace
        self.log = log
        let rawName = jsonStr(json, "name")
        self.name = rawName.isEmpty ? jsonStr(json, "where") : rawName
        self.eventId = eventId
        self.t = t
        self.type = jsonStr(json, "type")
        let rawLane = jsonStr(json, "lane")
        self.lane = rawLane.isEmpty ? "c" : rawLane
        self.who = jsonStr(json, "who")
        self.parts = rawParts
    }
}

/// One watch rule from `api/watches` matching `crates/core/src/watches.rs`.
public struct WatchRule: Identifiable, Equatable, Sendable {
    public let id: String
    public let group: String
    public let title: String
    public let sub: String
    public let at: Double
    public let every: String
    public let running: Bool

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String, !id.isEmpty else { return nil }
        self.id = id
        let g = jsonStr(json, "group")
        self.group = g.isEmpty ? (jsonStr(json, "trigger").isEmpty ? "ping" : jsonStr(json, "trigger")) : g
        self.title = jsonStr(json, "title")
        let sub = jsonStr(json, "sub")
        self.sub = sub.isEmpty ? jsonStr(json, "target") : sub
        self.at = jsonDouble(json, "at")
        self.every = jsonStr(json, "every")
        self.running = (json["running"] as? Bool) ?? false
    }
}

/// One stored secret's metadata from `api/secrets` (never its value).
public struct SecretEntry: Identifiable, Equatable, Sendable {
    public let name: String
    public let label: String
    public let when: Double
    public let by: String

    public var id: String { name }

    public init?(json: [String: Any]) {
        guard let name = json["name"] as? String, !name.isEmpty else { return nil }
        self.name = name
        let lbl = jsonStr(json, "label")
        self.label = lbl.isEmpty ? name : lbl
        let t = jsonDouble(json, "t")
        self.when = t > 0 ? t : jsonDouble(json, "when")
        let by = jsonStr(json, "by")
        self.by = by.isEmpty ? jsonStr(json, "from") : by
    }
}

/// One image or file in `api/gallery`.
public struct GalleryItem: Identifiable, Equatable, Sendable {
    public let id: String
    public let type: String
    public let file: String
    public let name: String
    public let bytes: Int64
    public let kind: String
    public let from: String
    public let t: Double

    public var isImage: Bool { type == "image" }

    public var fileRef: FileRef {
        FileRef(id: file, name: name.isEmpty ? file : name, size: bytes, kind: kind)
    }

    public init?(json: [String: Any]) {
        let file = jsonStr(json, "file")
        guard !file.isEmpty else { return nil }
        let type = jsonStr(json, "type").isEmpty ? jsonStr(json, "kind") : jsonStr(json, "type")
        let t = jsonDouble(json, "t")
        self.id = "\(type):\(file):\(t)"
        self.type = type
        self.file = file
        self.name = jsonStr(json, "name")
        let b = jsonInt64(json, "bytes")
        self.bytes = b > 0 ? b : jsonInt64(json, "size")
        self.kind = jsonStr(json, "kind")
        self.from = jsonStr(json, "from")
        self.t = t
    }
}

/// One tool call from `api/audit`.
public struct AuditEntry: Identifiable, Equatable, Sendable {
    public let id: String
    public let t: Double
    public let who: String
    public let tool: String
    public let input: String
    public let failed: Bool
    public let shortTool: String
    public let what: String

    private static let whatKeys = [
        "command", "file_path", "path", "pattern", "url", "query",
        "description", "prompt", "to", "task", "worker", "session", "window",
    ]

    private static func computeShortTool(_ tool: String) -> String {
        guard tool.hasPrefix("mcp__") else { return tool }
        let afterPrefix = tool.index(tool.startIndex, offsetBy: 5)
        if let sep = tool[afterPrefix...].range(of: "__"), sep.lowerBound > afterPrefix {
            return String(tool[sep.upperBound...])
        }
        return tool
    }

    private static func computeWhat(_ input: String) -> String {
        guard let data = input.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return input == "{}" ? "" : input
        }
        for k in whatKeys {
            if let v = obj[k] as? String {
                let line = v.trimmingCharacters(in: .whitespacesAndNewlines)
                    .split(separator: "\n", maxSplits: 1).first.map(String.init) ?? ""
                if !line.isEmpty { return line }
            }
        }
        return input == "{}" ? "" : input
    }

    public init?(json: [String: Any], index: Int) {
        let tool = jsonStr(json, "tool")
        let who = jsonStr(json, "who")
        if tool.isEmpty && who.isEmpty { return nil }
        let t = jsonDouble(json, "t")
        let input = jsonStr(json, "input")
        self.id = "\(index):\(t):\(tool)"
        self.t = t
        self.who = who
        self.tool = tool
        self.input = input
        self.failed = (json["failed"] as? Bool) ?? false
        self.shortTool = AuditEntry.computeShortTool(tool)
        self.what = AuditEntry.computeWhat(input)
    }
}

/// Tracks open "asks" cards across chat and trajectory lanes.
public final class AsksTracker {
    var open: [String: (ChatLog, Int)] = [:]
    public init() {}
}

/// Pure event-log reducer for one lane (chat `"c"` or trajectory `"t"`), matching `Chat.kt`.
public final class ChatLog {
    public private(set) var items: [ChatItem] = []
    public private(set) var said: [Int64: String] = [:]

    private let lane: String
    private let asks: AsksTracker
    private let calendar: Calendar

    private var foldIndex: Int?
    private var foldReports: [String] = []
    private var foldNotes: [String] = []
    private var lastUser: Int64 = 0
    private var between = false
    private var turn: Int64 = 0
    private var from: Int64 = 0
    private var dayKey: String?
    private var activityIndex: Int?
    private var tools: [String: Int] = [:]
    private var notes: [String: Int] = [:]
    private var approvals: [String: Int] = [:]
    private var outcomes: [String: ApprovalDone] = [:]
    private var doneAt: [String: Double] = [:]
    private var card: (String, Double)?
    private var msgAt: [Int64: Int] = [:]
    private var spoken: Set<Int64> = []
    private var seenIds: Set<Int64> = []
    private var seq = 0
    private var lastSaid: String?

    public static let repeatSeconds: Double = 900.0
    public static let afterCardSeconds: Double = 300.0
    private static let endedVerbs = [
        "done": "finished", "failed": "failed", "stopped": "was stopped", "interrupted": "was interrupted",
    ]
    private static let workerCards: Set<String> = ["summoned", "done", "failed", "asking"]

    public init(
        lane: String = "c",
        asks: AsksTracker = AsksTracker(),
        calendar: Calendar = .current
    ) {
        self.lane = lane
        self.asks = asks
        self.calendar = calendar
    }

    public var waitingApprovals: Int {
        approvals.keys.filter { outcomes[$0] == nil }.count
    }

    @discardableResult
    private func put(_ item: ChatItem) -> Int {
        items.append(item)
        lastSaid = nil
        card = nil
        return items.count - 1
    }

    private func addTrig(key: String, why: String) {
        if !why.isEmpty && why == lastSaid { return }
        put(.trig(key: key, text: why.isEmpty ? "on its own" : "after \(why)"))
    }

    private func addNote(text: String, level: String, t: Double, key: String) {
        if let idx = notes[text], case .note(let k, let txt, let lvl, let n, let prevT) = items[idx],
           t - prevT < ChatLog.repeatSeconds {
            items[idx] = .note(key: k, text: txt, level: lvl, count: n + 1, t: t > 0 ? t : prevT)
            return
        }
        notes[text] = put(.note(key: key, text: text, level: level, count: 1, t: t))
    }

    public func local(_ text: String, level: String = "error") {
        activityIndex = nil
        seq += 1
        put(.note(key: "local\(seq)", text: text, level: level, count: 1, t: Date().timeIntervalSince1970))
    }

    private func keyOf(_ ev: [String: Any]) -> String {
        if let n = ev["id"] as? NSNumber {
            return "e\(n.int64Value)"
        }
        if let s = ev["id"] as? String {
            return "s\(s)"
        }
        seq += 1
        return "x\(seq)"
    }

    private func daily(_ t: Double) {
        guard t > 0 else { return }
        let comps = calendar.dateComponents([.year, .month, .day], from: Date(timeIntervalSince1970: t))
        let k = "\(comps.year ?? 0)-\(comps.month ?? 0)-\(comps.day ?? 0)"
        if k != dayKey {
            dayKey = k
            put(.day(key: "d\(k)", t: t))
        }
    }

    func settleAsk(at index: Int, word: String) {
        guard index < items.count,
              case .worker(let k, let ev, let name, let w, let txt, let m, let cwd, let eff, _) = items[index] else {
            return
        }
        items[index] = .worker(key: k, event: ev, name: name, worker: w, text: txt, model: m, cwd: cwd, effort: eff, settled: word)
    }

    /// Trajectory events folded into a single summary line in the chat lane.
    public func fold(_ ev: [String: Any]) {
        let type = jsonStr(ev, "type")
        if type == "tool_result" || type == "approval_done" { return }
        if let (_, done) = card, done > 0, jsonDouble(ev, "t") - done <= ChatLog.afterCardSeconds { return }
        let label: String
        switch type {
        case "worker":
            let evName = jsonStr(ev, "event")
            label = "\(jsonStr(ev, "name")) \(ChatLog.endedVerbs[evName] ?? evName)"
        case "system":
            let txt = noteText(ev)
            label = txt.hasSuffix(".") ? String(txt.dropLast()) : txt
        case "rate_limit":
            label = limitText(ev)
        case "assistant":
            label = jsonInt64(ev, "re") > 0 ? "a reply to you" : ""
        default:
            label = ""
        }
        if label.isEmpty && foldIndex == nil { return }
        daily(jsonDouble(ev, "t"))
        let key = keyOf(ev)
        if foldIndex == nil {
            foldReports.removeAll()
            foldNotes.removeAll()
            foldIndex = put(.fold(key: "f\(key)", text: "", goto: key))
            activityIndex = nil
            between = true
        }
        guard let idx = foldIndex, idx < items.count,
              case .fold(let fKey, _, let goto) = items[idx] else { return }
        if !label.isEmpty {
            if type == "worker" {
                if !foldReports.contains(label) { foldReports.append(label) }
            } else {
                if !foldNotes.contains(label) { foldNotes.append(label) }
            }
        }
        let all = foldReports + foldNotes
        let shown = Array(all.prefix(max(1, min(3, foldReports.count))))
        let rest = all.count - shown.count
        let suffix = rest > 0 ? "\(shown.count > 1 ? "," : "") and \(rest) more" : ""
        items[idx] = .fold(key: fKey, text: shown.joined(separator: ", ") + suffix, goto: goto)
    }

    public func add(_ ev: [String: Any]) {
        let type = jsonStr(ev, "type")
        if type == "voice" {
            var copy = ev
            copy["type"] = jsonStr(ev, "who") == "user" ? "user" : "assistant"
            copy["voice"] = true
            add(copy)
            return
        }
        let eventId = jsonInt64(ev, "id")
        if eventId > 0 {
            if seenIds.contains(eventId) { return }
            seenIds.insert(eventId)
        }
        let t = jsonDouble(ev, "t")
        let key = keyOf(ev)

        if type == "approval_done" {
            let aid = jsonStr(ev, "aid")
            let done = ApprovalDone(
                outcome: jsonStr(ev, "outcome"),
                chosen: jsonStr(ev, "chosen"),
                note: jsonStr(ev, "note"),
                by: jsonStr(ev, "by")
            )
            outcomes[aid] = done
            let at = t > 0 ? t : Date().timeIntervalSince1970
            doneAt[aid] = at
            if card?.0 == aid { card = (aid, at) }
            if let idx = approvals[aid],
               case .approval(let k, let a, let who, let act, let tgt, let det, let exp, _, let opts, let sub, let suba, _, let sec) = items[idx] {
                items[idx] = .approval(
                    key: k, aid: a, who: who, action: act, target: tgt, detail: det, expires: exp,
                    outcome: done.outcome, options: opts, sub: sub, subagent: suba, done: done, secret: sec
                )
            }
            return
        }

        if type == "offer" {
            let re = jsonInt64(ev, "re")
            if let idx = msgAt[re],
               case .msg(let k, let role, let txt, let imgs, let mt, let files, let anc, let rep, let th, let tn, let snd, _, let v, let loc) = items[idx] {
                items[idx] = .msg(
                    key: k, role: role, text: txt, images: imgs, t: mt, files: files, anchor: anc,
                    reply: rep, thread: th, threadName: tn, sender: snd, offer: true, voiced: v, local: loc
                )
            }
            return
        }

        if type != "tool_result" { foldIndex = nil }
        daily(t)

        let turnId = jsonInt64(ev, "turn")
        if lane == "t" && turnId > 0 && turnId != turn && type != "tool_result" {
            turn = turnId
            activityIndex = nil
            addTrig(key: "g\(key)", why: jsonStr(ev, "why"))
        } else if lane == "t" && turnId == 0 {
            turn = 0
        }

        let fromId = jsonInt64(ev, "from")
        if lane == "c" && fromId > 0 && fromId != from && type != "tool_result" {
            from = fromId
            activityIndex = nil
            addTrig(key: "from\(key)", why: jsonStr(ev, "why"))
        } else if lane == "c" && fromId == 0 {
            from = 0
        }

        if type == "tool" && (jsonStr(ev, "name") == "mcp__seimei__summon" || jsonStr(ev, "name") == "AskUserQuestion" || jsonStr(ev, "name") == "mcp__seimei__ask") {
            return
        }

        if type == "tool" {
            let call = ToolCall(
                id: jsonStr(ev, "tool_id"),
                name: jsonStr(ev, "name"),
                summary: jsonStr(ev, "summary"),
                running: true,
                error: false,
                out: "",
                command: jsonStr(ev, "command")
            )
            let step = ActivityStep.tool(call)
            if let idx = activityIndex, case .activity(let k, let steps) = items[idx] {
                items[idx] = .activity(key: k, steps: steps + [step])
                tools[call.id] = idx
            } else {
                let idx = put(.activity(key: key, steps: [step]))
                activityIndex = idx
                tools[call.id] = idx
            }
            return
        }

        if type == "tool_result" {
            let tid = jsonStr(ev, "tool_id")
            guard let idx = tools[tid], case .activity(let k, let steps) = items[idx] else { return }
            let isErr = (ev["error"] as? Bool) ?? false
            let outText = jsonStr(ev, "text")
            let updated = steps.map { step -> ActivityStep in
                guard case .tool(var c) = step, c.id == tid, c.running else { return step }
                c.running = false
                c.error = isErr
                c.out = (!outText.isEmpty || !c.command.isEmpty) ? outText : "No output"
                return .tool(c)
            }
            items[idx] = .activity(key: k, steps: updated)
            return
        }

        if type == "update" || type == "reasoning" {
            let text = jsonStr(ev, "text").trimmingCharacters(in: .whitespacesAndNewlines)
            if text.isEmpty { return }
            let step = ActivityStep.thought(text)
            if let idx = activityIndex, case .activity(let k, let steps) = items[idx] {
                items[idx] = .activity(key: k, steps: steps + [step])
            } else {
                activityIndex = put(.activity(key: key, steps: [step]))
            }
            return
        }

        activityIndex = nil
        let id = eventId
        if type == "voice_end" || type == "voice_summary" { return }

        if type == "user" || type == "assistant" {
            let text = jsonStr(ev, "text")
            if id > 0 { said[id] = text }
            let re = jsonInt64(ev, "re")
            let anchor: Anchor?
            if type == "user" && !jsonStr(ev, "quote").isEmpty {
                let qLane = jsonStr(ev, "quote_lane")
                anchor = Anchor(
                    text: anchorText(jsonStr(ev, "quote")),
                    goto: "e\(jsonInt64(ev, "quote_id"))",
                    lane: qLane.isEmpty ? "t" : qLane
                )
            } else if type == "assistant" && re > 0
                        && ((ev["re_pin"] as? Bool ?? false) || re != lastUser || between)
                        && (said[re] != nil || !jsonStr(ev, "re_text").isEmpty) {
                anchor = Anchor(text: anchorText(said[re] ?? jsonStr(ev, "re_text")), goto: "e\(re)", lane: "c")
            } else {
                anchor = nil
            }
            if type == "user" {
                lastUser = id
                between = false
            } else if anchor != nil {
                between = false
            }
            let isVoice = (ev["voice"] as? Bool) ?? false
            if type == "user" && isVoice { spoken.insert(id) }
            let voiced = isVoice || (type == "assistant" && spoken.contains(re))
            let images = (ev["images"] as? [String]) ?? []
            let files = ((ev["files"] as? [[String: Any]]) ?? []).map { jsonFileRef($0) }
            let local = ((ev["attachments"] as? [[String: Any]]) ?? []).map { jsonLocalRef($0) }
            let sender = (ev["from"] as? String) ?? ""
            let at = put(.msg(
                key: key, role: type, text: text, images: images, t: t, files: files,
                anchor: anchor, reply: (lane == "t" && type == "assistant") ? id : 0,
                thread: jsonStr(ev, "thread"), threadName: jsonStr(ev, "thread_name"),
                sender: sender, offer: false, voiced: voiced, local: local
            ))
            if id > 0 { msgAt[id] = at }
            return
        }

        if jsonStr(ev, "lane") != "c" {
            between = true
        }

        switch type {
        case "system":
            addNote(text: noteText(ev), level: jsonStr(ev, "level"), t: t, key: key)
        case "worker":
            let event = jsonStr(ev, "event")
            let wid = jsonStr(ev, "worker")
            if event != "summoned", let (owner, idx) = asks.open.removeValue(forKey: wid) {
                let word: String
                if event == "settled" && jsonStr(ev, "by") == "user" {
                    word = "Done"
                } else if event == "replied" || event == "done" || event == "settled" {
                    word = "Answered"
                } else {
                    word = "Closed"
                }
                owner.settleAsk(at: idx, word: word)
            }
            if event == "replied" || event == "settled" {
                break
            } else if ChatLog.workerCards.contains(event) {
                if event == "asking" { asks.open[wid] = (self, items.count) }
                put(.worker(
                    key: key, event: event, name: jsonStr(ev, "name"), worker: wid,
                    text: jsonStr(ev, "text"), model: jsonStr(ev, "model"),
                    cwd: jsonStr(ev, "cwd"), effort: jsonStr(ev, "effort"), settled: nil
                ))
                lastSaid = "\(jsonStr(ev, "name")) \(ChatLog.endedVerbs[event] ?? event)"
            } else {
                let what = event == "stopped" ? "was stopped" : "was interrupted by a restart"
                put(.note(key: key, text: "\(jsonStr(ev, "name")) \(what)", level: "", count: 1, t: t))
            }
        case "image":
            put(.shown(
                key: key, file: jsonStr(ev, "file"), caption: jsonStr(ev, "caption"),
                w: (ev["w"] as? Int) ?? 0, h: (ev["h"] as? Int) ?? 0,
                from: jsonStr(ev, "from"), worker: jsonStr(ev, "worker")
            ))
        case "file":
            put(.sent(
                key: key, file: jsonFileRef(ev, idOverride: jsonStr(ev, "file")),
                caption: jsonStr(ev, "caption"), t: t,
                from: jsonStr(ev, "from"), worker: jsonStr(ev, "worker")
            ))
        case "artifact":
            let rawUrl = jsonStr(ev, "url")
            let rawAid = jsonStr(ev, "artifact")
            let aid = !rawAid.isEmpty ? rawAid : (rawUrl.split(separator: "/").last.map(String.init) ?? "")
            let url = rawUrl.isEmpty ? "/api/artifacts/\(aid)" : rawUrl
            let ref = ArtifactRef(
                id: aid,
                title: jsonStr(ev, "title"),
                kind: jsonStr(ev, "kind"),
                size: jsonInt64(ev, "size"),
                url: url
            )
            put(.artifact(
                key: key, artifact: ref, t: t,
                from: jsonStr(ev, "from"), worker: jsonStr(ev, "worker")
            ))
        case "approval":
            let aid = jsonStr(ev, "aid")
            let rawOpts = (ev["options"] as? [[String: Any]]) ?? []
            let opts = rawOpts.map { o in
                let w = jsonStr(o, "where")
                return ApprovalOption(
                    id: jsonStr(o, "id"), label: jsonStr(o, "label"), kind: jsonStr(o, "kind"),
                    rule: jsonStr(o, "rule"), whereText: w.isEmpty ? jsonStr(o, "sub") : w,
                    broad: (o["broad"] as? Bool) ?? false
                )
            }
            let sec: SecretRequest? = (ev["secret"] as? [String: Any]).map { s in
                SecretRequest(
                    name: jsonStr(s, "name"), label: jsonStr(s, "label"), reason: jsonStr(s, "reason"),
                    multiline: (s["multiline"] as? Bool) ?? false, replaces: (s["replaces"] as? Bool) ?? false
                )
            }
            let done = outcomes[aid]
            approvals[aid] = put(.approval(
                key: key, aid: aid, who: jsonStr(ev, "who"), action: jsonStr(ev, "action"),
                target: jsonStr(ev, "target"), detail: jsonStr(ev, "detail"),
                expires: jsonDouble(ev, "expires"), outcome: done?.outcome,
                options: opts, sub: jsonStr(ev, "sub"), subagent: (ev["subagent"] as? Bool) ?? false,
                done: done, secret: sec
            ))
            card = (aid, doneAt[aid] ?? 0.0)
        case "rate_limit":
            put(.note(
                key: key, text: limitText(ev),
                level: jsonStr(ev, "status") == "rejected" ? "error" : "warn",
                count: 1, t: t
            ))
        default:
            break
        }
    }
}

// MARK: - Helpers

public func jsonStr(_ obj: [String: Any], _ key: String) -> String {
    guard let s = obj[key] as? String, s != "null" else { return "" }
    return s
}

public func jsonInt64(_ obj: [String: Any], _ key: String) -> Int64 {
    (obj[key] as? NSNumber)?.int64Value ?? 0
}

public func jsonDouble(_ obj: [String: Any], _ key: String) -> Double {
    let d = (obj[key] as? NSNumber)?.doubleValue ?? 0.0
    return d.isNaN ? 0.0 : d
}

public func jsonFileRef(_ obj: [String: Any], idOverride: String? = nil) -> FileRef {
    FileRef(
        id: idOverride ?? jsonStr(obj, "id"),
        name: jsonStr(obj, "name"),
        size: jsonInt64(obj, "size"),
        kind: jsonStr(obj, "kind")
    )
}

public func jsonLocalRef(_ obj: [String: Any]) -> LocalRef {
    let size: Int64
    if let n = obj["size"] as? NSNumber {
        size = n.int64Value
    } else {
        size = -1
    }
    return LocalRef(
        path: jsonStr(obj, "path"),
        name: jsonStr(obj, "name"),
        size: size,
        kind: jsonStr(obj, "kind")
    )
}

/// Formats a 0...100 percentage rate with one decimal place (0% and 100% stay whole), matching web/usage.js and Android Usage.kt.
public func formatRatePercent(_ percent: Double) -> String {
    guard percent.isFinite, percent > 0 else { return "0%" }
    let tenths = Int((min(percent, 100.0) * 10.0).rounded())
    if tenths <= 0 { return "0%" }
    if tenths >= 1000 { return "100%" }
    return String(format: "%.1f%%", Double(tenths) / 10.0)
}

/// Readable activity text from a worker, session, or side thread's `doing` payload.
public func doingText(_ value: Any?) -> String {
    if let s = value as? String {
        return s
    }
    if let obj = value as? [String: Any] {
        let summary = jsonStr(obj, "summary")
        if !summary.isEmpty { return summary }
        let text = jsonStr(obj, "text")
        if !text.isEmpty { return text }
        let what = jsonStr(obj, "what")
        let tool = jsonStr(obj, "tool")
        if !tool.isEmpty {
            let formatted = liveToolDetail(name: tool, summary: what)
            if !formatted.isEmpty { return formatted }
        }
        if !what.isEmpty { return what }
        let name = jsonStr(obj, "name")
        if !name.isEmpty { return toolPhrase(name, count: 1) }
    }
    return ""
}

public func anchorText(_ text: String) -> String {
    let flat = text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    if flat.count > 60 {
        return String(flat.prefix(60)) + "\u{2026}"
    }
    return flat
}

public func noteText(_ ev: [String: Any]) -> String {
    var text = jsonStr(ev, "text")
    guard let pairs = ev["clock"] as? [[Any]] else { return text }
    for pair in pairs where pair.count >= 2 {
        if let ts = (pair[0] as? NSNumber)?.doubleValue, let raw = pair[1] as? String {
            text = text.replacingOccurrences(of: raw, with: shortClock(ts))
        }
    }
    return text
}

public func limitText(_ ev: [String: Any]) -> String {
    let win = jsonStr(ev, "window")
    let name = win == "five_hour" ? "5-hour" : (win == "seven_day" ? "Weekly" : win)
    let status = jsonStr(ev, "status")
    let used: String
    if let u = (ev["utilization"] as? NSNumber)?.doubleValue {
        used = "\(Int((u * 100).rounded()))% used, "
    } else {
        used = ""
    }
    let what: String
    switch status {
    case "rejected": what = "limit reached"
    case "allowed": what = "limit cleared"
    default: what = "\(used)ahead of pace"
    }
    let resets = jsonDouble(ev, "resets_at")
    let tail = (resets > 0 && status != "allowed") ? ", resets \(resetsAtLabel(resets))" : ""
    return "\(name) \(what)\(tail)"
}

private final class DateFormatterCache: @unchecked Sendable {
    static let shared = DateFormatterCache()
    private let lock = NSLock()
    private let clock: DateFormatter = {
        let f = DateFormatter()
        f.timeStyle = .short
        f.dateStyle = .none
        return f
    }()
    private let weekday: DateFormatter = {
        let f = DateFormatter()
        f.dateFormat = "EEE"
        return f
    }()
    private let monthDay: DateFormatter = {
        let f = DateFormatter()
        f.dateFormat = "d MMM"
        return f
    }()
    private let fullDay: DateFormatter = {
        let f = DateFormatter()
        f.dateFormat = "EEEE, d MMMM"
        return f
    }()

    func formatClock(_ d: Date) -> String {
        lock.lock()
        defer { lock.unlock() }
        return clock.string(from: d).replacingOccurrences(of: "\u{202F}", with: " ")
    }

    func formatWeekday(_ d: Date) -> String {
        lock.lock()
        defer { lock.unlock() }
        return weekday.string(from: d)
    }

    func formatMonthDay(_ d: Date) -> String {
        lock.lock()
        defer { lock.unlock() }
        return monthDay.string(from: d)
    }

    func formatFullDay(_ d: Date) -> String {
        lock.lock()
        defer { lock.unlock() }
        return fullDay.string(from: d)
    }
}

public func shortClock(_ t: Double) -> String {
    DateFormatterCache.shared.formatClock(Date(timeIntervalSince1970: t))
}

/// Reset time label: clock if today, else short weekday + clock ("Thu 4:00 PM").
public func resetsAtLabel(_ t: Double) -> String {
    guard t > 0, !t.isNaN else { return "" }
    let d = Date(timeIntervalSince1970: t)
    if Calendar.current.isDateInToday(d) { return shortClock(t) }
    return "\(DateFormatterCache.shared.formatWeekday(d)) \(shortClock(t))"
}

/// Timer due label: clock today, weekday + clock otherwise.
public func dueLabel(_ t: Double) -> String {
    resetsAtLabel(t)
}

/// "in 28m" for a future timestamp.
public func aheadLabel(_ t: Double, now: Double = Date().timeIntervalSince1970) -> String {
    let s = t - now
    if s <= 0 { return "due" }
    if s < 3600 { return "in \(max(1, Int((s / 60.0).rounded())))m" }
    if s < 86400 { return "in \(Int((s / 3600.0).rounded()))h" }
    return "in \(Int((s / 86400.0).rounded()))d"
}

/// Compact relative age ("now", "5m", "2h", "3d").
public func shortAge(_ t: Double, now: Double = Date().timeIntervalSince1970) -> String {
    guard t > 0, !t.isNaN else { return "" }
    let s = max(0, now - t)
    if s < 60 { return "now" }
    if s < 3600 { return "\(Int(s / 60.0))m" }
    if s < 86400 { return "\(Int(s / 3600.0))h" }
    return "\(Int(s / 86400.0))d"
}

/// Friendly timestamp: clock today, "Yesterday" or "d MMM" earlier.
public func whenText(_ t: Double) -> String {
    guard t > 0, !t.isNaN else { return "" }
    let d = Date(timeIntervalSince1970: t)
    if Calendar.current.isDateInToday(d) { return shortClock(t) }
    if Calendar.current.isDateInYesterday(d) { return "Yesterday" }
    return DateFormatterCache.shared.formatMonthDay(d)
}

/// Uploads expire on the server after 30 days.
public func expiredUpload(_ t: Double, now: Double = Date().timeIntervalSince1970) -> Bool {
    t > 0 && (now - t) > 30 * 86400.0
}

public func dayLabel(_ t: Double) -> String {
    let d = Date(timeIntervalSince1970: t)
    if Calendar.current.isDateInToday(d) { return "Today" }
    if Calendar.current.isDateInYesterday(d) { return "Yesterday" }
    return DateFormatterCache.shared.formatFullDay(d)
}

/// Active-tense phrase for a currently running tool call.
public func doingPhrase(_ tool: String) -> String {
    let normalized = normalizeToolName(tool)
    switch normalized {
    case "Bash": return "Running a command"
    case "Read": return "Reading a file"
    case "Edit", "Write", "MultiEdit", "NotebookEdit": return "Editing a file"
    case "Grep", "Glob": return "Searching files"
    case "WebSearch": return "Searching the web"
    case "WebFetch": return "Opening a page"
    case "Agent", "Task": return "Running a subagent"
    case "TodoWrite", "TaskCreate", "TaskUpdate", "TaskList", "TaskGet": return "Updating steps"
    case "mcp__seimei__show_artifact": return "Showing an artifact"
    case "mcp__seimei__browser_tabs": return "Checking browser tabs"
    case "mcp__seimei__browser_read": return "Reading a browser page"
    case "mcp__seimei__browser_open": return "Opening a page in the browser"
    case "mcp__seimei__browser_switch": return "Switching browser tabs"
    case "mcp__seimei__browser_close": return "Closing a browser tab"
    case "mcp__seimei__browser_download", "mcp__seimei__browser_downloads": return "Checking browser downloads"
    default:
        let short = normalized.hasPrefix("mcp__")
            ? (normalized.components(separatedBy: "__").last ?? normalized).replacingOccurrences(of: "_", with: " ")
            : normalized
        return "Using \(short)"
    }
}

private let pluginToolPrefixes = [
    "mcp__desktop__", "mcp__browser__", "mcp__computer__", "mcp__music__", "mcp__queue__",
    "mcp__watch__", "mcp__shikigami__",
]

private func normalizeToolName(_ tool: String) -> String {
    guard tool.hasPrefix("mcp__") else { return tool }
    for prefix in pluginToolPrefixes where tool.hasPrefix(prefix) {
        return "mcp__seimei__" + tool.dropFirst(prefix.count)
    }
    return tool
}

/// Human-readable summary of a group of tool calls ("ran 3 commands", "read a file").
public func toolPhrase(_ tool: String, count n: Int) -> String {
    let plural = { (one: String, many: String) in n == 1 ? one : "\(n) \(many)" }
    let normalized = normalizeToolName(tool)
    switch normalized {
    case "Bash": return "ran \(plural("a command", "commands"))"
    case "Read": return "read \(plural("a file", "files"))"
    case "Edit", "Write", "MultiEdit", "NotebookEdit": return "edited \(plural("a file", "files"))"
    case "Grep", "Glob": return n == 1 ? "searched the files" : "searched \(n) times"
    case "WebSearch": return "searched the web"
    case "WebFetch": return "opened \(plural("a page", "pages"))"
    case "Agent", "Task": return "started \(plural("a subagent", "subagents"))"
    case "TodoWrite", "TaskCreate", "TaskUpdate", "TaskList", "TaskGet": return "updated its steps"
    case "ToolSearch": return "loaded tools"
    case "AskUserQuestion", "mcp__seimei__ask": return n == 1 ? "asked you a question" : "asked you \(n) questions"
    case "mcp__seimei__workers": return "checked the shikigami"
    case "mcp__seimei__peek": return n == 1 ? "looked in on a shikigami" : "looked in on shikigami \(n) times"
    case "mcp__seimei__message": return n == 1 ? "messaged a shikigami" : "sent \(n) shikigami messages"
    case "mcp__seimei__stop": return "stopped a shikigami"
    case "mcp__seimei__archive": return n == 1 ? "archived a shikigami" : "archived \(n) shikigami"
    case "mcp__seimei__show_image": return n == 1 ? "showed you an image" : "showed you \(n) images"
    case "mcp__seimei__send_file": return n == 1 ? "sent you a file" : "sent you \(n) files"
    case "mcp__seimei__show_artifact": return n == 1 ? "showed you an artifact" : "showed you \(n) artifacts"
    case "mcp__seimei__browser_tabs": return "checked browser tabs"
    case "mcp__seimei__browser_read": return "read \(plural("a browser page", "browser pages"))"
    case "mcp__seimei__browser_open": return "opened \(plural("a page", "pages")) in the browser"
    case "mcp__seimei__browser_switch": return "switched browser tabs"
    case "mcp__seimei__browser_close": return "closed \(plural("a browser tab", "browser tabs"))"
    case "mcp__seimei__browser_download", "mcp__seimei__browser_downloads": return "checked browser downloads"
    default:
        let short = normalized.hasPrefix("mcp__")
            ? (normalized.components(separatedBy: "__").last ?? normalized).replacingOccurrences(of: "_", with: " ")
            : normalized
        return n == 1 ? "used \(short)" : "used \(short) \(n) times"
    }
}

/// Summarizes an activity group's steps by grouping tool names.
public func activitySummary(steps: [ActivityStep]) -> String {
    let calls = steps.compactMap { step -> ToolCall? in
        if case .tool(let c) = step { return c }
        return nil
    }
    if let running = calls.last(where: \.running) {
        let base = doingPhrase(running.name)
        return running.summary.isEmpty ? "\(base)\u{2026}" : "\(base): \(running.summary)"
    }
    if calls.isEmpty {
        return "Thinking"
    }
    var order: [String] = []
    var counts: [String: Int] = [:]
    for c in calls {
        let key: String
        switch normalizeToolName(c.name) {
        case "Edit", "Write", "MultiEdit", "NotebookEdit": key = "Edit"
        case "Grep", "Glob": key = "Grep"
        case "Agent", "Task": key = "Agent"
        case "TodoWrite", "TaskCreate", "TaskUpdate", "TaskList", "TaskGet": key = "TodoWrite"
        default: key = c.name
        }
        if counts[key] == nil { order.append(key) }
        counts[key, default: 0] += 1
    }
    let parts = order.prefix(3).map { toolPhrase($0, count: counts[$0] ?? 1) }
    var joined = parts.joined(separator: ", ")
    if order.count > 3 {
        joined += ", and more"
    }
    guard let first = joined.first else { return "Activity" }
    return first.uppercased() + joined.dropFirst()
}

/// Formats a duration in seconds as "4s", "1m 42s", or "1h 5m".
public func formatDuration(_ seconds: Double) -> String {
    guard seconds > 0, !seconds.isNaN else { return "" }
    let s = Int(seconds.rounded())
    if s < 1 { return "" }
    if s < 60 { return "\(s)s" }
    let m = s / 60
    let rem = s % 60
    if m < 60 { return rem > 0 ? "\(m)m \(rem)s" : "\(m)m" }
    let h = m / 60
    let rm = m % 60
    return rm > 0 ? "\(h)h \(rm)m" : "\(h)h"
}

/// Pure scroll-pinning state machine for bottom-anchored chat feeds.
public struct BottomPinState: Equatable, Sendable {
    public var pinned: Bool
    public var userInteracting: Bool
    public var hasGeometry: Bool
    public var lastDistance: Double
    public var settleUntil: Double

    public static let repinThreshold: Double = 16
    public static let unpinThreshold: Double = 40
    public static let externalUnpinThreshold: Double = 64
    public static let reattachThreshold: Double = 24

    /// True distance from the bottom scroll limit, accounting for top and bottom content insets.
    public static func distanceFromBottom(
        contentHeight: Double,
        contentInsetTop: Double,
        contentInsetBottom: Double,
        containerHeight: Double,
        contentOffsetY: Double
    ) -> Double {
        let maxOffsetY = max(-contentInsetTop, contentHeight + contentInsetBottom - containerHeight)
        return max(0, (maxOffsetY - contentOffsetY).rounded())
    }

    /// Visible content viewport height excluding top and bottom content insets.
    public static func visibleViewportHeight(
        containerHeight: Double,
        contentInsetTop: Double,
        contentInsetBottom: Double
    ) -> Double {
        max(0, (containerHeight - contentInsetTop - contentInsetBottom).rounded())
    }

    public init(pinned: Bool = true) {
        self.pinned = pinned
        self.userInteracting = false
        self.hasGeometry = false
        self.lastDistance = 0
        self.settleUntil = 0
    }

    public mutating func beginPin(now: Double, settleFor: Double = 0.9) {
        pinned = true
        if settleFor > 0 {
            settleUntil = max(settleUntil, now + settleFor)
        }
    }

    public mutating func unpin() {
        pinned = false
        settleUntil = 0
    }

    public mutating func setUserInteracting(_ active: Bool) {
        userInteracting = active
        if active {
            settleUntil = 0
        } else if hasGeometry {
            pinned = lastDistance <= Self.reattachThreshold
        }
    }

    /// Processes a scroll geometry update; returns true when the view should re-scroll to bottom.
    public mutating func updateGeometry(
        oldContentHeight: Double,
        newContentHeight: Double,
        oldViewportHeight: Double,
        newViewportHeight: Double,
        distanceFromBottom: Double,
        loadingOlder: Bool,
        now: Double
    ) -> Bool {
        let dist = max(0, distanceFromBottom)
        hasGeometry = true
        lastDistance = dist
        if userInteracting {
            if dist > Self.unpinThreshold {
                pinned = false
            } else if dist <= Self.reattachThreshold {
                pinned = true
            }
            return false
        }
        if loadingOlder {
            return false
        }
        let sizeChanged = abs(newContentHeight - oldContentHeight) > 1
            || abs(newViewportHeight - oldViewportHeight) > 1
        let settling = now < settleUntil
        if pinned {
            if dist > Self.repinThreshold && (sizeChanged || settling) {
                return true
            }
            if !sizeChanged && !settling && dist > Self.externalUnpinThreshold {
                pinned = false
            }
            return false
        }
        if !sizeChanged && dist <= 24 {
            pinned = true
        }
        return false
    }
}
