import Foundation

/// Lifecycle phase shown in the Dynamic Island and Lock Screen Live Activity.
public enum LiveActivityPhase: String, Codable, Equatable, Hashable, Sendable {
    case running
    case waiting
    case done
    case failed

    public var isTerminal: Bool {
        self == .done || self == .failed
    }
}

/// Deep-link target opened when the user taps the Live Activity.
public enum LiveActivityRoute: String, Codable, Equatable, Hashable, Sendable {
    case chat = "seimei://chat"
    case agents = "seimei://agents"

    public var url: URL? {
        URL(string: rawValue)
    }

    public static func parse(_ url: URL) -> LiveActivityRoute? {
        guard url.scheme?.lowercased() == "seimei" else { return nil }
        switch url.host?.lowercased() {
        case "chat":
            return .chat
        case "agents":
            return .agents
        default:
            return nil
        }
    }
}

/// App-wide `seimei://` deep-link target opened from notifications, widgets, or Live Activities.
public enum DeepLinkRoute: Equatable, Hashable, Sendable {
    case chat(threadId: String? = nil)
    case agents
    case tasks
    case watches

    public static func parse(_ url: URL) -> DeepLinkRoute? {
        guard url.scheme?.lowercased() == "seimei" else { return nil }
        let host = (url.host ?? "").lowercased()
        let components = URLComponents(url: url, resolvingAgainstBaseURL: false)
        let queryThread = components?.queryItems?
            .first(where: { $0.name == "thread" })?
            .value?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let fragmentThread: String? = {
            guard let frag = components?.fragment, frag.hasPrefix("thread=") else { return nil }
            let raw = String(frag.dropFirst("thread=".count))
            return (raw.removingPercentEncoding ?? raw).trimmingCharacters(in: .whitespacesAndNewlines)
        }()
        let threadParam = [queryThread, fragmentThread].compactMap { $0 }.first(where: { !$0.isEmpty })
        switch host {
        case "", "chat":
            return .chat(threadId: threadParam)
        case "thread":
            let pathId = url.pathComponents.dropFirst().first?.trimmingCharacters(in: .whitespacesAndNewlines)
            let tid = [pathId, threadParam].compactMap { $0 }.first(where: { !$0.isEmpty })
            return .chat(threadId: tid)
        case "agents":
            return .agents
        case "tasks":
            return .tasks
        case "watches":
            return .watches
        default:
            return nil
        }
    }
}

/// Compact per-task row shown in the expanded Dynamic Island and Lock Screen banner.
public struct LiveActivityTaskItem: Identifiable, Equatable, Hashable, Codable, Sendable {
    public let id, name, detail: String
    public let phase: LiveActivityPhase
    public let completedSteps, totalSteps: Int

    public var progressFraction: Double? { totalSteps > 0 ? min(1, max(0, Double(completedSteps) / Double(totalSteps))) : nil }
    public var stepBadge: String? { totalSteps > 0 ? "\(min(completedSteps, totalSteps))/\(totalSteps)" : nil }

    public init(id: String, name: String, detail: String = "", phase: LiveActivityPhase, completedSteps: Int = 0, totalSteps: Int = 0) {
        self.id = id; self.name = name; self.detail = detail; self.phase = phase
        self.completedSteps = max(0, completedSteps); self.totalSteps = max(0, totalSteps)
    }

    private enum CodingKeys: String, CodingKey { case id, name, detail, phase, completedSteps, totalSteps }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id); name = try c.decode(String.self, forKey: .name)
        detail = try c.decode(String.self, forKey: .detail); phase = try c.decode(LiveActivityPhase.self, forKey: .phase)
        completedSteps = max(0, try c.decodeIfPresent(Int.self, forKey: .completedSteps) ?? 0)
        totalSteps = max(0, try c.decodeIfPresent(Int.self, forKey: .totalSteps) ?? 0)
    }
}

/// Compact summary of one unsettled approval, question, or secret card.
public struct PendingApprovalInfo: Equatable, Hashable, Sendable {
    public let aid: String
    public let title: String
    public let detail: String

    public init(aid: String = "", title: String, detail: String = "") {
        self.aid = aid
        self.title = title
        self.detail = detail
    }

    /// Extracts unsettled approval, question, and secret cards from chat items in display order.
    public static func fromChatItems(_ items: [ChatItem]) -> [PendingApprovalInfo] {
        var out: [PendingApprovalInfo] = []
        for item in items {
            guard case .approval(
                _, let aid, let who, let action, let target, let detail,
                _, let outcome, _, let sub, _, _, let secret
            ) = item, outcome == nil else {
                continue
            }
            let actor = who.isEmpty ? "seimei" : who
            let title: String
            let line: String
            if let secret {
                let label = secret.label.isEmpty ? secret.name : secret.label
                title = "\(actor) asks for a secret"
                line = cleanLiveLine(!label.isEmpty ? label : secret.reason, limit: 80)
            } else if action == "question" {
                title = "\(actor) asks you"
                let body = !target.isEmpty ? target : (!detail.isEmpty ? detail : sub)
                line = cleanLiveLine(body, limit: 80)
            } else {
                let cleanTarget = cleanLiveLine(target, limit: 60)
                title = cleanTarget.isEmpty ? "\(actor) needs approval" : "\(actor) wants to \(cleanTarget)"
                let body = !detail.isEmpty ? detail : sub
                line = cleanLiveLine(body, limit: 80)
            }
            out.append(PendingApprovalInfo(aid: aid, title: title, detail: line))
        }
        return out
    }
}

