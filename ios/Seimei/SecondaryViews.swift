import SeimeiKit
import SwiftUI
import UIKit

// MARK: - Shared Native Helpers

/// Native segmented switcher (Liquid Glass on iOS 26, native segmented control on iOS 17-25).
private struct SegmentedSwitch<Value: Hashable>: View {
    let options: [(value: Value, label: String)]
    @Binding var selection: Value

    var body: some View {
        Picker("", selection: $selection) {
            ForEach(Array(options.enumerated()), id: \.offset) { _, opt in
                Text(opt.label).tag(opt.value)
            }
        }
        .pickerStyle(.segmented)
        .labelsHidden()
    }
}

private struct EmptyStateView: View {
    let title: String
    var subtitle: String = ""
    @Environment(\.tokens) private var t
    var body: some View {
        VStack(spacing: 6) {
            Text(title).font(.system(size: 16, weight: .medium)).foregroundStyle(t.text)
            if !subtitle.isEmpty {
                Text(subtitle).font(.system(size: 14)).foregroundStyle(t.text3).multilineTextAlignment(.center)
            }
        }
        .frame(maxWidth: .infinity).padding(.horizontal, 32).padding(.top, 72)
    }
}

private struct SheetShell<Content: View>: View {
    let title: String
    let detents: Set<PresentationDetent>
    @ViewBuilder let content: () -> Content
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            content()
                .background(t.container.ignoresSafeArea())
                .navigationTitle(title).navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .topBarTrailing) { Button("Done") { dismiss() } } }
        }
        .presentationDetents(detents)
    }
}

private func groupByDay<T>(_ items: [T], fallback: String, time: (T) -> Double) -> [(label: String, items: [T])] {
    var order: [String] = [], map: [String: [T]] = [:]
    for item in items {
        let ts = time(item), lbl = ts > 0 ? dayLabel(ts) : fallback
        if map[lbl] == nil { order.append(lbl) }
        map[lbl, default: []].append(item)
    }
    return order.map { ($0, map[$0] ?? []) }
}

// MARK: - Tasks (Now / All / Watches)

struct TasksView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var openProjects: Set<String> = []
    @State private var doneShown: Set<String> = []
    @State private var pausedShown = false
    @State private var moreMine = false
    @State private var showArchive = false
    @State private var archiveQuery = ""

    var body: some View {
        if showArchive {
            taskArchiveView
        } else {
            VStack(spacing: 0) {
                SegmentedSwitch(
                    options: [("now", "Now"), ("all", "All"), ("watches", "Watches")],
                    selection: $model.tasksFilter
                )
                .padding(.horizontal, 16).padding(.vertical, 8)
                if model.tasksFilter == "watches" {
                    WatchesView(model: model)
                } else {
                    mainBoard
                }
            }
            .background(t.surfaceLow)
            .task(id: model.tasksFilter) {
                if model.tasksFilter != "watches" { await model.refreshTasks() }
            }
        }
    }

    private var mainBoard: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                if model.tasksFilter == "now" {
                    if let board = model.taskBoard { nowContent(board.now()) }
                    else { loadingText }
                } else if let board = model.taskBoard {
                    if board.tasks.isEmpty && board.archived == 0 {
                        Text("No tasks on the board yet.").font(.subheadline).foregroundStyle(t.text3)
                            .frame(maxWidth: .infinity).padding(.top, 80)
                    } else {
                        allContent(board)
                    }
                } else {
                    loadingText
                }
            }
            .padding(.horizontal, 16).padding(.top, 4).padding(.bottom, 24)
            .animation(Motion.spring, value: model.taskBoard?.tasks.count ?? 0)
        }
        .refreshable { await model.refreshTasks() }
    }

    private var loadingText: some View {
        Text("Loading the board\u{2026}")
            .font(.subheadline).foregroundStyle(t.text3).frame(maxWidth: .infinity).padding(.top, 80)
    }

    @ViewBuilder
    private func nowContent(_ now: TaskNow) -> some View {
        if now.needsCount > 0 {
            taskGroupHeader("Needs you", count: now.needsCount, color: t.warn)
            let mineShown = moreMine ? now.mine : Array(now.mine.prefix(1))
            let rows: [(TaskItem, String, String)] =
                now.asks.map { ($0, "ask", taskSubtitle($0, suffix: "question", includeProject: true)) }
                + now.review.map { ($0, "review", taskSubtitle($0, suffix: "review", includeProject: true)) }
                + mineShown.map { ($0, "you", "your task") }
            let extraMine = now.mine.count - mineShown.count, total = rows.count + (extraMine > 0 ? 1 : 0)
            ForEach(Array(rows.enumerated()), id: \.element.0.id) { idx, e in
                taskCard(e.0, kind: e.1, sub: e.2, shape: segmentShape(index: idx, count: total, outer: 28, inner: 8), warm: true, showBar: false)
            }
            if extraMine > 0 {
                let s = segmentShape(index: total - 1, count: total, outer: 28, inner: 8)
                Button { withAnimation(Motion.spring) { moreMine = true } } label: {
                    Text("\(extraMine) more of yours").font(.subheadline.weight(.medium)).foregroundStyle(t.onWarnContainer)
                        .frame(maxWidth: .infinity).padding(.vertical, 12).background(t.warnContainer, in: s).contentShape(s)
                }.buttonStyle(.plain)
            }
        } else {
            HStack(spacing: 12) {
                Image(systemName: "checkmark.circle.fill").font(.system(size: 22)).foregroundStyle(t.ok)
                VStack(alignment: .leading, spacing: 2) {
                    Text("All clear").font(.headline).foregroundStyle(t.text)
                    Text("Nothing waiting on you right now").font(.footnote).foregroundStyle(t.text3)
                }
                Spacer()
            }
            .padding(16).background(t.container, in: RoundedRectangle(cornerRadius: 24, style: .continuous)).padding(.top, 10)
        }

        if !now.running.isEmpty {
            taskGroupHeader("Running", count: now.running.count, color: t.primary)
            ForEach(Array(now.running.enumerated()), id: \.element.id) { idx, item in
                taskCard(item, kind: "run", sub: taskSubtitle(item, suffix: item.currentStep, includeProject: true),
                         shape: segmentShape(index: idx, count: now.running.count), warm: false, showBar: true)
            }
        }
        if !now.next.isEmpty {
            taskGroupHeader("Up next", count: nil, color: t.text2)
            ForEach(Array(now.next.enumerated()), id: \.element.id) { idx, item in
                taskCard(item, kind: "open", sub: item.owner, shape: segmentShape(index: idx, count: now.next.count), warm: false, showBar: false)
            }
        }
    }

    @ViewBuilder
    private func allContent(_ board: TaskBoard) -> some View {
        let activeProjects = board.projects.filter { !$0.paused }, pausedProjects = board.projects.filter(\.paused)
        ForEach(activeProjects) { projectBlock($0, nextIds: board.nextIds).padding(.top, 8) }
        if !pausedProjects.isEmpty {
            Button { withAnimation(Motion.spring) { pausedShown.toggle() } } label: {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(pausedProjects.count == 1 ? "1 paused project" : "\(pausedProjects.count) paused projects")
                            .font(.subheadline.weight(.medium)).foregroundStyle(t.text2)
                        Text(pausedProjects.map(\.name).joined(separator: ", ")).font(.caption).foregroundStyle(t.text3).lineLimit(1)
                    }
                    Spacer()
                    Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(t.text3)
                        .rotationEffect(.degrees(pausedShown ? 90 : 0))
                }
                .padding(14).background(t.container, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                .contentShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
            }.buttonStyle(.plain).padding(.top, 12)
            if pausedShown { ForEach(pausedProjects) { projectBlock($0, nextIds: board.nextIds).padding(.top, 6) } }
        }
        let doneTotal = board.done.count + board.archived
        if doneTotal > 0 {
            let sub = board.folded.isEmpty ? "\(doneTotal) done" : "\(board.folded.joined(separator: ", ")): all done"
            ArchivedSectionRow(subtitle: sub) {
                withAnimation(Motion.snappy) { showArchive = true }
                Task { await model.refreshTaskArchive() }
            }.padding(.top, 12)
        }
    }

    private func projectBlock(_ proj: TaskProject, nextIds: Set<String>) -> some View {
        let isOpen = openProjects.contains(proj.name), showDone = doneShown.contains(proj.name)
        let doneRows = showDone ? Array(proj.done.reversed()) : []
        let rowCount = 1 + (isOpen ? (proj.done.isEmpty ? 0 : 1) + doneRows.count + proj.live.count : 0)
        return VStack(spacing: 2) {
            let hs = segmentShape(index: 0, count: rowCount)
            Button {
                withAnimation(Motion.spring) { if isOpen { openProjects.remove(proj.name) } else { openProjects.insert(proj.name) } }
            } label: {
                HStack(spacing: 12) {
                    Image(systemName: "folder").font(.system(size: 14, weight: .semibold)).foregroundStyle(t.text3).frame(width: 18)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(proj.name).font(.headline).foregroundStyle(t.text)
                        if !proj.summaryParts.isEmpty {
                            Text(proj.summaryParts.map(\.text).joined(separator: ", "))
                                .font(.caption).foregroundStyle(t.text3).lineLimit(1)
                        }
                    }
                    Spacer()
                    Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(t.text3)
                        .rotationEffect(.degrees(isOpen ? 90 : 0))
                }
                .padding(.horizontal, 14).padding(.vertical, 13).background(t.container, in: hs).contentShape(hs)
            }.buttonStyle(.plain)

            if isOpen {
                if !proj.done.isEmpty {
                    let fs = segmentShape(index: 1, count: rowCount)
                    Button { withAnimation(Motion.spring) { if showDone { doneShown.remove(proj.name) } else { doneShown.insert(proj.name) } } } label: {
                        HStack { Text(showDone ? "Hide done" : "\(proj.done.count) done").font(.caption.weight(.medium)).foregroundStyle(t.text3); Spacer() }
                            .padding(.horizontal, 18).padding(.vertical, 9).background(t.container, in: fs).contentShape(fs)
                    }.buttonStyle(.plain)
                }
                let baseDone = proj.done.isEmpty ? 1 : 2
                ForEach(Array(doneRows.enumerated()), id: \.element.id) { idx, item in
                    taskCard(item, kind: "done", sub: taskSubtitle(item, suffix: "done", includeProject: false),
                             shape: segmentShape(index: baseDone + idx, count: rowCount), warm: false, showBar: false)
                }
                let baseLive = baseDone + doneRows.count
                ForEach(Array(proj.live.enumerated()), id: \.element.id) { idx, item in
                    let kind = item.state == "asks" ? "ask" : (item.state == "review" ? "review" : (item.state == "running" ? "run" : (item.isYou ? "you" : "open")))
                    let tail = item.currentStep ?? (nextIds.contains(item.id) ? "next" : item.state)
                    taskCard(item, kind: kind, sub: taskSubtitle(item, suffix: tail, includeProject: false),
                             shape: segmentShape(index: baseLive + idx, count: rowCount), warm: item.state == "asks", showBar: item.state == "running")
                }
            }
        }
    }

    private func taskSubtitle(_ task: TaskItem, suffix: String? = nil, includeProject: Bool) -> String {
        var parts: [String] = []
        if !task.owner.isEmpty && !task.isYou && (includeProject || task.owner != task.project) { parts.append(task.owner) }
        if let suffix, !suffix.isEmpty { parts.append(suffix) }
        return parts.joined(separator: ", ")
    }

    @ViewBuilder
    private func taskCard(_ task: TaskItem, kind: String, sub: String, shape: UnevenRoundedRectangle, warm: Bool, showBar: Bool) -> some View {
        let fg = warm ? t.onWarnContainer : (task.isDone ? t.text3 : t.text)
        let card = VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 12) {
                taskGlyph(task: task, kind: kind, warm: warm)
                VStack(alignment: .leading, spacing: 2) {
                    Text(task.title).font(.subheadline.weight(.semibold)).strikethrough(task.isDone)
                        .foregroundStyle(fg).multilineTextAlignment(.leading)
                    if !sub.isEmpty { Text(sub).font(.footnote).foregroundStyle(warm ? t.onWarnContainer.opacity(0.8) : t.text3).lineLimit(1) }
                }
                Spacer(minLength: 4)
            }
            if showBar && !task.steps.isEmpty {
                HStack(spacing: 10) {
                    ProgressView(value: Double(task.stepsDone), total: Double(max(1, task.steps.count))).tint(t.primary)
                    Text("\(task.stepsDone) of \(task.steps.count)").font(.caption.monospacedDigit()).foregroundStyle(t.text3)
                }
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 13).frame(maxWidth: .infinity, alignment: .leading)
        .background(warm ? t.warnContainer : t.container, in: shape).contentShape(shape)

        Group {
            if task.worker != nil || task.isYou {
                Button {
                    if let wid = task.worker { model.openWorker(wid) } else if task.isYou { model.toggleTask(task) }
                } label: { card }.buttonStyle(.plain)
            } else { card }
        }
        .contextMenu {
            if task.isYou {
                Button { model.toggleTask(task) } label: {
                    Label(task.isDone ? "Reopen" : "Mark done", systemImage: task.isDone ? "arrow.uturn.backward" : "checkmark.circle")
                }
            }
            if let wid = task.worker { Button { model.openWorker(wid) } label: { Label("Open agent", systemImage: "person") } }
        }
    }

    @ViewBuilder
    private func taskGlyph(task: TaskItem, kind: String, warm: Bool) -> some View {
        switch kind {
        case "ask":
            ZStack { RoundedRectangle(cornerRadius: 12, style: .continuous).fill(t.warn).frame(width: 34, height: 34); Image(systemName: "questionmark").font(.system(size: 14, weight: .bold)).foregroundStyle(t.onWarn) }
        case "review":
            ZStack { Circle().fill(t.warn).frame(width: 34, height: 34); Image(systemName: "eye").font(.system(size: 14, weight: .bold)).foregroundStyle(t.onWarn) }
        case "you", "done":
            if task.isYou {
                Button { model.toggleTask(task) } label: {
                    Image(systemName: task.isDone ? "checkmark.circle.fill" : "circle").font(.system(size: 24))
                        .foregroundStyle(task.isDone ? t.ok : (warm ? t.warn : t.outline)).frame(width: 40, height: 40).contentShape(Circle())
                }.buttonStyle(.plain).accessibilityLabel(task.isDone ? "Mark not done" : "Mark done")
            } else {
                Image(systemName: "checkmark.circle.fill").font(.system(size: 20)).foregroundStyle(t.ok).frame(width: 34, height: 34)
            }
        default: EmptyView()
        }
    }

    private func taskGroupHeader(_ title: String, count: Int?, color: Color) -> some View {
        HStack(spacing: 8) {
            Text(title).font(.footnote.weight(.semibold)).foregroundStyle(color)
            if let count { Text("\(count)").font(.footnote.monospacedDigit()).foregroundStyle(color.opacity(0.75)) }
        }
        .padding(.leading, 14).padding(.top, 16).padding(.bottom, 6)
    }

    private var taskArchiveView: some View {
        let boardDone = model.taskBoard?.done ?? [], oldIds = Set(model.taskArchive.map(\.id))
        let all = (boardDone.filter { !oldIds.contains($0.id) } + model.taskArchive).sorted { $0.doneAt > $1.doneAt }
        let q = archiveQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let hits = q.isEmpty ? all : all.filter { $0.title.lowercased().contains(q) || $0.project.lowercased().contains(q) || $0.id.lowercased().contains(q) }
        return ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                ArchiveSearchHeader(query: $archiveQuery, totalCount: all.count, hitCount: hits.count) {
                    withAnimation(Motion.snappy) { showArchive = false; archiveQuery = "" }
                }
                ForEach(Array(hits.enumerated()), id: \.element.id) { idx, item in
                    let sub = [item.project, item.owner != item.project && !item.isYou ? item.owner : nil, whenText(item.doneAt)].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", ")
                    taskCard(item, kind: "done", sub: sub, shape: segmentShape(index: idx, count: hits.count), warm: false, showBar: false)
                }
            }
            .padding(.horizontal, 16).padding(.bottom, 24)
        }
        .background(t.surfaceLow)
    }
}

