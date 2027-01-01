import PhotosUI
import SeimeiKit
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Projects list matching Android's Projects screen: Active / Idle groups, segmented rows, and archive.
struct ThreadsView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @AppStorage("projectsActiveCollapsed") private var activeCollapsed = false
    @AppStorage("projectsIdleCollapsed") private var idleCollapsed = false
    @AppStorage("projectsArchivedCollapsed") private var archivedCollapsed = true
    @State private var archiveLoaded = false
    @State private var archiveLoading = false

    private var activeThreads: [ThreadInfo] { model.threads.filter { !$0.archived }.sorted { $0.updated > $1.updated } }
    private var workingThreads: [ThreadInfo] { activeThreads.filter(\.busy) }
    private var idleThreads: [ThreadInfo] { activeThreads.filter { !$0.busy } }
    private var archivedThreads: [ThreadInfo] {
        (model.allThreads ?? []).filter(\.archived).sorted { $0.updated > $1.updated }
    }
    private var archivedCount: Int { max(model.threadsArchived, archivedThreads.count) }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 2) {
                if activeThreads.isEmpty && archivedCount == 0 {
                    VStack(spacing: 6) {
                        Text("No projects yet").font(.callout.weight(.medium)).foregroundStyle(t.text)
                        Text("Start a project to keep side work out of Chat.")
                            .font(.footnote).foregroundStyle(t.text3).multilineTextAlignment(.center)
                    }
                    .frame(maxWidth: .infinity).padding(.horizontal, 32).padding(.top, 80)
                } else {
                    if !workingThreads.isEmpty {
                        groupHeader("Active", count: workingThreads.count, color: t.primary, collapsed: $activeCollapsed)
                        if !activeCollapsed {
                            ForEach(Array(workingThreads.enumerated()), id: \.element.id) { idx, th in
                                threadRow(th, shape: segmentShape(index: idx, count: workingThreads.count))
                                    .transition(.opacity.combined(with: .move(edge: .top)))
                            }
                        }
                    }
                    if !idleThreads.isEmpty {
                        groupHeader("Idle", count: idleThreads.count, color: t.text3, collapsed: $idleCollapsed)
                        if !idleCollapsed {
                            ForEach(Array(idleThreads.enumerated()), id: \.element.id) { idx, th in
                                threadRow(th, shape: segmentShape(index: idx, count: idleThreads.count))
                                    .contextMenu {
                                        Button { model.setThreadArchived(id: th.id, archived: true) } label: {
                                            Label("Archive", systemImage: "archivebox")
                                        }
                                    }
                                    .transition(.opacity.combined(with: .move(edge: .top)))
                            }
                        }
                    }
                    if archivedCount > 0 {
                        groupHeader("Archived", count: archivedCount, color: t.text3, collapsed: $archivedCollapsed) {
                            loadArchivedIfNeeded()
                        }
                        if !archivedCollapsed {
                            if archiveLoading && archivedThreads.isEmpty {
                                ProgressView().controlSize(.small).tint(t.primary)
                                    .frame(maxWidth: .infinity).padding(.vertical, 12)
                            } else if archivedThreads.isEmpty {
                                Text("No archived projects").font(.footnote).foregroundStyle(t.text3)
                                    .frame(maxWidth: .infinity).padding(.vertical, 12)
                            } else {
                                ForEach(Array(archivedThreads.enumerated()), id: \.element.id) { idx, th in
                                    threadRow(th, shape: segmentShape(index: idx, count: archivedThreads.count))
                                        .contextMenu {
                                            Button { model.setThreadArchived(id: th.id, archived: false) } label: {
                                                Label("Unarchive", systemImage: "tray.and.arrow.up")
                                            }
                                        }
                                        .transition(.opacity.combined(with: .move(edge: .top)))
                                }
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, 12).padding(.bottom, 24)
            .animation(Motion.spring, value: model.threads)
            .animation(Motion.spring, value: activeCollapsed)
            .animation(Motion.spring, value: idleCollapsed)
            .animation(Motion.spring, value: archivedCollapsed)
        }
        .background(t.surfaceLow)
        .refreshable { await model.refreshThreads() }
        .task {
            await model.refreshThreads()
            if !archivedCollapsed { loadArchivedIfNeeded() }
        }
    }

    private func loadArchivedIfNeeded() {
        guard !archiveLoaded, !archiveLoading else { return }
        archiveLoaded = true
        archiveLoading = true
        Task {
            await model.refreshThreads()
            archiveLoading = false
        }
    }

    private func groupHeader(
        _ title: String, count: Int, color: Color, collapsed: Binding<Bool>,
        onExpand: (() -> Void)? = nil
    ) -> some View {
        Button {
            withAnimation(Motion.spring) {
                let next = !collapsed.wrappedValue
                collapsed.wrappedValue = next
                if !next { onExpand?() }
            }
        } label: {
            HStack(spacing: 8) {
                Text(title).font(.footnote.weight(.semibold)).foregroundStyle(color)
                Text("\(count)").font(.caption.monospacedDigit()).foregroundStyle(color.opacity(0.75))
                Spacer()
                Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(t.text3)
                    .rotationEffect(.degrees(collapsed.wrappedValue ? 0 : 90))
            }
            .padding(.horizontal, 16).padding(.top, 18).padding(.bottom, 6).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(title), \(count)")
        .accessibilityHint(collapsed.wrappedValue ? "Expand" : "Collapse")
    }

    private func threadRow(_ th: ThreadInfo, shape: UnevenRoundedRectangle) -> some View {
        Button { model.openThread(th.id) } label: {
            HStack(spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .fill(th.busy ? t.primary : t.containerHigh).frame(width: 42, height: 42)
                    if th.busy { ProgressView().controlSize(.mini).tint(t.onPrimary) }
                    else { Image(systemName: "folder").font(.system(size: 17)).foregroundStyle(t.text2) }
                }
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(th.name).font(.subheadline.weight(th.unread ? .semibold : .medium)).foregroundStyle(t.text).lineLimit(1)
                        if th.sent > 0 {
                            Text("Sent").font(.caption2.weight(.medium)).foregroundStyle(t.text2)
                                .padding(.horizontal, 6).padding(.vertical, 1).background(t.containerHigh, in: Capsule())
                        }
                        Spacer(minLength: 4)
                        if th.updated > 0 { Text(shortAge(th.updated)).font(.caption2.monospacedDigit()).foregroundStyle(t.text3) }
                    }
                    HStack(spacing: 6) {
                        let preview = th.busy ? (th.doing.isEmpty ? "Working\u{2026}" : th.doing) : th.last
                        Text(preview.isEmpty ? "No messages yet" : preview)
                            .font(.footnote).foregroundStyle(th.busy ? t.primary : t.text3).lineLimit(1)
                        Spacer(minLength: 4)
                        if th.unreadCount > 0 {
                            Text(th.unreadCount > 99 ? "99+" : "\(th.unreadCount)")
                                .font(.caption2.weight(.bold).monospacedDigit()).foregroundStyle(t.onPrimary)
                                .padding(.horizontal, 7).padding(.vertical, 2).background(t.primary, in: Capsule())
                        }
                    }
                }
            }
            .padding(.horizontal, 12).padding(.vertical, 11).frame(maxWidth: .infinity, alignment: .leading)
            .background(t.container, in: shape).contentShape(shape)
        }
        .buttonStyle(.plain)
    }
}

