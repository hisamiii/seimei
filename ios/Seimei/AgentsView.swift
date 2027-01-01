import SeimeiKit
import SwiftUI

private let agentsCollapsedDefaultsKey = "agentsCollapsedOverrides"

private func loadAgentCollapsed() -> [String: Bool] {
    (UserDefaults.standard.dictionary(forKey: agentsCollapsedDefaultsKey) as? [String: Bool]) ?? [:]
}

/// Grouped Agents view: Project | Swarm | Status, static health strips, Lead -> Children, inline Peek, and bulk toolbar.
struct AgentsView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @AppStorage("agentsView") private var viewRaw = AgentsViewMode.project.rawValue
    @State private var showAllDone = false
    @State private var showArchive = false
    @State private var archiveQuery = ""
    @State private var collapsed = loadAgentCollapsed()
    @State private var selected: Set<String> = []
    @State private var selecting = false
    @State private var peek: Set<String> = []
    @State private var peekOutput: [String: String] = [:]

    private var viewMode: AgentsViewMode { AgentsViewMode.stored(viewRaw) }

    private var allWorkersList: [WorkerInfo] {
        guard let all = model.allWorkers else { return model.workers }
        var byId = Dictionary(uniqueKeysWithValues: all.map { ($0.id, $0) })
        for w in model.workers { byId[w.id] = w }
        return Array(byId.values)
    }

    private var activeItems: [AgentSummary] {
        model.workers.filter { $0.isActive && !$0.archived }.map { AgentSummary(worker: $0) }
            + model.sessions.filter { !$0.archived }.map { AgentSummary(session: $0) }
    }

    private var finished: [AgentSummary] {
        allWorkersList.filter { !$0.isActive && !$0.archived && $0.state != "released" }
            .sorted { $0.updated > $1.updated }.map { AgentSummary(worker: $0) }
    }

    private var archivedItems: [AgentSummary] {
        let ws = allWorkersList.filter { $0.archived && !$0.isActive && $0.state != "released" }.map { AgentSummary(worker: $0) }
        let ss = model.sessions.filter(\.archived).map { AgentSummary(session: $0) }
        return (ws + ss).sorted { $0.updated > $1.updated }
    }

    var body: some View { if showArchive { archiveList } else { mainList } }

    private var mainList: some View {
        let roster = AgentRoster.visible(active: activeItems, finished: finished, showAllDone: showAllDone)
        let rows = roster.rows
        let groups = AgentGrouping.groups(rows, view: viewMode)
        let archList = archivedItems
        let selectedRows = rows.filter { selected.contains($0.key) }
        return ZStack(alignment: .bottom) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    header
                    if rows.isEmpty && archList.isEmpty {
                        VStack(spacing: 6) {
                            Text("No agents or sessions yet").font(.headline).foregroundStyle(t.text3)
                            Text("Spawn an agent from a project to get started.").font(.footnote).foregroundStyle(t.text3)
                        }
                        .frame(maxWidth: .infinity).padding(.top, 80)
                    } else {
                        if viewMode == .status {
                            if !rows.isEmpty {
                                statusHead(rows)
                                ForEach(Array(rows.enumerated()), id: \.element.key) { idx, item in
                                    agentRow(item, shape: segmentShape(index: idx, count: rows.count, outer: 16, inner: 4))
                                }
                            }
                        } else {
                            ForEach(groups) { group in groupSection(group) }
                        }
                        if roster.hiddenDone > 0 {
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
                .padding(.horizontal, 12)
                .padding(.bottom, selected.isEmpty ? 24 : 96)
            }
            .refreshable { await model.refreshWorkers() }
            .task { await model.refreshWorkers() }
            if !selectedRows.isEmpty {
                agentToolbar(selectedRows).padding(.bottom, 12)
            }
        }
        .background(t.surfaceLow)
    }

    private var header: some View {
        HStack(spacing: 8) {
            HStack(spacing: 2) {
                ForEach(Array(AgentsViewMode.allCases.enumerated()), id: \.element.id) { idx, mode in
                    let on = viewMode == mode
                    Button {
                        viewRaw = mode.rawValue
                        selecting = false
                        selected.removeAll()
                    } label: {
                        Text(mode.label).font(.subheadline.weight(on ? .semibold : .medium))
                            .foregroundStyle(on ? t.onPrimaryContainer : t.text2)
                            .frame(maxWidth: .infinity, minHeight: 40)
                            .background(on ? t.primaryContainer : t.containerHigh, in: segmentShape(index: idx, count: 3, outer: 16, inner: 4))
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(on ? .isSelected : [])
                }
            }
            .frame(maxWidth: .infinity)
            Button {
                selecting.toggle()
                if !selecting { selected.removeAll() }
            } label: {
                Image(systemName: selecting ? "checkmark" : "checklist")
                    .font(.system(size: 16, weight: .semibold)).foregroundStyle(selecting ? t.onPrimaryContainer : t.text2)
                    .frame(width: 48, height: 48)
                    .background(selecting ? t.primaryContainer : t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(selecting ? "Done selecting" : "Select agents")
        }
        .padding(.top, 4).padding(.bottom, 6)
    }

    private func statusHead(_ rows: [AgentSummary]) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            healthPills(rows)
            healthStrip(rows)
        }
        .padding(.horizontal, 4).padding(.vertical, 6)
    }

    private func groupSection(_ group: AgentGroup) -> some View {
        let key = "\(viewMode.rawValue):\(group.key)"
        let open = collapsed[key].map { !$0 } ?? group.autoExpand
        let tree = group.tree
        let nodes = tree.flattened
        return VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 4) {
                Button {
                    let nextOpen = !open
                    collapsed[key] = !nextOpen
                    UserDefaults.standard.set(collapsed, forKey: agentsCollapsedDefaultsKey)
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(t.text3)
                            .rotationEffect(.degrees(open ? 90 : 0))
                        VStack(alignment: .leading, spacing: 1) {
                            Text(group.title).font(.system(size: 14, weight: .semibold)).foregroundStyle(t.text2).lineLimit(1)
                            if !group.subtitle.isEmpty {
                                Text(group.subtitle).font(.caption2).foregroundStyle(t.text3).lineLimit(1)
                            }
                        }
                        Spacer(minLength: 4)
                        healthPills(group.rows)
                    }
                    .padding(.leading, 4).padding(.trailing, 4).frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("\(group.title), \(group.rows.count)")
                Button {
                    selecting = true
                    for row in group.rows { selected.insert(row.key) }
                } label: {
                    Image(systemName: "checklist").font(.system(size: 15, weight: .semibold)).foregroundStyle(t.text3)
                        .frame(width: 40, height: 40).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Select group \(group.title)")
            }
            healthStrip(group.rows)
            if open {
                ForEach(Array(nodes.enumerated()), id: \.element.id) { idx, node in
                    agentRow(
                        node.row,
                        shape: segmentShape(index: idx, count: nodes.count, outer: 16, inner: 4),
                        lead: tree.isLead(node.row), child: node.isChild,
                        childrenCount: tree.childCount(of: node.row)
                    )
                }
            }
        }
        .padding(.bottom, 8)
    }

    private func healthPills(_ rows: [AgentSummary]) -> some View {
        let h = AgentHealth(rows: rows)
        let defs: [(count: Int, label: String, bg: Color, fg: Color)] = [
            (h.ask, "ask", t.warnContainer, t.onWarnContainer),
            (h.failed, "fail", t.errorContainer, t.onErrorContainer),
            (h.run, "run", t.primaryContainer, t.onPrimaryContainer),
            (h.idle, "idle", t.containerHigh, t.text3),
            (h.done, "ok", t.okContainer, t.onOkContainer),
        ]
        return HStack(spacing: 4) {
            ForEach(Array(defs.enumerated()), id: \.offset) { _, d in
                if d.count > 0 {
                    Text("\(d.count) \(d.label)").font(.caption2.weight(.semibold).monospacedDigit())
                        .foregroundStyle(d.fg).padding(.horizontal, 7).padding(.vertical, 1)
                        .background(d.bg, in: Capsule()).lineLimit(1)
                }
            }
        }
    }

    private func healthStrip(_ rows: [AgentSummary]) -> some View {
        let h = AgentHealth(rows: rows)
        let segments = [(h.ask, t.warn), (h.failed, t.error), (h.run, t.primary), (h.idle, t.outline), (h.done, t.ok)].filter { $0.0 > 0 }
        return GeometryReader { geo in
            let gap = CGFloat(max(0, segments.count - 1)) * 2
            let usable = max(0, geo.size.width - gap)
            HStack(spacing: 2) {
                ForEach(Array(segments.enumerated()), id: \.offset) { _, seg in
                    RoundedRectangle(cornerRadius: 2, style: .continuous).fill(seg.1)
                        .frame(width: usable * CGFloat(seg.0) / CGFloat(max(1, h.total)))
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
        }
        .frame(height: 4)
        .background(t.containerHigh, in: Capsule())
        .clipShape(Capsule())
        .accessibilityLabel("\(h.ask) asks, \(h.failed) failed, \(h.run) running, \(h.idle) idle, \(h.done) done")
    }

    @ViewBuilder
    private func agentRow(
        _ item: AgentSummary, shape: UnevenRoundedRectangle, lead: Bool = false,
        child: Bool = false, childrenCount: Int = 0, isArch: Bool = false
    ) -> some View {
        let selectedOn = !isArch && selected.contains(item.key)
        let showSelect = !isArch && (selecting || !selected.isEmpty)
        let isPeeking = !isArch && peek.contains(item.key)
        let bg: Color = selectedOn ? t.primaryContainer : (item.isAsk ? t.warnContainer : (item.isFailed ? t.errorContainer : t.container))
        let nameFg: Color = selectedOn ? t.onPrimaryContainer : (item.isAsk ? t.onWarnContainer : (item.isFailed ? t.onErrorContainer : (item.uiState == "done" ? t.text2 : t.text)))
        let lineFg: Color = selectedOn ? t.onPrimaryContainer.opacity(0.85) : (item.isAsk ? t.onWarnContainer.opacity(0.85) : (item.isFailed ? t.onErrorContainer.opacity(0.85) : (item.uiState == "work" ? t.text : t.text3)))
        let meta = [
            item.quiet ? "Quiet" : "", item.cohort.isEmpty ? "" : "cohort \(item.cohort)",
            childrenCount > 0 ? "\(childrenCount) \(childrenCount == 1 ? "child" : "children")" : "",
        ].filter { !$0.isEmpty }
        let row = HStack(spacing: 0) {
            if child {
                ZStack { RoundedRectangle(cornerRadius: 1).fill(t.outline.opacity(0.7)).frame(width: 2) }
                    .frame(width: 24).padding(.leading, 6).padding(.trailing, 4)
            }
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 8) {
                    HStack(spacing: 10) {
                        if showSelect {
                            Button { toggleSelect(item) } label: {
                                Image(systemName: selectedOn ? "checkmark" : "")
                                    .font(.caption.weight(.bold)).foregroundStyle(selectedOn ? t.onPrimary : t.text3)
                                    .frame(width: 24, height: 24)
                                    .background(selectedOn ? t.primary : t.containerHigh, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                                    .frame(width: 40, height: 40).contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(selectedOn ? "Deselect \(item.name)" : "Select \(item.name)")
                        }
                        HStack(spacing: 10) {
                            Capsule().fill(statusColor(item)).frame(width: 4, height: 32)
                            tile(item)
                            VStack(alignment: .leading, spacing: 3) {
                                HStack(spacing: 6) {
                                    Text(item.name).font(.subheadline.weight(item.isAsk || item.isFailed ? .semibold : .medium))
                                        .foregroundStyle(nameFg).lineLimit(1)
                                    if lead {
                                        Text("Lead").font(.system(size: 10, weight: .semibold)).foregroundStyle(t.onPrimaryContainer)
                                            .padding(.horizontal, 6).padding(.vertical, 1).background(t.primaryContainer, in: Capsule())
                                    }
                                    Spacer(minLength: 4)
                                    if item.updated > 0 {
                                        Text(item.uiState == "done" ? whenText(item.updated) : shortAge(item.updated))
                                            .font(.caption2.monospacedDigit()).foregroundStyle(lineFg)
                                    }
                                }
                                if !item.line.isEmpty {
                                    Text(item.line).font(.footnote).foregroundStyle(lineFg).lineLimit(item.isAsk || item.isFailed ? 2 : 1)
                                }
                                if !meta.isEmpty {
                                    Text(meta.joined(separator: ", ")).font(.caption2).foregroundStyle(lineFg).lineLimit(1)
                                }
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                        .onTapGesture {
                            if showSelect { toggleSelect(item) } else { open(item) }
                        }
                    }
                    if !isArch {
                        HStack(spacing: 4) {
                            if item.canRetry {
                                Button { model.workerRetry(id: item.id) } label: {
                                    Text("Retry").font(.caption2.weight(.semibold)).foregroundStyle(t.onErrorContainer)
                                        .padding(.horizontal, 10).frame(minHeight: 40)
                                        .background(t.errorContainer, in: Capsule()).contentShape(Capsule())
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel("Retry \(item.name)")
                            }
                            Button { togglePeek(item) } label: {
                                HStack(spacing: 4) {
                                    Text(isPeeking ? "Close" : "Peek").font(.caption.weight(.semibold))
                                    Image(systemName: "eye").font(.system(size: 11, weight: .semibold))
                                }
                                .foregroundStyle(t.text2).padding(.horizontal, 10).frame(minHeight: 40)
                                .background(t.containerHigh, in: Capsule()).contentShape(Capsule())
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(isPeeking ? "Close peek at \(item.name)" : "Peek at \(item.name)")
                        }
                    }
                }
                .padding(.horizontal, 10).padding(.vertical, 10)
                if isPeeking { peekPanel(item) }
            }
            .background(bg, in: shape)
            .contentShape(shape)
        }
        if isArch {
            row
        } else {
            row
            .contextMenu {
                if item.isWorker && !["asking", "running", "starting"].contains(item.rawState) {
                    Button { model.setWorkerArchived(id: item.id, archived: true) } label: {
                        Label("Archive", systemImage: "archivebox")
                    }
                } else if item.isSession {
                    Button { model.setSessionArchived(pid: Int64(item.id) ?? 0, archived: true) } label: {
                        Label("Archive", systemImage: "archivebox")
                    }
                }
            }
        }
    }

    private func peekPanel(_ item: AgentSummary) -> some View {
        let output = peekOutput[item.key] ?? ""
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(stateLabel(item)).font(.caption2.weight(.semibold))
                    .foregroundStyle(item.isAsk ? t.onWarnContainer : (item.isFailed ? t.onErrorContainer : t.text2))
                    .padding(.horizontal, 7).padding(.vertical, 2)
                    .background(item.isAsk ? t.warnContainer : (item.isFailed ? t.errorContainer : t.containerHigh), in: Capsule())
                Spacer(minLength: 4)
                if item.since > 0 {
                    Text("Seen \(shortAge(item.since)) ago").font(.caption2).foregroundStyle(t.text3)
                }
            }
            if !item.line.isEmpty { Text(item.line).font(.caption).foregroundStyle(t.text2).lineLimit(4) }
            if !item.summary.isEmpty && item.summary != item.line {
                Text(item.summary).font(.caption).foregroundStyle(t.text2).lineLimit(4)
            }
            if !item.card.isEmpty && item.card != item.line {
                Text(item.card).font(.caption).foregroundStyle(t.text2).lineLimit(4)
            }
            if !item.doing.isEmpty {
                Text(item.doing).font(.system(size: 11, design: .monospaced)).foregroundStyle(t.text3).lineLimit(1)
            }
            if !output.isEmpty {
                Text(output).font(.caption).foregroundStyle(t.text2).lineLimit(5)
            }
            if !item.cwd.isEmpty {
                Text(shortHome(item.cwd)).font(.system(size: 11, design: .monospaced)).foregroundStyle(t.text3).lineLimit(1)
            }
            HStack(spacing: 8) {
                if item.canRetry { peekAction("Retry") { model.workerRetry(id: item.id) } }
                if item.isSession || (item.isWorker && item.isStoppable) {
                    peekAction("Stop") { model.stopDetail(kind: item.kind.rawValue, id: item.id) }
                }
                if item.isWorker {
                    peekAction(item.quiet ? "Wake" : "Quiet") {
                        Task {
                            let next = !item.quiet
                            if let err = await model.workerTune(id: item.id, quiet: next) { model.showToast(err) }
                            else { model.showToast(next ? "Quiet on" : "Quiet off") }
                        }
                    }
                }
                peekAction("Open") { open(item) }
            }
        }
        .padding(10).frame(maxWidth: .infinity, alignment: .leading)
        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .padding(.horizontal, 12).padding(.bottom, 10)
    }

    private func peekAction(_ title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title).font(.caption.weight(.semibold)).foregroundStyle(t.onTonal)
                .padding(.horizontal, 12).frame(minHeight: 40)
                .background(t.tonal, in: Capsule()).contentShape(Capsule())
        }
        .buttonStyle(.plain)
    }

    private func agentToolbar(_ rows: [AgentSummary]) -> some View {
        let workers = rows.filter(\.isWorker)
        let allQuiet = !workers.isEmpty && workers.allSatisfy(\.quiet)
        let stoppable = rows.filter(\.isStoppable)
        let idle = rows.filter { $0.isStoppable && $0.isIdle }
        let lead = rows.first { $0.role == "lead" }
        return HStack(spacing: 2) {
            toolbarButton(allQuiet ? "Quiet on" : "Quiet", on: allQuiet) {
                guard !workers.isEmpty else { model.showToast("Select a worker to quiet"); return }
                let next = !allQuiet
                Task {
                    for worker in workers {
                        if let err = await model.workerTune(id: worker.id, quiet: next) { model.showToast(err); return }
                    }
                    model.showToast(next ? "Quiet on" : "Quiet off")
                }
            }
            toolbarButton("Peek all") {
                for item in rows {
                    peek.insert(item.key)
                    guard item.isWorker, peekOutput[item.key] == nil else { continue }
                    Task {
                        let out = await model.workerPeekOutput(id: item.id)
                        if peek.contains(item.key) { peekOutput[item.key] = out }
                    }
                }
            }
            HStack(spacing: 2) {
                Button {
                    stopMany(idle, label: "Stopped")
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "stop.fill").font(.system(size: 10, weight: .semibold))
                        Text("Stop").font(.caption.weight(.semibold))
                    }
                    .foregroundStyle(t.onErrorContainer).padding(.horizontal, 12).frame(minHeight: 44)
                    .background(t.errorContainer.opacity(idle.isEmpty ? 0.5 : 1), in: Capsule()).contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(idle.isEmpty)
                .accessibilityLabel("Stop idle")
                Menu {
                    if !idle.isEmpty {
                        Button("Stop idle") { stopMany(idle, label: "Stopped") }
                    }
                    if !stoppable.isEmpty {
                        Button("Stop all \(stoppable.count)", role: .destructive) { stopMany(stoppable, label: "Stopped") }
                    }
                    if let lead {
                        Button("Open lead") { model.openWorker(lead.id) }
                    }
                } label: {
                    Image(systemName: "chevron.down").font(.caption.weight(.semibold)).foregroundStyle(t.onErrorContainer)
                        .frame(width: 36, height: 44).background(t.errorContainer, in: Capsule()).contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("More stop actions")
            }
            Button {
                selected.removeAll(); selecting = false
            } label: {
                Image(systemName: "xmark").font(.caption.weight(.semibold)).foregroundStyle(t.text2)
                    .frame(width: 40, height: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Clear selection")
        }
        .padding(6)
        .glassSurface(in: Capsule(), tint: t.containerHighest)
        .padding(.horizontal, 8)
    }

    private func toolbarButton(_ title: String, on: Bool = false, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title).font(.caption.weight(on ? .semibold : .medium)).lineLimit(1)
                .foregroundStyle(on ? t.onPrimary : t.text2)
                .padding(.horizontal, 12).frame(minHeight: 44)
                .background(on ? t.primary : Color.clear, in: Capsule()).contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    private func stopMany(_ list: [AgentSummary], label: String) {
        guard !list.isEmpty else { model.showToast("Nothing to stop"); return }
        for item in list { model.stopDetail(kind: item.kind.rawValue, id: item.id) }
        model.showToast("\(label) \(list.count)")
    }

    private func toggleSelect(_ item: AgentSummary) {
        if selected.contains(item.key) {
            selected.remove(item.key)
            if selected.isEmpty { selecting = false }
        } else {
            selected.insert(item.key)
            selecting = true
        }
    }

    private func togglePeek(_ item: AgentSummary) {
        if peek.contains(item.key) {
            peek.remove(item.key)
            return
        }
        peek.insert(item.key)
        guard item.isWorker, peekOutput[item.key] == nil else { return }
        Task {
            let out = await model.workerPeekOutput(id: item.id)
            if peek.contains(item.key) { peekOutput[item.key] = out }
        }
    }

    private func open(_ item: AgentSummary) {
        switch item.kind {
        case .worker: model.openWorker(item.id)
        case .session: model.openSession(Int64(item.id) ?? 0)
        }
    }

    private func statusColor(_ item: AgentSummary) -> Color {
        if item.isAsk { return t.warn }
        if item.isFailed { return t.error }
        if item.uiState == "work" { return t.primary }
        if item.uiState == "idle" { return t.outline }
        return t.ok
    }

    private func stateLabel(_ item: AgentSummary) -> String {
        if item.isAsk { return "Needs you" }
        if item.isFailed { return item.rawState == "blocked" ? "Blocked" : "Failed" }
        if item.uiState == "work" { return item.rawState == "starting" ? "Starting" : "Running" }
        if item.uiState == "idle" { return "Idle" }
        return item.rawState.isEmpty ? "Done" : item.rawState.capitalized
    }

    private func shortHome(_ path: String) -> String {
        let pattern = "^/(?:home|Users)/[^/]+"
        guard let r = path.range(of: pattern, options: .regularExpression) else { return path }
        return "~" + path[r.upperBound...]
    }

    private func tile(_ item: AgentSummary) -> some View {
        let (bg, fg, sym): (Color, Color, String) = {
            if item.isAsk { return (t.warn, t.onWarn, "questionmark") }
            if item.isFailed { return (t.containerHigh, t.error, "exclamationmark") }
            switch item.uiState {
            case "work": return (t.primary, t.onPrimary, item.isSession ? "terminal" : "person.fill")
            case "idle": return (t.containerHighest, t.text2, item.isSession ? "terminal" : "clock")
            default: return item.rawState == "stopped" ? (t.containerHigh, t.text2, "stop.fill") : (t.containerHigh, t.text2, "checkmark")
            }
        }()
        return ZStack {
            RoundedRectangle(cornerRadius: item.uiState == "done" ? 20 : 14, style: .continuous).fill(bg).frame(width: 40, height: 40)
            Image(systemName: sym).font(.system(size: 15, weight: .bold)).foregroundStyle(fg)
        }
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
                    ForEach(Array(hits.enumerated()), id: \.element.key) { idx, item in
                        agentRow(item, shape: segmentShape(index: idx, count: hits.count, outer: 16, inner: 4), isArch: true)
                            .contextMenu {
                                Button {
                                    switch item.kind {
                                    case .worker: model.setWorkerArchived(id: item.id, archived: false)
                                    case .session: model.setSessionArchived(pid: Int64(item.id) ?? 0, archived: false)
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

    @State private var selectedHarness: String
    @State private var selectedModel: String
    @State private var selectedEffort: String
    @State private var selectedMode: String
    @State private var quietWakeups: Bool
    @State private var error: String?

    private static let modeOptions: [(id: String, label: String)] = [
        ("default", "Ask first"), ("acceptEdits", "Allow edits"), ("plan", "Plan first"),
        ("auto", "Auto"), ("dontAsk", "Only allowed"), ("bypassPermissions", "Bypass"),
    ]

    init(worker: WorkerInfo, model: Model) {
        self.worker = worker; self.model = model
        let harness = canonicalHarnessId(worker.harness)
        let fallback = model.harnesses.defaultHarness
        _selectedHarness = State(initialValue: harness.isEmpty ? fallback : harness)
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
                        if !worker.harness.isEmpty { DetailFactRow(label: "Harness", value: model.harnesses.label(for: worker.harness)) }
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

                    VStack(alignment: .leading, spacing: 8) {
                        Text("Model & effort").font(.caption.weight(.semibold)).foregroundStyle(t.text2)
                        HarnessPickerView(
                            model: model, harness: $selectedHarness, modelId: $selectedModel,
                            effort: $selectedEffort, account: .constant("auto"),
                            options: selectedHarness.isEmpty ? [] : [HarnessOption(id: selectedHarness, label: model.harnesses.label(for: selectedHarness))],
                            cascade: [.models, .efforts], preserveExisting: true, allowHarnessChange: false
                        ) { change in
                            guard change == .model || change == .effort else { return }
                            Task {
                                error = await model.workerTune(
                                    id: worker.id,
                                    model: change == .model && !selectedModel.isEmpty ? selectedModel : nil,
                                    effort: change == .effort && !selectedEffort.isEmpty ? selectedEffort : nil
                                )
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
