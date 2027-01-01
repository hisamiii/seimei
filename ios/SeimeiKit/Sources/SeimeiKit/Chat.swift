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
public struct LocalRef: Identifiable, Equatable, Hashable, Sendable {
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

    public var id: String { "\(path):\(name)" }
    public var isDenied: Bool { path.isEmpty }
    public var isMissing: Bool { !path.isEmpty && size < 0 }
    public var isImage: Bool { kind == "image" }
    public var displayName: String { name.isEmpty ? URL(fileURLWithPath: path).lastPathComponent : name }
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

/// One step inside a collapsed activity pill: tool, thought, worker, or handoff.
public enum ActivityStep: Equatable, Sendable {
    case tool(ToolCall)
    case thought(String)
    case worker(event: String, name: String, worker: String, text: String)
    case hop(from: String, to: String, text: String, isChannel: Bool)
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

// MARK: - Wire Decodable helpers

struct AnyKey: CodingKey {
    var stringValue: String
    var intValue: Int? { nil }
    init(_ s: String) { stringValue = s }
    init?(stringValue: String) { self.stringValue = stringValue }
    init?(intValue: Int) { nil }
}

private struct DoingWire: Decodable {
    let text: String
    init(from d: Decoder) throws {
        if let s = try? d.singleValueContainer().decode(String.self) { text = s; return }
        let c = try d.container(keyedBy: AnyKey.self)
        let summary = c.str("summary"), body = c.str("text"), what = c.str("what"), tool = c.str("tool"), name = c.str("name")
        if !summary.isEmpty { text = summary }
        else if !body.isEmpty { text = body }
        else if !tool.isEmpty, case let f = liveToolDetail(name: tool, summary: what), !f.isEmpty { text = f }
        else if !what.isEmpty { text = what }
        else if !name.isEmpty { text = toolPhrase(name, count: 1) }
        else { text = "" }
    }
}

extension KeyedDecodingContainer where Key == AnyKey {
    func str(_ k: String, or fallback: String = "") -> String {
        guard let s = try? decodeIfPresent(String.self, forKey: AnyKey(k)), !s.isEmpty, s != "null" else { return fallback }
        return s
    }
    func optStr(_ k: String) -> String? {
        let s = str(k)
        return s.isEmpty ? nil : s
    }
    func i64(_ k: String) -> Int64 {
        if let v = try? decodeIfPresent(Int64.self, forKey: AnyKey(k)) { return v }
        if let d = try? decodeIfPresent(Double.self, forKey: AnyKey(k)), d.isFinite { return Int64(d) }
        return 0
    }
    func optI64(_ k: String) -> Int64? {
        if let v = try? decodeIfPresent(Int64.self, forKey: AnyKey(k)) { return v }
        if let d = try? decodeIfPresent(Double.self, forKey: AnyKey(k)), d.isFinite { return Int64(d) }
        return nil
    }
    func dbl(_ k: String) -> Double {
        guard let v = try? decodeIfPresent(Double.self, forKey: AnyKey(k)), v.isFinite else { return 0 }
        return v
    }
    func optDbl(_ k: String) -> Double? {
        guard let v = try? decodeIfPresent(Double.self, forKey: AnyKey(k)), v.isFinite else { return nil }
        return v
    }
    func flag(_ k: String) -> Bool { (try? decodeIfPresent(Bool.self, forKey: AnyKey(k))) ?? false }
    func optFlag(_ k: String) -> Bool? { try? decodeIfPresent(Bool.self, forKey: AnyKey(k)) }
    func strs(_ k: String) -> [String] { (try? decodeIfPresent([String].self, forKey: AnyKey(k))) ?? [] }
    func opt<T: Decodable>(_ t: T.Type, _ k: String) -> T? { try? decodeIfPresent(t, forKey: AnyKey(k)) }
    func list<T: Decodable>(_ t: T.Type, _ k: String) -> [T] { (try? decodeIfPresent([T].self, forKey: AnyKey(k))) ?? [] }
    func ctxPct(_ k: String = "context") -> Int? {
        if let i = try? decodeIfPresent(Int.self, forKey: AnyKey(k)) { return min(100, max(0, i)) }
        if let d = try? decodeIfPresent(Double.self, forKey: AnyKey(k)), d.isFinite { return min(100, max(0, Int(d.rounded()))) }
        return nil
    }
    func doing(_ k: String = "doing") -> String { opt(DoingWire.self, k)?.text ?? "" }
}

func decodeDict<T: Decodable>(_ type: T.Type, from dict: [String: Any]) -> T? {
    guard JSONSerialization.isValidJSONObject(dict),
          let data = try? JSONSerialization.data(withJSONObject: dict) else { return nil }
    return try? JSONDecoder().decode(type, from: data)
}

func computeContextPercent(context: Int?, contextCap: String, tokens: Int64) -> Int? {
    if let context { return context }
    let cap = parseContextCap(contextCap)
    guard cap > 0, tokens > 0 else { return nil }
    return min(100, max(1, Int((Double(tokens) / Double(cap) * 100.0).rounded())))
}

/// Summary of a shikigami worker from `api/workers` or SSE `workers`.
public struct WorkerInfo: Identifiable, Equatable, Hashable, Sendable, Decodable {
    public let id, name, state, model, effort, mode, harness, cwd, project, task, summary, question, doing, contextCap: String
    public let workspaceId, workspaceName, card, role, parentId, threadId, cohort, blockedReason: String
    public let created, updated: Double
    public let tokens: Int64
    public var context: Int?
    public let quiet, archived: Bool
    public let channels, canMessage: [String]