/// Shared list group header used across Projects, Agents, and secondary views.
struct ListGroupHeader: View {
    let title: String
    let color: Color
    var trailing: String? = nil
    var body: some View {
        HStack(spacing: 8) {
            Text(title).font(.footnote.weight(.semibold)).foregroundStyle(color)
            if let trailing {
                Text(trailing).font(.caption.monospacedDigit()).foregroundStyle(color.opacity(0.75))
            }
        }
        .padding(.leading, 16).padding(.top, 18).padding(.bottom, 6)
    }
}

/// Shared archive back bar and search pill used by Threads and Agents archive lists.
struct ArchiveSearchHeader: View {
    @Binding var query: String
    let totalCount: Int
    let hitCount: Int
    let onBack: () -> Void
    @Environment(\.tokens) private var t

    var body: some View {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button(action: onBack) {
                    Image(systemName: "chevron.left").font(.system(size: 16, weight: .semibold)).foregroundStyle(t.text)
                        .frame(width: 42, height: 42).contentShape(Circle())
                }
                .buttonStyle(.plain).accessibilityLabel("Back")
                Text("Archived").font(.system(size: 18, weight: .medium)).foregroundStyle(t.text)
                Spacer()
                Text(trimmed.isEmpty ? "\(totalCount)" : "\(hitCount) of \(totalCount)")
                    .font(.caption.monospacedDigit()).foregroundStyle(t.text3).padding(.trailing, 8)
            }
            .padding(.top, 4)

            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(t.text3)
                TextField("Search", text: $query).font(.system(size: 15)).foregroundStyle(t.text)
                if !query.isEmpty {
                    Button { query = "" } label: {
                        Image(systemName: "xmark.circle.fill").font(.system(size: 17)).foregroundStyle(t.text3)
                            .frame(width: 36, height: 36).contentShape(Circle())
                    }
                    .buttonStyle(.plain).accessibilityLabel("Clear search")
                }
            }
            .padding(.leading, 14).padding(.trailing, query.isEmpty ? 14 : 4).frame(minHeight: 42)
            .background(t.containerHigh, in: Capsule()).padding(.vertical, 8)
        }
    }
}

/// Shared Archived section shortcut row used on Side Threads, Agents, and Tasks.
struct ArchivedSectionRow: View {
    let subtitle: String
    let action: () -> Void
    @Environment(\.tokens) private var t