// MARK: - Search (Messages / Files)

struct SearchView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var query = ""
    @State private var mode = "messages"

    var body: some View {
        VStack(spacing: 0) {
            SegmentedSwitch(options: [("messages", "Messages"), ("files", "Files")], selection: $mode)
                .padding(.horizontal, 12).padding(.top, 8).padding(.bottom, 2)
            if mode == "messages" { messagesContent } else { FilesView(model: model) }
        }
        .background(t.surfaceLow)
    }

    private var messagesContent: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(t.text3)
                TextField("Search", text: $query).font(.body).foregroundStyle(t.text)
                    .submitLabel(.search).onSubmit { model.search(query: query) }
                if !query.isEmpty {
                    Button { withAnimation(Motion.snappy) { query = ""; model.search(query: "") } } label: {
                        Image(systemName: "xmark.circle.fill").font(.system(size: 17)).foregroundStyle(t.text3)
                            .frame(width: 36, height: 36).contentShape(Circle())
                    }.buttonStyle(.plain).accessibilityLabel("Clear search")
                }
            }
            .padding(.leading, 14).padding(.trailing, query.isEmpty ? 14 : 4).frame(minHeight: 44)
            .glassSurface(in: Capsule(), tint: t.containerHigh).padding(.horizontal, 12).padding(.vertical, 8)

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    if model.searching && model.searchHits.isEmpty {
                        ProgressView().tint(t.primary).frame(maxWidth: .infinity).padding(.top, 40)
                    } else if model.searchHits.isEmpty {
                        let first = model.searchedQuery.isEmpty
                        EmptyStateView(
                            title: first ? "Search your history" : "No matches",
                            subtitle: first ? "What you, \(model.brand), projects and agents said" : "Every word has to be in the message"
                        )
                    } else {
                        ForEach(groupByDay(model.searchHits, fallback: "Results", time: \.t), id: \.label) { group in
                            ListGroupHeader(title: group.label, color: t.text3)
                            ForEach(Array(group.items.enumerated()), id: \.element.id) { idx, hit in
                                hitRow(hit, shape: segmentShape(index: idx, count: group.items.count))
                            }
                        }
                        if model.searchMore {
                            Button { model.search(query: model.searchedQuery, more: true) } label: {
                                Text("Older matches").font(.subheadline.weight(.semibold)).foregroundStyle(t.onTonal)
                                    .padding(.horizontal, 18).frame(height: 40).background(t.tonal, in: Capsule()).contentShape(Capsule())
                            }.buttonStyle(.plain).frame(maxWidth: .infinity).padding(.top, 14)
                        }
                    }
                }
                .padding(.horizontal, 12).padding(.bottom, 24)
                .animation(Motion.spring, value: model.searchHits)
            }
            .scrollDismissesKeyboard(.interactively)
        }
        .onChange(of: query) { _, next in model.search(query: next, more: false, debounceMs: 250) }
    }

    private func hitRow(_ hit: SearchHit, shape: UnevenRoundedRectangle) -> some View {
        Button { model.openHit(hit) } label: {
            HStack(alignment: .top, spacing: 12) {
                ZStack {
                    Circle().fill(hit.place == "chat" ? t.primaryContainer : t.containerHigh).frame(width: 42, height: 42)
                    if hit.place == "chat" { SeimanGlyph(size: 22, color: t.onPrimaryContainer) }
                    else { Image(systemName: hit.place == "thread" ? "folder" : "person.fill").font(.system(size: 16)).foregroundStyle(t.text2) }
                }
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(hit.place == "chat" ? model.brand : hit.name).font(.subheadline.weight(.medium)).foregroundStyle(t.text).lineLimit(1)
                        if !hit.tag.isEmpty {
                            Text(hit.tag).font(.caption2).foregroundStyle(t.text2)
                                .padding(.horizontal, 7).padding(.vertical, 1).background(t.containerHigh, in: Capsule())
                        }
                        Spacer(minLength: 4)
                        if hit.t > 0 { Text(shortClock(hit.t)).font(.caption2.monospacedDigit()).foregroundStyle(t.text3) }
                    }
                    highlightedSnippet(hit).font(.footnote).lineLimit(3)
                }
            }
            .padding(.horizontal, 12).padding(.vertical, 11).frame(maxWidth: .infinity, alignment: .leading)
            .background(t.container, in: shape).contentShape(shape)
        }.buttonStyle(.plain)
    }

    private func highlightedSnippet(_ hit: SearchHit) -> Text {
        var result = AttributedString()
        if hit.isUser {
            var p = AttributedString("You: "); p.foregroundColor = t.text2; p.font = .footnote.weight(.medium); result.append(p)
        }
        for (idx, part) in hit.parts.enumerated() where !part.isEmpty {
            var seg = AttributedString(part)
            seg.foregroundColor = idx % 2 == 1 ? t.text : t.text3
            if idx % 2 == 1 { seg.backgroundColor = t.primary.opacity(0.30) }
            result.append(seg)
        }
        return Text(result)
    }
}

