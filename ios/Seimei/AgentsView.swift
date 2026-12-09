import PhotosUI
import SeimeiKit
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Unified row model for shikigami workers and user terminal sessions on the Agents screen.
private enum AgentListItem: Identifiable, Equatable {
    case worker(WorkerInfo)
    case session(SessionInfo)

    var id: String {
        switch self {
        case .worker(let w): return "w-\(w.id)"
        case .session(let s): return "s-\(s.pid)"
        }
    }
    var name: String {
        switch self {
        case .worker(let w): return w.name
        case .session(let s): return s.name
        }
    }
    var project: String {
        switch self {
        case .worker(let w): return w.project
        case .session(let s): return s.project
        }
    }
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
    var updated: Double {
        switch self {
        case .worker(let w): return w.updated
        case .session(let s): return s.updated
        }
    }
    var uiState: String {
        switch self {
        case .worker(let w):
            if w.state == "asking" { return "ask" }
            if w.state == "running" || w.state == "starting" { return "work" }
            return "done"
        case .session(let s):
            return s.uiState
        }
    }
    var failed: Bool {
        if case .worker(let w) = self { return w.state == "failed" }
        return false
    }
    var isSession: Bool {
        if case .session = self { return true }
        return false
    }
    var quiet: Bool {
        if case .worker(let w) = self { return w.quiet }
        return false
    }
    var archived: Bool {
        switch self {
        case .worker(let w): return w.archived
        case .session(let s): return s.archived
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
        var byId: [String: WorkerInfo] = [:]
        for w in all {
            byId[w.id] = w
        }
        for w in model.workers {
            byId[w.id] = w
        }
        return Array(byId.values)
    }

    private var activeItems: [AgentListItem] {
        let ws = model.workers.filter { $0.isActive && !$0.archived }.map(AgentListItem.worker)
        let ss = model.sessions.filter { !$0.archived }.map(AgentListItem.session)
        return ws + ss
    }

    private var finished: [AgentListItem] {
        allWorkersList
            .filter { !$0.isActive && !$0.archived && $0.state != "released" }
            .sorted { $0.updated > $1.updated }
            .map(AgentListItem.worker)
    }

    private var archivedItems: [AgentListItem] {
        let ws = allWorkersList
            .filter { $0.archived && !$0.isActive && $0.state != "released" }
            .map(AgentListItem.worker)
        let ss = model.sessions.filter(\.archived).map(AgentListItem.session)
        return (ws + ss).sorted { $0.updated > $1.updated }
    }

    var body: some View {
        if showArchive {
            archiveList
        } else {
            mainList
        }
    }

    private var mainList: some View {
        let active = activeItems
        let askList = active.filter { $0.uiState == "ask" }.sorted { $0.updated > $1.updated }
        let workList = active.filter { $0.uiState == "work" }.sorted { $0.updated > $1.updated }
        let idleList = active.filter { $0.uiState == "idle" }.sorted { $0.updated > $1.updated }
        let doneList = finished
        let archList = archivedItems
        return ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                if active.isEmpty && doneList.isEmpty && archList.isEmpty {
                    Text("No shikigami or sessions yet")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(t.text3)
                        .frame(maxWidth: .infinity)
                        .padding(.top, 80)
                } else {
                    if !askList.isEmpty {
                        groupHeader("Needs you", color: t.warn)
                        ForEach(Array(askList.enumerated()), id: \.element.id) { idx, item in
                            agentRow(item, shape: segmentShape(index: idx, count: askList.count, outer: 28, inner: 8), warm: true)
                        }
                    }

                    if !workList.isEmpty {
                        groupHeader("Working", color: t.primary)
                        ForEach(Array(workList.enumerated()), id: \.element.id) { idx, item in
                            agentRow(item, shape: segmentShape(index: idx, count: workList.count), warm: false)
                        }
                    }

                    if !idleList.isEmpty {
                        groupHeader("Idle", color: t.text3)
                        ForEach(Array(idleList.enumerated()), id: \.element.id) { idx, item in
                            agentRow(item, shape: segmentShape(index: idx, count: idleList.count), warm: false)
                                .contextMenu {
                                    if case .session(let s) = item {
                                        Button {
                                            model.setSessionArchived(pid: s.pid, archived: true)
                                        } label: {
                                            Label("Archive", systemImage: "archivebox")
                                        }
                                    }
                                }
                        }
                    }

                    if !doneList.isEmpty {
                        let shown = showAllDone ? doneList : Array(doneList.prefix(15))
                        groupHeader("Finished", color: t.text3)
                        ForEach(Array(shown.enumerated()), id: \.element.id) { idx, item in
                            agentRow(item, shape: segmentShape(index: idx, count: shown.count), warm: false)
                                .contextMenu {
                                    if case .worker(let w) = item {
                                        Button {
                                            model.setWorkerArchived(id: w.id, archived: true)
                                        } label: {
                                            Label("Archive", systemImage: "archivebox")
                                        }
                                    }
                                }
                        }
                        if doneList.count > shown.count {
                            Button {
                                withAnimation(Motion.spring) { showAllDone = true }
                            } label: {
                                Text("Show all \(doneList.count)")
                                    .font(.system(size: 14, weight: .medium))
                                    .foregroundStyle(t.primary)
                                    .frame(maxWidth: .infinity, minHeight: 40)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }

                    if !archList.isEmpty {
                        ArchivedSectionRow(
                            subtitle: "\(archList.count) shikigami and session\(archList.count == 1 ? "" : "s")"
                        ) {
                            withAnimation(Motion.snappy) { showArchive = true }
                        }
                        .padding(.top, 12)
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 24)
            .animation(Motion.spring, value: model.workers.map(\.id))
            .animation(Motion.spring, value: model.sessions.map(\.pid))
        }
        .background(t.surfaceLow)
        .refreshable {
            await model.refreshWorkers()
        }
        .task {
            await model.refreshWorkers()
        }
    }

    private var archiveList: some View {
        let q = archiveQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let hits = q.isEmpty ? archivedItems : archivedItems.filter {
            $0.name.lowercased().contains(q)
                || $0.project.lowercased().contains(q)
                || $0.line.lowercased().contains(q)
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
                            .frame(width: 42, height: 42)
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Back")
                    Text("Archived")
                        .font(.system(size: 18, weight: .medium))
                        .foregroundStyle(t.text)
                    Spacer()
                    Text(q.isEmpty ? "\(archivedItems.count)" : "\(hits.count) of \(archivedItems.count)")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(t.text3)
                        .padding(.trailing, 8)
                }
                .padding(.top, 4)

                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass").foregroundStyle(t.text3)
                    TextField("Search", text: $archiveQuery)
                        .font(.system(size: 15))
                        .foregroundStyle(t.text)
                    if !archiveQuery.isEmpty {
                        Button { archiveQuery = "" } label: {
                            Image(systemName: "xmark.circle.fill")
                                .font(.system(size: 17))
                                .foregroundStyle(t.text3)
                                .frame(width: 36, height: 36)
                                .contentShape(Circle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Clear search")
                    }
                }
                .padding(.leading, 14)
                .padding(.trailing, archiveQuery.isEmpty ? 14 : 4)
                .frame(minHeight: 42)
                .background(t.containerHigh, in: Capsule())
                .padding(.vertical, 8)

                if hits.isEmpty {
                    Text(q.isEmpty ? "Nothing archived. Idle ones move here after 12 hours." : "No matches")
                        .font(.system(size: 14))
                        .foregroundStyle(t.text3)
                        .frame(maxWidth: .infinity)
                        .padding(.top, 32)
                } else {
                    ForEach(Array(hits.enumerated()), id: \.element.id) { idx, item in
                        agentRow(item, shape: segmentShape(index: idx, count: hits.count), warm: false)
                            .contextMenu {
                                switch item {
                                case .worker(let w):
                                    Button {
                                        model.setWorkerArchived(id: w.id, archived: false)
                                    } label: {
                                        Label("Unarchive", systemImage: "tray.and.arrow.up")
                                    }
                                case .session(let s):
                                    Button {
                                        model.setSessionArchived(pid: s.pid, archived: false)
                                    } label: {
                                        Label("Unarchive", systemImage: "tray.and.arrow.up")
                                    }
                                }
                            }
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 24)
        }
        .background(t.surfaceLow)
    }

    private func groupHeader(_ title: String, color: Color) -> some View {
        Text(title)
            .font(.system(size: 14, weight: .semibold))
            .foregroundStyle(color)
            .padding(.leading, 16)
            .padding(.top, 18)
            .padding(.bottom, 6)
    }

    private func agentRow(_ item: AgentListItem, shape: UnevenRoundedRectangle, warm: Bool) -> some View {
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
                        Text(item.name)
                            .font(.system(size: 15, weight: .semibold))
                            .foregroundStyle(warm ? t.onWarnContainer : t.text)
                            .lineLimit(1)
                        if !item.project.isEmpty && item.project != item.name {
                            Text(item.project)
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(warm ? t.onWarnContainer.opacity(0.8) : t.text3)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 1)
                                .background(
                                    warm ? t.onWarnContainer.opacity(0.12) : t.containerHigh,
                                    in: Capsule()
                                )
                                .lineLimit(1)
                        }
                        if item.quiet {
                            Text("Quiet")
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(warm ? t.onWarnContainer.opacity(0.8) : t.text3)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 1)
                                .background(
                                    warm ? t.onWarnContainer.opacity(0.12) : t.containerHigh,
                                    in: Capsule()
                                )
                                .lineLimit(1)
                        }
                        Spacer(minLength: 4)
                        if item.updated > 0 {
                            Text(item.uiState == "done" ? whenText(item.updated) : shortAge(item.updated))
                                .font(.caption2.monospacedDigit())
                                .foregroundStyle(warm ? t.onWarnContainer.opacity(0.75) : t.text3)
                        }
                    }
                    if !item.line.isEmpty {
                        Text(item.line)
                            .font(.system(size: 13))
                            .foregroundStyle(warm ? t.onWarnContainer.opacity(0.85) : t.text3)
                            .lineLimit(2)
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(warm ? t.warnContainer : t.container, in: shape)
            .contentShape(shape)
        }
        .buttonStyle(.plain)
    }

    private func tile(for item: AgentListItem) -> some View {
        let (bg, fg, sym): (Color, Color, String) = {
            switch item.uiState {
            case "ask": return (t.warn, t.onWarn, "questionmark")
            case "work": return (t.primary, t.onPrimary, item.isSession ? "terminal" : "sparkles")
            case "idle": return (t.containerHighest, t.text2, item.isSession ? "terminal" : "clock")
            default:
                if item.failed { return (t.containerHigh, t.error, "exclamationmark") }
                return (t.containerHigh, t.text2, "checkmark")
            }
        }()
        return ZStack {
            RoundedRectangle(cornerRadius: item.uiState == "done" ? 21 : 14, style: .continuous)
                .fill(bg)
                .frame(width: 42, height: 42)
            Image(systemName: sym)
                .font(.system(size: 16, weight: .bold))
                .foregroundStyle(fg)
        }
    }
}

/// Live shikigami worker page matching Android's AgentPage (kind "worker").
struct WorkerDetailView: View {
    let workerId: String
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    @State private var draft = ""
    @State private var pickingPhotos = false
    @State private var selectedPhotos: [PhotosPickerItem] = []
    @State private var attachedImages: [Data] = []
    @State private var attachedFiles: [(name: String, data: Data)] = []
    @State private var pickingFile = false
    @State private var pinTracker = BottomPinTracker(pinned: true)
    @State private var settleTask: Task<Void, Never>?
    @State private var showDetails = false
    @State private var lightboxFile: String?
    @State private var downloadShareURL: URL?