/// Raw app state consumed to derive the current Live Activity snapshot.
public struct LiveActivityInput: Equatable, Sendable {
    public let dispatcherBusy: Bool
    public let turnSteps: Int
    public let workers: [WorkerInfo]
    public let sessions: [SessionInfo]
    public let threads: [ThreadInfo]
    public let tasks: [TaskItem]
    public let pendingApprovals: [PendingApprovalInfo]
    public let pendingApprovalCount: Int
    public let chatToolDetail: String
    public let chatError: String
    public let hasPendingOutgoing: Bool

    public init(
        dispatcherBusy: Bool = false,
        turnSteps: Int = 0,
        workers: [WorkerInfo] = [],
        sessions: [SessionInfo] = [],
        threads: [ThreadInfo] = [],
        tasks: [TaskItem] = [],
        pendingApprovals: [PendingApprovalInfo] = [],
        pendingApprovalCount: Int = 0,
        chatToolDetail: String = "",
        chatError: String = "",
        hasPendingOutgoing: Bool = false
    ) {
        self.dispatcherBusy = dispatcherBusy
        self.turnSteps = max(0, turnSteps)
        self.workers = workers
        self.sessions = sessions
        self.threads = threads
        self.tasks = tasks
        self.pendingApprovals = pendingApprovals
        self.pendingApprovalCount = max(0, pendingApprovalCount)
        self.chatToolDetail = chatToolDetail
        self.chatError = chatError
        self.hasPendingOutgoing = hasPendingOutgoing
    }

    /// Extracts the most specific live action from the active chat turn's activity steps.
    public static func extractChatDetail(from items: [ChatItem]) -> String {
        outer: for item in items.reversed() {
            switch item {
            case .activity(_, let steps):
                for step in steps.reversed() {
                    if case .tool(let call) = step, call.running {
                        let formatted = liveToolDetail(name: call.name, summary: call.summary, command: call.command)
                        if !formatted.isEmpty { return formatted }
                    }
                }
            case .msg:
                break outer
            default:
                continue
            }
        }

        if let last = items.last, case .activity(_, let steps) = last {
            if let lastStep = steps.last, case .thought = lastStep {
                return "Thinking"
            }
        }
        return ""
    }

    /// Counts tool steps executed in the active chat turn since the last message row.
    public static func extractChatStepCount(from items: [ChatItem]) -> Int {
        var count = 0
        for item in items.reversed() {
            switch item {
            case .activity(_, let steps):
                for step in steps {
                    if case .tool = step {
                        count += 1
                    }
                }
            case .msg:
                return count
            default:
                continue
            }
        }
        return count
    }

    /// Extracts a trailing error note for the current chat turn if it ended in an error.
    public static func extractChatError(from items: [ChatItem]) -> String {
        for item in items.reversed() {
            switch item {
            case .note(_, let text, let level, _, _):
                if level == "error" {
                    let clean = cleanLiveLine(text, limit: 80)
                    return clean.isEmpty ? "Turn failed" : clean
                }
            case .msg:
                return ""
            default:
                continue
            }
        }
        return ""
    }

    /// Parses an `api/history` response so background refresh and live SSE share one reducer.
    public static func fromHistoryJSON(
        _ json: [String: Any],
        fallbackSessions: [SessionInfo] = []
    ) -> LiveActivityInput {
        let st = (json["state"] as? [String: Any]) ?? [:]
        let dispatcherBusy = (st["busy"] as? Bool) ?? false

        let rawWorkers = (json["workers"] as? [[String: Any]]) ?? []
        let workers = rawWorkers.compactMap(WorkerInfo.init)

        let sessions: [SessionInfo]
        if let rawSessions = json["sessions"] as? [[String: Any]] {
            sessions = rawSessions.compactMap(SessionInfo.init)
        } else {
            sessions = fallbackSessions
        }

        let rawThreadsObj = (json["threads"] as? [String: Any]) ?? [:]
        let rawThreads = (rawThreadsObj["list"] as? [[String: Any]])
            ?? (rawThreadsObj["threads"] as? [[String: Any]])
            ?? []
        let threads = rawThreads.compactMap(ThreadInfo.init)

        let tasks: [TaskItem]
        if let rawTasks = json["tasks"] as? [String: Any] {
            tasks = TaskBoard(json: rawTasks).tasks
        } else {
            tasks = []
        }

        let rawEvents = (json["events"] as? [[String: Any]]) ?? []
        let log = ChatLog(lane: "c")
        for ev in rawEvents {
            if jsonStr(ev, "lane") != "t" {
                log.add(ev)
            }
        }
        let approvals = PendingApprovalInfo.fromChatItems(log.items)
        let chatToolDetail = extractChatDetail(from: log.items)
        let chatStepCount = extractChatStepCount(from: log.items)
        let chatError = extractChatError(from: log.items)

        return LiveActivityInput(
            dispatcherBusy: dispatcherBusy,
            turnSteps: chatStepCount,
            workers: workers,
            sessions: sessions,
            threads: threads,
            tasks: tasks,
            pendingApprovals: approvals,
            pendingApprovalCount: log.waitingApprovals,
            chatToolDetail: chatToolDetail,
            chatError: chatError
        )
    }
}

/// Pure, Codable state rendered by the Dynamic Island and Lock Screen Live Activity.
public struct LiveActivitySnapshot: Equatable, Hashable, Codable, Sendable {
    public static let maxItems = 3
    public static let completionDisplayDuration: TimeInterval = 10

    public let title, detail: String
    public let runningCount, approvalCount, extraCount, completedSteps, totalSteps, completedTasks, totalTasks: Int
    public let needsApproval: Bool
    public let startedAt: Date
    public let phase: LiveActivityPhase
    public let route: LiveActivityRoute
    public let items: [LiveActivityTaskItem]
    public let finishedAt: Date?