// MARK: - Files (Gallery) Content

struct FilesView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var lightboxFile: String?
    @State private var shareURL: URL?

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 10) {
                if let items = model.gallery, items.isEmpty {
                    EmptyStateView(title: "No files yet", subtitle: "Pictures and files from the chat show here")
                } else if model.gallery == nil {
                    ProgressView().tint(t.primary).frame(maxWidth: .infinity).padding(.top, 60)
                } else {
                    let cols = Array(repeating: GridItem(.flexible(), spacing: 4), count: 3)
                    ForEach(groupByDay(model.gallery ?? [], fallback: "Files", time: \.t), id: \.label) { group in
                        Text(group.label).font(.footnote.weight(.semibold)).foregroundStyle(t.text2).padding(.top, 12)
                        let images = group.items.filter(\.isImage), files = group.items.filter { !$0.isImage }
                        if !images.isEmpty {
                            LazyVGrid(columns: cols, spacing: 4) {
                                ForEach(images) { item in
                                    Color.clear.aspectRatio(1, contentMode: .fit)
                                        .overlay { ServerImageView(file: item.file, thumb: true, model: model, aspectRatio: 1, contentMode: .fill) }
                                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                                        .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                                        .onTapGesture { lightboxFile = item.file }
                                }
                            }
                        }
                        ForEach(files) { item in
                            VStack(alignment: .leading, spacing: 2) {
                                FileChipView(file: item.fileRef, expired: expiredUpload(item.t)) {
                                    Task {
                                        if let url = try? await model.downloadUpload(item.fileRef) { shareURL = url }
                                        else { model.showToast("Couldn't download \(item.name)") }
                                    }
                                }
                                if !item.from.isEmpty { Text(item.from).font(.caption).foregroundStyle(t.text3).padding(.leading, 12) }
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, 16).padding(.bottom, 24)
        }
        .refreshable { await model.refreshGallery() }
        .task { await model.refreshGallery() }
        .fullScreenCover(isPresented: Binding(get: { lightboxFile != nil }, set: { if !$0 { lightboxFile = nil } })) {
            if let file = lightboxFile { ImageLightboxView(file: file, model: model) { lightboxFile = nil } }
        }
        .sheet(isPresented: Binding(get: { shareURL != nil }, set: { if !$0 { shareURL = nil } })) {
            if let url = shareURL { ShareSheet(items: [url]) }
        }
    }
}

// MARK: - Watches / Declarative Panels (folded into Tasks)

struct WatchesView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var pendingConfirm: PendingPanelAction?
    @State private var selectedWatch: WatchRule?
    private let groups: [(key: String, title: String)] = [("time", "Timers"), ("exits", "When it exits"), ("reboot", "After reboot"), ("ping", "Pings")]

    private struct PendingPanelAction: Identifiable {
        let panel: String
        let item: String
        let action: PanelAction
        var id: String { "\(panel):\(item):\(action.id)" }
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                if model.panels.isEmpty {
                    legacyWatches
                } else {
                    ForEach(model.panels) { panel in panelContent(panel) }
                }
            }
            .padding(.horizontal, 12).padding(.bottom, 24)
            .animation(Motion.spring, value: model.panels)
            .animation(Motion.spring, value: model.watches)
        }
        .refreshable { await model.refreshPanels() }
        .task { await model.refreshPanels() }
        .alert(
            pendingConfirm?.action.label ?? "",
            isPresented: Binding(
                get: { pendingConfirm != nil },
                set: { if !$0 { pendingConfirm = nil } }
            ),
            presenting: pendingConfirm
        ) { pending in
            if pending.action.style == "danger" {
                Button(pending.action.label, role: .destructive) { confirmPendingAction(pending) }
            } else {
                Button(pending.action.label) { confirmPendingAction(pending) }
            }
            Button("Cancel", role: .cancel) { pendingConfirm = nil }
        } message: { pending in
            if let confirm = pending.action.confirm, !confirm.isEmpty {
                Text(confirm)
            }
        }
        .sheet(item: $selectedWatch) { rule in
            SheetShell(title: rule.title.isEmpty ? "Watch" : rule.title, detents: [.medium]) {
                VStack(alignment: .leading, spacing: 6) {
                    Button { selectedWatch = nil; model.removeWatch(rule.id) } label: {
                        HStack(spacing: 14) {
                            Image(systemName: "trash").font(.system(size: 18)).foregroundStyle(t.error).frame(width: 24)
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Remove").font(.subheadline.weight(.medium)).foregroundStyle(t.error)
                                Text("\(model.brand) hears that you removed it").font(.footnote).foregroundStyle(t.text3)
                            }
                            Spacer()
                        }
                        .padding(.vertical, 10).padding(.horizontal, 8).contentShape(Rectangle())
                    }.buttonStyle(.plain)
                    Spacer()
                }.padding(20)
            }
        }
    }

    private func confirmPendingAction(_ pending: PendingPanelAction) {
        pendingConfirm = nil
        Task {
            if let err = await model.performPanelAction(panel: pending.panel, id: pending.item, action: pending.action) {
                model.showToast(err)
            }
        }
    }

    private func runPanelAction(panel: String, item: String, action: PanelAction) {
        if action.confirm != nil {
            pendingConfirm = PendingPanelAction(panel: panel, item: item, action: action)
        } else {
            Task {
                if let err = await model.performPanelAction(panel: panel, id: item, action: action) {
                    model.showToast(err)
                }
            }
        }
    }

    @ViewBuilder
    private func panelContent(_ panel: Panel) -> some View {
        let hasSections = !panel.sections.isEmpty
        let hasItems = !panel.items.isEmpty
        if !hasSections && !hasItems {
            EmptyStateView(
                title: panel.title,
                subtitle: panel.empty ?? "No \(panel.title.lowercased())"
            )
        } else {
            if hasSections {
                ForEach(panel.sections) { section in
                    if !section.items.isEmpty {
                        ListGroupHeader(title: section.title.isEmpty ? panel.title : section.title, color: t.text3)
                        ForEach(Array(section.items.enumerated()), id: \.element.id) { idx, item in
                            panelRow(panel: panel, item: item, shape: segmentShape(index: idx, count: section.items.count))
                        }
                    }
                }
            }
            if hasItems {
                ListGroupHeader(title: panel.title, color: t.text3)
                ForEach(Array(panel.items.enumerated()), id: \.element.id) { idx, item in
                    panelRow(panel: panel, item: item, shape: segmentShape(index: idx, count: panel.items.count))
                }
            }
        }
        if !panel.actions.isEmpty {
            HStack(spacing: 8) {
                ForEach(panel.actions) { action in
                    Button(action.label) {
                        runPanelAction(panel: panel.id, item: "", action: action)
                    }
                    .font(.footnote.weight(.semibold)).foregroundStyle(t.onTonal)
                    .padding(.horizontal, 14).frame(height: 36).background(t.tonal, in: Capsule()).contentShape(Capsule())
                    .buttonStyle(.plain)
                }
            }.padding(.top, 10)
        }
    }

    private func panelRow(panel: Panel, item: PanelItem, shape: UnevenRoundedRectangle) -> some View {
        let group = item.meta["group"] ?? "ping"
        let running = item.meta["running"].map { $0 == "1" || $0.lowercased() == "true" } ?? (item.active ?? false)
        let subtitle = [item.subtitle ?? "", item.badge ?? ""].filter { !$0.isEmpty }.joined(separator: ", ")
        return HStack(spacing: 12) {
            ZStack {
                RoundedRectangle(cornerRadius: running ? 14 : 22, style: .continuous)
                    .fill(running ? t.primary : t.containerHigh).frame(width: 42, height: 42)
                Image(systemName: watchIcon(group)).font(.system(size: 17, weight: .medium))
                    .foregroundStyle(running ? t.onPrimary : t.text2)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(item.title.isEmpty ? item.id : item.title).font(.subheadline.weight(.medium)).foregroundStyle(t.text).lineLimit(1)
                if !subtitle.isEmpty { Text(subtitle).font(.footnote).foregroundStyle(t.text3).lineLimit(2) }
            }
            Spacer(minLength: 6)
            if !item.actions.isEmpty {
                Menu {
                    ForEach(item.actions) { action in
                        Button(role: action.style == "danger" ? .destructive : nil) {
                            runPanelAction(panel: panel.id, item: item.id, action: action)
                        } label: { Text(action.label) }
                    }
                } label: {
                    Image(systemName: "ellipsis").font(.system(size: 15, weight: .semibold)).foregroundStyle(t.text3)
                        .frame(width: 38, height: 38).contentShape(Rectangle())
                }.buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading)
        .background(t.container, in: shape).contentShape(shape)
    }

    @ViewBuilder
    private var legacyWatches: some View {
        if model.watches.isEmpty {
            EmptyStateView(title: "No watches", subtitle: "Timers and what \(model.brand) waits for show here")
        } else {
            ForEach(groups, id: \.key) { g in
                let rows = model.watches.filter { $0.group == g.key }
                if !rows.isEmpty {
                    ListGroupHeader(title: g.title, color: t.text3)
                    ForEach(Array(rows.enumerated()), id: \.element.id) { idx, rule in
                        watchRow(rule, shape: segmentShape(index: idx, count: rows.count))
                    }
                }
            }
        }
    }

    private func watchRow(_ rule: WatchRule, shape: UnevenRoundedRectangle) -> some View {
        let timeStr = (rule.group == "time" && rule.at > 0) ? dueLabel(rule.at) : (rule.at > 0 && rule.group != "ping" ? shortAge(rule.at) : "")
        let subStr = rule.group == "time"
            ? [rule.sub, rule.at > 0 ? aheadLabel(rule.at) : "", rule.every.isEmpty ? "" : "every \(rule.every)"].filter { !$0.isEmpty }.joined(separator: ", ")
            : rule.sub
        return Button { selectedWatch = rule } label: {
            HStack(spacing: 14) {
                ZStack {
                    RoundedRectangle(cornerRadius: rule.running ? 14 : 22, style: .continuous)
                        .fill(rule.running ? t.primary : t.containerHigh).frame(width: 44, height: 44)
                    Image(systemName: watchIcon(rule.group)).font(.system(size: 18, weight: .medium))
                        .foregroundStyle(rule.running ? t.onPrimary : t.text2)
                }
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(rule.title.isEmpty ? rule.group : rule.title).font(.subheadline.weight(.medium)).foregroundStyle(t.text).lineLimit(1)
                        Spacer(minLength: 4)
                        if !timeStr.isEmpty { Text(timeStr).font(.caption.monospacedDigit()).foregroundStyle(t.text3) }
                    }
                    if !subStr.isEmpty { Text(subStr).font(.footnote).foregroundStyle(t.text3).lineLimit(1) }
                }
            }
            .padding(.horizontal, 12).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading)
            .background(t.container, in: shape).contentShape(shape)
        }.buttonStyle(.plain)
    }
}

