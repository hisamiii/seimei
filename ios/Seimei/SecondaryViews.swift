import SeimeiKit
import SwiftUI
import UIKit

// MARK: - Shared Connected Segmented Switcher (M3E ConnectedButtonGroup equivalent)

struct ConnectedSegmentGroup<Value: Hashable>: View {
    let options: [(value: Value, label: String)]
    @Binding var selection: Value
    @Environment(\.tokens) private var t

    var body: some View {
        HStack(spacing: 3) {
            ForEach(Array(options.enumerated()), id: \.offset) { idx, opt in
                let selected = selection == opt.value
                let inner: CGFloat = selected ? 24 : 8
                let leading: CGFloat = idx == 0 ? 24 : inner
                let trailing: CGFloat = idx == options.count - 1 ? 24 : inner
                let shape = UnevenRoundedRectangle(
                    topLeadingRadius: leading, bottomLeadingRadius: leading,
                    bottomTrailingRadius: trailing, topTrailingRadius: trailing,
                    style: .continuous
                )
                Button {
                    withAnimation(Motion.spring) { selection = opt.value }
                } label: {
                    Text(opt.label)
                        .font(.system(size: 14, weight: selected ? .semibold : .medium))
                        .foregroundStyle(selected ? t.onPrimary : t.text)
                        .lineLimit(1)
                        .frame(maxWidth: .infinity)
                        .frame(height: 44)
                        .background(selected ? t.primary : t.containerHigh, in: shape)
                        .contentShape(shape)
                }
                .buttonStyle(.plain)
            }
        }
    }
}

// MARK: - Tasks Lane (Now / All tasks / Archive)