    public var routeURL: String { route.rawValue }
    public var isActive: Bool { !phase.isTerminal }
    public var totalItemCount: Int { items.count + extraCount }

    /// Determinate completion fraction in 0...1 when plan steps, multi-task batches, or terminal states are known.
    public var progressFraction: Double? {
        if phase == .done { return 1.0 }
        if totalSteps > 0 { return min(1, max(0, Double(completedSteps) / Double(totalSteps))) }
        if totalTasks > 1 { return min(1, max(0, Double(completedTasks) / Double(totalTasks))) }
        return phase == .failed ? 1.0 : nil
    }

    /// Human-readable progress suffix shown alongside a progress bar or header.
    public var progressLabel: String? {
        let stepText = completedSteps > 0 ? "\(completedSteps) step\(completedSteps == 1 ? "" : "s")" : nil
        if phase == .done {
            if totalTasks > 1 { return "\(totalTasks)/\(totalTasks) tasks" }
            if totalSteps > 0 { return "\(totalSteps)/\(totalSteps) steps" }
            return stepText
        }
        if totalSteps > 0 { return "\(min(completedSteps, totalSteps))/\(totalSteps) steps" }
        if totalTasks > 1 { return "\(min(completedTasks, totalTasks))/\(totalTasks) \(phase == .failed ? "tasks" : "done")" }
        return stepText
    }

    /// Short ratio badge for compact and expanded Dynamic Island trailing pills.
    public var compactProgressBadge: String? {
        guard !phase.isTerminal else { return nil }
        if totalSteps > 0 { return "\(min(completedSteps, totalSteps))/\(totalSteps)" }
        if totalTasks > 1 && completedTasks > 0 { return "\(min(completedTasks, totalTasks))/\(totalTasks)" }
        return nil
    }

    /// Frozen total duration for terminal `.done` and `.failed` snapshots.
    public var finishedDurationText: String? {
        guard let finishedAt, case let elapsed = finishedAt.timeIntervalSince(startedAt), elapsed > 0 else { return nil }
        let text = formatDuration(max(1, elapsed))
        return text.isEmpty ? nil : text
    }

    public init(
        title: String, detail: String, runningCount: Int, needsApproval: Bool, approvalCount: Int = 0,
        startedAt: Date, phase: LiveActivityPhase, route: LiveActivityRoute,
        items: [LiveActivityTaskItem] = [], extraCount: Int = 0,
        completedSteps: Int = 0, totalSteps: Int = 0, completedTasks: Int = 0, totalTasks: Int = 0,
        finishedAt: Date? = nil
    ) {
        self.title = title; self.detail = detail; self.runningCount = runningCount
        self.needsApproval = needsApproval; self.approvalCount = approvalCount
        self.startedAt = startedAt; self.phase = phase; self.route = route
        self.items = items; self.extraCount = max(0, extraCount)
        self.completedSteps = max(0, completedSteps); self.totalSteps = max(0, totalSteps)
        self.completedTasks = max(0, completedTasks); self.totalTasks = max(0, totalTasks)
        self.finishedAt = finishedAt
    }

    private enum CodingKeys: String, CodingKey {
        case title, detail, runningCount, needsApproval, approvalCount, startedAt, phase, route
        case items, extraCount, completedSteps, totalSteps, completedTasks, totalTasks, finishedAt
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        title = try c.decode(String.self, forKey: .title); detail = try c.decode(String.self, forKey: .detail)
        runningCount = try c.decode(Int.self, forKey: .runningCount); needsApproval = try c.decode(Bool.self, forKey: .needsApproval)
        approvalCount = try c.decodeIfPresent(Int.self, forKey: .approvalCount) ?? 0
        startedAt = try c.decode(Date.self, forKey: .startedAt); phase = try c.decode(LiveActivityPhase.self, forKey: .phase)
        route = try c.decode(LiveActivityRoute.self, forKey: .route)
        items = try c.decodeIfPresent([LiveActivityTaskItem].self, forKey: .items) ?? []
        extraCount = max(0, try c.decodeIfPresent(Int.self, forKey: .extraCount) ?? 0)
        completedSteps = max(0, try c.decodeIfPresent(Int.self, forKey: .completedSteps) ?? 0)
        totalSteps = max(0, try c.decodeIfPresent(Int.self, forKey: .totalSteps) ?? 0)
        completedTasks = max(0, try c.decodeIfPresent(Int.self, forKey: .completedTasks) ?? 0)
        totalTasks = max(0, try c.decodeIfPresent(Int.self, forKey: .totalTasks) ?? 0)
        finishedAt = try c.decodeIfPresent(Date.self, forKey: .finishedAt)
    }