    public var isActive: Bool { activeWorkerStates.contains(state) }
    public var contextPercent: Int? { computeContextPercent(context: context, contextCap: contextCap, tokens: tokens) }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        let id = c.str("id", or: c.str("worker"))
        guard !id.isEmpty else { throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "missing id")) }
        self.id = id
        name = c.str("name", or: id)
        state = c.str("state"); model = c.str("model"); effort = c.str("effort")
        mode = c.str("mode"); harness = canonicalHarnessId(c.str("harness")); cwd = c.str("cwd")
        project = c.str("project", or: cwd.isEmpty ? "" : URL(fileURLWithPath: cwd).lastPathComponent)
        workspaceId = c.str("workspace_id"); workspaceName = c.str("workspace_name")
        let rawTask = c.str("task")
        if !rawTask.isEmpty { task = rawTask }
        else if let nowC = try? c.nestedContainer(keyedBy: AnyKey.self, forKey: AnyKey("now")) { task = nowC.str("title") }
        else { task = "" }
        summary = c.str("summary"); question = c.str("question"); doing = c.doing()
        card = c.str("card"); role = c.str("role"); parentId = c.str("parent_id")
        threadId = c.str("thread_id"); cohort = c.str("cohort"); blockedReason = c.str("blocked_reason")
        created = c.dbl("created"); updated = c.dbl("updated"); tokens = c.i64("tokens")
        contextCap = c.str("context_cap"); context = c.ctxPct()
        quiet = c.flag("quiet"); archived = c.flag("archived")
        channels = c.strs("channels").filter { !$0.isEmpty }
        canMessage = c.strs("can_message").filter { !$0.isEmpty }
    }

    public init?(json: [String: Any]) {
        guard let v = decodeDict(Self.self, from: json) else { return nil }
        self = v
    }

    public func preservingContext(from previous: WorkerInfo?) -> WorkerInfo {
        guard context == nil, let prevContext = previous?.context else { return self }
        var copy = self; copy.context = prevContext; return copy
    }
}

/// Summary of a user terminal session from SSE `sessions` or `api/sessions/{pid}`.
public struct SessionInfo: Identifiable, Equatable, Hashable, Sendable, Decodable {
    public let pid, tokens: Int64
    public let name, status, cwd, project, contextCap, waitingFor, waitingText, ask, doing, model, line, kind: String
    public let updated: Double
    public let context: Int?
    public let question, stoppable: Bool
    public let reach, via: String?
    public var archived: Bool

    public func withArchived(_ archived: Bool) -> SessionInfo { var copy = self; copy.archived = archived; return copy }
    public var id: String { "\(pid)" }
    public var uiState: String {
        if question || status == "waiting" || !waitingFor.isEmpty { return "ask" }
        return (status == "busy" || status == "running") ? "work" : "idle"
    }
    public var contextPercent: Int? { computeContextPercent(context: context, contextCap: contextCap, tokens: tokens) }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        let pid = c.i64("pid")
        guard pid > 0 else { throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "missing pid")) }
        self.pid = pid
        name = c.str("name", or: "session-\(pid)"); status = c.str("status"); cwd = c.str("cwd")
        project = c.str("project", or: cwd.isEmpty ? "" : URL(fileURLWithPath: cwd).lastPathComponent)
        let raw = c.dbl("updated") > 0 ? c.dbl("updated") : (c.dbl("active") > 0 ? c.dbl("active") : c.dbl("since"))
        updated = raw > 1e12 ? raw / 1000.0 : raw
        tokens = c.i64("tokens"); contextCap = c.str("context_cap"); context = c.ctxPct()
        waitingFor = c.str("waitingFor", or: c.str("waiting_for")); waitingText = c.str("waiting_text")
        question = c.optFlag("question") ?? !waitingFor.isEmpty
        ask = c.str("ask"); doing = c.doing(); model = c.str("model"); line = c.str("line"); kind = c.str("kind")
        reach = c.optStr("reach"); via = c.optStr("via")
        stoppable = c.flag("stoppable"); archived = c.flag("archived")
    }

    public init?(json: [String: Any]) {
        guard let v = decodeDict(Self.self, from: json) else { return nil }
        self = v
    }
}

/// Summary of a side thread from `api/threads` or SSE `threads`.
public struct ThreadInfo: Identifiable, Equatable, Hashable, Sendable, Decodable {
    public let id, name, state, shikigami, model, harness, contextCap, last, doing: String
    public let busy, unread, archived: Bool
    public let unreadCount, sent: Int
    public let created, updated: Double
    public let tokens: Int64
    public let context: Int?

    public var contextPercent: Int? { computeContextPercent(context: context, contextCap: contextCap, tokens: tokens) }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        let id = c.str("id")
        guard !id.isEmpty else { throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "missing id")) }
        self.id = id; name = c.str("name", or: id)
        let st = c.str("state"); state = st
        busy = c.optFlag("busy") ?? (st == "running" || st == "starting")
        let cnt = c.optFlag("unread").map { $0 ? 1 : 0 } ?? max(0, Int(c.i64("unread")))
        unreadCount = cnt; unread = cnt > 0
        sent = Int(c.i64("sent")); shikigami = c.str("shikigami"); archived = c.flag("archived")
        model = c.str("model"); harness = canonicalHarnessId(c.str("harness"))
        created = c.dbl("created"); updated = c.dbl("updated"); tokens = c.i64("tokens")
        contextCap = c.str("context_cap"); context = c.ctxPct(); last = c.str("last"); doing = c.doing()
    }

    public init?(json: [String: Any]) {
        guard let v = decodeDict(Self.self, from: json) else { return nil }
        self = v
    }

    /// Decodes `thread` or legacy `workspace` rows from start, detail, and fork responses.
    public static func row(from response: [String: Any]) -> ThreadInfo? {
        if let row = response["thread"] as? [String: Any], let parsed = ThreadInfo(json: row) { return parsed }
        if let row = response["workspace"] as? [String: Any], let parsed = ThreadInfo(json: row) { return parsed }
        return ThreadInfo(json: response)
    }

    /// Decodes the v1.0 Projects list from `threads`, `workspaces`, or the SSE `list`.
    public static func list(from response: [String: Any]) -> [ThreadInfo] {
        let rows = (response["threads"] as? [[String: Any]])
            ?? (response["workspaces"] as? [[String: Any]])
            ?? (response["list"] as? [[String: Any]])
            ?? []
        return rows.compactMap(ThreadInfo.init)
    }
}

