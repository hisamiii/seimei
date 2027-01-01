import SeimeiKit
import SwiftUI

/// Unified row model for agents and user terminal sessions on the Agents screen.
private enum AgentListItem: Identifiable, Equatable {
    case worker(WorkerInfo)
    case session(SessionInfo)

    var id: String { switch self { case .worker(let w): return "w-\(w.id)"; case .session(let s): return "s-\(s.pid)" } }
    var name: String { switch self { case .worker(let w): return w.name; case .session(let s): return s.name } }
    var project: String { switch self { case .worker(let w): return w.project; case .session(let s): return s.project } }
    var groupProject: String {
        switch self {
        case .worker(let w): return !w.workspaceName.isEmpty ? w.workspaceName : (w.project.isEmpty ? "General" : w.project)
        case .session(let s): return s.project.isEmpty ? "General" : s.project
        }
    }
    var updated: Double { switch self { case .worker(let w): return w.updated; case .session(let s): return s.updated } }
    var archived: Bool { switch self { case .worker(let w): return w.archived; case .session(let s): return s.archived } }
    var failed: Bool { if case .worker(let w) = self { return w.state == "failed" }; return false }
    var isSession: Bool { if case .session = self { return true }; return false }
    var quiet: Bool { if case .worker(let w) = self { return w.quiet }; return false }

    var line: String {
        switch self {
        case .worker(let w):
            if w.state == "asking" && !w.question.isEmpty { return w.question }
            if w.isActive && !w.doing.isEmpty { return w.doing }
            return w.summary.isEmpty ? w.task : w.summary
        case .session(let s):
            if !s.waitingText.isEmpty { return s.waitingText }
            if !s.waitingFor.isEmpty { return "Waiting for \(s.waitingFor)" }
            if s.uiState == "work" && !s.doing.isEmpty { return s.doing }
            return s.reach ?? (s.status.isEmpty ? "idle" : s.status)
        }
    }

    var uiState: String {
        switch self {
        case .worker(let w):
            return w.state == "asking" ? "ask" : ((w.state == "running" || w.state == "starting") ? "work" : "done")
        case .session(let s): return s.uiState
        }
    }
}