// MARK: - Usage Screen

struct UsageView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    @State private var pickedHarness = ""
    @State private var sessionScope = "day"
    @State private var cacheScope = "day"
    @State private var expandedPoolId: String?
    @State private var expandedSessionId: String?
    @State private var showAllSessions = false
    @State private var expandedPeriod: String?
    @State private var expandedCauses = false
    @State private var pickModel = ""
    @State private var pickEffort = ""
    @State private var pickAccount = "auto"

    private var usageSnap: UsageSnapshot { model.usageSnapshot }
    private var todaySnap: UsageTodaySnapshot { model.usageTodaySnapshot }
    private var costSnap: CostSnapshot { model.costSnapshot }

    private var harnesses: [(key: String, title: String)] {
        var seen = Set<String>(), out: [(String, String)] = []
        func add(_ raw: String, _ title: String) {
            let clean = canonicalHarnessId(raw)
            guard !clean.isEmpty, seen.insert(clean).inserted else { return }
            let label = canonicalHarnessId(title)
            out.append((clean, label.isEmpty ? clean : label))
        }
        for k in usageSnap.orderedKeys { add(k, usageSnap.byHarness[k]?.title ?? k) }
        for k in todaySnap.byHarness.keys.sorted() { add(k, todaySnap.byHarness[k]?.title ?? k) }
        for k in costSnap.byHarness.keys.sorted() { add(k, costSnap.byHarness[k]?.title ?? k) }
        if out.isEmpty, let fb = costSnap.fallback, fb.all.messages > 0 { add(fb.key, fb.title) }
        return out
    }

    private var activeHarness: String {
        let picked = canonicalHarnessId(pickedHarness)
        if !picked.isEmpty && harnesses.contains(where: { $0.key == picked }) { return picked }
        let snap = canonicalHarnessId(usageSnap.harness)
        if !snap.isEmpty && harnesses.contains(where: { $0.key == snap }) { return snap }
        return harnesses.first?.key ?? ""
    }

    private func byHarness<T>(_ map: [String: T], _ active: String) -> T? {
        map[active] ?? map["acp:\(active)"] ?? map.first { canonicalHarnessId($0.key) == active }?.value
    }

    private var hUsage: UsageHarnessSnapshot? { byHarness(usageSnap.byHarness, activeHarness) }
    private var hToday: UsageTodayHarness? { byHarness(todaySnap.byHarness, activeHarness) }
    private var hCost: CostHarnessSnapshot? {
        byHarness(costSnap.byHarness, activeHarness)
            ?? costSnap.fallback.flatMap { canonicalHarnessId($0.key) == activeHarness ? $0 : nil }
    }
    private var weekLabel: String { hToday?.weekLabel ?? hCost?.weekLabel ?? hUsage?.weekLabel ?? "7 days" }

    private var sessionRows: [UsageSessionRow] {
        if let ht = hToday { return sessionScope == "week" ? ht.week : ht.day }
        return sessionScope == "day" ? todaySnap.fallbackSessions.filter {
            activeHarness.isEmpty || $0.harness.isEmpty || canonicalHarnessId($0.harness) == activeHarness
        } : []
    }

    private var activeCache: CachePeriod? {
        guard let hc = hCost else { return nil }
        return cacheScope == "week" ? (hc.cacheWeek ?? hc.cacheDay) : (hc.cacheDay ?? hc.cacheWeek)
    }

    private func toneColor(_ tone: String, normal: Color) -> Color { tone == "bad" ? t.error : (tone == "warn" ? t.warn : normal) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                if harnesses.count > 1 {
                    HarnessPickerView(
                        model: model,
                        harness: Binding(
                            get: { activeHarness },
                            set: { next in
                                let clean = canonicalHarnessId(next)
                                guard clean != activeHarness else { return }
                                pickedHarness = clean
                                expandedPoolId = nil; expandedSessionId = nil; showAllSessions = false
                                expandedPeriod = nil; expandedCauses = false
                            }
                        ),
                        modelId: $pickModel, effort: $pickEffort, account: $pickAccount,
                        options: harnesses.map { HarnessOption(id: $0.key, label: $0.title) }
                    )
                }
                if hUsage == nil && sessionRows.isEmpty && hCost == nil {
                    Text("No usage data yet").font(.system(size: 14)).foregroundStyle(t.text3).frame(maxWidth: .infinity).padding(.top, 64)
                } else {
                    if let hu = hUsage, !hu.pools.isEmpty { quotaSection(hu) }
                    if !sessionRows.isEmpty || hToday != nil { sessionsSection }
                    if let hc = hCost, hc.all.messages > 0 || hc.all.usd > 0 || hc.week.usd > 0 || hc.day.usd > 0 { costSection(hc) }
                    if let cache = activeCache, cache.hasData { cacheSection(cache) }
                }
            }
            .padding(16)
        }
        .background(t.surfaceLow)
        .refreshable { await model.refreshUsage() }
        .task { await model.refreshUsage() }
    }

    @ViewBuilder
    private func quotaSection(_ hu: UsageHarnessSnapshot) -> some View {
        let primaryWins = hu.primaryPool?.windows ?? [], extras = hu.secondaryPools, total = primaryWins.count + extras.count
        VStack(alignment: .leading, spacing: 6) {
            Text((hu.primaryPool?.name).flatMap { $0.isEmpty ? nil : $0 } ?? hu.title)
                .font(.system(size: 14, weight: .semibold)).foregroundStyle(t.text2).padding(.leading, 10)
            VStack(spacing: 2) {
                ForEach(Array(primaryWins.enumerated()), id: \.element.id) { idx, win in
                    let bg: Color = win.tone == "bad" ? t.errorContainer : (win.tone == "warn" ? t.warnContainer : t.container)
                    quotaWindowInner(win).padding(14).background(bg, in: segmentShape(index: idx, count: total))
                }
                ForEach(Array(extras.enumerated()), id: \.element.id) { pIdx, pool in
                    let isOpen = expandedPoolId == pool.id
                    VStack(spacing: 0) {
                        Button { withAnimation(Motion.spring) { expandedPoolId = isOpen ? nil : pool.id } } label: {
                            HStack(spacing: 10) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(pool.name).font(.system(size: 14, weight: .semibold)).foregroundStyle(t.text2)
                                    if !isOpen {
                                        HStack(spacing: 12) {
                                            ForEach(pool.windows) { Text("\(Int(($0.utilization * 100).rounded()))% \($0.label.lowercased())").font(.caption.monospacedDigit()).foregroundStyle(t.text3) }
                                        }
                                    }
                                }
                                Spacer()
                                Image(systemName: "chevron.down").font(.caption.weight(.semibold)).foregroundStyle(t.text3).rotationEffect(.degrees(isOpen ? 180 : 0))
                            }
                            .padding(.horizontal, 14).padding(.vertical, 12).contentShape(Rectangle())
                        }.buttonStyle(.plain)
                        if isOpen {
                            ForEach(pool.windows) { wv in Divider().overlay(t.outline.opacity(0.2)); quotaWindowInner(wv).padding(14) }
                        }
                    }
                    .background(t.container, in: segmentShape(index: primaryWins.count + pIdx, count: total))
                }
            }
            if hu.updated > 0 {
                let stale = (Date().timeIntervalSince1970 - hu.updated > 900) || primaryWins.contains(where: \.stale)
                HStack {
                    Text(stale ? "Updated \(shortClock(hu.updated)) (stale)" : "Updated \(shortClock(hu.updated))")
                        .font(.caption.monospacedDigit()).foregroundStyle(stale ? t.warn : t.text3)
                    Spacer()
                    if hu.source == nil { Text("From session turns").font(.caption).foregroundStyle(t.text3) }
                }.padding(.horizontal, 10)
            }
        }
    }

    private func quotaWindowInner(_ win: UsageWindow) -> some View {
        let isBad = win.tone == "bad", isWarn = win.tone == "warn"
        let fg: Color = isBad ? t.onErrorContainer : (isWarn ? t.onWarnContainer : t.text)
        let subFg: Color = (isBad || isWarn) ? fg.opacity(0.85) : t.text3
        let now = Date().timeIntervalSince1970
        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline) {
                Text(win.label).font(.system(size: 15, weight: .semibold)).foregroundStyle(fg)
                Spacer()
                if let proj = win.projection {
                    Text(proj.text).font(.caption.weight(proj.tone != "ok" ? .semibold : .medium).monospacedDigit())
                        .foregroundStyle((isBad || isWarn) ? fg : toneColor(proj.tone, normal: t.text3)).lineLimit(1)
                }
            }
            HStack(alignment: .firstTextBaseline, spacing: 4) {
                Text("\(Int((win.utilization * 100).rounded()))%").font(.system(size: 24, weight: .semibold).monospacedDigit()).foregroundStyle(fg)
                Text("used").font(.caption).foregroundStyle(subFg)
            }
            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule().fill((isBad || isWarn) ? fg.opacity(0.20) : t.containerHigh)
                    Capsule().fill(isBad ? t.error : (isWarn ? t.warn : t.primary)).frame(width: max(4, geo.size.width * win.utilization))
                }
            }.frame(height: 8)
            HStack {
                if win.resetsAt > now {
                    Text("Resets \(aheadLabel(win.resetsAt))").font(.caption.monospacedDigit()).foregroundStyle(subFg)
                    Spacer()
                    Text(resetsAtLabel(win.resetsAt)).font(.caption.monospacedDigit()).foregroundStyle(subFg)
                } else {
                    Text(win.stale ? "Window reset, awaiting update" : "No active window").font(.caption).foregroundStyle(subFg)
                }
            }
        }
    }

    private var sessionsSection: some View {
        let rows = sessionRows, shouldCollapse = !showAllSessions && rows.count > 6
        let visible = shouldCollapse ? Array(rows.prefix(5)) : rows, count = visible.count + (shouldCollapse ? 1 : 0)
        let yoursUsd = sessionScope == "week" ? (hToday?.weekYoursUsd ?? 0) : (hToday?.dayYoursUsd ?? 0)
        let agentsUsd = sessionScope == "week" ? (hToday?.weekAgentsUsd ?? 0) : (hToday?.dayAgentsUsd ?? 0)
        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Agents & sessions").font(.system(size: 14, weight: .semibold)).foregroundStyle(t.text2).padding(.leading, 10)
                if !rows.isEmpty { Text("\(rows.count)").font(.caption.monospacedDigit()).foregroundStyle(t.text3) }
                Spacer()
                scopeToggle(selection: $sessionScope)
            }
            if rows.isEmpty {
                Text(sessionScope == "day" ? "No sessions today" : "No sessions in \(weekLabel.lowercased())")
                    .font(.system(size: 14)).foregroundStyle(t.text3).padding(14).frame(maxWidth: .infinity, alignment: .leading)
                    .background(t.container, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
            } else {
                if yoursUsd > 0 || agentsUsd > 0 {
                    HStack {
                        Text("\(formatUsd(yoursUsd)) yours").font(.caption.monospacedDigit()).foregroundStyle(t.text3)
                        Spacer()
                        Text("\(formatUsd(agentsUsd)) agents").font(.caption.monospacedDigit()).foregroundStyle(t.text3)
                    }.padding(.horizontal, 10)
                }
                VStack(spacing: 2) {
                    ForEach(Array(visible.enumerated()), id: \.element.id) { idx, s in
                        sessionRowCard(s, shape: segmentShape(index: idx, count: count))
                    }
                    if shouldCollapse {
                        let s = segmentShape(index: visible.count, count: count)
                        Button { withAnimation(Motion.spring) { showAllSessions = true } } label: {
                            Text("Show all \(rows.count) sessions").font(.system(size: 14, weight: .medium)).foregroundStyle(t.primary)
                                .frame(maxWidth: .infinity).frame(height: 44).background(t.container, in: s).contentShape(s)
                        }.buttonStyle(.plain)
                    }
                }
            }
        }
    }

    private func sessionRowCard(_ s: UsageSessionRow, shape: UnevenRoundedRectangle) -> some View {
        let isOpen = expandedSessionId == s.id
        let title = (s.who == "seimei" && (s.name.isEmpty || s.name == "seimei")) ? model.brand : s.name
        let cColor = toneColor(s.cacheTone, normal: t.text3)
        return VStack(alignment: .leading, spacing: 0) {
            Button { withAnimation(Motion.spring) { expandedSessionId = isOpen ? nil : s.id } } label: {
                HStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(title).font(.system(size: 15, weight: .medium)).foregroundStyle(t.text).lineLimit(1)
                        HStack(spacing: 6) {
                            if !s.displayModel.isEmpty { Text(s.displayModel).foregroundStyle(t.text2) }
                            if !s.roleLabel.isEmpty {
                                Text(s.roleLabel).foregroundStyle(s.state == "working" ? t.primary : (s.state == "asking" ? t.warn : t.text3))
                            }
                            if !isOpen && s.cacheTone != "ok" { Text("\(s.cachePct) cache").fontWeight(.semibold).foregroundStyle(cColor) }
                            else if !isOpen && s.displayModel.isEmpty && s.roleLabel.isEmpty {
                                Text("\(s.calls) \(s.calls == 1 ? "turn" : "turns"), \(s.cachePct) cache").foregroundStyle(cColor)
                            }
                        }.font(.caption.monospacedDigit()).lineLimit(1)
                    }
                    Spacer(minLength: 4)
                    VStack(alignment: .trailing, spacing: 2) {
                        Text(s.usd.map(formatUsd) ?? "\(s.calls) calls").font(.system(size: 14, weight: .semibold).monospacedDigit()).foregroundStyle(t.text)
                        Text("\(formatTokens(s.totalTokens)) tok").font(.caption.monospacedDigit()).foregroundStyle(t.text3)
                    }
                    Image(systemName: "chevron.down").font(.caption2.weight(.semibold)).foregroundStyle(t.text3).rotationEffect(.degrees(isOpen ? 180 : 0))
                }
                .padding(.horizontal, 14).padding(.vertical, 12).contentShape(Rectangle())
            }.buttonStyle(.plain)

            if isOpen {
                VStack(alignment: .leading, spacing: 10) {
                    Divider().overlay(t.outline.opacity(0.2))
                    HStack {
                        Text("Cache hit").font(.caption.weight(.medium)).foregroundStyle(t.text2); Spacer()
                        Text(s.cachePct).font(.caption.weight(.semibold).monospacedDigit()).foregroundStyle(toneColor(s.cacheTone, normal: t.text))
                    }
                    .padding(.horizontal, 10).padding(.vertical, 7)
                    .background(s.cacheTone == "bad" ? t.errorContainer : (s.cacheTone == "warn" ? t.warnContainer : t.containerHigh), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    HStack(spacing: 8) {
                        tokenMini("Input", formatTokens(s.input)); tokenMini("Read", formatTokens(s.cacheRead))
                        tokenMini("Write", formatTokens(s.cacheWrite)); tokenMini("Output", formatTokens(s.output))
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        if !s.shareText.isEmpty { usageFactRow("Share", s.shareText) }
                        if !s.timeText.isEmpty { usageFactRow("Time", s.timeText) }
                        if !s.reopenedText.isEmpty { usageFactRow("Reopened", model.brand == "seimei" ? s.reopenedText : s.reopenedText.replacingOccurrences(of: " seimei", with: " \(model.brand)")) }
                        if !s.source.isEmpty { usageFactRow("Source", s.source) }
                        if !s.cwd.isEmpty { usageFactRow("Folder", s.cwd, mono: true) }
                    }
                    if s.who == "seimei" || !s.workerId.isEmpty || !s.threadId.isEmpty {
                        HStack {
                            Spacer()
                            Button {
                                if s.who == "seimei" { model.showLane("c") }
                                else if !s.threadId.isEmpty { model.openThread(s.threadId) }
                                else if !s.workerId.isEmpty { model.openWorker(s.workerId) }
                            } label: {
                                Text(s.who == "seimei" ? "Open chat" : (!s.threadId.isEmpty ? "Open project" : "Open agent"))
                                    .font(.caption.weight(.semibold)).foregroundStyle(t.onTonal)
                                    .padding(.horizontal, 14).frame(height: 34).background(t.tonal, in: Capsule()).contentShape(Capsule())
                            }.buttonStyle(.plain)
                        }
                    }
                }
                .padding(.horizontal, 14).padding(.bottom, 12)
            }
        }
        .background(t.container, in: shape)
    }

    private func costSection(_ hc: CostHarnessSnapshot) -> some View {
        let weekOpen = expandedPeriod == "week" && hc.week.modelList.count > 1
        return VStack(alignment: .leading, spacing: 6) {
            Text("API-equivalent").font(.system(size: 14, weight: .semibold)).foregroundStyle(t.text2).padding(.leading, 10)
            VStack(spacing: 2) {
                VStack(alignment: .leading, spacing: 0) {
                    Button {
                        guard hc.week.modelList.count > 1 else { return }
                        withAnimation(Motion.spring) { expandedPeriod = expandedPeriod == "week" ? nil : "week" }
                    } label: {
                        VStack(alignment: .leading, spacing: 10) {
                            HStack(alignment: .bottom) {
                                metricStat(hc.weekLabel, formatUsd(hc.week.usd), size: 28, color: t.text)
                                Spacer()
                                if let y = hc.yield, (y.weeklyUtilization ?? 0) >= 0.05, let at100 = y.at100Pct {
                                    metricStat("At 100%", "~\(formatUsd(at100))", size: 18, color: t.primary, align: .trailing)
                                } else {
                                    metricStat("Volume", "\(formatTokens(hc.week.totalTokens)) tok", size: 13, color: t.text3, align: .trailing)
                                }
                                if hc.week.modelList.count > 1 {
                                    Image(systemName: "chevron.down").font(.caption2.weight(.semibold)).foregroundStyle(t.text3)
                                        .rotationEffect(.degrees(weekOpen ? 180 : 0)).padding(.leading, 4)
                                }
                            }
                            Divider().overlay(t.outline.opacity(0.2))
                            HStack {
                                if let y = hc.yield, let per = y.perPct, (y.weeklyUtilization ?? 0) >= 0.05 {
                                    Text("~\(formatUsd(per)) per 1%").font(.caption.monospacedDigit()).foregroundStyle(t.text2)
                                } else {
                                    Text("\(formatTokens(hc.week.outputTokens)) out, \(formatTokens(hc.week.inputTokens)) in").font(.caption.monospacedDigit()).foregroundStyle(t.text2)
                                }
                                Spacer()
                                if !weekOpen && !hc.week.modelSplit.isEmpty {
                                    Text(hc.week.modelSplit).font(.caption.monospacedDigit()).foregroundStyle(t.text3).lineLimit(1)
                                }
                            }
                        }
                        .padding(14).contentShape(Rectangle())
                    }.buttonStyle(.plain)
                    if weekOpen { modelBreakdownView(hc.week) }
                }
                .background(t.container, in: segmentShape(index: 0, count: 3))

                periodRow(label: "Today", period: hc.day, key: "day", shape: segmentShape(index: 1, count: 3))
                periodRow(label: "All time", period: hc.all, key: "all", shape: segmentShape(index: 2, count: 3))
            }
            HStack {
                Text(hc.estimated ? "Estimated at published API rates" : (hc.pricesChecked.isEmpty ? "At API prices" : "Prices of \(hc.pricesChecked)"))
                    .font(.caption).foregroundStyle(t.text3)
                Spacer()
                Text("This server only").font(.caption).foregroundStyle(t.text3)
            }.padding(.horizontal, 10)
        }
    }

    private func periodRow(label: String, period: CostPeriod, key: String, shape: UnevenRoundedRectangle) -> some View {
        let expandable = period.modelList.count > 1, isOpen = expandedPeriod == key && expandable
        return VStack(alignment: .leading, spacing: 0) {
            Button {
                guard expandable else { return }
                withAnimation(Motion.spring) { expandedPeriod = expandedPeriod == key ? nil : key }
            } label: {
                HStack {
                    Text(label).font(.system(size: 15, weight: .medium)).foregroundStyle(t.text)
                    Spacer()
                    VStack(alignment: .trailing, spacing: 2) {
                        Text(formatUsd(period.usd)).font(.system(size: 15, weight: .semibold).monospacedDigit()).foregroundStyle(t.text)
                        Text("\(formatTokens(period.totalTokens)) tok").font(.caption.monospacedDigit()).foregroundStyle(t.text3)
                    }
                    if expandable {
                        Image(systemName: "chevron.down").font(.caption2.weight(.semibold)).foregroundStyle(t.text3)
                            .rotationEffect(.degrees(isOpen ? 180 : 0)).padding(.leading, 4)
                    }
                }
                .padding(.horizontal, 14).padding(.vertical, 12).contentShape(Rectangle())
            }.buttonStyle(.plain)
            if isOpen { modelBreakdownView(period) }
        }
        .background(t.container, in: shape)
    }

    private func modelBreakdownView(_ period: CostPeriod) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Divider().overlay(t.outline.opacity(0.2))
            ForEach(period.modelList) { m in
                VStack(alignment: .leading, spacing: 2) {
                    HStack {
                        Text(m.displayModel).font(.caption.weight(.medium)).foregroundStyle(t.text)
                        Text("\(m.sharePct)%").font(.caption2.monospacedDigit()).foregroundStyle(t.text3)
                        Spacer()
                        Text(formatUsd(m.usd)).font(.caption.weight(.semibold).monospacedDigit()).foregroundStyle(t.text)
                    }
                    HStack(spacing: 10) {
                        Text("\(formatTokens(m.totalTokens)) tok"); Text("\(formatTokens(m.output)) out"); Text("\(formatTokens(m.input)) in")
                        if m.cacheRead > 0 { Text("\(formatTokens(m.cacheRead)) read") }
                    }.font(.caption2.monospacedDigit()).foregroundStyle(t.text3)
                }
            }
            if !period.unpriced.isEmpty {
                Text("Unpriced models counted as $0: \(period.unpriced.joined(separator: ", "))").font(.caption2).foregroundStyle(t.text3)
            }
        }
        .padding(.horizontal, 14).padding(.bottom, 12)
    }

    private func cacheSection(_ cache: CachePeriod) -> some View {
        let hitColor = toneColor(cache.cacheTone, normal: t.text), invColor = toneColor(cache.invalidationTone, normal: t.text3)
        let savedText = cache.savedUsd > 0 && cache.savedUsd < 1 ? String(format: "~$%.2f", cache.savedUsd) : "~$\(Int(cache.savedUsd.rounded()))"
        let totalRows = cache.flaggedSessions.isEmpty ? 2 : 3
        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Prompt cache").font(.system(size: 14, weight: .semibold)).foregroundStyle(t.text2).padding(.leading, 10)
                Spacer()
                scopeToggle(selection: $cacheScope)
            }
            VStack(spacing: 2) {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(alignment: .bottom) {
                        metricStat("Hit rate", cache.hitPct, size: 28, color: hitColor)
                        Spacer()
                        metricStat("Saved", savedText, size: 18, color: t.text, align: .trailing)
                    }
                    if let ttl = cache.ttlDisplay {
                        Divider().overlay(t.outline.opacity(0.2))
                        HStack {
                            Text(ttl.label).font(.caption).foregroundStyle(t.text3)
                            Text(ttl.val).font(.caption.weight(.semibold).monospacedDigit()).foregroundStyle(t.text)
                            Spacer()
                            if !ttl.note.isEmpty { Text(ttl.note).font(.caption.monospacedDigit()).foregroundStyle(t.text3) }
                        }
                    }
                }
                .padding(14).background(t.container, in: segmentShape(index: 0, count: totalRows))

                VStack(alignment: .leading, spacing: 0) {
                    Button {
                        guard !cache.causeList.isEmpty else { return }
                        withAnimation(Motion.spring) { expandedCauses.toggle() }
                    } label: {
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Invalidations").font(.system(size: 15, weight: .medium)).foregroundStyle(t.text)
                                Text(cache.invalidationSummaryText).font(.caption.monospacedDigit())
                                    .foregroundStyle(cache.invalidationSummaryHot ? invColor : t.text3)
                            }
                            Spacer()
                            Text(cache.invalidationPct).font(.system(size: 15, weight: .semibold).monospacedDigit()).foregroundStyle(invColor)
                            if !cache.causeList.isEmpty {
                                Image(systemName: "chevron.down").font(.caption2.weight(.semibold)).foregroundStyle(t.text3)
                                    .rotationEffect(.degrees(expandedCauses ? 180 : 0)).padding(.leading, 4)
                            }
                        }
                        .padding(.horizontal, 14).padding(.vertical, 12).contentShape(Rectangle())
                    }.buttonStyle(.plain)
                    if expandedCauses {
                        VStack(alignment: .leading, spacing: 6) {
                            Divider().overlay(t.outline.opacity(0.2))
                            ForEach(cache.causeList) { c in
                                HStack {
                                    Text(c.label).font(.caption).foregroundStyle(toneColor(c.tone, normal: t.text2))
                                    Spacer()
                                    Text("\(c.count)").font(.caption.weight(.semibold).monospacedDigit()).foregroundStyle(toneColor(c.tone, normal: t.text))
                                }
                            }
                        }.padding(.horizontal, 14).padding(.bottom, 12)
                    }
                }
                .background(t.container, in: segmentShape(index: 1, count: totalRows))

                if !cache.flaggedSessions.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Low cache hit sessions").font(.caption.weight(.semibold)).foregroundStyle(t.text2)
                        ForEach(cache.flaggedSessions) { f in
                            HStack {
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(f.name).font(.caption.weight(.medium)).foregroundStyle(t.text).lineLimit(1)
                                    if !f.displayModel.isEmpty { Text(f.displayModel).font(.caption2).foregroundStyle(t.text3) }
                                }
                                Spacer()
                                Text(f.cachePct).font(.caption.weight(.semibold).monospacedDigit()).foregroundStyle(toneColor(f.cacheTone, normal: t.error))
                            }
                        }
                    }
                    .padding(14).background(t.container, in: segmentShape(index: 2, count: totalRows))
                }
            }
        }
    }

    private func metricStat(_ label: String, _ value: String, size: CGFloat, color: Color, align: HorizontalAlignment = .leading) -> some View {
        VStack(alignment: align, spacing: 2) {
            Text(label).font(.caption).foregroundStyle(t.text3)
            Text(value).font(.system(size: size, weight: .semibold).monospacedDigit()).foregroundStyle(color)
        }
    }

    private func scopeToggle(selection: Binding<String>) -> some View {
        HStack(spacing: 2) {
            ForEach([("day", "Today"), ("week", weekLabel)], id: \.0) { opt in
                let on = selection.wrappedValue == opt.0
                Button { withAnimation(Motion.spring) { selection.wrappedValue = opt.0 } } label: {
                    Text(opt.1).font(.caption.weight(on ? .semibold : .medium)).foregroundStyle(on ? t.onTonal : t.text2)
                        .padding(.horizontal, 10).frame(height: 30).background(on ? t.tonal : t.container, in: Capsule()).contentShape(Capsule())
                }.buttonStyle(.plain)
            }
        }
    }

    private func tokenMini(_ label: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label).font(.caption2).foregroundStyle(t.text3)
            Text(value).font(.caption.weight(.semibold).monospacedDigit()).foregroundStyle(t.text)
        }.frame(maxWidth: .infinity, alignment: .leading)
    }

    private func usageFactRow(_ label: String, _ value: String, mono: Bool = false) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Text(label).font(.caption).foregroundStyle(t.text3).frame(width: 64, alignment: .leading)
            Text(value).font(mono ? .system(size: 11, design: .monospaced) : .caption).foregroundStyle(t.text2).frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func formatUsd(_ n: Double) -> String { n >= 100 ? String(format: "$%.0f", n.rounded()) : String(format: "$%.2f", n) }
    private func formatTokens(_ n: Int64) -> String {
        n >= 1_000_000 ? String(format: "%.1fM", Double(n) / 1_000_000) : (n >= 1_000 ? String(format: "%.1fk", Double(n) / 1_000) : "\(n)")
    }
}