    private var worker: WorkerInfo? { model.worker(id: workerId) }
    private var isActive: Bool { worker?.isActive ?? false }
    private var isRunning: Bool {
        let s = worker?.state ?? ""
        return s == "running" || s == "starting"
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    if let w = worker, w.state == "asking", !w.question.isEmpty {
                        askingBanner(w)
                    }

                    if model.detailLoading && model.detailItems.isEmpty {
                        ProgressView().tint(t.primary).frame(maxWidth: .infinity).padding(.top, 48)
                    } else if model.detailItems.isEmpty && model.detailPending.isEmpty {
                        Text("No events for this agent yet")
                            .font(.system(size: 14))
                            .foregroundStyle(t.text3)
                            .frame(maxWidth: .infinity)
                            .padding(.top, 48)
                    } else {
                        ForEach(model.detailItems) { item in
                            ChatRowView(
                                item: item,
                                model: model,
                                lane: "c",
                                allowReply: false,
                                onOpenImage: { lightboxFile = $0 },
                                onDownloadFile: { file in
                                    Task {
                                        if let url = try? await model.downloadUpload(file) {
                                            downloadShareURL = url
                                        }
                                    }
                                },
                                onOpenLocalFile: { ref in
                                    Task {
                                        if let url = try? await model.downloadLocalFile(ref) {
                                            downloadShareURL = url
                                        } else {
                                            model.showToast("Couldn't open \(ref.displayName)")
                                        }
                                    }
                                }
                            )
                            .id(item.id)
                        }
                    }

                    ForEach(model.detailPending) { pending in
                        DetailPendingBubble(pending: pending) {
                            model.retryDetailPending(kind: "worker", id: workerId, pending)
                        }
                    }

                    if isRunning {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small).tint(t.primary)
                            let doing = worker?.doing ?? ""
                            Text(doing.isEmpty ? "Working\u{2026}" : doing)
                                .font(.system(size: 13))
                                .foregroundStyle(t.text3)
                                .lineLimit(1)
                        }
                        .padding(.vertical, 4)
                    }