/// Shikigami and user terminal sessions list matching Android's AgentsTab.
struct AgentsView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var showAllDone = false
    @State private var showArchive = false
    @State private var archiveQuery = ""

    private var allWorkersList: [WorkerInfo] {
        guard let all = model.allWorkers else { return model.workers }
        var byId = Dictionary(uniqueKeysWithValues: all.map { ($0.id, $0) })
        for w in model.workers { byId[w.id] = w }
        return Array(byId.values)
    }

    private var activeItems: [AgentListItem] {
        model.workers.filter { $0.isActive && !$0.archived }.map(AgentListItem.worker)
            + model.sessions.filter { !$0.archived }.map(AgentListItem.session)
    }

    private var finished: [AgentListItem] {
        allWorkersList.filter { !$0.isActive && !$0.archived && $0.state != "released" }
            .sorted { $0.updated > $1.updated }.map(AgentListItem.worker)
    }

    private var archivedItems: [AgentListItem] {
        let ws = allWorkersList.filter { $0.archived && !$0.isActive && $0.state != "released" }.map(AgentListItem.worker)
        let ss = model.sessions.filter(\.archived).map(AgentListItem.session)
        return (ws + ss).sorted { $0.updated > $1.updated }
    }

    private struct AgentProjectGroup: Identifiable {
        let name: String
        let items: [AgentListItem]
        let active: Int
        let latest: Double
        let isOther: Bool
        var id: String { name }
    }

    private static func rank(_ item: AgentListItem) -> Int {
        if item.failed { return 1 }
        switch item.uiState {
        case "ask": return 0
        case "work": return 2
        case "idle": return 3
        default: return 4
        }
    }

    private var groupedItems: [AgentProjectGroup] {
        let live = activeItems
        let shownDone = showAllDone ? finished : Array(finished.prefix(15))
        let all = (live + shownDone).filter { !$0.archived }
        var order: [String] = []
        var grouped: [String: [AgentListItem]] = [:]
        for item in all {
            let name = item.groupProject
            if grouped[name] == nil { order.append(name) }
            grouped[name, default: []].append(item)
        }
        return order.map { name in
            let list = (grouped[name] ?? []).sorted {
                let (l, r) = (Self.rank($0), Self.rank($1))
                return l != r ? l < r : $0.updated > $1.updated
            }
            let active = list.filter { $0.uiState == "ask" || $0.uiState == "work" }.count
            return AgentProjectGroup(
                name: name, items: list, active: active,
                latest: list.map(\.updated).max() ?? 0, isOther: name == "General"
            )
        }.sorted { a, b in
            if a.isOther != b.isOther { return !a.isOther }
            if (a.active > 0) != (b.active > 0) { return a.active > 0 }
            if a.active != b.active { return a.active > b.active }
            if a.latest != b.latest { return a.latest > b.latest }
            return a.name.localizedCaseInsensitiveCompare(b.name) == .orderedAscending
        }
    }

    var body: some View { if showArchive { archiveList } else { mainList } }

    private var mainList: some View {
        let groups = groupedItems
        let archList = archivedItems
        return ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                if groups.isEmpty && archList.isEmpty {
                    VStack(spacing: 6) {
                        Text("No agents or sessions yet").font(.headline).foregroundStyle(t.text3)
                        Text("Spawn an agent from a project to get started.").font(.footnote).foregroundStyle(t.text3)
                    }
                    .frame(maxWidth: .infinity).padding(.top, 80)
                } else {
                    ForEach(groups) { group in
                        ListGroupHeader(
                            title: group.name, color: t.text3,
                            trailing: group.active > 0 ? "\(group.active) active" : "\(group.items.count) \(group.items.count == 1 ? "agent" : "agents")"
                        )
                        ForEach(Array(group.items.enumerated()), id: \.element.id) { idx, item in
                            agentRow(item, shape: segmentShape(index: idx, count: group.items.count), warm: false, grouped: true)
                                .contextMenu {
                                    if case .worker(let w) = item, w.state != "asking", w.state != "running", w.state != "starting" {
                                        Button { model.setWorkerArchived(id: w.id, archived: true) } label: {
                                            Label("Archive", systemImage: "archivebox")
                                        }
                                    } else if case .session(let s) = item {
                                        Button { model.setSessionArchived(pid: s.pid, archived: true) } label: {
                                            Label("Archive", systemImage: "archivebox")
                                        }
                                    }
                                }
                        }
                    }
                    if !showAllDone && finished.count > 15 {
                        Button { withAnimation(Motion.spring) { showAllDone = true } } label: {
                            Text("Show all \(finished.count)").font(.subheadline.weight(.medium)).foregroundStyle(t.primary)
                                .frame(maxWidth: .infinity, minHeight: 40).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                    if !archList.isEmpty {
                        ArchivedSectionRow(subtitle: "\(archList.count) agent\(archList.count == 1 ? "" : "s") and session\(archList.count == 1 ? "" : "s")") {
                            withAnimation(Motion.snappy) { showArchive = true }
                        }
                        .padding(.top, 12)
                    }
                }
            }
            .padding(.horizontal, 12).padding(.bottom, 24)
            .animation(Motion.spring, value: model.workers.map(\.id))
            .animation(Motion.spring, value: model.sessions.map(\.pid))
        }
        .background(t.surfaceLow)
        .refreshable { await model.refreshWorkers() }
        .task { await model.refreshWorkers() }
    }

    private var archiveList: some View {
        let q = archiveQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let hits = q.isEmpty ? archivedItems : archivedItems.filter {
            $0.name.lowercased().contains(q) || $0.project.lowercased().contains(q) || $0.line.lowercased().contains(q)
        }
        return ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                ArchiveSearchHeader(query: $archiveQuery, totalCount: archivedItems.count, hitCount: hits.count) {
                    withAnimation(Motion.snappy) { showArchive = false; archiveQuery = "" }
                }
                if hits.isEmpty {
                    Text(q.isEmpty ? "Nothing archived. Idle ones move here after 12 hours." : "No matches")
                        .font(.system(size: 14)).foregroundStyle(t.text3).frame(maxWidth: .infinity).padding(.top, 32)
                } else {
                    ForEach(Array(hits.enumerated()), id: \.element.id) { idx, item in
                        agentRow(item, shape: segmentShape(index: idx, count: hits.count), warm: false)
                            .contextMenu {
                                Button {
                                    switch item {
                                    case .worker(let w): model.setWorkerArchived(id: w.id, archived: false)
                                    case .session(let s): model.setSessionArchived(pid: s.pid, archived: false)
                                    }
                                } label: { Label("Unarchive", systemImage: "tray.and.arrow.up") }
                            }
                    }
                }
            }
            .padding(.horizontal, 12).padding(.bottom, 24)
        }
        .background(t.surfaceLow)
    }

    private func agentRow(_ item: AgentListItem, shape: UnevenRoundedRectangle, warm: Bool, grouped: Bool = false) -> some View {
        Button {
            switch item {
            case .worker(let w): model.openWorker(w.id)
            case .session(let s): model.openSession(s.pid)
            }
        } label: {
            HStack(spacing: 12) {
                tile(for: item)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(item.name).font(.subheadline.weight(.semibold))
                            .foregroundStyle(warm ? t.onWarnContainer : t.text).lineLimit(1)
                        if !grouped && !item.project.isEmpty && item.project != item.name { chip(item.project, warm: warm) }
                        if item.quiet { chip("Quiet", warm: warm) }
                        Spacer(minLength: 4)
                        if item.updated > 0 {
                            Text(item.uiState == "done" ? whenText(item.updated) : shortAge(item.updated))
                                .font(.caption2.monospacedDigit())
                                .foregroundStyle(warm ? t.onWarnContainer.opacity(0.75) : t.text3)
                        }
                    }
                    if !item.line.isEmpty {
                        Text(item.line).font(.footnote)
                            .foregroundStyle(warm ? t.onWarnContainer.opacity(0.85) : t.text3).lineLimit(2)
                    }
                }
            }
            .padding(.horizontal, 12).padding(.vertical, 12).frame(maxWidth: .infinity, alignment: .leading)
            .background(warm ? t.warnContainer : t.container, in: shape).contentShape(shape)
        }
        .buttonStyle(.plain)
    }

    private func chip(_ text: String, warm: Bool) -> some View {
        Text(text).font(.caption2.weight(.medium))
            .foregroundStyle(warm ? t.onWarnContainer.opacity(0.8) : t.text3)
            .padding(.horizontal, 6).padding(.vertical, 1)
            .background(warm ? t.onWarnContainer.opacity(0.12) : t.containerHigh, in: Capsule())
            .lineLimit(1)
    }

    private func tile(for item: AgentListItem) -> some View {
        let (bg, fg, sym): (Color, Color, String) = {
            switch item.uiState {
            case "ask": return (t.warn, t.onWarn, "questionmark")
            case "work": return (t.primary, t.onPrimary, item.isSession ? "terminal" : "person.fill")
            case "idle": return (t.containerHighest, t.text2, item.isSession ? "terminal" : "clock")
            default: return item.failed ? (t.containerHigh, t.error, "exclamationmark") : (t.containerHigh, t.text2, "checkmark")
            }
        }()
        return ZStack {
            RoundedRectangle(cornerRadius: item.uiState == "done" ? 21 : 14, style: .continuous).fill(bg).frame(width: 42, height: 42)
            Image(systemName: sym).font(.system(size: 16, weight: .bold)).foregroundStyle(fg)
        }
    }
}