// MARK: - Settings Screen & Sheets

struct SettingsView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    private enum SheetKind: String, Identifiable { case about, notifications, theme, audit, secrets; var id: String { rawValue } }
    @State private var activeSheet: SheetKind?

    var body: some View {
        ScrollView {
            VStack(spacing: 12) {
                VStack(spacing: 2) {
                    let rows: [(String, String, () -> Void)] = [
                        ("About \(model.brand)", "info.circle", { activeSheet = .about }),
                        ("Notifications", "bell", { activeSheet = .notifications }),
                        ("Theme", "paintpalette", { activeSheet = .theme }),
                        ("Activity log", "shield", { activeSheet = .audit }),
                        ("Secrets", "key", { activeSheet = .secrets }),
                        ("Log out", "rectangle.portrait.and.arrow.right", { model.lock() }),
                    ]
                    ForEach(Array(rows.enumerated()), id: \.offset) { idx, row in
                        let s = segmentShape(index: idx, count: rows.count)
                        Button(action: row.2) {
                            HStack(spacing: 16) {
                                Image(systemName: row.1).font(.system(size: 18)).foregroundStyle(t.text3).frame(width: 24)
                                Text(row.0).font(.system(size: 16)).foregroundStyle(t.text)
                                Spacer()
                            }
                            .padding(.horizontal, 16).frame(maxWidth: .infinity, minHeight: 56, alignment: .leading)
                            .background(t.container, in: s).contentShape(s)
                        }.buttonStyle(.plain)
                    }
                }
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 16) {
                        Image(systemName: "dot.radiowaves.left.and.right").font(.system(size: 18)).foregroundStyle(t.text3).frame(width: 24)
                        Toggle("Background live updates", isOn: $model.backgroundLiveUpdates).font(.system(size: 16)).foregroundStyle(t.text).tint(t.primary)
                    }
                    .padding(.horizontal, 16).frame(maxWidth: .infinity, minHeight: 56, alignment: .leading)
                    .background(t.container, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                    Text("Keeps the Dynamic Island updating in real time while tasks run in the background. Uses silent mixed audio, stops automatically when tasks finish, and uses slightly more battery.")
                        .font(.caption).foregroundStyle(t.text3).padding(.horizontal, 14)
                }
            }
            .padding(.horizontal, 12).padding(.top, 12).padding(.bottom, 24)
        }
        .background(t.surfaceLow)
        .sheet(item: $activeSheet) { kind in
            switch kind {
            case .about: AboutSheet(model: model)
            case .notifications: NotificationsSheet(model: model)
            case .theme: ThemePickerSheet(model: model)
            case .audit: ActivityLogSheet(model: model)
            case .secrets: SecretsSheet(model: model)
            }
        }
    }
}