    var body: some View {
        Button(action: action) {
            HStack(spacing: 14) {
                ZStack {
                    RoundedRectangle(cornerRadius: 14, style: .continuous).fill(t.containerHigh).frame(width: 42, height: 42)
                    Image(systemName: "archivebox").font(.system(size: 18)).foregroundStyle(t.text3)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text("Archived").font(.system(size: 16, weight: .medium)).foregroundStyle(t.text)
                    Text(subtitle).font(.system(size: 13)).foregroundStyle(t.text3)
                }
                Spacer()
                Image(systemName: "chevron.right").font(.system(size: 14, weight: .semibold)).foregroundStyle(t.text3)
            }
            .padding(.horizontal, 12).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading)
            .background(t.container, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
        }
        .buttonStyle(.plain)
    }
}

/// Full-screen draft project composer (launched from the header pen or a message's project action).
struct DraftThreadView: View {
    let quoteId: Int64
    let quoteText: String
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    @State private var draft = ""
    @State private var creating = false
    @FocusState private var focused: Bool

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Button { dismiss() } label: {
                    Image(systemName: "chevron.left").font(.system(size: 16, weight: .semibold)).foregroundStyle(t.text)
                        .frame(width: 42, height: 42).glassSurface(in: Circle(), tint: t.container, interactive: true).contentShape(Circle())
                }
                .buttonStyle(.plain).accessibilityLabel("Back")
                Text("New project").font(.system(size: 18, weight: .semibold)).foregroundStyle(t.text)
                Spacer()
            }
            .padding(.horizontal, 14).padding(.vertical, 6)

            Spacer()

            VStack(spacing: 10) {
                if !quoteText.isEmpty {
                    HStack(spacing: 8) {
                        RoundedRectangle(cornerRadius: 2).fill(t.primary).frame(width: 3)
                        Text(anchorText(quoteText)).font(.system(size: 14)).foregroundStyle(t.text2).lineLimit(3)
                        Spacer()
                    }
                    .padding(12).background(t.container, in: RoundedRectangle(cornerRadius: 14, style: .continuous)).padding(.horizontal, 16)
                }
                Text("Start a project to keep side work out of Chat.")
                    .font(.system(size: 14)).foregroundStyle(t.text3).multilineTextAlignment(.center).padding(.horizontal, 32)
            }

            Spacer()

            HStack(alignment: .bottom, spacing: 8) {
                TextField("Ask anything", text: $draft, axis: .vertical)
                    .lineLimit(1...6).font(.body).foregroundStyle(t.text).focused($focused)
                    .padding(.horizontal, 16).padding(.vertical, 10).frame(minHeight: 42)
                    .glassSurface(in: RoundedRectangle(cornerRadius: 22, style: .continuous), tint: t.containerHigh)

                let canSend = !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !creating
                Button {
                    let msg = draft.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !msg.isEmpty else { return }
                    creating = true
                    Task {
                        if let created = await model.createThread(text: msg, quoteId: quoteId, quoteText: quoteText) {
                            if !model.navPath.isEmpty { model.navPath[model.navPath.count - 1] = .thread(created.id) }
                            else { model.navPath = [.thread(created.id)] }
                        }
                        creating = false
                    }
                } label: {
                    Group {
                        if creating { ProgressView().controlSize(.small).tint(t.onPrimary) }
                        else { Image(systemName: "arrow.up").font(.system(size: 16, weight: .bold)) }
                    }
                    .foregroundStyle(canSend ? t.onPrimary : t.text3)
                    .frame(width: 42, height: 42)
                    .background(canSend ? t.primary : t.containerHigh.opacity(0.75), in: Circle()).contentShape(Circle())
                }
                .buttonStyle(.plain).disabled(!canSend).accessibilityLabel("Send")
            }
            .padding(.horizontal, 12).padding(.vertical, 4)
        }
        .background(t.surfaceLow.ignoresSafeArea())
        .toolbar(.hidden, for: .navigationBar)
        .onAppear { focused = true }
    }
}

/// Shared detail timeline container for Side Threads, Shikigami Workers, and Terminal Sessions.
struct DetailTimelineView<TrailingHeader: View, Banner: View, Footer: View>: View {
    let kind: String
    let id: String
    let title: String
    let subtitle: String
    let subtitleColor: Color
    let emptyText: String?
    let composerPlaceholder: String
    let showComposer: Bool
    let isBusy: Bool
    let showStop: Bool
    let showUnreadDot: Bool
    let contextPercent: Int?
    let detailsAccessibilityLabel: String
    let onOpenDetails: (() -> Void)?
    @Bindable var model: Model
    @ViewBuilder let trailingHeader: () -> TrailingHeader
    @ViewBuilder let banner: () -> Banner
    @ViewBuilder let footer: () -> Footer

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
    @State private var lightboxFile: String?
    @State private var downloadShareURL: URL?

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    banner()