struct TasksView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    @State private var mode = "now"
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
            mainBoard
        }
    }

    private var mainBoard: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                if let board = model.taskBoard, !board.tasks.isEmpty || board.archived > 0 {
                    ConnectedSegmentGroup(
                        options: [("now", "Now"), ("all", "All tasks")],
                        selection: $mode
                    )
                    .padding(.vertical, 6)

                    if mode == "now" {
                        nowContent(board.now())
                    } else {
                        allContent(board)
                    }
                } else {
                    Text(model.taskBoard == nil ? "Loading the board\u{2026}" : "No tasks")
                        .font(.system(size: 14))
                        .foregroundStyle(t.text3)
                        .frame(maxWidth: .infinity)
                        .padding(.top, 80)
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 8)
            .padding(.bottom, 24)
            .animation(Motion.spring, value: model.taskBoard)
        }
        .background(t.surfaceLow)
        .refreshable { await model.refreshTasks() }
        .task { await model.refreshTasks() }
    }

    @ViewBuilder
    private func nowContent(_ now: TaskNow) -> some View {
        if now.needsCount > 0 {
            taskGroupHeader("Needs you", count: now.needsCount, color: t.warn)
            let mineShown = moreMine ? now.mine : Array(now.mine.prefix(1))
            let rows: [(TaskItem, String, String)] =
                now.asks.map { ($0, "ask", "\($0.owner) \u{00B7} question") }
                + now.review.map { ($0, "review", "\($0.owner) \u{00B7} review") }
                + mineShown.map { ($0, "you", "your task") }
            let extraMine = now.mine.count - mineShown.count
            let total = rows.count + (extraMine > 0 ? 1 : 0)
            ForEach(Array(rows.enumerated()), id: \.element.0.id) { idx, entry in
                taskCard(
                    entry.0,
                    kind: entry.1,
                    sub: entry.2,
                    shape: segmentShape(index: idx, count: total, outer: 28, inner: 8),
                    warm: true,
                    showBar: false
                )
            }
            if extraMine > 0 {
                Button {
                    withAnimation(Motion.spring) { moreMine = true }
                } label: {
                    Text("\(extraMine) more of yours")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(t.onWarnContainer)
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 12)
                        .background(t.warnContainer, in: segmentShape(index: total - 1, count: total, outer: 28, inner: 8))
                }
                .buttonStyle(.plain)
            }
        } else {
            HStack(spacing: 12) {
                Image(systemName: "checkmark.circle.fill")
                    .font(.system(size: 22))
                    .foregroundStyle(t.ok)
                VStack(alignment: .leading, spacing: 2) {
                    Text("All clear")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(t.text)
                    Text("Nothing waiting on you right now")
                        .font(.system(size: 13))
                        .foregroundStyle(t.text3)
                }
                Spacer()
            }
            .padding(16)
            .background(t.container, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
            .padding(.top, 10)
        }

        if !now.running.isEmpty {
            taskGroupHeader("Running", count: now.running.count, color: t.primary)
            ForEach(Array(now.running.enumerated()), id: \.element.id) { idx, item in
                let sub = [item.owner, item.currentStep].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " \u{00B7} ")
                taskCard(
                    item,
                    kind: "run",
                    sub: sub,
                    shape: segmentShape(index: idx, count: now.running.count),
                    warm: false,
                    showBar: true
                )
            }
        }

        if !now.next.isEmpty {
            taskGroupHeader("Up next", count: nil, color: t.text2)
            ForEach(Array(now.next.enumerated()), id: \.element.id) { idx, item in
                taskCard(
                    item,
                    kind: "open",
                    sub: item.owner,
                    shape: segmentShape(index: idx, count: now.next.count),
                    warm: false,
                    showBar: false
                )
            }
        }
    }

    @ViewBuilder
    private func allContent(_ board: TaskBoard) -> some View {
        let activeProjects = board.projects.filter { !$0.paused }
        let pausedProjects = board.projects.filter(\.paused)

        ForEach(activeProjects) { proj in
            projectBlock(proj, nextIds: board.nextIds)
                .padding(.top, 8)
        }

        if !pausedProjects.isEmpty {
            Button {
                withAnimation(Motion.spring) { pausedShown.toggle() }
            } label: {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(pausedProjects.count == 1 ? "1 paused project" : "\(pausedProjects.count) paused projects")
                            .font(.system(size: 15, weight: .medium))
                            .foregroundStyle(t.text2)
                        Text(pausedProjects.map(\.name).joined(separator: ", "))
                            .font(.caption)
                            .foregroundStyle(t.text3)
                            .lineLimit(1)
                    }
                    Spacer()
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(t.text3)
                        .rotationEffect(.degrees(pausedShown ? 90 : 0))
                }
                .padding(14)
                .background(t.container, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
            }
            .buttonStyle(.plain)
            .padding(.top, 12)

            if pausedShown {
                ForEach(pausedProjects) { proj in
                    projectBlock(proj, nextIds: board.nextIds)
                        .padding(.top, 6)
                }
            }
        }

        let doneTotal = board.done.count + board.archived
        if doneTotal > 0 {
            let sub = board.folded.isEmpty
                ? "\(doneTotal) done"
                : "\(board.folded.joined(separator: ", ")): all done"
            ArchivedSectionRow(subtitle: sub) {
                withAnimation(Motion.snappy) { showArchive = true }
                Task { await model.refreshTaskArchive() }
            }
            .padding(.top, 12)
        }
    }

    private func projectBlock(_ proj: TaskProject, nextIds: Set<String>) -> some View {
        let isOpen = openProjects.contains(proj.name)
        let showDone = doneShown.contains(proj.name)
        let doneRows = showDone ? Array(proj.done.reversed()) : []
        let rowCount = 1 + (isOpen ? (proj.done.isEmpty ? 0 : 1) + doneRows.count + proj.live.count : 0)

        return VStack(spacing: 2) {
            Button {
                withAnimation(Motion.spring) {
                    if isOpen { openProjects.remove(proj.name) } else { openProjects.insert(proj.name) }
                }
            } label: {
                HStack(spacing: 12) {
                    Circle().fill(t.projectTint(proj.name)).frame(width: 10, height: 10)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(proj.name)
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(t.text)
                        if !proj.summaryParts.isEmpty {
                            HStack(spacing: 6) {
                                ForEach(Array(proj.summaryParts.enumerated()), id: \.offset) { idx, part in
                                    if idx > 0 { Text("\u{00B7}").foregroundStyle(t.text3) }
                                    Text(part.text)
                                        .foregroundStyle(part.tone == "warn" ? t.warn : (part.tone == "run" ? t.primary : t.text3))
                                }
                            }
                            .font(.caption)
                            .lineLimit(1)
                        }
                    }
                    Spacer()
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(t.text3)
                        .rotationEffect(.degrees(isOpen ? 90 : 0))
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 13)
                .background(t.container, in: segmentShape(index: 0, count: rowCount))
            }
            .buttonStyle(.plain)

            if isOpen {
                if !proj.done.isEmpty {
                    let foldIdx = 1
                    Button {
                        withAnimation(Motion.spring) {
                            if showDone { doneShown.remove(proj.name) } else { doneShown.insert(proj.name) }
                        }
                    } label: {
                        HStack {
                            Text(showDone ? "Hide done" : "\(proj.done.count) done")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(t.text3)
                            Spacer()
                        }
                        .padding(.horizontal, 18)
                        .padding(.vertical, 9)
                        .background(t.container, in: segmentShape(index: foldIdx, count: rowCount))
                    }
                    .buttonStyle(.plain)
                }

                let baseDoneIdx = proj.done.isEmpty ? 1 : 2
                ForEach(Array(doneRows.enumerated()), id: \.element.id) { idx, item in
                    taskCard(
                        item, kind: "done", sub: "done",
                        shape: segmentShape(index: baseDoneIdx + idx, count: rowCount),
                        warm: false, showBar: false
                    )
                }

                let baseLiveIdx = baseDoneIdx + doneRows.count
                ForEach(Array(proj.live.enumerated()), id: \.element.id) { idx, item in
                    let kind = item.state == "asks" ? "ask" : (item.state == "running" ? "run" : (item.isYou ? "you" : "open"))
                    let sub = item.currentStep ?? (nextIds.contains(item.id) ? "next" : item.state)
                    taskCard(
                        item, kind: kind, sub: sub,
                        shape: segmentShape(index: baseLiveIdx + idx, count: rowCount),
                        warm: item.state == "asks", showBar: item.state == "running"
                    )
                }
            }
        }
    }

    private func taskCard(
        _ task: TaskItem, kind: String, sub: String,
        shape: UnevenRoundedRectangle, warm: Bool, showBar: Bool
    ) -> some View {
        let fg = warm ? t.onWarnContainer : (task.isDone ? t.text3 : t.text)
        let subFg = warm ? t.onWarnContainer.opacity(0.8) : t.text3
        return Button {
            if let wid = task.worker {
                model.openWorker(wid)
            } else {
                model.toggleTask(task)
            }
        } label: {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 12) {
                    taskGlyph(task: task, kind: kind, warm: warm)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(task.title)
                            .font(.system(size: 15, weight: .semibold))
                            .strikethrough(task.isDone)
                            .foregroundStyle(fg)
                            .multilineTextAlignment(.leading)
                        if !sub.isEmpty {
                            Text(sub)
                                .font(.system(size: 13))
                                .foregroundStyle(subFg)
                                .lineLimit(1)
                        }
                    }
                    Spacer(minLength: 4)
                }

                if showBar && !task.steps.isEmpty {
                    HStack(spacing: 10) {
                        WavyProgressBar(
                            fraction: Double(task.stepsDone) / Double(max(1, task.steps.count)),
                            color: t.primary,
                            track: t.containerHighest
                        )
                        Text("\(task.stepsDone) of \(task.steps.count)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(t.text3)
                    }
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 13)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(warm ? t.warnContainer : t.container, in: shape)
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .contextMenu {
            Button {
                model.toggleTask(task)
            } label: {
                Label(task.isDone ? "Reopen" : "Mark done", systemImage: task.isDone ? "arrow.uturn.backward" : "checkmark.circle")
            }
            if let wid = task.worker {
                Button {
                    model.openWorker(wid)
                } label: {
                    Label("Open shikigami", systemImage: "sparkles")
                }
            }
        }
    }

    @ViewBuilder
    private func taskGlyph(task: TaskItem, kind: String, warm: Bool) -> some View {
        switch kind {
        case "ask":
            ZStack {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(t.warn)
                    .frame(width: 34, height: 34)
                Image(systemName: "questionmark")
                    .font(.system(size: 14, weight: .bold))
                    .foregroundStyle(t.onWarn)
            }
        case "review":
            ZStack {
                Circle().fill(t.warn).frame(width: 34, height: 34)
                Image(systemName: "eye").font(.system(size: 14, weight: .bold)).foregroundStyle(t.onWarn)
            }
        case "you", "done":
            Button {
                model.toggleTask(task)
            } label: {
                Image(systemName: task.isDone ? "checkmark.circle.fill" : "circle")
                    .font(.system(size: 24))
                    .foregroundStyle(task.isDone ? t.ok : (warm ? t.warn : t.outline))
                    .frame(width: 34, height: 34)
            }
            .buttonStyle(.plain)
        default:
            EmptyView()
        }
    }

    private func taskGroupHeader(_ title: String, count: Int?, color: Color) -> some View {
        HStack(spacing: 8) {
            Text(title)
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(color)
            if let count {
                Text("\(count)")
                    .font(.system(size: 14).monospacedDigit())
                    .foregroundStyle(color.opacity(0.75))
            }
        }
        .padding(.leading, 14)
        .padding(.top, 16)
        .padding(.bottom, 6)
    }

    private var taskArchiveView: some View {
        let boardDone = model.taskBoard?.done ?? []
        let oldIds = Set(model.taskArchive.map(\.id))
        let all = (boardDone.filter { !oldIds.contains($0.id) } + model.taskArchive).sorted { $0.doneAt > $1.doneAt }
        let q = archiveQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let hits = q.isEmpty ? all : all.filter {
            $0.title.lowercased().contains(q) || $0.project.lowercased().contains(q) || $0.id.lowercased().contains(q)
        }
        return ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Button {
                        withAnimation(Motion.snappy) {
                            showArchive = false
                            archiveQuery = ""
                        }
                    } label: {
                        Image(systemName: "chevron.left")
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(t.text)
                            .frame(width: 40, height: 40)
                    }
                    .buttonStyle(.plain)
                    Text("Archived").font(.system(size: 18, weight: .medium)).foregroundStyle(t.text)
                    Spacer()
                    Text(q.isEmpty ? "\(all.count)" : "\(hits.count) of \(all.count)")
                        .font(.caption.monospacedDigit()).foregroundStyle(t.text3).padding(.trailing, 8)
                }

                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass").foregroundStyle(t.text3)
                    TextField("Search", text: $archiveQuery).font(.system(size: 15)).foregroundStyle(t.text)
                }
                .padding(.horizontal, 14).padding(.vertical, 10)
                .background(t.containerHigh, in: Capsule())
                .padding(.vertical, 8)

                ForEach(Array(hits.enumerated()), id: \.element.id) { idx, item in
                    taskCard(
                        item, kind: "done",
                        sub: [item.project, whenText(item.doneAt)].filter { !$0.isEmpty }.joined(separator: " \u{00B7} "),
                        shape: segmentShape(index: idx, count: hits.count),
                        warm: false, showBar: false
                    )
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 24)
        }
        .background(t.surfaceLow)
    }
}