                    Color.clear.frame(height: 1).id("bottom")
                        .onAppear {
                            if !pinTracker.state.hasGeometry && !pinTracker.state.userInteracting {
                                pinTracker.setPinned(true)
                            }
                        }
                        .onDisappear {
                            if !pinTracker.state.hasGeometry && pinTracker.state.userInteracting {
                                pinTracker.setPinned(false)
                            }
                        }
                }
                .padding(.horizontal, 16)
                .padding(.top, 12)
            }
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            .background(t.surfaceLow)
            .trackBottomScroll(
                tracker: pinTracker,
                onUserScrollStart: { settleTask?.cancel() },
                onRepin: {
                    guard pinTracker.state.pinned, !pinTracker.state.userInteracting else { return }
                    proxy.scrollTo("bottom", anchor: .bottom)
                }
            )
            .safeAreaInset(edge: .top, spacing: 0) {
                header
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                DetailComposer(
                    placeholder: "Message \(worker?.name ?? "agent")",
                    draft: $draft,
                    attachedImages: $attachedImages,
                    attachedFiles: $attachedFiles,
                    isBusy: isRunning,
                    onPickPhotos: { pickingPhotos = true },
                    onPickFile: { pickingFile = true },
                    onStop: { model.stopDetail(kind: "worker", id: workerId) },
                    onSend: send
                )
            }
            .onChange(of: model.detailLoadGeneration) { _, _ in
                guard !model.detailItems.isEmpty, !pinTracker.state.userInteracting else { return }
                pinTracker.beginPin(now: Date().timeIntervalSinceReferenceDate)
                settleTask?.cancel()
                proxy.scrollTo("bottom", anchor: .bottom)
                settleTask = runBottomSettle(
                    proxy: proxy,
                    isPinned: { pinTracker.state.pinned },
                    isInteracting: { pinTracker.state.userInteracting },
                    needsTick: { !pinTracker.state.hasGeometry || pinTracker.state.lastDistance > BottomPinState.repinThreshold }
                )
            }
            .onChange(of: model.detailItems.last?.id) { oldId, newId in
                guard newId != nil, !pinTracker.state.userInteracting else { return }
                if oldId == nil {
                    pinTracker.beginPin(now: Date().timeIntervalSinceReferenceDate)
                    settleTask?.cancel()
                    proxy.scrollTo("bottom", anchor: .bottom)
                    settleTask = runBottomSettle(
                        proxy: proxy,
                        isPinned: { pinTracker.state.pinned },
                        isInteracting: { pinTracker.state.userInteracting },
                        needsTick: { !pinTracker.state.hasGeometry || pinTracker.state.lastDistance > BottomPinState.repinThreshold }
                    )
                } else if pinTracker.state.pinned {
                    pinTracker.beginPin(now: Date().timeIntervalSinceReferenceDate, settleFor: 0.4)
                    withAnimation(Motion.spring) { proxy.scrollTo("bottom", anchor: .bottom) }
                }
            }
            .onDisappear {
                settleTask?.cancel()
                settleTask = nil
            }
        }
        .toolbar(.hidden, for: .navigationBar)
        .photosPicker(isPresented: $pickingPhotos, selection: $selectedPhotos, maxSelectionCount: 4, matching: .images)
        .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.data, .item]) { result in
            guard case .success(let url) = result else { return }
            let ok = url.startAccessingSecurityScopedResource()
            defer { if ok { url.stopAccessingSecurityScopedResource() } }
            if let data = try? Data(contentsOf: url) {
                attachedFiles.append((name: url.lastPathComponent, data: data))
            }
        }
        .onChange(of: selectedPhotos) { _, picked in
            guard !picked.isEmpty else { return }
            Task {
                for item in picked {
                    if let data = try? await item.loadTransferable(type: Data.self) {
                        attachedImages.append(data)
                    }
                }
                selectedPhotos = []
            }
        }
        .sheet(isPresented: $showDetails) {
            if let w = worker {
                WorkerDetailsSheet(worker: w, model: model)
            }
        }
        .fullScreenCover(isPresented: Binding(get: { lightboxFile != nil }, set: { if !$0 { lightboxFile = nil } })) {
            if let file = lightboxFile { ImageLightboxView(file: file, model: model) { lightboxFile = nil } }
        }
        .sheet(isPresented: Binding(get: { downloadShareURL != nil }, set: { if !$0 { downloadShareURL = nil } })) {
            if let url = downloadShareURL { ShareSheet(items: [url]) }
        }
        .task(id: workerId) {
            await model.openDetail(kind: "worker", id: workerId)
        }
        .onDisappear {
            model.closeDetail(id: workerId)
        }
    }

    private var header: some View {
        HStack(spacing: 10) {
            Button { dismiss() } label: {
                ZStack(alignment: .topTrailing) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(t.text)
                        .frame(width: 42, height: 42)
                        .glassSurface(in: Circle(), tint: t.container, interactive: true)
                    if model.unreadChat > 0 {
                        Circle()
                            .fill(t.primary)
                            .frame(width: 9, height: 9)
                            .offset(x: 1, y: -1)
                            .allowsHitTesting(false)
                    }
                }
                .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Back")

            VStack(alignment: .leading, spacing: 1) {
                Text(worker?.name ?? "Agent")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(t.text)
                    .lineLimit(1)
                let sub = [worker?.state, worker?.model, worker?.quiet == true ? "quiet" : nil, worker?.project]
                    .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " \u{00B7} ")
                if !sub.isEmpty {
                    Text(sub)
                        .font(.caption)
                        .foregroundStyle(worker?.state == "asking" ? t.warn : (isRunning ? t.primary : t.text3))
                        .lineLimit(1)
                }
            }

            Spacer(minLength: 6)

            Button {
                showDetails = true
                Task { await model.loadWorkerMetrics(id: workerId) }
            } label: {
                ContextRingButton(percent: worker?.contextPercent)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Agent details")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .background(t.surface)
    }

    private func askingBanner(_ w: WorkerInfo) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Waiting for your answer")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(t.onWarnContainer)
                Spacer()
                Button {
                    model.settleWorkerAsk(id: w.id)
                } label: {
                    Text("Settle")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(t.onWarn)
                        .padding(.horizontal, 12)
                        .frame(minHeight: 32)
                        .background(t.warn, in: Capsule())
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
            }
            Text(w.question)
                .font(.system(size: 14))
                .foregroundStyle(t.onWarnContainer)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(t.warnContainer, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
    }

    private func send() {
        let msg = draft
        let imgs = attachedImages
        let fls = attachedFiles
        guard !msg.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !imgs.isEmpty || !fls.isEmpty else { return }
        draft = ""
        attachedImages = []
        attachedFiles = []
        model.sendDetailMessage(kind: "worker", id: workerId, text: msg, images: imgs, files: fls)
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
        ("default", "Ask first"),
        ("acceptEdits", "Allow edits"),
        ("plan", "Plan first"),
        ("auto", "Auto"),
        ("dontAsk", "Only allowed"),
        ("bypassPermissions", "Bypass"),
    ]

    private var availableModels: [String] {
        model.modelsFor(harness: worker.harness, model: worker.model)
    }

    private var availableEfforts: [String] {
        model.effortsFor(harness: worker.harness, model: worker.model)
    }

    init(worker: WorkerInfo, model: Model) {
        self.worker = worker
        self.model = model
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
                        factRow("State", value: worker.state)
                        if !worker.harness.isEmpty { factRow("Harness", value: worker.harness) }
                        if !worker.model.isEmpty && availableModels.isEmpty { factRow("Model", value: worker.model) }
                        if !worker.cwd.isEmpty { factRow("Folder", value: worker.cwd) }
                        if let pct = worker.contextPercent { factRow("Context", value: "\(pct)% used") }
                        if worker.created > 0 { factRow("Started", value: whenText(worker.created)) }
                        if let raw = model.detailMetrics {
                            let m = (raw["metrics"] as? [String: Any]) ?? raw
                            let wall = jsonDouble(m, "wall")
                            let busy = jsonDouble(m, "busy")
                            if wall > 0 {
                                let busyPart = busy > 0 ? " (busy \(formatDuration(busy)))" : ""
                                factRow("Time", value: "\(formatDuration(wall))\(busyPart)")
                            }
                            let turns = jsonInt64(m, "turns")
                            let calls = turns > 0 ? turns : jsonInt64(m, "calls")
                            if calls > 0 { factRow(turns > 0 ? "Turns" : "Calls", value: "\(calls)") }
                            let usd = jsonDouble(m, "usd")
                            let cost = usd > 0 ? usd : jsonDouble(m, "cost_usd")
                            if cost > 0 { factRow("Cost", value: String(format: "$%.2f", cost)) }
                        }
                    }
                    .padding(14)
                    .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                    if !worker.task.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Task").font(.caption.weight(.semibold)).foregroundStyle(t.text3)
                            Text(worker.task).font(.system(size: 14)).foregroundStyle(t.text)
                        }
                        .padding(14)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    }

                    if !availableModels.isEmpty || !availableEfforts.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(availableEfforts.isEmpty ? "Model" : (availableModels.isEmpty ? "Effort" : "Model & effort"))
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(t.text2)
                            if !availableModels.isEmpty {
                                let cols = availableModels.count <= 3
                                    ? Array(repeating: GridItem(.flexible(), spacing: 8), count: availableModels.count)
                                    : [GridItem(.flexible(), spacing: 8), GridItem(.flexible(), spacing: 8)]
                                LazyVGrid(columns: cols, spacing: 8) {
                                    ForEach(availableModels, id: \.self) { m in
                                        Button {
                                            selectedModel = m
                                            // Send only model (no effort) so non-effort ACP harnesses are not rejected.
                                            Task { error = await model.workerTune(id: worker.id, model: m) }
                                        } label: {
                                            Text(m)
                                                .font(.caption.weight(.semibold))
                                                .lineLimit(1)
                                                .foregroundStyle(selectedModel == m ? t.onPrimary : t.text2)
                                                .padding(.horizontal, 10)
                                                .frame(maxWidth: .infinity).frame(height: 38)
                                                .background(selectedModel == m ? t.primary : t.containerHigh, in: Capsule())
                                                .contentShape(Capsule())
                                        }
                                        .buttonStyle(.plain)
                                    }
                                }
                            }
                            if !availableEfforts.isEmpty {
                                let effCols = availableEfforts.count <= 3
                                    ? Array(repeating: GridItem(.flexible(), spacing: 8), count: availableEfforts.count)
                                    : [GridItem(.flexible(), spacing: 8), GridItem(.flexible(), spacing: 8), GridItem(.flexible(), spacing: 8)]
                                LazyVGrid(columns: effCols, spacing: 8) {
                                    ForEach(availableEfforts, id: \.self) { ef in
                                        Button {
                                            selectedEffort = ef
                                            Task { error = await model.workerTune(id: worker.id, effort: ef) }
                                        } label: {
                                            Text(ef)
                                                .font(.caption.weight(.semibold))
                                                .lineLimit(1)
                                                .foregroundStyle(selectedEffort == ef ? t.onPrimary : t.text2)
                                                .padding(.horizontal, 8)
                                                .frame(maxWidth: .infinity).frame(height: 38)
                                                .background(selectedEffort == ef ? t.primary : t.containerHigh, in: Capsule())
                                                .contentShape(Capsule())
                                        }
                                        .buttonStyle(.plain)
                                    }
                                }
                            }
                        }
                    }

                    VStack(alignment: .leading, spacing: 8) {
                        Text("Permission mode").font(.caption.weight(.semibold)).foregroundStyle(t.text2)
                        LazyVGrid(columns: [GridItem(.flexible(), spacing: 8), GridItem(.flexible(), spacing: 8)], spacing: 8) {
                            ForEach(Self.modeOptions, id: \.id) { opt in
                                Button {
                                    selectedMode = opt.id
                                    Task { error = await model.workerTune(id: worker.id, mode: opt.id) }
                                } label: {
                                    Text(opt.label)
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(selectedMode == opt.id ? t.onPrimary : t.text2)
                                        .frame(maxWidth: .infinity).frame(height: 38)
                                        .background(selectedMode == opt.id ? t.primary : t.containerHigh, in: Capsule())
                                        .contentShape(Capsule())
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }

                    Toggle(isOn: Binding(
                        get: { quietWakeups },
                        set: { next in
                            quietWakeups = next
                            Task { error = await model.workerTune(id: worker.id, quiet: next) }
                        }
                    )) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Quiet wakeups")
                                .font(.system(size: 14, weight: .medium))
                                .foregroundStyle(t.text)
                            Text("Mute dispatcher notifications when this shikigami finishes")
                                .font(.caption)
                                .foregroundStyle(t.text3)
                        }
                    }
                    .tint(t.primary)
                    .padding(14)
                    .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                    if worker.isActive {
                        Button {
                            model.stopDetail(kind: "worker", id: worker.id)
                            dismiss()
                        } label: {
                            Label("Stop shikigami", systemImage: "stop.circle")
                                .font(.system(size: 15, weight: .semibold))
                                .foregroundStyle(t.onErrorContainer)
                                .frame(maxWidth: .infinity).frame(height: 46)
                                .background(t.errorContainer, in: Capsule())
                                .contentShape(Capsule())
                        }
                        .buttonStyle(.plain)
                    } else {
                        Button {
                            dismiss()
                            model.setWorkerArchived(id: worker.id, archived: !worker.archived)
                        } label: {
                            Label(worker.archived ? "Unarchive" : "Archive", systemImage: "archivebox")
                                .font(.system(size: 15, weight: .medium))
                                .foregroundStyle(t.onTonal)
                                .frame(maxWidth: .infinity).frame(height: 46)
                                .background(t.tonal, in: Capsule())
                                .contentShape(Capsule())
                        }
                        .buttonStyle(.plain)
                    }

                    if let error {
                        Text(error).font(.caption).foregroundStyle(t.error)
                    }
                }
                .padding(20)
            }
            .background(t.container.ignoresSafeArea())
            .navigationTitle(worker.name)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) { Button("Done") { dismiss() } }
            }
        }
        .presentationDetents([.medium, .large])
    }

    private func factRow(_ label: String, value: String) -> some View {
        HStack {
            Text(label).font(.system(size: 14)).foregroundStyle(t.text3)
            Spacer()
            Text(value).font(.system(size: 14, weight: .medium)).foregroundStyle(t.text).lineLimit(1)
        }
    }
}