/// One step of a worker's plan for a task.
public struct TaskStep: Equatable, Hashable, Sendable, Decodable {
    public let title, state: String
    public init(title: String, state: String) { self.title = title; self.state = state }
    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        title = c.str("title"); state = c.str("state")
    }
}

/// One task on the task board (`api/tasks`).
public struct TaskItem: Identifiable, Equatable, Sendable {
    public let id, title, note, project, owner, state: String
    public let worker: String?
    public let pos, stale: Int
    public let steps: [TaskStep]
    public let doneAt: Double

    public var isDone: Bool { state == "done" }
    public var isYou: Bool { owner == "you" }
    public var isMine: Bool { isYou && state == "open" }
    public var stepsDone: Int { steps.filter { $0.state == "completed" }.count }
    public var currentStep: String? { steps.first { $0.state == "in_progress" }?.title }

    public init?(json: [String: Any], heldProjects: Set<String> = [], now: Double = Date().timeIntervalSince1970) {
        guard let id = json["id"] as? String, !id.isEmpty else { return nil }
        self.id = id; title = jsonStr(json, "title"); note = jsonStr(json, "note")
        let proj = jsonStr(json, "project"); project = proj; owner = jsonStr(json, "owner")
        let st = jsonStr(json, "state"); state = st
        let w = jsonStr(json, "worker"); worker = w.isEmpty ? nil : w
        pos = Int(jsonInt64(json, "pos"))
        steps = ((json["steps"] as? [[String: Any]]) ?? []).map { TaskStep(title: jsonStr($0, "title"), state: jsonStr($0, "state")) }
        doneAt = jsonDouble(json, "done_at")
        let since = max(jsonDouble(json, "since"), jsonDouble(json, "updated"))
        let idle = since > 0 ? (now - since) : 0
        let parked = st != "done" && (st == "paused" || heldProjects.contains(proj))
        stale = (parked && idle >= 3 * 86400.0) ? Int(idle / 86400.0) : 0
    }
}

/// A project group on the All tasks view.
public struct TaskProject: Identifiable, Equatable, Sendable {
    public let name: String
    public let paused: Bool
    public let live, done: [TaskItem]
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
    public let asks, review, mine, running, next: [TaskItem]
    public var needsCount: Int { asks.count + review.count + mine.count }
}

/// Full parsed task board from `api/tasks` or SSE `tasks`.
public struct TaskBoard: Equatable, Sendable {
    public let tasks: [TaskItem]
    public let projects: [TaskProject]
    public let folded: [String]
    public let archived: Int

    public var done: [TaskItem] { tasks.filter(\.isDone) }
    public var active: [TaskItem] { projects.filter { !$0.paused }.flatMap { $0.live.filter { $0.state != "paused" } } }
    public var nextIds: Set<String> { Set(TaskBoard.nextOf(active).map(\.id)) }

    public func now() -> TaskNow {
        let ts = active.sorted { $0.pos < $1.pos }
        return TaskNow(
            asks: ts.filter { $0.state == "asks" },
            review: ts.filter { $0.state == "review" },
            mine: ts.filter(\.isMine),
            running: ts.filter { $0.state == "running" },
            next: TaskBoard.nextOf(ts)
        )
    }

    public static func nextOf(_ ts: [TaskItem]) -> [TaskItem] {
        var seen = Set<String>()
        return ts.sorted { $0.pos < $1.pos }.filter { $0.state == "open" && !$0.isYou && seen.insert($0.owner).inserted }
    }

    public init(json: [String: Any], now: Double = Date().timeIntervalSince1970) {
        var held = Set<String>(), projMeta: [(String, Bool)] = []
        for p in (json["projects"] as? [[String: Any]]) ?? [] {
            let name = jsonStr(p, "name"); guard !name.isEmpty else { continue }
            let paused = (p["paused"] as? Bool) ?? false
            if paused { held.insert(name) }
            projMeta.append((name, paused))
        }
        let parsed = ((json["tasks"] as? [[String: Any]]) ?? []).compactMap { TaskItem(json: $0, heldProjects: held, now: now) }
        tasks = parsed
        var seenNames = Set(projMeta.map(\.0))
        for t in parsed where !t.project.isEmpty && seenNames.insert(t.project).inserted { projMeta.append((t.project, false)) }
        let order = ["review": 0, "asks": 1, "running": 1, "open": 2]
        func rank(_ ts: [TaskItem]) -> Int {
            ts.isEmpty ? 4 : ts.contains { $0.state == "asks" } ? 0 : ts.contains { $0.state == "review" } ? 1 : ts.contains { $0.state == "running" } ? 2 : 3
        }
        let built: [(Int, TaskProject)] = projMeta.enumerated().compactMap { idx, entry in
            let ts = parsed.filter { $0.project == entry.0 }
            guard !ts.isEmpty else { return nil }
            let live = ts.filter { !$0.isDone }.sorted {
                let (l, r) = (order[$0.state] ?? 3, order[$1.state] ?? 3)
                return l != r ? l < r : $0.pos < $1.pos
            }
            return (idx, TaskProject(name: entry.0, paused: entry.1, live: live, done: ts.filter(\.isDone).sorted { $0.doneAt > $1.doneAt }))
        }
        let sorted = built.sorted { let (l, r) = (rank($0.1.live), rank($1.1.live)); return l != r ? l < r : $0.0 < $1.0 }.map(\.1)
        projects = sorted.filter { !$0.live.isEmpty }
        folded = sorted.filter { $0.live.isEmpty }.map(\.name)
        archived = Int(jsonInt64(json, "archived"))
    }
}