private struct AboutSheet: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss
    @State private var confirmUnpair = false

    var body: some View {
        SheetShell(title: "About \(model.brand)", detents: [.medium]) {
            VStack(spacing: 16) {
                ZStack {
                    RoundedRectangle(cornerRadius: 20, style: .continuous).fill(t.primaryContainer).frame(width: 68, height: 68)
                    SeimanGlyph(size: 38, color: t.onPrimaryContainer)
                }.padding(.top, 8)
                Text(model.brand).font(.system(size: 22, weight: .semibold)).foregroundStyle(t.text)
                VStack(spacing: 8) {
                    DetailFactRow(label: "Server", value: Server.shown(model.server))
                    if !model.name.isEmpty { DetailFactRow(label: "Device", value: model.name) }
                    if !model.harness.isEmpty { DetailFactRow(label: "Harness", value: model.harnesses.label(for: model.harness)) }
                }.padding(14).background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                Spacer()
                Button { confirmUnpair = true } label: {
                    Text("Unpair this iPhone").font(.system(size: 15, weight: .semibold)).foregroundStyle(t.onErrorContainer)
                        .frame(maxWidth: .infinity).frame(height: 48).background(t.errorContainer, in: Capsule()).contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .confirmationDialog("Unpair this iPhone?", isPresented: $confirmUnpair, titleVisibility: .visible) {
                    Button("Unpair", role: .destructive) { dismiss(); model.unpair() }
                } message: { Text("It forgets the server and its key. Pairing again needs a new code.") }
            }.padding(20)
        }
    }
}