/// Wavy progress bar matching Android's StepBar on running tasks.
private struct WavyProgressBar: View {
    let fraction: Double
    let color: Color
    let track: Color

    var body: some View {
        Canvas { ctx, size in
            let midY = size.height / 2
            let clamped = min(max(fraction, 0.08), 1.0)
            let splitX = size.width * clamped

            // Track
            var trackPath = Path()
            trackPath.move(to: CGPoint(x: splitX + 4, y: midY))
            trackPath.addLine(to: CGPoint(x: size.width, y: midY))
            ctx.stroke(trackPath, with: .color(track), style: StrokeStyle(lineWidth: 3.5, lineCap: .round))

            // Wavy active segment
            var wave = Path()
            let amp: CGFloat = 3.2
            let period: CGFloat = 24
            var x: CGFloat = 0
            wave.move(to: CGPoint(x: 0, y: midY))
            while x <= splitX {
                let y = midY + sin(x / period * .pi * 2) * amp
                wave.addLine(to: CGPoint(x: x, y: y))
                x += 2
            }
            ctx.stroke(wave, with: .color(color), style: StrokeStyle(lineWidth: 3.5, lineCap: .round, lineJoin: .round))
        }
        .frame(height: 12)
    }
}

// MARK: - Search Screen (Debounced, Day-Grouped, Highlighted, Tappable)

struct SearchView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var query = ""

    private var groupedDays: [(label: String, hits: [SearchHit])] {
        var order: [String] = []
        var map: [String: [SearchHit]] = [:]
        for h in model.searchHits {
            let lbl = h.t > 0 ? dayLabel(h.t) : "Results"
            if map[lbl] == nil { order.append(lbl) }
            map[lbl, default: []].append(h)
        }
        return order.map { ($0, map[$0] ?? []) }
    }

    var body: some View {
        VStack(spacing: 0) {
            searchBar
            resultsList
        }
        .background(t.surfaceLow)
        .onChange(of: query) { _, next in
            model.search(query: next, more: false, debounceMs: 250)
        }
    }

    private var searchBar: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(t.text3)
            TextField("Search", text: $query)
                .font(.system(size: 16))
                .foregroundStyle(t.text)
                .submitLabel(.search)
                .onSubmit { model.search(query: query) }
            if !query.isEmpty {
                Button {
                    withAnimation(Motion.snappy) {
                        query = ""
                        model.search(query: "")
                    }
                } label: {
                    Image(systemName: "xmark.circle.fill").foregroundStyle(t.text3)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .glassSurface(in: Capsule(), tint: t.containerHigh)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    private var resultsList: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                if model.searching && model.searchHits.isEmpty {
                    ProgressView().tint(t.primary).frame(maxWidth: .infinity).padding(.top, 40)
                } else if model.searchHits.isEmpty {
                    let first = model.searchedQuery.isEmpty
                    VStack(spacing: 6) {
                        Text(first ? "Search your history" : "No matches")
                            .font(.system(size: 16, weight: .medium))
                            .foregroundStyle(t.text)
                        Text(first ? "What you, \(model.brand), the side threads and the shikigami said" : "Every word has to be in the message")
                            .font(.system(size: 14))
                            .foregroundStyle(t.text3)
                            .multilineTextAlignment(.center)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 32)
                    .padding(.top, 64)
                } else {
                    ForEach(groupedDays, id: \.label) { group in
                        Text(group.label)
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.text3)
                            .padding(.leading, 14)
                            .padding(.top, 16)
                            .padding(.bottom, 6)
                        ForEach(Array(group.hits.enumerated()), id: \.element.id) { idx, hit in
                            hitRow(hit, shape: segmentShape(index: idx, count: group.hits.count))
                        }
                    }

                    if model.searchMore {
                        Button {
                            model.search(query: model.searchedQuery, more: true)
                        } label: {
                            Text("Older matches")
                                .font(.system(size: 14, weight: .semibold))
                                .foregroundStyle(t.onTonal)
                                .padding(.horizontal, 18)
                                .frame(height: 40)
                                .background(t.tonal, in: Capsule())
                        }
                        .buttonStyle(.plain)
                        .frame(maxWidth: .infinity)
                        .padding(.top, 14)
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 24)
            .animation(Motion.spring, value: model.searchHits)
        }
        .scrollDismissesKeyboard(.interactively)
    }

    private func hitRow(_ hit: SearchHit, shape: UnevenRoundedRectangle) -> some View {
        Button {
            model.openHit(hit)
        } label: {
            HStack(alignment: .top, spacing: 12) {
                ZStack {
                    Circle()
                        .fill(hit.place == "chat" ? t.primaryContainer : t.containerHigh)
                        .frame(width: 42, height: 42)
                    if hit.place == "chat" {
                        SeimanGlyph(size: 22, color: t.onPrimaryContainer)
                    } else {
                        Image(systemName: hit.place == "thread" ? "text.bubble" : "sparkles")
                            .font(.system(size: 17))
                            .foregroundStyle(t.text2)
                    }
                }
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(hit.place == "chat" ? model.brand : hit.name)
                            .font(.system(size: 15, weight: .medium))
                            .foregroundStyle(t.text)
                            .lineLimit(1)
                        if !hit.tag.isEmpty {
                            Text(hit.tag)
                                .font(.system(size: 11))
                                .foregroundStyle(t.text2)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 1)
                                .background(t.containerHigh, in: Capsule())
                        }
                        Spacer(minLength: 4)
                        if hit.t > 0 {
                            Text(shortClock(hit.t))
                                .font(.caption2.monospacedDigit())
                                .foregroundStyle(t.text3)
                        }
                    }
                    highlightedSnippet(hit)
                        .font(.system(size: 14))
                        .lineLimit(3)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 11)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(t.container, in: shape)
            .contentShape(shape)
        }
        .buttonStyle(.plain)
    }

    private func highlightedSnippet(_ hit: SearchHit) -> Text {
        var result = AttributedString()
        if hit.isUser {
            var prefix = AttributedString("You: ")
            prefix.foregroundColor = t.text2
            prefix.font = .system(size: 14, weight: .medium)
            result.append(prefix)
        }
        for (idx, part) in hit.parts.enumerated() where !part.isEmpty {
            var seg = AttributedString(part)
            if idx % 2 == 1 {
                seg.foregroundColor = t.text
                seg.backgroundColor = t.primary.opacity(0.30)
            } else {
                seg.foregroundColor = t.text3
            }
            result.append(seg)
        }
        return Text(result)
    }
}