/// One search match from `api/search` matching `crates/core/src/search.rs`.
public struct SearchHit: Identifiable, Equatable, Sendable, Decodable {
    public let id, place, log, name, type, lane, who: String
    public let eventId: Int64
    public let t: Double
    public let parts: [String]

    public var isUser: Bool { type == "user" || (type == "voice" && who == "user") }
    public var tag: String { place == "thread" ? "Project" : (place == "worker" ? "Agent" : (lane == "t" ? "Trajectory" : "")) }
    public var text: String { parts.joined() }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        let rawParts = c.strs("parts")
        if !rawParts.isEmpty { parts = rawParts }
        else { let fb = c.str("text"); guard !fb.isEmpty else { throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "empty")) }; parts = [fb] }
        place = c.str("in", or: c.str("kind", or: "chat"))
        log = c.str("log", or: c.str("ref"))
        eventId = c.i64("id"); t = c.dbl("t")
        id = "\(place):\(log):\(eventId):\(t)"
        name = c.str("name", or: c.str("where"))
        type = c.str("type"); lane = c.str("lane", or: "c"); who = c.str("who")
    }

    public init?(json: [String: Any]) { guard let v = decodeDict(Self.self, from: json) else { return nil }; self = v }
}

/// One watch rule from `api/watches` matching `crates/core/src/watches.rs`.
public struct WatchRule: Identifiable, Equatable, Sendable, Decodable {
    public let id, group, title, sub, every: String
    public let at: Double
    public let running: Bool

    public init(id: String, group: String, title: String, sub: String, at: Double, every: String, running: Bool) {
        self.id = id; self.group = group; self.title = title; self.sub = sub
        self.at = at; self.every = every; self.running = running
    }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        let id = c.str("id")
        guard !id.isEmpty else { throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "missing id")) }
        let group = c.str("group", or: c.str("trigger", or: "ping"))
        let title = c.str("title"), sub = c.str("sub", or: c.str("target"))
        self.init(id: id, group: group, title: title, sub: sub, at: c.dbl("at"), every: c.str("every"), running: c.flag("running"))
    }

    public init?(json: [String: Any]) { guard let v = decodeDict(Self.self, from: json) else { return nil }; self = v }

    public init(panelItem item: PanelItem, group: String) {
        let runningMeta = item.meta["running"].map { $0 == "1" || $0.lowercased() == "true" }
        self.init(
            id: item.id, group: item.meta["group"].flatMap { $0.isEmpty ? nil : $0 } ?? group,
            title: item.title, sub: item.subtitle ?? "",
            at: Double(item.meta["at"] ?? "") ?? 0, every: item.meta["every"] ?? "",
            running: runningMeta ?? (item.active ?? false)
        )
    }
}

/// One stored secret's metadata from `api/secrets` (never its value).
public struct SecretEntry: Identifiable, Equatable, Sendable, Decodable {
    public let name, label, by: String
    public let when: Double
    public var id: String { name }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        name = c.str("name"); guard !name.isEmpty else { throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "missing name")) }
        label = c.str("label", or: name)
        when = c.dbl("t") > 0 ? c.dbl("t") : c.dbl("when")
        by = c.str("by", or: c.str("from"))
    }

    public init?(json: [String: Any]) { guard let v = decodeDict(Self.self, from: json) else { return nil }; self = v }
}

/// One image or file in `api/gallery`.
public struct GalleryItem: Identifiable, Equatable, Sendable, Decodable {
    public let id, type, file, name, kind, from: String
    public let bytes: Int64
    public let t: Double
    public var isImage: Bool { type == "image" }
    public var fileRef: FileRef { FileRef(id: file, name: name.isEmpty ? file : name, size: bytes, kind: kind) }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        file = c.str("file"); guard !file.isEmpty else { throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "missing file")) }
        type = c.str("type", or: c.str("kind")); t = c.dbl("t")
        id = "\(type):\(file):\(t)"; name = c.str("name")
        bytes = c.i64("bytes") > 0 ? c.i64("bytes") : c.i64("size")
        kind = c.str("kind"); from = c.str("from")
    }

    public init?(json: [String: Any]) { guard let v = decodeDict(Self.self, from: json) else { return nil }; self = v }
}

/// One tool call from `api/audit`.
public struct AuditEntry: Identifiable, Equatable, Sendable {
    public let id, who, tool, input, shortTool, what: String
    public let t: Double
    public let failed: Bool

    private static let whatKeys = ["command", "file_path", "path", "pattern", "url", "query", "description", "prompt", "to", "task", "worker", "session", "window"]

    private static func computeShortTool(_ tool: String) -> String {
        guard tool.hasPrefix("mcp__") else { return tool }
        let after = tool.index(tool.startIndex, offsetBy: 5)
        return tool[after...].range(of: "__").flatMap { $0.lowerBound > after ? String(tool[$0.upperBound...]) : nil } ?? tool
    }