    /// Derives the next Live Activity snapshot, returning `nil` when already idle and `.done`/`.failed` on idle transition.
    public static func derive(
        from input: LiveActivityInput,
        previous: LiveActivitySnapshot? = nil,
        now: Date = Date()
    ) -> LiveActivitySnapshot? {
        let activePrevious: LiveActivitySnapshot? = (previous?.phase.isTerminal == true) ? nil : previous
        let previousWasPendingSend = activePrevious?.items.count == 1
            && activePrevious?.items.first?.id == "chat:sending"
        let batchPrevious = previousWasPendingSend ? nil : activePrevious

        let askingWorkers = input.workers
            .filter { !$0.archived && $0.state == "asking" }
            .sorted { $0.updated > $1.updated }
        let askingSessions = input.sessions
            .filter { !$0.archived && $0.uiState == "ask" }
            .sorted { $0.updated > $1.updated }

        let runningWorkers = input.workers
            .filter { !$0.archived && ($0.state == "running" || $0.state == "starting") }
            .sorted { $0.updated > $1.updated }
        let runningSessions = input.sessions
            .filter { !$0.archived && $0.uiState == "work" }
            .sorted { $0.updated > $1.updated }
        let runningThreads = input.threads
            .filter { !$0.archived && $0.busy }
            .sorted { $0.updated > $1.updated }

        let dispatcherActive = input.dispatcherBusy
        let dispatcherCount = input.dispatcherBusy ? 1 : 0
        let agentRunningCount = runningWorkers.count + runningSessions.count
        let runningCount = dispatcherCount + agentRunningCount + runningThreads.count

        let chatApprovalCount = max(input.pendingApprovals.count, input.pendingApprovalCount)
        let agentAskingCount = askingWorkers.count + askingSessions.count
        let totalApprovals = chatApprovalCount + agentAskingCount
        let needsApproval = totalApprovals > 0

        let activeWorkCount = runningCount + agentAskingCount
        let (completedTasks, totalTasks) = resolveTaskBatchProgress(
            activeWorkCount: activeWorkCount,
            previous: batchPrevious
        )

        let startedAt = activePrevious?.startedAt ?? now

        let tasksByWorker = indexTasksByWorker(input.tasks)

        let dispatcherDetail = resolveDispatcherDetail(input)
        let allItems = buildTaskItems(
            input: input,
            dispatcherDetail: dispatcherDetail,
            chatApprovalCount: chatApprovalCount,
            askingWorkers: askingWorkers,
            askingSessions: askingSessions,
            runningWorkers: runningWorkers,
            runningSessions: runningSessions,
            runningThreads: runningThreads,
            tasksByWorker: tasksByWorker
        )
        let visibleItems = Array(allItems.prefix(maxItems))
        let extraCount = max(0, allItems.count - visibleItems.count)

        let (completedSteps, totalSteps) = resolveStepProgress(
            allItems: allItems,
            dispatcherBusy: input.dispatcherBusy,
            turnSteps: input.turnSteps
        )

        // Shared snapshot builder: captures the common fields so each return site only names what varies.
        func snap(
            _ title: String, _ detail: String,
            runningCount: Int = runningCount,
            needsApproval: Bool = false,
            approvalCount: Int = 0,
            phase: LiveActivityPhase = .running,
            route: LiveActivityRoute = .chat,
            items: [LiveActivityTaskItem] = visibleItems,
            extraCount: Int = extraCount,
            completedSteps: Int = completedSteps,
            totalSteps: Int = totalSteps,
            completedTasks: Int = completedTasks,
            totalTasks: Int = totalTasks
        ) -> LiveActivitySnapshot {
            LiveActivitySnapshot(
                title: title, detail: detail,
                runningCount: runningCount, needsApproval: needsApproval, approvalCount: approvalCount,
                startedAt: startedAt, phase: phase, route: route,
                items: items, extraCount: extraCount,
                completedSteps: completedSteps, totalSteps: totalSteps,
                completedTasks: completedTasks, totalTasks: totalTasks
            )
        }

        // Priority 1: waiting approvals, questions, secrets, or asking agents.
        if needsApproval {
            if chatApprovalCount > 0 {
                let firstCard = input.pendingApprovals.first
                let title: String
                let detail: String
                if totalApprovals > 1 {
                    title = "\(totalApprovals) items need attention"
                    if let first = firstCard, !first.title.isEmpty {
                        detail = cleanLiveLine(first.title, limit: 80)
                    } else if runningCount > 0 {
                        detail = "\(runningCount) running"
                    } else {
                        detail = "Tap to respond"
                    }
                } else {
                    let cardTitle = cleanLiveLine(firstCard?.title ?? "", limit: 64)
                    title = cardTitle.isEmpty ? "Approval needed" : cardTitle
                    let cardDetail = cleanLiveLine(firstCard?.detail ?? "", limit: 80)
                    if !cardDetail.isEmpty {
                        detail = cardDetail
                    } else if runningCount > 0 {
                        detail = runningCount == 1 ? "1 task running" : "\(runningCount) tasks running"
                    } else {
                        detail = "Tap to respond"
                    }
                }
                return snap(title, detail, needsApproval: true, approvalCount: totalApprovals, phase: .waiting, route: .chat)
            }

            // Asking worker(s) or session(s) on the Agents screen.
            let title: String
            let detail: String
            if agentAskingCount > 1 {
                title = "\(agentAskingCount) agents need input"
                let names = askingWorkers.map(\.name) + askingSessions.map(\.name)
                detail = summarizeNames(names)
            } else if let worker = askingWorkers.first {
                title = cleanLiveLine("\(worker.name) asks you", limit: 64)
                let body = !worker.question.isEmpty ? worker.question : (!worker.doing.isEmpty ? worker.doing : "Waiting for reply")
                detail = cleanLiveLine(body, limit: 80)
            } else if let session = askingSessions.first {
                title = cleanLiveLine("\(session.name) needs input", limit: 64)
                let body = askingSessionDetail(session, fallback: "Tap to respond")
                detail = cleanLiveLine(body, limit: 80)
            } else {
                title = "Input needed"
                detail = "Tap to respond"
            }
            return snap(title, detail, needsApproval: true, approvalCount: totalApprovals, phase: .waiting, route: .agents)
        }

        // Priority 2: active main turn, workers, sessions, or side threads.
        if runningCount > 0 {
            if dispatcherActive {
                if agentRunningCount == 0 && runningThreads.isEmpty {
                    return snap("seimei", dispatcherDetail)
                }
                let title = "\(runningCount) tasks running"
                let detail: String
                if !cleanLiveLine(input.chatToolDetail, limit: 80).isEmpty {
                    detail = cleanLiveLine(input.chatToolDetail, limit: 80)
                } else {
                    let names = runningWorkers.map(\.name) + runningSessions.map(\.name) + runningThreads.map(\.name)
                    detail = summarizeNames(names)
                }
                return snap(title, detail)
            }

            if agentRunningCount == 1 && runningThreads.isEmpty {
                if let worker = runningWorkers.first {
                    let linked = tasksByWorker[worker.id]
                    return snap(
                        cleanLiveLine(worker.name, limit: 64),
                        cleanLiveLine(runningWorkerDetail(worker, linkedTask: linked), limit: 80),
                        runningCount: 1, route: .agents
                    )
                }
                if let session = runningSessions.first {
                    return snap(
                        cleanLiveLine(session.name, limit: 64),
                        cleanLiveLine(runningSessionDetail(session), limit: 80),
                        runningCount: 1, route: .agents
                    )
                }
            }

            if agentRunningCount == 0 && runningThreads.count == 1, let thread = runningThreads.first {
                return snap(
                    cleanLiveLine(thread.name, limit: 64),
                    cleanLiveLine(runningThreadDetail(thread), limit: 80),
                    runningCount: 1, route: .chat
                )
            }

            let allNames = runningWorkers.map(\.name) + runningSessions.map(\.name) + runningThreads.map(\.name)
            let route: LiveActivityRoute = agentRunningCount > 0 ? .agents : .chat
            let title = agentRunningCount > 0 ? "\(runningCount) agents running" : "\(runningCount) projects running"
            return snap(title, summarizeNames(allNames), route: route)
        }

        // Priority 3: optimistic placeholder while an outgoing message is in flight so foreground ActivityKit starts before backgrounding.
        if input.hasPendingOutgoing {
            let sendingDetail = "Sending\u{2026}"
            return snap(
                "seimei", sendingDetail, runningCount: 1,
                items: [LiveActivityTaskItem(id: "chat:sending", name: "seimei", detail: sendingDetail, phase: .running)],
                extraCount: 0, completedSteps: 0, totalSteps: 0, completedTasks: 0, totalTasks: 1
            )
        }

        // Priority 4: idle transition emits one terminal `.done` or `.failed` snapshot; an unused sending placeholder ends silently.
        guard let activePrevious, !previousWasPendingSend else { return nil }
        return buildTerminalSnapshot(from: input, previous: activePrevious, now: now)
    }