                    if model.detailLoading && model.detailItems.isEmpty {
                        ProgressView().tint(t.primary).frame(maxWidth: .infinity).padding(.top, 48)
                    } else if let emptyText, model.detailItems.isEmpty && model.detailPending.isEmpty {
                        Text(emptyText).font(.system(size: 14)).foregroundStyle(t.text3)
                            .frame(maxWidth: .infinity).padding(.top, 48)
                    } else {
                        ForEach(model.detailItems) { item in
                            ChatRowView(
                                item: item, model: model, lane: "c", allowReply: false,
                                onOpenImage: { lightboxFile = $0 },
                                onDownloadFile: { file in
                                    Task { if let url = try? await model.downloadUpload(file) { downloadShareURL = url } }
                                },
                                onOpenLocalFile: { ref in
                                    Task {
                                        if let url = try? await model.downloadLocalFile(ref) { downloadShareURL = url }
                                        else { model.showToast("Couldn't open \(ref.displayName)") }
                                    }
                                }
                            )
                            .id(item.id)
                        }
                    }

                    ForEach(model.detailPending) { pending in
                        DetailPendingBubble(pending: pending) { model.retryDetailPending(kind: kind, id: id, pending) }
                    }

                    footer()

                    Color.clear.frame(height: 1).id("bottom")
                        .onAppear { if !pinTracker.state.hasGeometry && !pinTracker.state.userInteracting { pinTracker.setPinned(true) } }
                        .onDisappear { if !pinTracker.state.hasGeometry && pinTracker.state.userInteracting { pinTracker.setPinned(false) } }
                }
                .padding(.horizontal, 16).padding(.top, 12)
            }
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            .background(t.surfaceLow)
            .trackBottomScroll(
                tracker: pinTracker,
                onUserScrollStart: { settleTask?.cancel() },
                onRepin: { if pinTracker.state.pinned && !pinTracker.state.userInteracting { proxy.scrollTo("bottom", anchor: .bottom) } }
            )
            .safeAreaInset(edge: .top, spacing: 0) { header }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if showComposer {
                    DetailComposer(
                        placeholder: composerPlaceholder, draft: $draft,
                        attachedImages: $attachedImages, attachedFiles: $attachedFiles,
                        isBusy: isBusy, onPickPhotos: { pickingPhotos = true }, onPickFile: { pickingFile = true },
                        onStop: showStop ? { model.stopDetail(kind: kind, id: id) } : nil, onSend: send
                    )
                }
            }
            .onChange(of: model.detailLoadGeneration) { _, _ in
                guard !model.detailItems.isEmpty, !pinTracker.state.userInteracting else { return }
                settleBottom(proxy: proxy)
            }
            .onChange(of: model.detailItems.last?.id) { oldId, newId in
                guard newId != nil, !pinTracker.state.userInteracting else { return }
                if oldId == nil { settleBottom(proxy: proxy) }
                else if pinTracker.state.pinned {
                    pinTracker.beginPin(now: Date().timeIntervalSinceReferenceDate, settleFor: 0.4)
                    withAnimation(Motion.spring) { proxy.scrollTo("bottom", anchor: .bottom) }
                }
            }
            .onChange(of: model.detailPending.count) { oldCount, newCount in
                guard newCount > oldCount else { return }
                pinTracker.beginPin(now: Date().timeIntervalSinceReferenceDate, settleFor: 0.4)
                withAnimation(Motion.spring) { proxy.scrollTo("bottom", anchor: .bottom) }
            }
            .onDisappear { settleTask?.cancel(); settleTask = nil }
        }
        .toolbar(.hidden, for: .navigationBar)
        .photosPicker(isPresented: $pickingPhotos, selection: $selectedPhotos, maxSelectionCount: 4, matching: .images)
        .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.data, .item]) { result in
            guard case .success(let url) = result else { return }
            let ok = url.startAccessingSecurityScopedResource()
            defer { if ok { url.stopAccessingSecurityScopedResource() } }
            if let data = try? Data(contentsOf: url) { attachedFiles.append((name: url.lastPathComponent, data: data)) }
        }
        .onChange(of: selectedPhotos) { _, picked in
            guard !picked.isEmpty else { return }
            Task {
                for item in picked { if let data = try? await item.loadTransferable(type: Data.self) { attachedImages.append(data) } }
                selectedPhotos = []
            }
        }
        .fullScreenCover(isPresented: Binding(get: { lightboxFile != nil }, set: { if !$0 { lightboxFile = nil } })) {
            if let file = lightboxFile { ImageLightboxView(file: file, model: model) { lightboxFile = nil } }
        }
        .sheet(isPresented: Binding(get: { downloadShareURL != nil }, set: { if !$0 { downloadShareURL = nil } })) {
            if let url = downloadShareURL { ShareSheet(items: [url]) }
        }
        .task(id: "\(kind):\(id)") { await model.openDetail(kind: kind, id: id) }
        .onDisappear { model.closeDetail(id: id) }
    }

    private func settleBottom(proxy: ScrollViewProxy) {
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

    private var header: some View {
        HStack(spacing: 10) {
            Button { dismiss() } label: {
                ZStack(alignment: .topTrailing) {
                    Image(systemName: "chevron.left").font(.system(size: 16, weight: .semibold)).foregroundStyle(t.text)
                        .frame(width: 42, height: 42).glassSurface(in: Circle(), tint: t.container, interactive: true)
                    if showUnreadDot && model.unreadChat > 0 {
                        Circle().fill(t.primary).frame(width: 9, height: 9).offset(x: 1, y: -1).allowsHitTesting(false)
                    }
                }
                .contentShape(Circle())
            }
            .buttonStyle(.plain).accessibilityLabel("Back")

            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(.system(size: 16, weight: .semibold)).foregroundStyle(t.text).lineLimit(1)
                if !subtitle.isEmpty {
                    Text(subtitle).font(.caption).foregroundStyle(subtitleColor).lineLimit(1)
                }
            }

            Spacer(minLength: 6)
            trailingHeader()

            if let onOpenDetails {
                Button(action: onOpenDetails) { ContextRingButton(percent: contextPercent) }
                    .buttonStyle(.plain).accessibilityLabel(detailsAccessibilityLabel)
            } else {
                ContextRingButton(percent: contextPercent)
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 6).background(t.surface)
    }

    private func send() {
        let msg = draft, imgs = attachedImages, fls = attachedFiles
        guard !msg.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !imgs.isEmpty || !fls.isEmpty else { return }
        draft = ""; attachedImages = []; attachedFiles = []
        model.sendDetailMessage(kind: kind, id: id, text: msg, images: imgs, files: fls)
    }
}