// MARK: - Files (Gallery) Screen

struct FilesView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var lightboxFile: String?
    @State private var shareURL: URL?

    private var groupedDays: [(label: String, items: [GalleryItem])] {
        var order: [String] = []
        var map: [String: [GalleryItem]] = [:]
        for item in model.gallery ?? [] {
            let lbl = item.t > 0 ? dayLabel(item.t) : "Files"
            if map[lbl] == nil { order.append(lbl) }
            map[lbl, default: []].append(item)
        }
        return order.map { ($0, map[$0] ?? []) }
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 10) {
                if let items = model.gallery, items.isEmpty {
                    VStack(spacing: 6) {
                        Text("No files yet")
                            .font(.system(size: 16, weight: .medium))
                            .foregroundStyle(t.text)
                        Text("Pictures and files from the chat show here")
                            .font(.system(size: 14))
                            .foregroundStyle(t.text3)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.top, 80)
                } else if model.gallery == nil {
                    ProgressView().tint(t.primary).frame(maxWidth: .infinity).padding(.top, 60)
                } else {
                    let cols = Array(repeating: GridItem(.flexible(), spacing: 4), count: 3)
                    ForEach(groupedDays, id: \.label) { group in
                        Text(group.label)
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.text2)
                            .padding(.top, 12)

                        let images = group.items.filter(\.isImage)
                        let files = group.items.filter { !$0.isImage }

                        if !images.isEmpty {
                            LazyVGrid(columns: cols, spacing: 4) {
                                ForEach(images) { item in
                                    Color.clear
                                        .aspectRatio(1, contentMode: .fit)
                                        .overlay {
                                            ServerImageView(file: item.file, thumb: true, model: model, aspectRatio: 1, contentMode: .fill)
                                        }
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
                                        if let url = try? await model.downloadUpload(item.fileRef) {
                                            shareURL = url
                                        } else {
                                            model.showToast("Couldn't download \(item.name)")
                                        }
                                    }
                                }
                                if !item.from.isEmpty {
                                    Text(item.from)
                                        .font(.caption)
                                        .foregroundStyle(t.text3)
                                        .padding(.leading, 12)
                                }
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 24)
        }
        .background(t.surfaceLow)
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

// MARK: - Watches Screen (Grouped + Action Sheet with Webhook Secret Copy)

struct WatchesView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var selectedWatch: WatchRule?

    private let groups: [(key: String, title: String)] = [
        ("time", "Timers"),
        ("exits", "When it exits"),
        ("hook", "Webhooks"),
        ("reboot", "After reboot"),
        ("ping", "Pings"),
    ]

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                if model.watches.isEmpty {
                    VStack(spacing: 6) {
                        Text("No watches")
                            .font(.system(size: 16, weight: .medium))
                            .foregroundStyle(t.text)
                        Text("Timers and what \(model.brand) waits for show here")
                            .font(.system(size: 14))
                            .foregroundStyle(t.text3)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.top, 80)
                } else {
                    ForEach(groups, id: \.key) { g in
                        let rows = model.watches.filter { $0.group == g.key }
                        if !rows.isEmpty {
                            Text(g.title)
                                .font(.system(size: 14, weight: .semibold))
                                .foregroundStyle(t.text3)
                                .padding(.leading, 14)
                                .padding(.top, 16)
                                .padding(.bottom, 6)
                            ForEach(Array(rows.enumerated()), id: \.element.id) { idx, rule in
                                watchRow(rule, shape: segmentShape(index: idx, count: rows.count))
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 24)
            .animation(Motion.spring, value: model.watches)
        }
        .background(t.surfaceLow)
        .refreshable { await model.refreshWatches() }
        .task { await model.refreshWatches() }
        .sheet(item: $selectedWatch) { rule in
            WatchActionsSheet(rule: rule, model: model)
        }
    }

    private func watchRow(_ rule: WatchRule, shape: UnevenRoundedRectangle) -> some View {
        let timeStr: String = {
            if rule.group == "time" && rule.at > 0 { return dueLabel(rule.at) }
            if rule.at > 0 && rule.group != "ping" { return shortAge(rule.at) }
            return ""
        }()
        let subStr: String = {
            if rule.group == "time" {
                let parts = [
                    rule.sub,
                    rule.at > 0 ? aheadLabel(rule.at) : "",
                    rule.every.isEmpty ? "" : "every \(rule.every)",
                ].filter { !$0.isEmpty }
                return parts.joined(separator: " \u{00B7} ")
            }
            return rule.sub
        }()
        return Button {
            selectedWatch = rule
        } label: {
            HStack(spacing: 14) {
                ZStack {
                    RoundedRectangle(cornerRadius: rule.running ? 14 : 22, style: .continuous)
                        .fill(rule.running ? t.primary : t.containerHigh)
                        .frame(width: 44, height: 44)
                    Image(systemName: watchIcon(rule.group))
                        .font(.system(size: 18, weight: .medium))
                        .foregroundStyle(rule.running ? t.onPrimary : t.text2)
                }
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(rule.title.isEmpty ? rule.group : rule.title)
                            .font(.system(size: 15, weight: .medium))
                            .foregroundStyle(t.text)
                            .lineLimit(1)
                        Spacer(minLength: 4)
                        if !timeStr.isEmpty {
                            Text(timeStr)
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(t.text3)
                        }
                    }
                    if !subStr.isEmpty {
                        Text(subStr)
                            .font(.system(size: 13))
                            .foregroundStyle(t.text3)
                            .lineLimit(1)
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(t.container, in: shape)
            .contentShape(shape)
        }
        .buttonStyle(.plain)
    }
}

private struct WatchActionsSheet: View {
    let rule: WatchRule
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 6) {
                if !rule.hookSecret.isEmpty {
                    let base = model.server.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
                    let url = base + rule.hookPath
                    if rule.hookAuth == "token" {
                        actionRow("doc.on.doc", "Copy URL", "send the secret as Authorization: Bearer") {
                            copyValue(url, sensitive: false)
                        }
                        actionRow("key", "Copy secret", "the bearer token") {
                            copyValue(rule.hookSecret, sensitive: true)
                        }
                        actionRow("link", "Copy URL with token", "for a sender that cannot set a header") {
                            copyValue("\(url)?token=\(rule.hookSecret)", sensitive: true)
                        }
                    } else {
                        actionRow("doc.on.doc", "Copy URL", "the payload URL, with content type JSON") {
                            copyValue(url, sensitive: false)
                        }
                        actionRow("key", "Copy secret", "the sender signs each delivery with it") {
                            copyValue(rule.hookSecret, sensitive: true)
                        }
                    }
                }

                actionRow("trash", "Remove", "\(model.brand) hears that you removed it", destructive: true) {
                    dismiss()
                    model.removeWatch(rule.id)
                }

                Spacer()
            }
            .padding(20)
            .background(t.container.ignoresSafeArea())
            .navigationTitle(rule.title.isEmpty ? "Watch" : rule.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) { Button("Done") { dismiss() } }
            }
        }
        .presentationDetents([.medium])
    }

    private func copyValue(_ value: String, sensitive: Bool) {
        if sensitive {
            UIPasteboard.general.setItems([[UIPasteboard.typeAutomatic: value]], options: [.localOnly: true])
        } else {
            UIPasteboard.general.string = value
        }
        dismiss()
        model.showToast("Copied")
    }

    private func actionRow(_ icon: String, _ title: String, _ sub: String, destructive: Bool = false, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 14) {
                Image(systemName: icon)
                    .font(.system(size: 18))
                    .foregroundStyle(destructive ? t.error : t.text2)
                    .frame(width: 24)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(destructive ? t.error : t.text)
                    Text(sub)
                        .font(.system(size: 13))
                        .foregroundStyle(t.text3)
                }
                Spacer()
            }
            .padding(.vertical, 10)
            .padding(.horizontal, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

// MARK: - Usage Screen (Multi-Harness Quota, Today Sessions, API-Equivalent Cost)

struct UsageView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var selectedHarness = "all"

    private var harnessKeys: [String] {
        guard let byH = model.usageJSON["by_harness"] as? [String: Any] else { return [] }
        return byH.keys.sorted()
    }

    private struct QuotaRow: Identifiable {
        let id: String
        let label: String
        let utilization: Double
        let resetsAt: Double
    }

    private var quotaSections: [(title: String, rows: [QuotaRow])] {
        if let byH = model.usageJSON["by_harness"] as? [String: Any], !byH.isEmpty {
            let keys = selectedHarness == "all" ? byH.keys.sorted() : [selectedHarness]
            return keys.compactMap { key in
                guard let h = byH[key] as? [String: Any],
                      let windows = h["windows"] as? [String: Any] else { return nil }
                let rows = parseWindows(windows, prefix: key)
                return rows.isEmpty ? nil : (key, rows)
            }
        }
        if let windows = model.usageJSON["windows"] as? [String: Any] {
            let rows = parseWindows(windows, prefix: "default")
            return rows.isEmpty ? [] : [("Quota", rows)]
        }
        return []
    }

    private func parseWindows(_ windows: [String: Any], prefix: String) -> [QuotaRow] {
        let order = ["five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet"]
        let sortedKeys = windows.keys.sorted { a, b in
            let ia = order.firstIndex(of: a) ?? 99
            let ib = order.firstIndex(of: b) ?? 99
            return ia != ib ? ia < ib : a < b
        }
        return sortedKeys.compactMap { k in
            guard let obj = windows[k] as? [String: Any] else { return nil }
            let rawLabel = jsonStr(obj, "label")
            let label: String
            if !rawLabel.isEmpty {
                label = rawLabel
            } else {
                switch k {
                case "five_hour": label = "5-hour window"
                case "seven_day": label = "Weekly window"
                case "seven_day_opus": label = "Weekly Opus"
                case "seven_day_sonnet": label = "Weekly Sonnet"
                default: label = k.replacingOccurrences(of: "_", with: " ").capitalized
                }
            }
            return QuotaRow(
                id: "\(prefix):\(k)",
                label: label,
                utilization: min(max(jsonDouble(obj, "utilization"), 0), 1),
                resetsAt: jsonDouble(obj, "resets_at")
            )
        }
    }

    private var todaySessions: [(name: String, turns: Int64, output: Int64, cacheRead: Int64)] {
        let root = (model.usageTodayJSON["sessions"] as? [String: Any])
            ?? ((model.usageJSON["today"] as? [String: Any])?["sessions"] as? [String: Any])
            ?? [:]
        return root.compactMap { name, raw in
            guard let obj = raw as? [String: Any] else { return nil }
            return (
                name: name,
                turns: jsonInt64(obj, "turns"),
                output: jsonInt64(obj, "output"),
                cacheRead: jsonInt64(obj, "cache_read")
            )
        }.sorted { $0.turns > $1.turns }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if harnessKeys.count > 1 {
                    let opts: [(String, String)] = [("all", "All")] + harnessKeys.map { ($0, $0) }
                    ConnectedSegmentGroup(options: opts, selection: $selectedHarness)
                }

                if quotaSections.isEmpty && todaySessions.isEmpty {
                    Text("No usage data yet")
                        .font(.system(size: 14))
                        .foregroundStyle(t.text3)
                        .frame(maxWidth: .infinity)
                        .padding(.top, 64)
                } else {
                    ForEach(quotaSections, id: \.title) { section in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(section.title)
                                .font(.system(size: 14, weight: .semibold))
                                .foregroundStyle(t.text2)
                                .padding(.leading, 10)
                                .padding(.bottom, 6)
                            ForEach(Array(section.rows.enumerated()), id: \.element.id) { idx, row in
                                meterRow(row, shape: segmentShape(index: idx, count: section.rows.count))
                            }
                        }
                    }

                    if !model.costJSON.isEmpty {
                        costSection
                    }

                    if !todaySessions.isEmpty {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Agents & sessions today")
                                .font(.system(size: 14, weight: .semibold))
                                .foregroundStyle(t.text2)
                                .padding(.leading, 10)
                                .padding(.bottom, 6)
                            ForEach(Array(todaySessions.enumerated()), id: \.element.name) { idx, s in
                                HStack {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(s.name).font(.system(size: 15, weight: .medium)).foregroundStyle(t.text)
                                        Text("\(s.turns) turns \u{00B7} \(formatTokens(s.cacheRead)) cached")
                                            .font(.caption.monospacedDigit())
                                            .foregroundStyle(t.text3)
                                    }
                                    Spacer()
                                    Text("\(formatTokens(s.output)) out")
                                        .font(.caption.weight(.semibold).monospacedDigit())
                                        .foregroundStyle(t.text2)
                                }
                                .padding(.horizontal, 14)
                                .padding(.vertical, 12)
                                .background(t.container, in: segmentShape(index: idx, count: todaySessions.count))
                            }
                        }
                    }
                }
            }
            .padding(16)
        }
        .background(t.surfaceLow)
        .refreshable { await model.refreshUsage() }
        .task { await model.refreshUsage() }
    }

    private func meterRow(_ row: QuotaRow, shape: UnevenRoundedRectangle) -> some View {
        let color = row.utilization >= 0.85 ? t.error : (row.utilization >= 0.7 ? t.warn : t.primary)
        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(row.label)
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(t.text)
                Spacer()
                Text("\(Int((row.utilization * 100).rounded()))%")
                    .font(.system(size: 15, weight: .semibold).monospacedDigit())
                    .foregroundStyle(color)
            }
            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule().fill(t.containerHigh)
                    Capsule()
                        .fill(color)
                        .frame(width: max(4, geo.size.width * row.utilization))
                }
            }
            .frame(height: 8)
            if row.resetsAt > 0 {
                Text("Resets \(resetsAtLabel(row.resetsAt)), \(aheadLabel(row.resetsAt))")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(t.text3)
            }
        }
        .padding(14)
        .background(t.container, in: shape)
    }

    private var costSection: some View {
        let today = jsonDouble(model.costJSON, "today")
        let week = jsonDouble(model.costJSON, "week")
        let month = jsonDouble(model.costJSON, "month")
        return VStack(alignment: .leading, spacing: 6) {
            Text("API-equivalent")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(t.text2)
                .padding(.leading, 10)
            HStack(spacing: 8) {
                costTile("Today", value: today)
                costTile("7 days", value: week)
                costTile("30 days", value: month)
            }
        }
    }

    private func costTile(_ label: String, value: Double) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(label).font(.caption).foregroundStyle(t.text3)
            Text(String(format: "$%.2f", value))
                .font(.system(size: 16, weight: .semibold).monospacedDigit())
                .foregroundStyle(t.text)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(t.container, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func formatTokens(_ n: Int64) -> String {
        if n >= 1_000_000 { return String(format: "%.1fM", Double(n) / 1_000_000.0) }
        if n >= 1_000 { return String(format: "%.1fk", Double(n) / 1_000.0) }
        return "\(n)"
    }
}