    private static func buildTerminalSnapshot(
        from input: LiveActivityInput,
        previous: LiveActivitySnapshot,
        now: Date
    ) -> LiveActivitySnapshot {
        let trackedWorkerIds = Set(
            previous.items
                .map(\.id)
                .filter { $0.hasPrefix("worker:") }
                .map { String($0.dropFirst("worker:".count)) }
        )
        let startedEpoch = previous.startedAt.timeIntervalSince1970
        let failedWorkers = input.workers
            .filter { worker in
                guard !worker.archived && worker.state == "failed" else { return false }
                let shortId = cleanLiveLine(worker.id, limit: 16)
                if trackedWorkerIds.contains(shortId) { return true }
                return worker.updated > 0 && worker.updated >= startedEpoch
            }
            .sorted { $0.updated > $1.updated }

        let hadMainChat = previous.items.contains { $0.id == "chat:main" }
        let cleanChatError = hadMainChat ? cleanLiveLine(input.chatError, limit: 80) : ""

        if !failedWorkers.isEmpty || !cleanChatError.isEmpty {
            let title: String
            let detail: String
            if failedWorkers.count > 1 {
                title = "\(failedWorkers.count) tasks failed"
                detail = summarizeNames(failedWorkers.map(\.name))
            } else if let failed = failedWorkers.first {
                title = cleanLiveLine(failed.name, limit: 64)
                detail = cleanLiveLine(firstNonEmpty([failed.summary, failed.doing, "Failed"]), limit: 80)
            } else {
                title = previous.title
                detail = cleanChatError
            }
            let totalTasks = max(previous.totalTasks, previous.completedTasks)
            return LiveActivitySnapshot(
                title: title, detail: detail, runningCount: 0,
                needsApproval: false, approvalCount: 0,
                startedAt: previous.startedAt, phase: .failed,
                route: !failedWorkers.isEmpty ? .agents : previous.route,
                items: [], extraCount: 0,
                completedSteps: previous.completedSteps, totalSteps: previous.totalSteps,
                completedTasks: previous.completedTasks, totalTasks: totalTasks,
                finishedAt: now
            )
        }

        let finalTotalTasks = max(previous.totalTasks, previous.runningCount)
        let finalCompletedTasks = finalTotalTasks
        let finalTotalSteps = previous.totalSteps
        let finalCompletedSteps = finalTotalSteps > 0
            ? finalTotalSteps
            : max(previous.completedSteps, input.turnSteps)

        let doneTitle = finalTotalTasks > 1 ? "All done" : previous.title
        let doneDetail: String
        if finalTotalTasks > 1 {
            doneDetail = "\(finalTotalTasks) tasks done"
        } else if finalTotalSteps > 0 {
            doneDetail = "\(finalTotalSteps) steps done"
        } else if finalCompletedSteps > 0 {
            doneDetail = "\(finalCompletedSteps) step\(finalCompletedSteps == 1 ? "" : "s") done"
        } else {
            doneDetail = "Done"
        }

        return LiveActivitySnapshot(
            title: doneTitle, detail: doneDetail, runningCount: 0,
            needsApproval: false, approvalCount: 0,
            startedAt: previous.startedAt, phase: .done, route: previous.route,
            items: [], extraCount: 0,
            completedSteps: finalCompletedSteps, totalSteps: finalTotalSteps,
            completedTasks: finalCompletedTasks, totalTasks: finalTotalTasks,
            finishedAt: now
        )
    }