private struct NotificationsSheet: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    var body: some View {
        SheetShell(title: "Notifications", detents: [.medium]) {
            VStack(alignment: .leading, spacing: 14) {
                Text("Push notifications arrive through Apple Push Notification service for approvals, replies, and project updates.")
                    .font(.system(size: 14)).foregroundStyle(t.text3)
                if model.pushSending == false {
                    Text("This server does not have APNs configured yet.").font(.caption).foregroundStyle(t.warn)
                }
                Button { model.sendTestPush() } label: {
                    Text("Send a test notification").font(.system(size: 15, weight: .semibold)).foregroundStyle(t.onTonal)
                        .frame(maxWidth: .infinity).frame(height: 48).background(t.tonal, in: Capsule()).contentShape(Capsule())
                }.buttonStyle(.plain).disabled(model.pushTestStatus == "Sending\u{2026}")
                if let st = model.pushTestStatus { Text(st).font(.caption).foregroundStyle(t.text2).frame(maxWidth: .infinity) }
                Spacer()
            }.padding(20)
        }
    }
}

struct ThemePickerSheet: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.colorScheme) private var systemScheme
    private var effectiveScheme: ColorScheme { model.themeMode.preferredColorScheme ?? systemScheme }

    var body: some View {
        SheetShell(title: "Theme", detents: [.large]) {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    SegmentedSwitch(options: ThemeMode.allCases.map { ($0, $0.label) }, selection: $model.themeMode)
                    LazyVGrid(columns: [GridItem(.flexible(), spacing: 12), GridItem(.flexible(), spacing: 12)], spacing: 12) {
                        ForEach(SeimeiTheme.all(including: model.customTheme)) { theme in
                            themeTile(theme: theme, preview: theme.tokens(for: effectiveScheme, accent: model.catppuccinAccent), picked: model.themeId == theme.id)
                        }
                    }
                    if model.themeId == "catppuccin" || model.themeId == "oled" {
                        Text("Accent").font(.system(size: 14, weight: .semibold)).foregroundStyle(t.text2)
                        LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 6), count: 7), spacing: 8) {
                            ForEach(CatppuccinAccent.all) { acc in
                                Button { withAnimation(Motion.snappy) { model.catppuccinAccent = acc.id } } label: {
                                    Circle().fill(acc.palette(for: effectiveScheme).primary).frame(width: 34, height: 34).padding(3)
                                        .overlay(Circle().stroke(model.catppuccinAccent == acc.id ? t.text : Color.clear, lineWidth: 2))
                                        .frame(width: 40, height: 40).contentShape(Circle())
                                }.buttonStyle(.plain).accessibilityLabel("Accent \(acc.id)")
                            }
                        }
                    }
                }.padding(20)
            }
        }
    }

    private func themeTile(theme: SeimeiTheme, preview p: Tokens, picked: Bool) -> some View {
        Button { withAnimation(Motion.snappy) { model.themeId = theme.id } } label: {
            VStack(alignment: .leading, spacing: 8) {
                ZStack(alignment: .topLeading) {
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Spacer()
                            Text("ship it").font(.system(size: 10, weight: .medium)).foregroundStyle(p.onPrimaryContainer)
                                .padding(.horizontal, 8).padding(.vertical, 4)
                                .background(p.primaryContainer, in: UnevenRoundedRectangle(topLeadingRadius: 10, bottomLeadingRadius: 10, bottomTrailingRadius: 3, topTrailingRadius: 10))
                        }
                        (Text("Deployed ").foregroundStyle(p.text) + Text("0ea1eca").font(.system(size: 10, design: .monospaced)).foregroundStyle(p.primary) + Text(". Pass.").foregroundStyle(p.text))
                        Spacer(minLength: 4)
                        VStack(alignment: .leading, spacing: 5) {
                            Text("Run deploy.sh?").font(.system(size: 10, weight: .medium)).foregroundStyle(p.text)
                            HStack(spacing: 5) {
                                Text("Deny").font(.system(size: 9, weight: .semibold)).foregroundStyle(p.onTonal).padding(.horizontal, 8).padding(.vertical, 3).background(p.tonal, in: Capsule())
                                Text("Allow").font(.system(size: 9, weight: .semibold)).foregroundStyle(p.onPrimary).padding(.horizontal, 8).padding(.vertical, 3).background(p.primary, in: Capsule())
                            }
                        }.padding(8).frame(maxWidth: .infinity, alignment: .leading).background(p.containerHigh, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    }
                    .font(.system(size: 10)).padding(9).frame(height: 138)
                    .background(p.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                    if picked {
                        ZStack { Circle().fill(t.primary).frame(width: 22, height: 22); Image(systemName: "checkmark").font(.system(size: 11, weight: .bold)).foregroundStyle(t.onPrimary) }.padding(6)
                    }
                }
                VStack(alignment: .leading, spacing: 1) {
                    Text(theme.name).font(.system(size: 14, weight: .bold)).foregroundStyle(t.text)
                    Text(theme.variantLabel(for: effectiveScheme)).font(.caption).foregroundStyle(t.text3)
                }.padding(.horizontal, 6).padding(.bottom, 4)
            }
            .padding(6).background(t.containerHigh, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 24, style: .continuous).stroke(picked ? t.primary : Color.clear, lineWidth: 2))
            .contentShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
        }.buttonStyle(.plain)
    }
}