    private static func computeWhat(_ input: String) -> String {
        guard let data = input.data(using: .utf8), let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return input == "{}" ? "" : input
        }
        for k in whatKeys {
            if let v = obj[k] as? String,
               let line = v.trimmingCharacters(in: .whitespacesAndNewlines).split(separator: "\n", maxSplits: 1).first,
               !line.isEmpty { return String(line) }
        }
        return input == "{}" ? "" : input
    }

    public init?(json: [String: Any], index: Int) {
        tool = jsonStr(json, "tool"); who = jsonStr(json, "who")
        if tool.isEmpty && who.isEmpty { return nil }
        t = jsonDouble(json, "t"); input = jsonStr(json, "input")
        id = "\(index):\(t):\(tool)"; failed = (json["failed"] as? Bool) ?? false
        shortTool = Self.computeShortTool(tool); what = Self.computeWhat(input)
    }
}

/// Tracks open "asks" cards across chat and trajectory lanes.
public final class AsksTracker {
    var open: [String: (ChatLog, Int)] = [:]
    public init() {}
}

/// A recent user message anchor, so a late reply from an earlier turn renders before the next user message.
private struct UserMark {
    let id: Int64
    var startIdx: Int
    let prevUser: Int64
    var prevBetween: Bool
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
    private var users: [UserMark] = []
    private var maxAnsweredRe: Int64 = 0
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

    /// Index of the user message a late reply should hoist above, if any.
    private func hoistTargetIndex(re: Int64) -> Int? {
        guard lane == "c", re > 0 else { return nil }
        guard let idx = users.firstIndex(where: { $0.id > re }) else { return nil }
        let u = users[idx]
        return maxAnsweredRe < u.id && u.startIdx >= 0 && u.startIdx <= items.count ? idx : nil
    }

    /// Placement of the streaming live bubble: -1 for bottom, 0 for above pending, or k > 0 for hoisted.
    public func liveInsertIndex(re: Int64, hasPending: Bool) -> Int {
        guard lane == "c", re > 0 else { return -1 }
        if let idx = hoistTargetIndex(re: re) {
            return items.count - users[idx].startIdx
        }
        return hasPending && lastUser == re ? 0 : -1
    }