    private static func resolveTaskBatchProgress(
        activeWorkCount: Int,
        previous: LiveActivitySnapshot?
    ) -> (completed: Int, total: Int) {
        let prevDone = previous?.completedTasks ?? 0
        let prevTotal = previous?.totalTasks ?? 0
        let prevActive = max(0, prevTotal - prevDone)
        if activeWorkCount == 0 {
            return (prevDone, prevTotal)
        }
        if activeWorkCount < prevActive {
            let finishedNow = prevActive - activeWorkCount
            return (prevDone + finishedNow, prevTotal)
        }
        return (prevDone, prevDone + activeWorkCount)
    }

    private static func resolveStepProgress(
        allItems: [LiveActivityTaskItem],
        dispatcherBusy: Bool,
        turnSteps: Int
    ) -> (completed: Int, total: Int) {
        let planned = allItems.filter { $0.totalSteps > 0 }
        if !planned.isEmpty {
            let total = planned.reduce(0) { $0 + $1.totalSteps }
            let completed = planned.reduce(0) { $0 + min($1.completedSteps, $1.totalSteps) }
            return (completed, total)
        }
        if dispatcherBusy && turnSteps > 0 {
            return (turnSteps, 0)
        }
        return (0, 0)
    }

    private static func indexTasksByWorker(_ tasks: [TaskItem]) -> [String: TaskItem] {
        var map: [String: TaskItem] = [:]
        for task in tasks where !task.isDone {
            guard let wid = task.worker, !wid.isEmpty else { continue }
            if let existing = map[wid] {
                if existing.steps.isEmpty && !task.steps.isEmpty {
                    map[wid] = task
                }
            } else {
                map[wid] = task
            }
        }
        return map
    }

    private static func resolveDispatcherDetail(_ input: LiveActivityInput) -> String {
        let specific = cleanLiveLine(input.chatToolDetail, limit: 80)
        if !specific.isEmpty { return specific }
        return "Working\u{2026}"
    }

    private static func buildTaskItems(
        input: LiveActivityInput,
        dispatcherDetail: String,
        chatApprovalCount: Int,
        askingWorkers: [WorkerInfo],
        askingSessions: [SessionInfo],
        runningWorkers: [WorkerInfo],
        runningSessions: [SessionInfo],
        runningThreads: [ThreadInfo],
        tasksByWorker: [String: TaskItem]
    ) -> [LiveActivityTaskItem] {
        var out: [LiveActivityTaskItem] = []

        func item(
            _ id: String, _ name: String, _ detail: String,
            phase: LiveActivityPhase,
            completedSteps: Int = 0,
            totalSteps: Int = 0
        ) {
            out.append(LiveActivityTaskItem(
                id: id,
                name: cleanLiveLine(name, limit: 36),
                detail: cleanLiveLine(detail, limit: 48),
                phase: phase,
                completedSteps: completedSteps,
                totalSteps: totalSteps
            ))
        }

        for (idx, card) in input.pendingApprovals.enumerated() {
            let itemId = card.aid.isEmpty ? "approval:\(idx)" : "approval:\(cleanLiveLine(card.aid, limit: 16))"
            item(itemId, card.title.isEmpty ? "Approval needed" : card.title,
                 card.detail.isEmpty ? "Waiting for OK" : card.detail, phase: .waiting)
        }
        if chatApprovalCount > input.pendingApprovals.count {
            for idx in 0..<(chatApprovalCount - input.pendingApprovals.count) {
                item("approval:extra:\(idx)", "Approval needed", "Waiting for OK", phase: .waiting)
            }
        }

        for worker in askingWorkers {
            let linked = tasksByWorker[worker.id]
            item(
                "worker:\(cleanLiveLine(worker.id, limit: 16))", worker.name,
                firstNonEmpty([worker.question, worker.doing, linked?.currentStep ?? "", "Waiting for reply"]),
                phase: .waiting,
                completedSteps: linked?.stepsDone ?? 0,
                totalSteps: linked?.steps.count ?? 0
            )
        }

        for session in askingSessions {
            item("session:\(session.pid)", session.name,
                 askingSessionDetail(session, fallback: "Waiting for OK"), phase: .waiting)
        }

        if input.dispatcherBusy {
            item("chat:main", "seimei", dispatcherDetail, phase: .running,
                 completedSteps: input.turnSteps, totalSteps: 0)
        }

        for worker in runningWorkers {
            let linked = tasksByWorker[worker.id]
            item(
                "worker:\(cleanLiveLine(worker.id, limit: 16))", worker.name,
                runningWorkerDetail(worker, linkedTask: linked), phase: .running,
                completedSteps: linked?.stepsDone ?? 0,
                totalSteps: linked?.steps.count ?? 0
            )
        }

        for session in runningSessions {
            item("session:\(session.pid)", session.name, runningSessionDetail(session), phase: .running)
        }

        for thread in runningThreads {
            item("thread:\(cleanLiveLine(thread.id, limit: 16))", thread.name,
                 runningThreadDetail(thread), phase: .running)
        }

        return out
    }

    private static func askingSessionDetail(_ session: SessionInfo, fallback: String) -> String {
        firstNonEmpty([
            session.ask,
            session.waitingFor.isEmpty ? "" : "Waiting for \(session.waitingFor)",
            session.waitingText,
            fallback,
        ])
    }

    private static func runningWorkerDetail(_ worker: WorkerInfo, linkedTask: TaskItem? = nil) -> String {
        firstNonEmpty([
            worker.doing,
            linkedTask?.currentStep ?? "",
            worker.task,
            worker.project,
            shortModelName(worker.model),
            "Running\u{2026}",
        ])
    }