// MARK: - Settings Screen (Exact Android Segmented 7-Row List + Sheets)

struct SettingsView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    @State private var showAbout = false
    @State private var showNotifications = false
    @State private var showTheme = false
    @State private var showAudit = false
    @State private var showSecrets = false
    @State private var exporting = false
    @State private var exportURL: URL?

    var body: some View {
        ScrollView {
            VStack(spacing: 2) {
                let rows: [(label: String, icon: String, action: () -> Void)] = [
                    ("About \(model.brand)", "info.circle", { showAbout = true }),
                    ("Notifications", "bell", { showNotifications = true }),
                    ("Theme", "paintpalette", { showTheme = true }),
                    ("Activity log", "shield", { showAudit = true }),
                    ("Secrets", "key", { showSecrets = true }),
                    (exporting ? "Exporting data\u{2026}" : "Export data", "arrow.down.circle", exportData),
                    ("Log out", "rectangle.portrait.and.arrow.right", { model.lock() }),
                ]
                ForEach(Array(rows.enumerated()), id: \.offset) { idx, row in
                    let shape = segmentShape(index: idx, count: rows.count)
                    Button(action: row.action) {
                        HStack(spacing: 16) {
                            Image(systemName: row.icon)
                                .font(.system(size: 18))
                                .foregroundStyle(t.text3)
                                .frame(width: 24)
                            Text(row.label)
                                .font(.system(size: 16))
                                .foregroundStyle(t.text)
                            Spacer()
                        }
                        .padding(.horizontal, 16)
                        .frame(maxWidth: .infinity, minHeight: 56, alignment: .leading)
                        .background(t.container, in: shape)
                        .contentShape(shape)
                    }
                    .buttonStyle(.plain)
                    .disabled(exporting && row.icon == "arrow.down.circle")
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 12)
            .padding(.bottom, 24)
        }
        .background(t.surfaceLow)
        .sheet(isPresented: $showAbout) { AboutSheet(model: model) }
        .sheet(isPresented: $showNotifications) { NotificationsSheet(model: model) }
        .sheet(isPresented: $showTheme) { ThemePickerSheet(model: model) }
        .sheet(isPresented: $showAudit) { ActivityLogSheet(model: model) }
        .sheet(isPresented: $showSecrets) { SecretsSheet(model: model) }
        .sheet(isPresented: Binding(get: { exportURL != nil }, set: { if !$0 { exportURL = nil } })) {
            if let url = exportURL { ShareSheet(items: [url]) }
        }
    }

    private func exportData() {
        guard !exporting else { return }
        exporting = true
        Task {
            defer { exporting = false }
            do {
                exportURL = try await model.downloadExport()
            } catch {
                model.showToast("Couldn't export data")
            }
        }
    }
}