/// Live user terminal session page matching Android's AgentPage (kind "session").
struct SessionDetailView: View {
    let pid: Int64
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    @State private var draft = ""
    @State private var attachedImages: [Data] = []
    @State private var attachedFiles: [(name: String, data: Data)] = []
    @State private var pickingPhotos = false
    @State private var selectedPhotos: [PhotosPickerItem] = []
    @State private var pickingFile = false
    @State private var pinTracker = BottomPinTracker(pinned: true)
    @State private var settleTask: Task<Void, Never>?
    @State private var lightboxFile: String?
    @State private var downloadShareURL: URL?

    private var session: SessionInfo? { model.session(pid: pid) }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    if let reach = model.detailReach ?? session?.reach {
                        HStack(spacing: 8) {
                            Image(systemName: "info.circle").foregroundStyle(t.text3)
                            Text(reach).font(.caption).foregroundStyle(t.text2)
                        }
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(t.container, in: RoundedRectangle(cornerRadius: 14))
                    }

                    if model.detailLoading && model.detailItems.isEmpty {
                        ProgressView().tint(t.primary).frame(maxWidth: .infinity).padding(.top, 48)
                    } else {
                        ForEach(model.detailItems) { item in
                            ChatRowView(
                                item: item,
                                model: model,
                                lane: "c",
                                allowReply: false,
                                onOpenImage: { lightboxFile = $0 },
                                onDownloadFile: { file in
                                    Task {
                                        if let url = try? await model.downloadUpload(file) {
                                            downloadShareURL = url
                                        }
                                    }
                                },
                                onOpenLocalFile: { ref in
                                    Task {
                                        if let url = try? await model.downloadLocalFile(ref) {
                                            downloadShareURL = url
                                        } else {
                                            model.showToast("Couldn't open \(ref.displayName)")
                                        }
                                    }
                                }
                            )
                            .id(item.id)
                        }
                    }