/// Live agent page matching Android's AgentPage (kind "worker").
struct WorkerDetailView: View {
    let workerId: String
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var showDetails = false

    private var worker: WorkerInfo? { model.worker(id: workerId) }
    private var isRunning: Bool { let s = worker?.state ?? ""; return s == "running" || s == "starting" }

    var body: some View {
        let sub = [worker?.state, worker?.model, worker?.quiet == true ? "quiet" : nil, worker?.project]
            .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", ")
        DetailTimelineView(
            kind: "worker", id: workerId, title: worker?.name ?? "Agent",
            subtitle: sub, subtitleColor: worker?.state == "asking" ? t.warn : (isRunning ? t.primary : t.text3),
            emptyText: "No events for this agent yet", composerPlaceholder: "Message \(worker?.name ?? "agent")",
            showComposer: true, isBusy: isRunning, showStop: true, showUnreadDot: true,
            contextPercent: worker?.contextPercent, detailsAccessibilityLabel: "Agent details",
            onOpenDetails: { showDetails = true; Task { await model.loadWorkerMetrics(id: workerId) } },
            model: model
        ) {
            EmptyView()
        } banner: {
            if let w = worker, w.state == "asking", !w.question.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("Waiting for your answer").font(.caption.weight(.semibold)).foregroundStyle(t.onWarnContainer)
                        Spacer()
                    }
                    Text(w.question).font(.system(size: 14)).foregroundStyle(t.onWarnContainer)
                }
                .padding(14).frame(maxWidth: .infinity, alignment: .leading)
                .background(t.warnContainer, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
            }
        } footer: {
            if isRunning {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small).tint(t.primary)
                    let doing = worker?.doing ?? ""
                    Text(doing.isEmpty ? "Working\u{2026}" : doing).font(.footnote).foregroundStyle(t.text3).lineLimit(1)
                }
                .padding(.vertical, 4)
            }
        }
        .sheet(isPresented: $showDetails) { if let w = worker { WorkerDetailsSheet(worker: w, model: model) } }
    }
}