// MARK: - Settings Sheets (About, Notifications, Theme, Activity Log, Secrets)

private struct AboutSheet: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss
    @State private var confirmUnpair = false

    var body: some View {
        NavigationStack {
            VStack(spacing: 16) {
                ZStack {
                    RoundedRectangle(cornerRadius: 20, style: .continuous)
                        .fill(t.primaryContainer)
                        .frame(width: 68, height: 68)
                    SeimanGlyph(size: 38, color: t.onPrimaryContainer)
                }
                .padding(.top, 8)

                Text(model.brand)
                    .font(.system(size: 22, weight: .semibold))
                    .foregroundStyle(t.text)

                VStack(spacing: 8) {
                    infoRow("Server", Server.shown(model.server))
                    if !model.name.isEmpty { infoRow("Device", model.name) }
                    if !model.harness.isEmpty { infoRow("Harness", model.harness) }
                }
                .padding(14)
                .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                Spacer()

                Button {
                    confirmUnpair = true
                } label: {
                    Text("Unpair this iPhone")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(t.onErrorContainer)
                        .frame(maxWidth: .infinity)
                        .frame(height: 48)
                        .background(t.errorContainer, in: Capsule())
                }
                .buttonStyle(.plain)
                .confirmationDialog("Unpair this iPhone?", isPresented: $confirmUnpair, titleVisibility: .visible) {
                    Button("Unpair", role: .destructive) {
                        dismiss()
                        model.unpair()
                    }
                } message: {
                    Text("It forgets the server and its key. Pairing again needs a new code.")
                }
            }
            .padding(20)
            .background(t.container.ignoresSafeArea())
            .navigationTitle("About \(model.brand)")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) { Button("Done") { dismiss() } }
            }
        }
        .presentationDetents([.medium])
    }

    private func infoRow(_ label: String, _ value: String) -> some View {
        HStack {
            Text(label).font(.system(size: 14)).foregroundStyle(t.text3)
            Spacer()
            Text(value).font(.system(size: 14, weight: .medium)).foregroundStyle(t.text).lineLimit(1)
        }
    }
}