    private static func runningSessionDetail(_ session: SessionInfo) -> String {
        if !session.doing.isEmpty { return session.doing }
        let project = (!session.project.isEmpty && session.project != session.name) ? session.project : ""
        let model = shortModelName(session.model)
        if !project.isEmpty && !model.isEmpty { return "\(project), \(model)" }
        return firstNonEmpty([project, model, session.line, "Running\u{2026}"])
    }

    private static func runningThreadDetail(_ thread: ThreadInfo) -> String {
        firstNonEmpty([thread.doing, shortModelName(thread.model), "Working\u{2026}"])
    }

    private static func shortModelName(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if let dash = trimmed.firstIndex(of: "-") {
            let prefix = trimmed[..<dash]
            let rest = trimmed[trimmed.index(after: dash)...]
            let lowerRest = rest.lowercased()
            let knownFamily = ["opus", "sonnet", "haiku", "fable", "mythos"].contains { lowerRest.hasPrefix($0) }
            if knownFamily, !prefix.isEmpty, prefix.allSatisfy({ $0.isASCII && $0.isLetter }) {
                return String(rest)
            }
        }
        return trimmed
    }

    private static func firstNonEmpty(_ candidates: [String]) -> String {
        for c in candidates {
            let trimmed = c.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { return trimmed }
        }
        return ""
    }

    private static func summarizeNames(_ names: [String]) -> String {
        let cleaned = names.map { cleanLiveLine($0, limit: 28) }.filter { !$0.isEmpty }
        guard !cleaned.isEmpty else { return "Working\u{2026}" }
        if cleaned.count <= 2 {
            return cleaned.joined(separator: ", ")
        }
        let head = cleaned.prefix(2).joined(separator: ", ")
        return "\(head) +\(cleaned.count - 2)"
    }
}

/// Active completion-hold record tracked while a `.done` or `.failed` indicator is visible.
public struct LiveActivityPendingCompletion: Equatable, Sendable {
    public let snapshot: LiveActivitySnapshot
    public let dismissAt: Date
    public let generation: UInt64

    public init(snapshot: LiveActivitySnapshot, dismissAt: Date, generation: UInt64) {
        self.snapshot = snapshot
        self.dismissAt = dismissAt
        self.generation = generation
    }
}

/// Pure side-effect returned by `LiveActivityCoordinator` for ActivityKit to execute.
public enum LiveActivityEffect: Equatable, Sendable {
    case none
    case start(LiveActivitySnapshot)
    case update(LiveActivitySnapshot)
    case holdCompletion(snapshot: LiveActivitySnapshot, dismissAt: Date, generation: UInt64)
    case endImmediately(LiveActivitySnapshot?)
    case endAfter(LiveActivitySnapshot, dismissAt: Date)
}

/// Pure lifecycle coordinator for ActivityKit start, update, 10s completion hold, and re-activation.
public struct LiveActivityCoordinator: Equatable, Sendable {
    public static let activeStaleInterval: TimeInterval = 30 * 60
    public static let staleRefreshInterval: TimeInterval = 10 * 60

    /// Picks the permitted BGAppRefreshTask identifier from Info.plist so resigned builds with rewritten bundle IDs still match.
    public static func resolveBackgroundRefreshIdentifier(
        permittedIdentifiers: [String],
        bundleIdentifier: String?
    ) -> String {
        let cleaned = permittedIdentifiers
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        if let refresh = cleaned.first(where: { $0.hasSuffix(".refresh") }) {
            return refresh
        }
        if let first = cleaned.first {
            return first
        }
        let base = bundleIdentifier?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return (base.isEmpty ? "com.hisamiowo.seimei" : base) + ".refresh"
    }

    public private(set) var lastSnapshot: LiveActivitySnapshot?
    public private(set) var lastSyncedSnapshot: LiveActivitySnapshot?
    public private(set) var lastPushAt: Date?
    public private(set) var pendingCompletion: LiveActivityPendingCompletion?
    public private(set) var generation: UInt64 = 0

    public init() {}

    public var isWorking: Bool { lastSnapshot?.isActive == true }
    public var hasPendingCompletion: Bool { pendingCompletion != nil }

    private mutating func clearAll() {
        pendingCompletion = nil; lastSnapshot = nil; lastSyncedSnapshot = nil; lastPushAt = nil
    }

    private mutating func hold(_ snapshot: LiveActivitySnapshot, until dismissAt: Date, now: Date) -> LiveActivityEffect {
        generation &+= 1
        lastSnapshot = snapshot; lastSyncedSnapshot = snapshot; lastPushAt = now
        pendingCompletion = LiveActivityPendingCompletion(snapshot: snapshot, dismissAt: dismissAt, generation: generation)
        return .holdCompletion(snapshot: snapshot, dismissAt: dismissAt, generation: generation)
    }

    /// Reattaches coordinator state to an existing activity restored after app relaunch.
    public mutating func restore(snapshot: LiveActivitySnapshot, staleDate: Date?, now: Date = Date()) -> LiveActivityEffect {
        if snapshot.phase.isTerminal {
            let target = staleDate ?? snapshot.finishedAt?.addingTimeInterval(LiveActivitySnapshot.completionDisplayDuration) ?? now
            if target <= now { clearAll(); return .endImmediately(snapshot) }
            return hold(snapshot, until: min(target, now.addingTimeInterval(LiveActivitySnapshot.completionDisplayDuration)), now: now)
        }
        pendingCompletion = nil; lastSnapshot = snapshot; lastSyncedSnapshot = snapshot
        lastPushAt = staleDate?.addingTimeInterval(-Self.activeStaleInterval)
        return .none
    }