/// Live side-thread conversation matching Android's AgentPage (kind "thread").
struct ThreadDetailView: View {
    let threadId: String
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var showSendSheet = false
    @State private var showDetails = false

    private var thread: ThreadInfo? { model.thread(id: threadId) }
    private var isBusy: Bool { thread?.busy ?? false }
    private var isReadOnly: Bool { !(thread?.shikigami.isEmpty ?? true) }

    var body: some View {
        let sub = isBusy ? ((thread?.doing.isEmpty ?? true) ? "Working\u{2026}" : (thread?.doing ?? "")) : (thread?.model ?? "")
        DetailTimelineView(
            kind: "thread", id: threadId, title: thread?.name ?? "Project",
            subtitle: sub, subtitleColor: isBusy ? t.primary : t.text3,
            emptyText: "No messages in this project yet", composerPlaceholder: "Reply in project",
            showComposer: !isReadOnly, isBusy: isBusy, showStop: true, showUnreadDot: true,
            contextPercent: thread?.contextPercent, detailsAccessibilityLabel: "Project details",
            onOpenDetails: { showDetails = true }, model: model
        ) {
            if !isReadOnly {
                Button { showSendSheet = true } label: {
                    Text("Send").font(.system(size: 13, weight: .semibold)).foregroundStyle(t.onTonal)
                        .padding(.horizontal, 14).frame(height: 38).background(t.tonal, in: Capsule()).contentShape(Capsule())
                }
                .buttonStyle(.plain)
            }
        } banner: {
            if let th = thread, !th.shikigami.isEmpty {
                HStack(spacing: 8) {
                    Image(systemName: "person.fill").foregroundStyle(t.primary)
                    Text("Promoted to an agent. This project is read-only.").font(.caption).foregroundStyle(t.text2)
                }
                .padding(12).frame(maxWidth: .infinity, alignment: .leading)
                .background(t.container, in: RoundedRectangle(cornerRadius: 14))
            }
        } footer: {
            if isBusy {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small).tint(t.primary)
                    let doing = thread?.doing ?? ""
                    Text(doing.isEmpty ? "Working\u{2026}" : doing).font(.system(size: 13)).foregroundStyle(t.text3).lineLimit(1)
                }
                .padding(.vertical, 4)
            }
        }
        .sheet(isPresented: $showSendSheet) { SendThreadSheet(threadId: threadId, model: model) }
        .sheet(isPresented: $showDetails) { if let th = thread { ThreadDetailsSheet(thread: th, model: model) } }
    }
}

/// Circular context usage ring button for detail page headers (matches Android's ContextRing).
struct ContextRingButton: View {
    let percent: Int?
    @Environment(\.tokens) private var t

    var body: some View {
        let frac = Double(percent ?? 0) / 100.0
        let color: Color = (percent ?? 0) >= 85 ? t.error : ((percent ?? 0) >= 65 ? t.warn : t.primary)
        ZStack {
            Circle().stroke(t.containerHighest, lineWidth: 2.5).padding(3)
            Circle().trim(from: 0, to: min(1, max(0, frac)))
                .stroke(color, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
                .rotationEffect(.degrees(-90)).padding(3)
            if let p = percent {
                Text("\(p)").font(.system(size: 10, weight: .semibold).monospacedDigit()).foregroundStyle(t.text2)
            } else {
                Image(systemName: "info").font(.system(size: 13, weight: .semibold)).foregroundStyle(t.text2)
            }
        }
        .frame(width: 40, height: 40)
        .glassSurface(in: Circle(), tint: t.container, interactive: true).contentShape(Circle())
    }
}

/// Shared composer for Thread, Worker, and Session detail pages with photo/file attachments and Stop button.
struct DetailComposer: View {
    let placeholder: String
    @Binding var draft: String
    @Binding var attachedImages: [Data]
    @Binding var attachedFiles: [(name: String, data: Data)]
    let isBusy: Bool
    let onPickPhotos: () -> Void
    let onPickFile: () -> Void
    let onStop: (() -> Void)?
    let onSend: () -> Void
    @Environment(\.tokens) private var t