private struct NotificationsSheet: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 14) {
                Text("Push notifications arrive through Apple Push Notification service for approvals, replies, and side-thread updates.")
                    .font(.system(size: 14))
                    .foregroundStyle(t.text3)

                Button {
                    model.sendTestPush()
                } label: {
                    Text("Send a test notification")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(t.onTonal)
                        .frame(maxWidth: .infinity)
                        .frame(height: 48)
                        .background(t.tonal, in: Capsule())
                }
                .buttonStyle(.plain)
                .disabled(model.pushTestStatus == "Sending\u{2026}")

                if let st = model.pushTestStatus {
                    Text(st)
                        .font(.caption)
                        .foregroundStyle(t.text2)
                        .frame(maxWidth: .infinity)
                }

                Spacer()
            }
            .padding(20)
            .background(t.container.ignoresSafeArea())
            .navigationTitle("Notifications")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) { Button("Done") { dismiss() } }
            }
        }
        .presentationDetents([.medium])
    }
}

/// Theme picker matching Android's ThemeSheet: System/Light/Dark switcher, 2-column live mini-chat previews, and 14 Catppuccin accents.
struct ThemePickerSheet: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.colorScheme) private var systemScheme
    @Environment(\.dismiss) private var dismiss

    private var effectiveScheme: ColorScheme {
        model.themeMode.preferredColorScheme ?? systemScheme
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    ConnectedSegmentGroup(
                        options: ThemeMode.allCases.map { ($0, $0.label) },
                        selection: $model.themeMode
                    )

                    let cols = [GridItem(.flexible(), spacing: 12), GridItem(.flexible(), spacing: 12)]
                    LazyVGrid(columns: cols, spacing: 12) {
                        ForEach(SeimeiTheme.all) { theme in
                            let previewTokens = theme.tokens(for: effectiveScheme, accent: model.catppuccinAccent)
                            let picked = model.themeId == theme.id
                            themeTile(theme: theme, preview: previewTokens, picked: picked)
                        }
                    }

                    if model.themeId == "catppuccin" {
                        Text("Accent")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.text2)
                        let accentCols = Array(repeating: GridItem(.flexible(), spacing: 6), count: 7)
                        LazyVGrid(columns: accentCols, spacing: 8) {
                            ForEach(CatppuccinAccent.all) { acc in
                                let active = model.catppuccinAccent == acc.id
                                let swatch = acc.palette(for: effectiveScheme).primary
                                Button {
                                    withAnimation(Motion.snappy) { model.catppuccinAccent = acc.id }
                                } label: {
                                    Circle()
                                        .fill(swatch)
                                        .frame(width: 34, height: 34)
                                        .padding(3)
                                        .overlay(
                                            Circle()
                                                .stroke(active ? t.text : Color.clear, lineWidth: 2)
                                        )
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel("Accent \(acc.id)")
                            }
                        }
                    }
                }
                .padding(20)
            }
            .background(t.container.ignoresSafeArea())
            .navigationTitle("Theme")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) { Button("Done") { dismiss() } }
            }
        }
        .presentationDetents([.large])
    }

    private func themeTile(theme: SeimeiTheme, preview p: Tokens, picked: Bool) -> some View {
        Button {
            withAnimation(Motion.snappy) { model.themeId = theme.id }
        } label: {
            VStack(alignment: .leading, spacing: 8) {
                ZStack(alignment: .topLeading) {
                    // Mini chat preview in the theme's own tokens
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Spacer()
                            Text("ship it")
                                .font(.system(size: 10, weight: .medium))
                                .foregroundStyle(p.onPrimaryContainer)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 4)
                                .background(
                                    p.primaryContainer,
                                    in: UnevenRoundedRectangle(topLeadingRadius: 10, bottomLeadingRadius: 10, bottomTrailingRadius: 3, topTrailingRadius: 10)
                                )
                        }
                        Text("Deployed ")
                            .foregroundStyle(p.text)
                            + Text("0ea1eca")
                                .font(.system(size: 10, design: .monospaced))
                                .foregroundStyle(p.primary)
                            + Text(". Pass.")
                                .foregroundStyle(p.text)
                        Spacer(minLength: 4)
                        VStack(alignment: .leading, spacing: 5) {
                            Text("Run deploy.sh?")
                                .font(.system(size: 10, weight: .medium))
                                .foregroundStyle(p.text)
                            HStack(spacing: 5) {
                                Text("Deny")
                                    .font(.system(size: 9, weight: .semibold))
                                    .foregroundStyle(p.onTonal)
                                    .padding(.horizontal, 8).padding(.vertical, 3)
                                    .background(p.tonal, in: Capsule())
                                Text("Allow")
                                    .font(.system(size: 9, weight: .semibold))
                                    .foregroundStyle(p.onPrimary)
                                    .padding(.horizontal, 8).padding(.vertical, 3)
                                    .background(p.primary, in: Capsule())
                            }
                        }
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(p.containerHigh, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    }
                    .font(.system(size: 10))
                    .padding(9)
                    .frame(height: 138)
                    .background(p.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))

                    if picked {
                        ZStack {
                            Circle().fill(t.primary).frame(width: 22, height: 22)
                            Image(systemName: "checkmark")
                                .font(.system(size: 11, weight: .bold))
                                .foregroundStyle(t.onPrimary)
                        }
                        .padding(6)
                    }
                }

                VStack(alignment: .leading, spacing: 1) {
                    Text(theme.name)
                        .font(.system(size: 14, weight: .bold))
                        .foregroundStyle(t.text)
                    Text(theme.variantLabel(for: effectiveScheme))
                        .font(.caption)
                        .foregroundStyle(t.text3)
                }
                .padding(.horizontal, 6)
                .padding(.bottom, 4)
            }
            .padding(6)
            .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 24, style: .continuous)
                    .stroke(picked ? t.primary : Color.clear, lineWidth: 2)
            )
        }
        .buttonStyle(.plain)
    }
}