private struct ActivityLogSheet: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    var body: some View {
        SheetShell(title: "Activity log", detents: [.large]) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    if model.auditEntries.isEmpty {
                        Text("Nothing yet").font(.system(size: 14)).foregroundStyle(t.text3).frame(maxWidth: .infinity).padding(.top, 48)
                    } else {
                        ForEach(groupByDay(model.auditEntries, fallback: "Activity", time: \.t), id: \.label) { group in
                            Text(group.label).font(.system(size: 14, weight: .semibold)).foregroundStyle(t.text2).padding(.top, 12).padding(.bottom, 4)
                            ForEach(Array(group.items.enumerated()), id: \.element.id) { idx, c in
                                VStack(alignment: .leading, spacing: 4) {
                                    HStack(spacing: 8) {
                                        Text(shortClock(c.t)).font(.caption.monospacedDigit()).foregroundStyle(t.text3)
                                        Text(c.who).font(.system(size: 14, weight: .medium)).foregroundStyle(t.text)
                                        Text(c.shortTool).font(.system(size: 14)).foregroundStyle(t.text2).lineLimit(1)
                                        Spacer()
                                        if c.failed { Text("Failed").font(.caption.weight(.medium)).foregroundStyle(t.error) }
                                    }
                                    if !c.what.isEmpty { Text(c.what).font(.system(size: 13, design: .monospaced)).foregroundStyle(t.text3).lineLimit(1) }
                                }
                                .padding(.horizontal, 14).padding(.vertical, 11).frame(maxWidth: .infinity, alignment: .leading)
                                .background(t.containerHigh, in: segmentShape(index: idx, count: group.items.count))
                            }
                        }
                    }
                }.padding(20)
            }
        }
        .task { await model.refreshAudit() }
    }
}

private struct SecretsSheet: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var deletingName: String?

    var body: some View {
        SheetShell(title: "Secrets", detents: [.medium, .large]) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text("An agent asks for a token, password or key on a card; the value goes to a file your agents use by path, never to the chat.")
                        .font(.system(size: 14)).foregroundStyle(t.text3)
                    if model.secrets.isEmpty {
                        Text("None yet").font(.system(size: 14)).foregroundStyle(t.text3).padding(.top, 12)
                    } else {
                        VStack(spacing: 2) {
                            ForEach(Array(model.secrets.enumerated()), id: \.element.id) { idx, s in
                                HStack(spacing: 10) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(s.label == s.name ? s.name : "\(s.label) (\(s.name))").font(.system(size: 15, weight: .medium)).foregroundStyle(t.text)
                                        let from = s.by.isEmpty ? "" : " from \(s.by)"
                                        let when = s.when > 0 ? "Given \(whenText(s.when))\(from)" : s.by
                                        if !when.isEmpty { Text(when).font(.caption).foregroundStyle(t.text3) }
                                    }
                                    Spacer()
                                    Button { deletingName = s.name } label: {
                                        Text("Delete").font(.system(size: 14, weight: .medium)).foregroundStyle(t.primary)
                                            .padding(.horizontal, 8).frame(minHeight: 36).contentShape(Rectangle())
                                    }.buttonStyle(.plain)
                                }
                                .padding(.horizontal, 14).padding(.vertical, 10)
                                .background(t.containerHigh, in: segmentShape(index: idx, count: model.secrets.count))
                            }
                        }
                    }
                }.padding(20)
            }
            .alert("Delete \(deletingName ?? "")?", isPresented: Binding(get: { deletingName != nil }, set: { if !$0 { deletingName = nil } })) {
                Button("Delete", role: .destructive) { if let n = deletingName { model.deleteSecret(n) }; deletingName = nil }
                Button("Cancel", role: .cancel) { deletingName = nil }
            } message: {
                Text("The file is removed. A plugin that read it keeps it until \(model.brand) restarts; revoke it at its service if it may have leaked.")
            }
        }
        .task { await model.refreshSecrets() }
    }
}

struct ShareSheet: UIViewControllerRepresentable {
    let items: [Any]
    func makeUIViewController(context: Context) -> UIActivityViewController { UIActivityViewController(activityItems: items, applicationActivities: nil) }
    func updateUIViewController(_ uiViewController: UIActivityViewController, context: Context) {}
}