    private var canSend: Bool {
        !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !attachedImages.isEmpty || !attachedFiles.isEmpty
    }

    var body: some View {
        VStack(spacing: 6) {
            if !attachedImages.isEmpty || !attachedFiles.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(Array(attachedImages.enumerated()), id: \.offset) { idx, data in
                            ZStack(alignment: .topTrailing) {
                                if let ui = Model.shared.thumbnailImage(for: data) {
                                    Image(uiImage: ui).resizable().scaledToFill()
                                        .frame(width: 56, height: 56).clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                                }
                                Button { if attachedImages.indices.contains(idx) { attachedImages.remove(at: idx) } } label: {
                                    Image(systemName: "xmark.circle.fill").font(.system(size: 16))
                                        .foregroundStyle(t.text, t.surfaceLowest).padding(3)
                                        .frame(width: 36, height: 36, alignment: .topTrailing).contentShape(Circle())
                                }
                                .buttonStyle(.plain).accessibilityLabel("Remove photo")
                            }
                        }
                        ForEach(Array(attachedFiles.enumerated()), id: \.offset) { idx, file in
                            HStack(spacing: 4) {
                                Image(systemName: "doc").foregroundStyle(t.primary)
                                Text(file.name).foregroundStyle(t.text).lineLimit(1)
                                Button { if attachedFiles.indices.contains(idx) { attachedFiles.remove(at: idx) } } label: {
                                    Image(systemName: "xmark").font(.system(size: 11, weight: .semibold))
                                        .foregroundStyle(t.text3).frame(width: 36, height: 36).contentShape(Circle())
                                }
                                .buttonStyle(.plain).accessibilityLabel("Remove \(file.name)")
                            }
                            .font(.caption).padding(.leading, 12).padding(.trailing, 2).frame(minHeight: 36)
                            .background(t.containerHigh, in: Capsule())
                        }
                    }
                    .padding(.horizontal, 14)
                }
            }

            HStack(alignment: .bottom, spacing: 8) {
                Menu {
                    Button(action: onPickPhotos) { Label("Photo", systemImage: "photo") }
                    Button(action: onPickFile) { Label("File", systemImage: "doc") }
                } label: {
                    Image(systemName: "plus").font(.system(size: 16, weight: .semibold)).foregroundStyle(t.text2)
                        .frame(width: 42, height: 42).glassSurface(in: Circle(), tint: t.container, interactive: true).contentShape(Circle())
                }
                .buttonStyle(.plain).accessibilityLabel("Attach photo or file")

                TextField(placeholder, text: $draft, axis: .vertical)
                    .lineLimit(1...6).font(.body).foregroundStyle(t.text)
                    .padding(.horizontal, 16).padding(.vertical, 10).frame(minHeight: 42)
                    .glassSurface(in: RoundedRectangle(cornerRadius: 22, style: .continuous), tint: t.containerHigh)

                if isBusy && !canSend, let onStop {
                    Button(action: onStop) {
                        Image(systemName: "stop.fill").font(.system(size: 14, weight: .bold)).foregroundStyle(t.onPrimaryContainer)
                            .frame(width: 42, height: 42).background(t.primaryContainer, in: Circle()).contentShape(Circle())
                    }
                    .buttonStyle(.plain).accessibilityLabel("Stop")
                } else {
                    Button(action: onSend) {
                        Image(systemName: "arrow.up").font(.system(size: 16, weight: .bold))
                            .foregroundStyle(canSend ? t.onPrimary : t.text3).frame(width: 42, height: 42)
                            .background(canSend ? t.primary : t.containerHigh.opacity(0.75), in: Circle()).contentShape(Circle())
                    }
                    .buttonStyle(.plain).disabled(!canSend).accessibilityLabel("Send")
                }
            }
            .glassGroup(spacing: 8).padding(.horizontal, 12).padding(.vertical, 4)
        }
    }
}

struct DetailPendingBubble: View {
    let pending: PendingMessage
    let onRetry: () -> Void
    @Environment(\.tokens) private var t

    private var shape: UnevenRoundedRectangle {
        UnevenRoundedRectangle(topLeadingRadius: 20, bottomLeadingRadius: 20, bottomTrailingRadius: 4, topTrailingRadius: 20, style: .continuous)
    }