private struct ActivityLogSheet: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    private var groupedDays: [(label: String, rows: [AuditEntry])] {
        var order: [String] = []
        var map: [String: [AuditEntry]] = [:]
        for entry in model.auditEntries {
            let lbl = entry.t > 0 ? dayLabel(entry.t) : "Activity"
            if map[lbl] == nil { order.append(lbl) }
            map[lbl, default: []].append(entry)
        }
        return order.map { ($0, map[$0] ?? []) }
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    if model.auditEntries.isEmpty {
                        Text("Nothing yet")
                            .font(.system(size: 14))
                            .foregroundStyle(t.text3)
                            .frame(maxWidth: .infinity)
                            .padding(.top, 48)
                    } else {
                        ForEach(groupedDays, id: \.label) { group in
                            Text(group.label)
                                .font(.system(size: 14, weight: .semibold))
                                .foregroundStyle(t.text2)
                                .padding(.top, 12)
                                .padding(.bottom, 4)
                            ForEach(Array(group.rows.enumerated()), id: \.element.id) { idx, c in
                                VStack(alignment: .leading, spacing: 4) {
                                    HStack(spacing: 8) {
                                        Text(shortClock(c.t))
                                            .font(.caption.monospacedDigit())
                                            .foregroundStyle(t.text3)
                                        Text(c.who == "seimei" ? model.brand : c.who)
                                            .font(.system(size: 14, weight: .medium))
                                            .foregroundStyle(t.text)
                                        Text(c.shortTool)
                                            .font(.system(size: 14))
                                            .foregroundStyle(t.text2)
                                            .lineLimit(1)
                                        Spacer()
                                        if c.failed {
                                            Text("Failed")
                                                .font(.caption.weight(.medium))
                                                .foregroundStyle(t.error)
                                        }
                                    }
                                    if !c.what.isEmpty {
                                        Text(c.what)
                                            .font(.system(size: 13, design: .monospaced))
                                            .foregroundStyle(t.text3)
                                            .lineLimit(1)
                                    }
                                }
                                .padding(.horizontal, 14)
                                .padding(.vertical, 11)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(t.containerHigh, in: segmentShape(index: idx, count: group.rows.count))
                            }
                        }
                    }
                }
                .padding(20)
            }
            .background(t.container.ignoresSafeArea())
            .navigationTitle("Activity log")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) { Button("Done") { dismiss() } }
            }
        }
        .presentationDetents([.large])
        .task { await model.refreshAudit() }
    }
}

private struct SecretsSheet: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss
    @State private var deletingName: String?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text("An agent asks for a token, password or key on a card; the value goes to a file your agents use by path, never to the chat.")
                        .font(.system(size: 14))
                        .foregroundStyle(t.text3)

                    if model.secrets.isEmpty {
                        Text("None yet")
                            .font(.system(size: 14))
                            .foregroundStyle(t.text3)
                            .padding(.top, 12)
                    } else {
                        VStack(spacing: 2) {
                            ForEach(Array(model.secrets.enumerated()), id: \.element.id) { idx, s in
                                HStack(spacing: 10) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(s.label == s.name ? s.name : "\(s.label) (\(s.name))")
                                            .font(.system(size: 15, weight: .medium))
                                            .foregroundStyle(t.text)
                                        let from = s.by.isEmpty ? "" : " from \(s.by)"
                                        let when = s.when > 0 ? "Given \(whenText(s.when))\(from)" : s.by
                                        if !when.isEmpty {
                                            Text(when)
                                                .font(.caption)
                                                .foregroundStyle(t.text3)
                                        }
                                    }
                                    Spacer()
                                    Button("Delete") {
                                        deletingName = s.name
                                    }
                                    .font(.system(size: 14, weight: .medium))
                                    .foregroundStyle(t.primary)
                                    .buttonStyle(.plain)
                                }
                                .padding(.horizontal, 14)
                                .padding(.vertical, 10)
                                .background(t.containerHigh, in: segmentShape(index: idx, count: model.secrets.count))
                            }
                        }
                    }
                }
                .padding(20)
            }
            .background(t.container.ignoresSafeArea())
            .navigationTitle("Secrets")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) { Button("Done") { dismiss() } }
            }
            .alert(
                "Delete \(deletingName ?? "")?",
                isPresented: Binding(get: { deletingName != nil }, set: { if !$0 { deletingName = nil } })
            ) {
                Button("Delete", role: .destructive) {
                    if let name = deletingName {
                        model.deleteSecret(name)
                    }
                    deletingName = nil
                }
                Button("Cancel", role: .cancel) { deletingName = nil }
            } message: {
                Text("The file is removed. A plugin that read it keeps it until \(model.brand) restarts; revoke it at its service if it may have leaked.")
            }
        }
        .presentationDetents([.medium, .large])
        .task { await model.refreshSecrets() }
    }
}

struct ShareSheet: UIViewControllerRepresentable {
    let items: [Any]
    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: items, applicationActivities: nil)
    }
    func updateUIViewController(_ uiViewController: UIActivityViewController, context: Context) {}
}