    /// Advances the lifecycle from the latest app input and current ActivityKit availability.
    public mutating func sync(
        input: LiveActivityInput, hasActiveActivity: Bool, canStartActivity: Bool,
        allowDeferredDismissal: Bool = true, activityIsStale: Bool = false, now: Date = Date()
    ) -> LiveActivityEffect {
        guard let snapshot = LiveActivitySnapshot.derive(from: input, previous: lastSnapshot, now: now) else {
            if pendingCompletion != nil {
                if hasActiveActivity { return .none }
                clearAll(); return .none
            }
            clearAll()
            return hasActiveActivity ? .endImmediately(nil) : .none
        }

        if snapshot.phase.isTerminal {
            let dismissAt = now.addingTimeInterval(LiveActivitySnapshot.completionDisplayDuration)
            guard hasActiveActivity else { clearAll(); return .none }
            if allowDeferredDismissal { return hold(snapshot, until: dismissAt, now: now) }
            generation &+= 1; clearAll()
            return .endAfter(snapshot, dismissAt: dismissAt)
        }

        if pendingCompletion != nil { generation &+= 1; pendingCompletion = nil }
        lastSnapshot = snapshot
        if hasActiveActivity {
            let needsStaleRefresh = activityIsStale || lastPushAt.map { now.timeIntervalSince($0) >= Self.staleRefreshInterval } ?? true
            guard lastSyncedSnapshot != snapshot || needsStaleRefresh else { return .none }
            lastSyncedSnapshot = snapshot; lastPushAt = now
            return .update(snapshot)
        }
        guard canStartActivity else { return .none }
        lastSyncedSnapshot = snapshot; lastPushAt = now
        return .start(snapshot)
    }

    /// Finalizes the Live Activity when the 10-second completion timer expires without re-activation.
    public mutating func completionTimerFired(generation firedGeneration: UInt64) -> LiveActivityEffect {
        guard let pending = pendingCompletion, pending.generation == firedGeneration else { return .none }
        clearAll()
        return .endImmediately(pending.snapshot)
    }

    /// Transfers a pending completion hold to ActivityKit's system dismissal policy before suspension.
    public mutating func handOffCompletionToSystem(now: Date = Date()) -> LiveActivityEffect {
        guard let pending = pendingCompletion else { return .none }
        clearAll(); generation &+= 1
        return pending.dismissAt <= now ? .endImmediately(pending.snapshot) : .endAfter(pending.snapshot, dismissAt: pending.dismissAt)
    }

    public mutating func markStartFailed() { lastSyncedSnapshot = nil; lastPushAt = nil }
    public mutating func reset() { generation &+= 1; clearAll() }
}

/// Formats a live tool call into a specific, compact action string for the Live Activity.
public func liveToolDetail(name: String, summary: String = "", command: String = "") -> String {
    let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmedName.isEmpty else { return "" }

    let rawArg = !summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? summary : command
    let cleanArg = cleanLiveLine(rawArg, limit: 56)
    let arg = (cleanArg.hasPrefix("{") || cleanArg.hasPrefix("[")) ? "" : cleanArg

    switch trimmedName {
    case "Bash", "run_command":
        return arg.isEmpty ? "Running a command" : "Running: \(arg)"
    case "Read", "read_file", "view_file":
        let file = shortPathLabel(arg)
        return file.isEmpty ? "Reading a file" : "Reading \(file)"
    case "Edit", "Write", "MultiEdit", "NotebookEdit", "edit_file", "write_file":
        let file = shortPathLabel(arg)
        return file.isEmpty ? "Editing a file" : "Editing \(file)"
    case "Grep", "Glob", "grep_search", "find_by_name":
        return arg.isEmpty ? "Searching files" : "Searching \(arg)"
    case "WebSearch", "search_web":
        return arg.isEmpty ? "Searching the web" : "Searching \(arg)"
    case "WebFetch":
        let target = shortURLLabel(arg)
        return target.isEmpty ? "Opening a page" : "Opening \(target)"
    case "Agent", "Task":
        return arg.isEmpty ? "Running a subagent" : "Subagent: \(arg)"
    case "TodoWrite", "TaskCreate", "TaskUpdate", "TaskList", "TaskGet":
        return "Updating steps"
    default:
        let base = doingPhrase(trimmedName)
        return arg.isEmpty ? base : "\(base): \(arg)"
    }
}

private func shortPathLabel(_ raw: String) -> String {
    guard !raw.isEmpty else { return "" }
    if raw.contains("/") {
        let base = URL(fileURLWithPath: raw).lastPathComponent
        if !base.isEmpty && base != "/" {
            return cleanLiveLine(base, limit: 40)
        }
    }
    return cleanLiveLine(raw, limit: 40)
}

private func shortURLLabel(_ raw: String) -> String {
    guard !raw.isEmpty else { return "" }
    var s = raw
    if s.hasPrefix("https://") {
        s = String(s.dropFirst("https://".count))
    } else if s.hasPrefix("http://") {
        s = String(s.dropFirst("http://".count))
    }
    if s.hasPrefix("www.") {
        s = String(s.dropFirst("www.".count))
    }
    return cleanLiveLine(s, limit: 44)
}

/// Collapses whitespace to one trimmed line and caps length to keep ActivityKit payloads small.
private func cleanLiveLine(_ raw: String, limit: Int) -> String {
    let lines = raw.components(separatedBy: .newlines)
    var first = ""
    for line in lines {
        let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            first = trimmed
            break
        }
    }
    if first.isEmpty { return "" }
    let collapsed = first.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
    if collapsed.count <= limit {
        return collapsed
    }
    let idx = collapsed.index(collapsed.startIndex, offsetBy: max(1, limit - 1))
    return String(collapsed[..<idx]).trimmingCharacters(in: .whitespaces) + "\u{2026}"
}