    var body: some View {
        HStack {
            Spacer(minLength: 44)
            VStack(alignment: .trailing, spacing: 4) {
                if !pending.text.isEmpty {
                    Text(pending.text).font(.body).padding(.horizontal, 16).padding(.vertical, 11)
                        .background(pending.failed ? t.errorContainer : t.primaryContainer.opacity(0.62), in: shape)
                        .foregroundStyle(pending.failed ? t.onErrorContainer : t.onPrimaryContainer)
                        .onTapGesture { if pending.failed { onRetry() } }
                }
                if pending.failed {
                    Button("Not sent. Tap to retry.", action: onRetry)
                        .font(.caption2.weight(.medium)).foregroundStyle(t.error).buttonStyle(.plain)
                }
            }
        }
    }
}

/// Shared key-value fact row and pill grid used by ThreadDetailsSheet and WorkerDetailsSheet.
struct DetailFactRow: View {
    let label: String
    let value: String
    @Environment(\.tokens) private var t
    var body: some View {
        HStack {
            Text(label).font(.system(size: 14)).foregroundStyle(t.text3)
            Spacer()
            Text(value).font(.system(size: 14, weight: .medium)).foregroundStyle(t.text).lineLimit(1)
        }
    }
}

struct OptionPillGrid: View {
    let options: [(id: String, label: String)]
    let selected: String
    var maxCols: Int = 3
    var height: CGFloat = 38
    let onSelect: (String) -> Void
    @Environment(\.tokens) private var t