    @discardableResult
    private func insertAt(_ idx: Int, _ item: ChatItem) -> Int {
        items.insert(item, at: idx)
        if let f = foldIndex, f >= idx { foldIndex = f + 1 }
        if let a = activityIndex, a >= idx { activityIndex = a + 1 }
        for k in tools.keys { if let v = tools[k], v >= idx { tools[k] = v + 1 } }
        for k in notes.keys { if let v = notes[k], v >= idx { notes[k] = v + 1 } }
        for k in approvals.keys { if let v = approvals[k], v >= idx { approvals[k] = v + 1 } }
        for k in msgAt.keys { if let v = msgAt[k], v >= idx { msgAt[k] = v + 1 } }
        for k in asks.open.keys {
            if let (owner, i) = asks.open[k], owner === self, i >= idx {
                asks.open[k] = (owner, i + 1)
            }
        }
        for i in users.indices where users[i].startIdx >= idx {
            users[i].startIdx += 1
        }
        return idx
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
            seq += 1
            put(.day(key: "d\(k)-\(seq)", t: t))
        }
    }

    func settleAsk(at index: Int, word: String) {
        guard index < items.count,
              case .worker(let k, let ev, let name, let w, let txt, let m, let cwd, let eff, _) = items[index] else {
            return
        }
        items[index] = .worker(key: k, event: ev, name: name, worker: w, text: txt, model: m, cwd: cwd, effort: eff, settled: word)
    }

    /// Diagnostic system notices (cache invalidation, compaction) stay in the trajectory and out of chat.
    private func isQuietSystem(_ ev: [String: Any]) -> Bool {
        guard jsonStr(ev, "type") == "system" else { return false }
        if (ev["quiet"] as? Bool) ?? false { return true }
        let text = jsonStr(ev, "text")
        return text.hasPrefix("cache invalidated:")
            || text == "Older context was compacted"
            || text.hasPrefix("Compacting older context")
    }

    /// Trajectory events folded into a single summary line in the chat lane.
    public func fold(_ ev: [String: Any]) {
        let type = jsonStr(ev, "type")
        if type == "tool_result" || type == "approval_done" || isQuietSystem(ev) { return }
        if let (_, done) = card, done > 0, jsonDouble(ev, "t") - done <= ChatLog.afterCardSeconds { return }
        let label: String
        switch type {
        case "worker":
            let evName = jsonStr(ev, "event")
            label = "\(jsonStr(ev, "name")) \(ChatLog.endedVerbs[evName] ?? evName)"
        case "peer_message":
            let from = jsonStr(ev, "from_name").isEmpty ? jsonStr(ev, "from_worker") : jsonStr(ev, "from_name")
            let to = jsonStr(ev, "to_name").isEmpty ? jsonStr(ev, "to_worker") : jsonStr(ev, "to_name")
            label = "\(from) -> \(to)"
        case "channel_message":
            let from = jsonStr(ev, "from_name").isEmpty ? jsonStr(ev, "from_worker") : jsonStr(ev, "from_name")
            label = "\(from) -> #\(jsonStr(ev, "channel"))"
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

    private static func isRunEvent(_ ev: [String: Any]) -> Bool {
        switch jsonStr(ev, "type") {
        case "tool", "tool_result", "update", "reasoning", "peer_message", "channel_message":
            return true
        case "worker":
            let event = jsonStr(ev, "event")
            return event != "asking" && event != "cohort_settled"
        case "user":
            return !jsonStr(ev, "from_worker").isEmpty
        default:
            return false
        }
    }

    private func appendStep(_ step: ActivityStep, key: String) {
        if let idx = activityIndex, case .activity(let k, let steps) = items[idx] {
            items[idx] = .activity(key: k, steps: steps + [step])
        } else {
            activityIndex = put(.activity(key: key, steps: [step]))
        }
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
        if lane != "t" && isQuietSystem(ev) { return }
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
            activityIndex = nil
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
            activityIndex = nil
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

        let re = jsonInt64(ev, "re")
        let hoistIdx = type == "assistant" && !(ev["re_pin"] as? Bool ?? false) && re > 0
            ? hoistTargetIndex(re: re)
            : nil

        if type != "tool_result" && hoistIdx == nil { foldIndex = nil }
        if hoistIdx == nil { daily(t) }

        let turnId = jsonInt64(ev, "turn")
        if lane == "t" && turnId > 0 && turnId != turn && type != "tool_result" {
            turn = turnId
            activityIndex = nil
            addTrig(key: "g\(key)", why: jsonStr(ev, "why"))
        } else if lane == "t" && turnId == 0 {
            turn = 0
        }

        let fromId = jsonInt64(ev, "from")
        if lane == "c" && hoistIdx == nil && fromId > 0 && fromId != from && type != "tool_result" {
            from = fromId
            activityIndex = nil
            addTrig(key: "from\(key)", why: jsonStr(ev, "why"))
        } else if lane == "c" && hoistIdx == nil && fromId == 0 {
            from = 0
        }

        if type == "tool" && (jsonStr(ev, "name") == "mcp__seimei__summon" || jsonStr(ev, "name") == "AskUserQuestion" || jsonStr(ev, "name") == "mcp__seimei__ask") {
            return
        }

        let runType = ChatLog.isRunEvent(ev)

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
            appendStep(.tool(call), key: key)
            if let idx = activityIndex { tools[call.id] = idx }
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
            appendStep(.thought(text), key: key)
            return
        }

        if !runType { activityIndex = nil }
        let id = eventId
        if type == "voice_end" || type == "voice_summary" { return }

        // A message from a peer worker or channel joins the activity pill with its text folded inside.
        if type == "user" && !jsonStr(ev, "from_worker").isEmpty {
            let ch = jsonStr(ev, "channel")
            let isChan = !ch.isEmpty
            let from = jsonStr(ev, "from_name").isEmpty ? jsonStr(ev, "from_worker") : jsonStr(ev, "from_name")
            let body = stripPeerHeader(jsonStr(ev, "text"))
            appendStep(.hop(from: from, to: isChan ? "#\(ch)" : "peer", text: body, isChannel: isChan), key: key)
            return
        }

        if type == "user" || type == "assistant" {
            let text = jsonStr(ev, "text")
            if id > 0 { said[id] = text }
            let anchor: Anchor?
            if type == "user" && !jsonStr(ev, "quote").isEmpty {
                let qLane = jsonStr(ev, "quote_lane")
                anchor = Anchor(
                    text: anchorText(jsonStr(ev, "quote")),
                    goto: "e\(jsonInt64(ev, "quote_id"))",
                    lane: qLane.isEmpty ? "t" : qLane
                )
            } else if let hIdx = hoistIdx {
                let h = users[hIdx]
                if (re != h.prevUser || h.prevBetween) && (said[re] != nil || !jsonStr(ev, "re_text").isEmpty) {
                    anchor = Anchor(text: anchorText(said[re] ?? jsonStr(ev, "re_text")), goto: "e\(re)", lane: "c")
                } else {
                    anchor = nil
                }
            } else if type == "assistant" && re > 0
                        && ((ev["re_pin"] as? Bool ?? false) || re != lastUser || between)
                        && (said[re] != nil || !jsonStr(ev, "re_text").isEmpty) {
                anchor = Anchor(text: anchorText(said[re] ?? jsonStr(ev, "re_text")), goto: "e\(re)", lane: "c")
            } else {
                anchor = nil
            }
            let userStart = type == "user" ? items.count : -1
            if type == "user" {
                if lane == "c" && id > 0 {
                    users.append(UserMark(id: id, startIdx: userStart, prevUser: lastUser, prevBetween: between))
                    if users.count > 64 { users.removeFirst() }
                }
                lastUser = id
                between = false
            } else if let hIdx = hoistIdx {
                if re > maxAnsweredRe { maxAnsweredRe = re }
                users[hIdx].prevBetween = false
            } else {
                if re > maxAnsweredRe { maxAnsweredRe = re }
                if anchor != nil { between = false }
            }
            let isVoice = (ev["voice"] as? Bool) ?? false
            if type == "user" && isVoice { spoken.insert(id) }
            let voiced = isVoice || (type == "assistant" && spoken.contains(re))
            let images = (ev["images"] as? [String]) ?? []
            let files = ((ev["files"] as? [[String: Any]]) ?? []).map { jsonFileRef($0) }
            let local = ((ev["attachments"] as? [[String: Any]]) ?? []).map { jsonLocalRef($0) }
            let sender = (ev["from"] as? String) ?? ""
            let msg = ChatItem.msg(
                key: key, role: type, text: text, images: images, t: t, files: files,
                anchor: anchor, reply: (lane == "t" && type == "assistant") ? id : 0,
                thread: jsonStr(ev, "thread"), threadName: jsonStr(ev, "thread_name"),
                sender: sender, offer: false, voiced: voiced, local: local
            )
            let at = hoistIdx.map { insertAt(users[$0].startIdx, msg) } ?? put(msg)
            if id > 0 { msgAt[id] = at }
            return
        }

        if jsonStr(ev, "lane") != "c" {
            between = true
        }

        switch type {
        case "system":
            addNote(text: noteText(ev), level: jsonStr(ev, "level"), t: t, key: key)
        case "peer_message":
            appendStep(.hop(
                from: jsonStr(ev, "from_name").isEmpty ? jsonStr(ev, "from_worker") : jsonStr(ev, "from_name"),
                to: jsonStr(ev, "to_name").isEmpty ? jsonStr(ev, "to_worker") : jsonStr(ev, "to_name"),
                text: jsonStr(ev, "text"), isChannel: false
            ), key: key)
        case "channel_message":
            let ch = jsonStr(ev, "channel")
            appendStep(.hop(
                from: jsonStr(ev, "from_name").isEmpty ? jsonStr(ev, "from_worker") : jsonStr(ev, "from_name"),
                to: "#\(ch)", text: jsonStr(ev, "text"), isChannel: true
            ), key: key)
        case "worker":
            let event = jsonStr(ev, "event")
            let wid = jsonStr(ev, "worker")
            if event == "cohort_settled" {
                activityIndex = nil
                let cohort = jsonStr(ev, "cohort")
                let title = cohort.isEmpty ? "Cohort" : "Cohort \(cohort)"
                put(.worker(
                    key: key, event: event, name: title, worker: "", text: jsonStr(ev, "text"),
                    model: "", cwd: "", effort: "", settled: nil
                ))
                lastSaid = title
                break
            }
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
            } else if event == "asking" {
                activityIndex = nil
                asks.open[wid] = (self, items.count)
                put(.worker(
                    key: key, event: event, name: jsonStr(ev, "name"), worker: wid,
                    text: jsonStr(ev, "text"), model: jsonStr(ev, "model"),
                    cwd: jsonStr(ev, "cwd"), effort: jsonStr(ev, "effort"), settled: nil
                ))
                lastSaid = "\(jsonStr(ev, "name")) \(ChatLog.endedVerbs[event] ?? event)"
            } else if ChatLog.workerCards.contains(event) || event == "stopped" || event == "interrupted" {
                appendStep(.worker(
                    event: event, name: jsonStr(ev, "name"), worker: wid, text: jsonStr(ev, "text")
                ), key: key)
            } else {
                appendStep(.worker(
                    event: event, name: jsonStr(ev, "name"), worker: wid, text: jsonStr(ev, "text")
                ), key: key)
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

/// Strips a leading `[from peer X]` or `[from #channel]` header from a peer message body.
public func stripPeerHeader(_ text: String) -> String {
    guard text.hasPrefix("[from ") else { return text }
    guard let close = text.firstIndex(of: "]") else { return text }
    let after = text[text.index(after: close)...]
    return after.drop(while: { $0 == "\n" || $0 == " " }).description
}

/// Numeric event id encoded in an item key (`"e123"` -> `123`), or `0` for synthetic/string keys.
public func eventIdOf(_ item: ChatItem) -> Int64 {
    let key = item.id
    guard key.hasPrefix("e") else { return 0 }
    return Int64(key.dropFirst()) ?? 0
}

/// Count of persisted rows with numeric id strictly greater than `sinceId`.
public func missedSince(_ rows: [ChatItem], sinceId: Int64) -> Int {
    rows.filter { eventIdOf($0) > sinceId }.count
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
    private let clock: DateFormatter = { let f = DateFormatter(); f.timeStyle = .short; f.dateStyle = .none; return f }()
    private let weekday: DateFormatter = { let f = DateFormatter(); f.dateFormat = "EEE"; return f }()
    private let monthDay: DateFormatter = { let f = DateFormatter(); f.dateFormat = "d MMM"; return f }()
    private let fullDay: DateFormatter = { let f = DateFormatter(); f.dateFormat = "EEEE, d MMMM"; return f }()

    private func run(_ f: DateFormatter, _ d: Date) -> String { lock.lock(); defer { lock.unlock() }; return f.string(from: d) }
    func formatClock(_ d: Date) -> String { run(clock, d).replacingOccurrences(of: "\u{202F}", with: " ") }
    func formatWeekday(_ d: Date) -> String { run(weekday, d) }
    func formatMonthDay(_ d: Date) -> String { run(monthDay, d) }
    func formatFullDay(_ d: Date) -> String { run(fullDay, d) }
}

public func shortClock(_ t: Double) -> String { DateFormatterCache.shared.formatClock(Date(timeIntervalSince1970: t)) }

/// Reset time label: clock if today, else short weekday + clock ("Thu 4:00 PM").
public func resetsAtLabel(_ t: Double) -> String {
    guard t > 0, !t.isNaN else { return "" }
    let d = Date(timeIntervalSince1970: t)
    return Calendar.current.isDateInToday(d) ? shortClock(t) : "\(DateFormatterCache.shared.formatWeekday(d)) \(shortClock(t))"
}

/// Timer due label: clock today, weekday + clock otherwise.
public func dueLabel(_ t: Double) -> String { resetsAtLabel(t) }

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
    return s < 60 ? "now" : s < 3600 ? "\(Int(s / 60.0))m" : s < 86400 ? "\(Int(s / 3600.0))h" : "\(Int(s / 86400.0))d"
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
public func expiredUpload(_ t: Double, now: Double = Date().timeIntervalSince1970) -> Bool { t > 0 && (now - t) > 30 * 86400.0 }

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
    case "mcp__seimei__message_peer": return "Messaging a peer"
    case "mcp__seimei__broadcast_channel": return "Broadcasting to a channel"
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
    for prefix in pluginToolPrefixes where tool.hasPrefix(prefix) { return "mcp__seimei__" + tool.dropFirst(prefix.count) }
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
    case "mcp__seimei__message_peer": return n == 1 ? "messaged a peer" : "sent \(n) peer messages"
    case "mcp__seimei__broadcast_channel": return n == 1 ? "broadcast to a channel" : "sent \(n) channel broadcasts"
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
    let calls = steps.compactMap { if case .tool(let c) = $0 { return c }; return nil }
    if let running = calls.last(where: \.running) {
        let base = doingPhrase(running.name)
        return running.summary.isEmpty ? "\(base)\u{2026}" : "\(base): \(running.summary)"
    }
    var done = 0, failed = 0, started = 0, tools = 0, hops = 0, thoughts = 0
    for step in steps {
        switch step {
        case .tool: tools += 1
        case .thought: thoughts += 1
        case .hop: hops += 1
        case .worker(let event, _, _, _):
            switch event {
            case "done": done += 1
            case "failed": failed += 1
            case "summoned": started += 1
            default: break
            }
        }
    }
    func count(_ n: Int, _ one: String, _ many: String) -> String { "\(n) \(n == 1 ? one : many)" }
    var parts: [String] = []
    if done > 0 { parts.append(count(done, "agent", "agents") + " finished") }
    if failed > 0 { parts.append(count(failed, "agent", "agents") + " failed") }
    if done == 0 && failed == 0 && started > 0 { parts.append(count(started, "agent", "agents") + " started") }
    if tools > 0 { parts.append(count(tools, "tool", "tools")) }
    if hops > 0 { parts.append(count(hops, "handoff", "handoffs")) }
    if parts.isEmpty && thoughts > 0 { parts.append(count(thoughts, "thought", "thoughts")) }
    return parts.isEmpty ? "Activity" : parts.joined(separator: ", ")
}

/// Formats a duration in seconds as "4s", "1m 42s", or "1h 5m".
public func formatDuration(_ seconds: Double) -> String {
    guard seconds > 0, !seconds.isNaN else { return "" }
    let s = Int(seconds.rounded())
    if s < 1 { return "" }
    if s < 60 { return "\(s)s" }
    let (m, rem) = (s / 60, s % 60)
    if m < 60 { return rem > 0 ? "\(m)m \(rem)s" : "\(m)m" }
    let (h, rm) = (m / 60, m % 60)
    return rm > 0 ? "\(h)h \(rm)m" : "\(h)h"
}

/// Pure scroll-pinning state machine for bottom-anchored chat feeds.
public struct BottomPinState: Equatable, Sendable {
    public var pinned, userInteracting, hasGeometry: Bool
    public var lastDistance, settleUntil: Double

    public static let repinThreshold: Double = 16
    public static let unpinThreshold: Double = 40
    public static let externalUnpinThreshold: Double = 64
    public static let reattachThreshold: Double = 24

    public static func distanceFromBottom(
        contentHeight: Double, contentInsetTop: Double, contentInsetBottom: Double,
        containerHeight: Double, contentOffsetY: Double
    ) -> Double {
        let maxOffsetY = max(-contentInsetTop, contentHeight + contentInsetBottom - containerHeight)
        return max(0, (maxOffsetY - contentOffsetY).rounded())
    }

    public static func visibleViewportHeight(
        containerHeight: Double, contentInsetTop: Double, contentInsetBottom: Double
    ) -> Double {
        max(0, (containerHeight - contentInsetTop - contentInsetBottom).rounded())
    }

    public init(pinned: Bool = true) {
        self.pinned = pinned; userInteracting = false; hasGeometry = false; lastDistance = 0; settleUntil = 0
    }

    public func isSettling(at now: Double) -> Bool { pinned && now < settleUntil }

    public mutating func beginPin(now: Double, settleFor: Double = 0.9) {
        pinned = true; userInteracting = false
        if settleFor > 0 { settleUntil = max(settleUntil, now + settleFor) }
    }

    public mutating func unpin() { pinned = false; settleUntil = 0 }

    public mutating func setUserInteracting(_ active: Bool, now: Double? = nil) {
        userInteracting = active
        if active { settleUntil = 0; return }
        guard hasGeometry else { return }
        if let now, pinned, now < settleUntil { return }
        pinned = lastDistance <= Self.reattachThreshold
    }

    public mutating func updateGeometry(
        oldContentHeight: Double, newContentHeight: Double,
        oldViewportHeight: Double, newViewportHeight: Double,
        distanceFromBottom: Double, loadingOlder: Bool, now: Double
    ) -> Bool {
        let dist = max(0, distanceFromBottom)
        let hadGeometry = hasGeometry, prevDistance = lastDistance
        hasGeometry = true; lastDistance = dist
        if userInteracting {
            if dist > Self.unpinThreshold { pinned = false }
            else if dist <= Self.reattachThreshold { pinned = true }
            return false
        }
        if loadingOlder { return false }
        let sizeChanged = abs(newContentHeight - oldContentHeight) > 1 || abs(newViewportHeight - oldViewportHeight) > 1
        let settling = now < settleUntil
        if pinned {
            if dist > Self.repinThreshold && (sizeChanged || (settling && (!hadGeometry || dist >= prevDistance - 1))) { return true }
            if !sizeChanged && !settling && dist > Self.externalUnpinThreshold { pinned = false }
            return false
        }
        if !sizeChanged && dist <= 24 { pinned = true }
        return false
    }
}