                    ForEach(model.detailPending) { pending in
                        DetailPendingBubble(pending: pending) {
                            model.retryDetailPending(kind: "session", id: "\(pid)", pending)
                        }
                    }

                    if (model.detailLiveTool?.isEmpty == false) || !model.detailLiveLines.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(spacing: 6) {
                                ProgressView().controlSize(.mini).tint(t.primary)
                                Text(model.detailLiveTool ?? "Running")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(t.primary)
                                if let what = model.detailLiveWhat, !what.isEmpty {
                                    Text(what).font(.caption.monospaced()).foregroundStyle(t.text2).lineLimit(1)
                                }
                            }
                            if !model.detailLiveLines.isEmpty {
                                Text(model.detailLiveLines.suffix(4).joined(separator: "\n"))
                                    .font(.system(size: 11, design: .monospaced))
                                    .foregroundStyle(t.text3)
                            }
                        }
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(t.container, in: RoundedRectangle(cornerRadius: 14))
                    }

                    Color.clear.frame(height: 1).id("bottom")
                        .onAppear {
                            if !pinTracker.state.hasGeometry && !pinTracker.state.userInteracting {
                                pinTracker.setPinned(true)
                            }
                        }
                        .onDisappear {
                            if !pinTracker.state.hasGeometry && pinTracker.state.userInteracting {
                                pinTracker.setPinned(false)
                            }
                        }
                }
                .padding(.horizontal, 16)
                .padding(.top, 12)
            }
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            .background(t.surfaceLow)
            .trackBottomScroll(
                tracker: pinTracker,
                onUserScrollStart: { settleTask?.cancel() },
                onRepin: {
                    guard pinTracker.state.pinned, !pinTracker.state.userInteracting else { return }
                    proxy.scrollTo("bottom", anchor: .bottom)
                }
            )
            .safeAreaInset(edge: .top, spacing: 0) {
                HStack(spacing: 10) {
                    Button { dismiss() } label: {
                        Image(systemName: "chevron.left")
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(t.text)
                            .frame(width: 42, height: 42)
                            .glassSurface(in: Circle(), tint: t.container, interactive: true)
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Back")
                    VStack(alignment: .leading, spacing: 1) {
                        Text(session?.name ?? "Session")
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(t.text)
                            .lineLimit(1)
                        let sub = [session?.project, session?.status].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " \u{00B7} ")
                        if !sub.isEmpty {
                            Text(sub).font(.caption).foregroundStyle(t.text3).lineLimit(1)
                        }
                    }
                    Spacer()
                    ContextRingButton(percent: session?.contextPercent)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
                .background(t.surface)
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if (model.detailReach ?? session?.reach) == nil {
                    DetailComposer(
                        placeholder: "Type into \(session?.name ?? "session")",
                        draft: $draft,
                        attachedImages: $attachedImages,
                        attachedFiles: $attachedFiles,
                        isBusy: session?.uiState == "work",
                        onPickPhotos: { pickingPhotos = true },
                        onPickFile: { pickingFile = true },
                        onStop: (session?.stoppable ?? false)
                            ? { model.stopDetail(kind: "session", id: "\(pid)") }
                            : nil,
                        onSend: {
                            let msg = draft.trimmingCharacters(in: .whitespacesAndNewlines)
                            let imgs = attachedImages
                            let fls = attachedFiles
                            guard !msg.isEmpty || !imgs.isEmpty || !fls.isEmpty else { return }
                            draft = ""
                            attachedImages = []
                            attachedFiles = []
                            model.sendDetailMessage(kind: "session", id: "\(pid)", text: msg, images: imgs, files: fls)
                        }
                    )
                }
            }
            .onChange(of: model.detailLoadGeneration) { _, _ in
                guard !model.detailItems.isEmpty, !pinTracker.state.userInteracting else { return }
                pinTracker.beginPin(now: Date().timeIntervalSinceReferenceDate)
                settleTask?.cancel()
                proxy.scrollTo("bottom", anchor: .bottom)
                settleTask = runBottomSettle(
                    proxy: proxy,
                    isPinned: { pinTracker.state.pinned },
                    isInteracting: { pinTracker.state.userInteracting },
                    needsTick: { !pinTracker.state.hasGeometry || pinTracker.state.lastDistance > BottomPinState.repinThreshold }
                )
            }
            .onChange(of: model.detailItems.last?.id) { oldId, newId in
                guard newId != nil, !pinTracker.state.userInteracting else { return }
                if oldId == nil || pinTracker.state.pinned {
                    pinTracker.beginPin(now: Date().timeIntervalSinceReferenceDate, settleFor: oldId == nil ? 0.9 : 0.4)
                    proxy.scrollTo("bottom", anchor: .bottom)
                    if oldId == nil {
                        settleTask?.cancel()
                        settleTask = runBottomSettle(
                            proxy: proxy,
                            isPinned: { pinTracker.state.pinned },
                            isInteracting: { pinTracker.state.userInteracting },
                            needsTick: { !pinTracker.state.hasGeometry || pinTracker.state.lastDistance > BottomPinState.repinThreshold }
                        )
                    }
                }
            }
            .onDisappear {
                settleTask?.cancel()
                settleTask = nil
            }
        }
        .toolbar(.hidden, for: .navigationBar)
        .photosPicker(isPresented: $pickingPhotos, selection: $selectedPhotos, maxSelectionCount: 4, matching: .images)
        .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.data, .item]) { result in
            guard case .success(let url) = result else { return }
            let ok = url.startAccessingSecurityScopedResource()
            defer { if ok { url.stopAccessingSecurityScopedResource() } }
            if let data = try? Data(contentsOf: url) {
                attachedFiles.append((name: url.lastPathComponent, data: data))
            }
        }
        .onChange(of: selectedPhotos) { _, picked in
            guard !picked.isEmpty else { return }
            Task {
                for item in picked {
                    if let data = try? await item.loadTransferable(type: Data.self) {
                        attachedImages.append(data)
                    }
                }
                selectedPhotos = []
            }
        }
        .fullScreenCover(isPresented: Binding(get: { lightboxFile != nil }, set: { if !$0 { lightboxFile = nil } })) {
            if let file = lightboxFile { ImageLightboxView(file: file, model: model) { lightboxFile = nil } }
        }
        .sheet(isPresented: Binding(get: { downloadShareURL != nil }, set: { if !$0 { downloadShareURL = nil } })) {
            if let url = downloadShareURL { ShareSheet(items: [url]) }
        }
        .task(id: pid) {
            await model.openDetail(kind: "session", id: "\(pid)")
        }
        .onDisappear {
            model.closeDetail(id: "\(pid)")
        }
    }
}