    var body: some View {
        let colCount = options.count <= 3 ? max(1, options.count) : maxCols
        let cols = Array(repeating: GridItem(.flexible(), spacing: 8), count: colCount)
        LazyVGrid(columns: cols, spacing: 8) {
            ForEach(options, id: \.id) { opt in
                Button { onSelect(opt.id) } label: {
                    Text(opt.label).font(.caption.weight(.semibold)).lineLimit(1)
                        .foregroundStyle(selected == opt.id ? t.onPrimary : t.text2)
                        .padding(.horizontal, 8).frame(maxWidth: .infinity).frame(height: height)
                        .background(selected == opt.id ? t.primary : t.containerHigh, in: Capsule())
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
            }
        }
    }
}

// MARK: - Send to Seimei & Thread Details Sheets

private struct SendThreadSheet: View {
    let threadId: String
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    @State private var text = ""
    @State private var ready = false
    @State private var busy = false
    @State private var error: String?

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 14) {
                TextEditor(text: $text)
                    .font(.system(size: 16)).foregroundStyle(t.text).scrollContentBackground(.hidden)
                    .padding(12).frame(minHeight: 150)
                    .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .overlay(alignment: .topLeading) {
                        if text.isEmpty {
                            Text(ready ? "What \(model.brand) should know" : "Writing a summary\u{2026}")
                                .font(.system(size: 15)).foregroundStyle(t.text3).padding(18).allowsHitTesting(false)
                        }
                    }
                    .disabled(!ready)

                if let error { Text(error).font(.caption).foregroundStyle(t.error) }
                Spacer()

                HStack {
                    Spacer()
                    Button { dismiss() } label: {
                        Text("Cancel").foregroundStyle(t.text2).padding(.horizontal, 14).frame(height: 40).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    Button {
                        busy = true
                        Task {
                            error = await model.threadPost(id: threadId, text: text.trimmingCharacters(in: .whitespacesAndNewlines))
                            busy = false
                            if error == nil { dismiss() }
                        }
                    } label: {
                        Text("Send").font(.system(size: 15, weight: .semibold)).foregroundStyle(t.onPrimary)
                            .padding(.horizontal, 20).frame(height: 40).background(t.primary, in: Capsule()).contentShape(Capsule())
                    }
                    .buttonStyle(.plain).disabled(!ready || busy || text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            .padding(20).background(t.container.ignoresSafeArea())
            .navigationTitle("Send to \(model.brand)").navigationBarTitleDisplayMode(.inline)
        }
        .presentationDetents([.medium, .large])
        .task {
            switch await model.threadSummary(id: threadId) {
            case .success(let summary): text = summary
            case .failure(let err): error = "\(err.localizedDescription). Write it yourself."
            }
            ready = true
        }
    }
}

private struct ThreadDetailsSheet: View {
    let thread: ThreadInfo
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.dismiss) private var dismiss

    @State private var selectedModel: String
    @State private var selectedEffort: String
    @State private var selectedAccount = "auto"
    @State private var selectedHarness: String
    @State private var promoteHarness: String
    @State private var promoteModel: String
    @State private var promoteEffort: String
    @State private var promoteAccount = "auto"
    @State private var showPromote = false
    @State private var shikiName: String
    @State private var shikiCwd: String
    @State private var shikiTask = ""
    @State private var busy = false
    @State private var error: String?

    init(thread: ThreadInfo, model: Model) {
        self.thread = thread; self.model = model
        let raw = canonicalHarnessId(thread.harness)
        let fallback = model.harnesses.threadHarness.isEmpty ? model.harnesses.defaultHarness : model.harnesses.threadHarness
        let harness = raw.isEmpty ? (fallback.isEmpty ? (model.harness.isEmpty ? "claude" : model.harness) : fallback) : raw
        _selectedHarness = State(initialValue: harness)
        _promoteHarness = State(initialValue: harness)
        _selectedModel = State(initialValue: thread.model)
        _promoteModel = State(initialValue: thread.model)
        _selectedEffort = State(initialValue: "")
        _promoteEffort = State(initialValue: "high")
        _shikiName = State(initialValue: thread.name)
        _shikiCwd = State(initialValue: model.lastThreadCwd.isEmpty ? "~" : model.lastThreadCwd)
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if showPromote { promoteForm } else { detailsBody }
                }
                .padding(20)
            }
            .background(t.container.ignoresSafeArea())
            .navigationTitle(showPromote ? "Make this an agent" : thread.name)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .topBarTrailing) { Button("Done") { dismiss() } } }
        }
        .presentationDetents([.medium, .large])
    }

    @ViewBuilder
    private var detailsBody: some View {
        Text("Project").font(.caption).foregroundStyle(t.text3)
        VStack(spacing: 8) {
            if !thread.harness.isEmpty { DetailFactRow(label: "Harness", value: model.harnesses.label(for: thread.harness)) }
            DetailFactRow(label: "Model", value: thread.model.isEmpty ? "default" : thread.model)
            if let pct = thread.contextPercent { DetailFactRow(label: "Context", value: "\(pct)% used") }
            if thread.created > 0 { DetailFactRow(label: "Started", value: whenText(thread.created)) }
        }
        .padding(14).background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

        if thread.shikigami.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text("Model & effort").font(.caption.weight(.semibold)).foregroundStyle(t.text2)
                HarnessPickerView(
                    model: model, harness: $selectedHarness, modelId: $selectedModel,
                    effort: $selectedEffort, account: $selectedAccount,
                    options: [HarnessOption(id: selectedHarness, label: model.harnesses.label(for: selectedHarness))],
                    allowHarnessChange: false
                ) { change in
                    guard change == .model, !selectedModel.isEmpty else { return }
                    Task { error = await model.threadTune(id: thread.id, model: selectedModel) }
                }
            }
            Button { withAnimation(Motion.snappy) { showPromote = true } } label: {
                Label("Make this an agent", systemImage: "person.fill").font(.subheadline.weight(.medium))
                    .foregroundStyle(t.onTonal).frame(maxWidth: .infinity).frame(height: 46)
                    .background(t.tonal, in: Capsule()).contentShape(Capsule())
            }
            .buttonStyle(.plain)
        }

        Button {
            dismiss()
            model.setThreadArchived(id: thread.id, archived: !thread.archived)
        } label: {
            Label(thread.archived ? "Unarchive" : "Archive", systemImage: "archivebox").font(.system(size: 15, weight: .medium))
                .foregroundStyle(t.onTonal).frame(maxWidth: .infinity).frame(height: 46)
                .background(t.tonal, in: Capsule()).contentShape(Capsule())
        }
        .buttonStyle(.plain)

        if let error { Text(error).font(.caption).foregroundStyle(t.error) }
    }

    private var promoteForm: some View {
        VStack(alignment: .leading, spacing: 12) {
            TextField("Name", text: $shikiName).padding(12).background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12))
            TextField("Folder", text: $shikiCwd).font(.system(size: 14, design: .monospaced))
                .padding(12).background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12))
            Text("Harness").font(.caption.weight(.semibold)).foregroundStyle(t.text2)
            HarnessPickerView(
                model: model, harness: $promoteHarness, modelId: $promoteModel,
                effort: $promoteEffort, account: $promoteAccount
            )
            TextField("What it should do", text: $shikiTask, axis: .vertical).lineLimit(3...6)
                .padding(12).background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12))
            if let error { Text(error).font(.caption).foregroundStyle(t.error) }
            HStack {
                Button { withAnimation(Motion.snappy) { showPromote = false } } label: {
                    Text("Back").foregroundStyle(t.text2).padding(.horizontal, 8).frame(height: 40).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                Spacer()
                Button {
                    busy = true
                    Task {
                        let picker = HarnessPickerState(
                            registry: model.harnesses, selected: promoteHarness,
                            model: promoteModel, effort: promoteEffort, account: promoteAccount
                        )
                        error = await model.threadShikigami(
                            id: thread.id, name: shikiName, cwd: shikiCwd, picker: picker, task: shikiTask,
                            project: thread.name
                        )
                        busy = false
                        if error == nil { dismiss() }
                    }
                } label: {
                    Text("Summon").font(.system(size: 15, weight: .semibold)).foregroundStyle(t.onPrimary)
                        .padding(.horizontal, 20).frame(height: 40).background(t.primary, in: Capsule()).contentShape(Capsule())
                }
                .buttonStyle(.plain).disabled(busy || shikiTask.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
    }
}