private struct WorkerDetailsSheet: View {
    let worker: WorkerInfo
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    @State private var selectedModel: String
    @State private var selectedEffort: String
    @State private var selectedMode: String
    @State private var quietWakeups: Bool
    @State private var error: String?

    private static let modeOptions: [(id: String, label: String)] = [
        ("default", "Ask first"), ("acceptEdits", "Allow edits"), ("plan", "Plan first"),
        ("auto", "Auto"), ("dontAsk", "Only allowed"), ("bypassPermissions", "Bypass"),
    ]

    private var availableModels: [String] { model.modelsFor(harness: worker.harness, model: worker.model) }
    private var availableEfforts: [String] { model.effortsFor(harness: worker.harness, model: worker.model) }

    init(worker: WorkerInfo, model: Model) {
        self.worker = worker; self.model = model
        _selectedModel = State(initialValue: worker.model)
        _selectedEffort = State(initialValue: worker.effort)
        _selectedMode = State(initialValue: worker.mode.isEmpty ? "default" : worker.mode)
        _quietWakeups = State(initialValue: worker.quiet)
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    VStack(spacing: 8) {
                        DetailFactRow(label: "State", value: worker.state)
                        if !worker.harness.isEmpty { DetailFactRow(label: "Harness", value: worker.harness) }
                        if !worker.model.isEmpty && availableModels.isEmpty { DetailFactRow(label: "Model", value: worker.model) }
                        if !worker.cwd.isEmpty { DetailFactRow(label: "Folder", value: worker.cwd) }
                        if let pct = worker.contextPercent { DetailFactRow(label: "Context", value: "\(pct)% used") }
                        if worker.created > 0 { DetailFactRow(label: "Started", value: whenText(worker.created)) }
                        if !worker.channels.isEmpty { DetailFactRow(label: "Channels", value: worker.channels.map { "#\($0)" }.joined(separator: ", ")) }
                        if !worker.canMessage.isEmpty { DetailFactRow(label: "Linked peers", value: "\(worker.canMessage.count) linked") }
                        if let raw = model.detailMetrics {
                            let m = (raw["metrics"] as? [String: Any]) ?? raw
                            let wall = jsonDouble(m, "wall"), busy = jsonDouble(m, "busy")
                            if wall > 0 { DetailFactRow(label: "Time", value: "\(formatDuration(wall))\(busy > 0 ? " (busy \(formatDuration(busy)))" : "")") }
                            let turns = jsonInt64(m, "turns"), calls = turns > 0 ? turns : jsonInt64(m, "calls")
                            if calls > 0 { DetailFactRow(label: turns > 0 ? "Turns" : "Calls", value: "\(calls)") }
                            let usd = jsonDouble(m, "usd"), cost = usd > 0 ? usd : jsonDouble(m, "cost_usd")
                            if cost > 0 { DetailFactRow(label: "Cost", value: String(format: "$%.2f", cost)) }
                        }
                    }
                    .padding(14).background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                    if !worker.task.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Task").font(.caption.weight(.semibold)).foregroundStyle(t.text3)
                            Text(worker.task).font(.system(size: 14)).foregroundStyle(t.text)
                        }
                        .padding(14).frame(maxWidth: .infinity, alignment: .leading)
                        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    }

                    if !availableModels.isEmpty || !availableEfforts.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(availableEfforts.isEmpty ? "Model" : (availableModels.isEmpty ? "Effort" : "Model & effort"))
                                .font(.caption.weight(.semibold)).foregroundStyle(t.text2)
                            if !availableModels.isEmpty {
                                OptionPillGrid(options: availableModels.map { ($0, $0) }, selected: selectedModel, maxCols: 2) { m in
                                    selectedModel = m
                                    Task { error = await model.workerTune(id: worker.id, model: m) }
                                }
                            }
                            if !availableEfforts.isEmpty {
                                OptionPillGrid(options: availableEfforts.map { ($0, $0) }, selected: selectedEffort, maxCols: 3) { ef in
                                    selectedEffort = ef
                                    Task { error = await model.workerTune(id: worker.id, effort: ef) }
                                }
                            }
                        }
                    }

                    VStack(alignment: .leading, spacing: 8) {
                        Text("Permission mode").font(.caption.weight(.semibold)).foregroundStyle(t.text2)
                        OptionPillGrid(options: Self.modeOptions, selected: selectedMode, maxCols: 2) { id in
                            selectedMode = id
                            Task { error = await model.workerTune(id: worker.id, mode: id) }
                        }
                    }

                    Toggle(isOn: Binding(get: { quietWakeups }, set: { next in
                        quietWakeups = next; Task { error = await model.workerTune(id: worker.id, quiet: next) }
                    })) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Quiet wakeups").font(.system(size: 14, weight: .medium)).foregroundStyle(t.text)
                            Text("Mute dispatcher notifications when this agent finishes").font(.caption).foregroundStyle(t.text3)
                        }
                    }
                    .tint(t.primary).padding(14)
                    .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                    if worker.isActive {
                        Button { model.stopDetail(kind: "worker", id: worker.id); dismiss() } label: {
                            Label("Stop agent", systemImage: "stop.circle").font(.system(size: 15, weight: .semibold))
                                .foregroundStyle(t.onErrorContainer).frame(maxWidth: .infinity).frame(height: 46)
                                .background(t.errorContainer, in: Capsule()).contentShape(Capsule())
                        }
                        .buttonStyle(.plain)
                    } else {
                        Button { dismiss(); model.setWorkerArchived(id: worker.id, archived: !worker.archived) } label: {
                            Label(worker.archived ? "Unarchive" : "Archive", systemImage: "archivebox").font(.system(size: 15, weight: .medium))
                                .foregroundStyle(t.onTonal).frame(maxWidth: .infinity).frame(height: 46)
                                .background(t.tonal, in: Capsule()).contentShape(Capsule())
                        }
                        .buttonStyle(.plain)
                    }

                    if let error { Text(error).font(.caption).foregroundStyle(t.error) }
                }
                .padding(20)
            }
            .background(t.container.ignoresSafeArea())
            .navigationTitle(worker.name).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .topBarTrailing) { Button("Done") { dismiss() } } }
        }
        .presentationDetents([.medium, .large])
    }
}

/// Live user terminal session page matching Android's AgentPage (kind "session").
struct SessionDetailView: View {
    let pid: Int64
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    private var session: SessionInfo? { model.session(pid: pid) }

    var body: some View {
        let reach = model.detailReach ?? session?.reach
        let sub = [session?.project, session?.status].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", ")
        DetailTimelineView(
            kind: "session", id: "\(pid)", title: session?.name ?? "Session",
            subtitle: sub, subtitleColor: t.text3, emptyText: nil,
            composerPlaceholder: "Type into \(session?.name ?? "session")",
            showComposer: reach == nil, isBusy: session?.uiState == "work",
            showStop: session?.stoppable ?? false, showUnreadDot: false,
            contextPercent: session?.contextPercent, detailsAccessibilityLabel: "Session details",
            onOpenDetails: nil, model: model
        ) {
            EmptyView()
        } banner: {
            if let reach {
                HStack(spacing: 8) {
                    Image(systemName: "info.circle").foregroundStyle(t.text3)
                    Text(reach).font(.caption).foregroundStyle(t.text2)
                }
                .padding(12).frame(maxWidth: .infinity, alignment: .leading)
                .background(t.container, in: RoundedRectangle(cornerRadius: 14))
            }
        } footer: {
            if (model.detailLiveTool?.isEmpty == false) || !model.detailLiveLines.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        ProgressView().controlSize(.mini).tint(t.primary)
                        Text(model.detailLiveTool ?? "Running").font(.caption.weight(.semibold)).foregroundStyle(t.primary)
                        if let what = model.detailLiveWhat, !what.isEmpty {
                            Text(what).font(.caption.monospaced()).foregroundStyle(t.text2).lineLimit(1)
                        }
                    }
                    if !model.detailLiveLines.isEmpty {
                        Text(model.detailLiveLines.suffix(4).joined(separator: "\n"))
                            .font(.system(size: 11, design: .monospaced)).foregroundStyle(t.text3)
                    }
                }
                .padding(12).frame(maxWidth: .infinity, alignment: .leading)
                .background(t.container, in: RoundedRectangle(cornerRadius: 14))
            }
        }
    }
}
