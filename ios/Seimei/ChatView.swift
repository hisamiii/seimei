import PhotosUI
import SeimeiKit
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import WebKit

/// Native chat and trajectory feed anchored to the bottom, matching Android's ChatUi with Liquid Glass controls.
struct ChatView: View {
    @Bindable var model: Model
    let lane: String
    @Environment(\.tokens) private var t
    @Environment(\.scenePhase) private var scenePhase

    @State private var pickingPhotos = false
    @State private var selectedPhotos: [PhotosPickerItem] = []
    @State private var pickingFile = false
    @State private var pinTracker = BottomPinTracker(pinned: true)
    @State private var isPinned = true
    @State private var settleTask: Task<Void, Never>?
    @State private var lightboxFile: String?
    @State private var downloadShareURL: URL?
    @State private var composerHeight: CGFloat = 68

    private var items: [ChatItem] {
        lane == "t" ? model.trajectoryItems : model.chatItems
    }

    private var bottomSignature: String {
        "\(items.count):\(items.last?.id ?? "")"
    }

    var body: some View {
        ScrollViewReader { proxy in
            ZStack(alignment: .bottomTrailing) {
                messageScroll(proxy: proxy)
                    .safeAreaInset(edge: .bottom, spacing: 0) {
                        if lane == "c" || lane == "t" {
                            ChatComposerView(
                                model: model,
                                lane: lane,
                                pickingPhotos: $pickingPhotos,
                                pickingFile: $pickingFile
                            )
                            .background {
                                GeometryReader { geo in
                                    Color.clear
                                        .onAppear { updateComposerHeight(geo.size.height) }
                                        .onChange(of: geo.size.height) { _, h in updateComposerHeight(h) }
                                }
                            }
                        }
                    }

                if !isPinned && !items.isEmpty {
                    latestButton(proxy: proxy)
                        .padding(.trailing, 16)
                        .padding(.bottom, max(64, composerHeight + 12))
                        .transition(.scale(scale: 0.85).combined(with: .opacity))
                }
            }
            .animation(Motion.snappy, value: isPinned)
        }
        .photosPicker(isPresented: $pickingPhotos, selection: $selectedPhotos, maxSelectionCount: 4, matching: .images)
        .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.data, .item]) { result in
            handleFileImport(result)
        }
        .onChange(of: selectedPhotos) { _, picked in
            handlePhotoSelection(picked)
        }
        .fullScreenCover(isPresented: Binding(get: { lightboxFile != nil }, set: { if !$0 { lightboxFile = nil } })) {
            if let file = lightboxFile {
                ImageLightboxView(file: file, model: model) { lightboxFile = nil }
            }
        }
        .sheet(isPresented: Binding(get: { downloadShareURL != nil }, set: { if !$0 { downloadShareURL = nil } })) {
            if let url = downloadShareURL {
                ShareSheet(items: [url])
            }
        }
        .onDisappear {
            settleTask?.cancel()
            settleTask = nil
        }
    }

    private func updateComposerHeight(_ height: CGFloat) {
        guard height > 0 else { return }
        if abs(composerHeight - height) > 0.5 {
            composerHeight = height
        }
        if model.chatLane == lane && abs(model.composerHeight - height) > 0.5 {
            model.composerHeight = height
        }
    }

    private func pinToBottom(proxy: ScrollViewProxy, animated: Bool, settle: Bool) {
        guard model.gotoItemKey == nil else { return }
        pinTracker.beginPin(now: Date().timeIntervalSinceReferenceDate, settleFor: settle ? 0.9 : 0.25)
        if !isPinned { isPinned = true }
        settleTask?.cancel()
        if animated {
            withAnimation(Motion.spring) {
                proxy.scrollTo("bottom", anchor: .bottom)
            }
        } else {
            proxy.scrollTo("bottom", anchor: .bottom)
        }
        guard settle else { return }
        settleTask = runBottomSettle(
            proxy: proxy,
            isPinned: { pinTracker.state.pinned },
            isInteracting: { pinTracker.state.userInteracting },
            isLoadingOlder: { model.loadingOlder },
            needsTick: { !pinTracker.state.hasGeometry || pinTracker.state.lastDistance > BottomPinState.repinThreshold }
        )
    }

    private func latestButton(proxy: ScrollViewProxy) -> some View {
        Button {
            pinToBottom(proxy: proxy, animated: true, settle: true)
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "arrow.down")
                    .font(.system(size: 13, weight: .semibold))
                Text("Latest")
                    .font(.system(size: 13, weight: .semibold))
            }
            .foregroundStyle(t.text)
            .padding(.horizontal, 14)
            .frame(height: 40)
            .glassSurface(in: Capsule(), tint: t.containerHigh, interactive: true)
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
    }

    private func messageScroll(proxy: ScrollViewProxy) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 12) {
                if model.hasOlder {
                    loadOlderButton
                }

                if items.isEmpty && model.pendingMessages.isEmpty && model.awaySince == nil {
                    emptyState
                }

                ForEach(items) { item in
                    ChatRowView(
                        item: item,
                        model: model,
                        lane: lane,
                        flashing: model.flashingItemKey == item.id,
                        allowRunningSpinner: model.dispatcherBusy,
                        onOpenImage: { lightboxFile = $0 },
                        onDownloadFile: { downloadFile($0) },
                        onOpenLocalFile: { downloadLocal($0) }
                    )
                    .id(item.id)
                }

                if lane == "c" {
                    pendingBubbles
                }

                LiveStreamsSection(model: model, lane: lane, onFallbackScroll: {
                    guard pinTracker.state.pinned, !pinTracker.state.userInteracting, !pinTracker.state.hasGeometry else { return }
                    proxy.scrollTo("bottom", anchor: .bottom)
                })

                if !model.online, let since = model.awaySince {
                    awayCard(since: since)
                }

                Color.clear
                    .frame(height: 1)
                    .id("bottom")
                    .onAppear {
                        if !pinTracker.state.hasGeometry && !pinTracker.state.userInteracting {
                            pinTracker.setPinned(true)
                            if !isPinned { isPinned = true }
                        }
                    }
                    .onDisappear {
                        if !pinTracker.state.hasGeometry && pinTracker.state.userInteracting {
                            pinTracker.setPinned(false)
                            if isPinned { isPinned = false }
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
            loadingOlder: model.loadingOlder,
            onPinnedChange: { pinned in
                if isPinned != pinned { isPinned = pinned }
            },
            onUserScrollStart: {
                settleTask?.cancel()
            },
            onRepin: {
                guard pinTracker.state.pinned, !pinTracker.state.userInteracting, !model.loadingOlder, model.gotoItemKey == nil else {
                    return
                }
                proxy.scrollTo("bottom", anchor: .bottom)
            }
        )
        .onAppear {
            if model.chatLane == lane, let target = model.gotoItemKey {
                model.gotoItemKey = nil
                pinTracker.unpin()
                if isPinned { isPinned = false }
                settleTask?.cancel()
                proxy.scrollTo(target, anchor: .center)
                DispatchQueue.main.async {
                    proxy.scrollTo(target, anchor: .center)
                }
            } else {
                pinToBottom(proxy: proxy, animated: false, settle: true)
            }
        }
        .onChange(of: model.chatLane) { _, activeLane in
            guard activeLane == lane else { return }
            if abs(model.composerHeight - composerHeight) > 0.5 {
                model.composerHeight = composerHeight
            }
            if let target = model.gotoItemKey {
                model.gotoItemKey = nil
                pinTracker.unpin()
                if isPinned { isPinned = false }
                settleTask?.cancel()
                withAnimation(Motion.spring) {
                    proxy.scrollTo(target, anchor: .center)
                }
            }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active && pinTracker.state.pinned && !pinTracker.state.userInteracting && model.gotoItemKey == nil && !items.isEmpty {
                pinToBottom(proxy: proxy, animated: false, settle: true)
            }
        }
        .onChange(of: model.historyGeneration) { _, _ in
            guard model.gotoItemKey == nil else { return }
            if pinTracker.state.pinned && !pinTracker.state.userInteracting {
                pinToBottom(proxy: proxy, animated: false, settle: true)
            }
        }
        .onChange(of: model.gotoItemKey) { _, target in
            guard model.chatLane == lane, let target else { return }
            model.gotoItemKey = nil
            pinTracker.unpin()
            if isPinned { isPinned = false }
            settleTask?.cancel()
            withAnimation(Motion.spring) {
                proxy.scrollTo(target, anchor: .center)
            }
        }
        .onChange(of: bottomSignature) { oldSig, newSig in
            guard !items.isEmpty, !model.loadingOlder else { return }
            let isOpenApproval: Bool = {
                if case .approval(_, _, _, _, _, _, _, let outcome, _, _, _, _, _) = items.last {
                    return outcome == nil
                }
                return false
            }()
            let wasEmpty = oldSig.hasPrefix("0:")
            let oldLastId = oldSig.split(separator: ":", omittingEmptySubsequences: false).dropFirst().first
            let newLastId = newSig.split(separator: ":", omittingEmptySubsequences: false).dropFirst().first
            if wasEmpty {
                pinToBottom(proxy: proxy, animated: false, settle: true)
            } else if !pinTracker.state.userInteracting && (pinTracker.state.pinned || isOpenApproval) {
                pinToBottom(proxy: proxy, animated: oldLastId != newLastId, settle: true)
            }
        }
        .onChange(of: model.pendingMessages.count) { oldCount, newCount in
            guard newCount > oldCount else { return }
            pinToBottom(proxy: proxy, animated: true, settle: true)
        }
        .onChange(of: model.dispatcherBusy) { _, busy in
            guard busy, lane == "c", pinTracker.state.pinned, !pinTracker.state.userInteracting else { return }
            pinToBottom(proxy: proxy, animated: true, settle: false)
        }
    }

    private var emptyState: some View {
        VStack(spacing: 6) {
            Text(lane == "t" ? "No background activity yet" : "Say hello to \(model.brand)")
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(t.text)
            Text(lane == "t" ? "Worker updates and background turns appear here" : "Messages, cards, and results show up here")
                .font(.system(size: 14))
                .foregroundStyle(t.text3)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 64)
    }

    private func awayCard(since: Date) -> some View {
        VStack(spacing: 8) {
            Text("Can't reach the server")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(t.text)
            Text("Since \(shortClock(since.timeIntervalSince1970)). Reconnects on its own.")
                .font(.system(size: 13))
                .foregroundStyle(t.text3)
            Button {
                model.retryNow()
            } label: {
                Text("Try now")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(t.onTonal)
                    .padding(.horizontal, 16)
                    .frame(minHeight: 36)
                    .background(t.tonal, in: Capsule())
                    .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .padding(.top, 2)
        }
        .frame(maxWidth: .infinity)
        .padding(16)
        .background(t.container, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
    }

    private var loadOlderButton: some View {
        Button {
            pinTracker.unpin()
            if isPinned { isPinned = false }
            settleTask?.cancel()
            model.loadOlder()
        } label: {
            Group {
                if model.loadingOlder {
                    ProgressView().controlSize(.small).tint(t.primary)
                } else {
                    Text("Load earlier")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(t.primary)
                }
            }
            .frame(maxWidth: .infinity, minHeight: 40)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder
    private var pendingBubbles: some View {
        ForEach(model.pendingMessages) { pending in
            HStack {
                Spacer(minLength: 44)
                VStack(alignment: .trailing, spacing: 5) {
                    VStack(alignment: .leading, spacing: 6) {
                        if let reply = pending.reply {
                            HStack(spacing: 5) {
                                Image(systemName: "arrowshape.turn.up.left").font(.system(size: 11))
                                Text(anchorText(reply.text)).font(.caption).lineLimit(1)
                            }
                            .foregroundStyle(t.onPrimaryContainer.opacity(0.8))
                            .padding(.horizontal, 8)
                            .padding(.vertical, 4)
                            .background(t.onPrimaryContainer.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
                        }
                        if !pending.imageData.isEmpty {
                            HStack(spacing: 6) {
                                ForEach(Array(pending.imageData.enumerated()), id: \.offset) { _, data in
                                    if let ui = model.thumbnailImage(for: data) {
                                        Image(uiImage: ui)
                                            .resizable()
                                            .scaledToFill()
                                            .frame(width: 64, height: 64)
                                            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                                    }
                                }
                            }
                        }
                        ForEach(pending.fileNames, id: \.self) { fname in
                            HStack(spacing: 6) {
                                Image(systemName: "doc").font(.caption)
                                Text(fname).font(.caption).lineLimit(1)
                            }
                            .foregroundStyle(t.onPrimaryContainer)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 4)
                            .background(t.onPrimaryContainer.opacity(0.14), in: Capsule())
                        }
                        if !pending.text.isEmpty {
                            Text(pending.text)
                                .font(.system(size: 16))
                                .foregroundStyle(pending.failed ? t.onErrorContainer : t.onPrimaryContainer)
                        }
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 11)
                    .background(
                        pending.failed ? t.errorContainer : t.primaryContainer.opacity(0.62),
                        in: userBubbleShape
                    )
                    .overlay(
                        userBubbleShape.stroke(pending.failed ? t.error : Color.clear, lineWidth: 1.5)
                    )
                    .onTapGesture {
                        if pending.failed { model.retryPending(pending) }
                    }

                    if pending.failed {
                        HStack(spacing: 4) {
                            Button {
                                model.retryPending(pending)
                            } label: {
                                Text("Retry")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(t.primary)
                                    .padding(.horizontal, 8)
                                    .frame(minHeight: 36)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            Button {
                                model.dismissPending(pending.id)
                            } label: {
                                Text("Dismiss")
                                    .font(.caption)
                                    .foregroundStyle(t.text3)
                                    .padding(.horizontal, 8)
                                    .frame(minHeight: 36)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
            }
            .transition(.move(edge: .bottom).combined(with: .opacity))
        }
    }

    private var userBubbleShape: UnevenRoundedRectangle {
        UnevenRoundedRectangle(
            topLeadingRadius: 20, bottomLeadingRadius: 20,
            bottomTrailingRadius: 4, topTrailingRadius: 20,
            style: .continuous
        )
    }

    // MARK: - Attachment Handlers

    private func handlePhotoSelection(_ picked: [PhotosPickerItem]) {
        guard !picked.isEmpty else { return }
        Task {
            for item in picked {
                if let data = try? await item.loadTransferable(type: Data.self) {
                    model.chatAttachedImages.append(data)
                }
            }
            selectedPhotos = []
        }
    }

    private func handleFileImport(_ result: Result<URL, Error>) {
        guard case .success(let url) = result else { return }
        let ok = url.startAccessingSecurityScopedResource()
        defer { if ok { url.stopAccessingSecurityScopedResource() } }
        if let data = try? Data(contentsOf: url) {
            model.chatAttachedFiles.append((name: url.lastPathComponent, data: data))
        }
    }

    private func downloadFile(_ file: FileRef) {
        Task {
            do {
                let url = try await model.downloadUpload(file)
                downloadShareURL = url
            } catch {
                model.showToast("Couldn't download \(file.name)")
            }
        }
    }

    private func downloadLocal(_ ref: LocalRef) {
        Task {
            do {
                let url = try await model.downloadLocalFile(ref)
                downloadShareURL = url
            } catch {
                model.showToast("Couldn't open \(ref.displayName)")
            }
        }
    }
}

// MARK: - Swipe Left To Reply

/// Shared coordinate space and preferences so horizontally scrollable blocks suppress swipe-to-reply.
enum SwipeToReplySpace {
    static var space: NamedCoordinateSpace { .named("SwipeToReply") }
}

struct HorizontalScrollExclusionKey: PreferenceKey {
    static let defaultValue: [CGRect] = []

    static func reduce(value: inout [CGRect], nextValue: () -> [CGRect]) {
        value.append(contentsOf: nextValue())
    }
}

struct HorizontalScrollActiveKey: PreferenceKey {
    static let defaultValue = false

    static func reduce(value: inout Bool, nextValue: () -> Bool) {
        value = value || nextValue()
    }
}

struct SwipeToReply<Content: View>: View {
    let enabled: Bool
    let onReply: () -> Void
    @ViewBuilder let content: () -> Content
    @Environment(\.tokens) private var t

    private enum DragPhase: Equatable {
        case inactive
        case pulling(CGFloat)
    }

    private enum DragLock {
        case none
        case pulling
        case rejected
    }

    // Non-observed gesture tracker so rejected vertical scrolls never invalidate SwipeToReply.body.
    private final class SwipeTracker {
        var lock: DragLock = .none
        var startLocation: CGPoint?
        var crossed = false
        var excludedRects: [CGRect] = []
        var horizontalScrollActive = false
    }

    @GestureState(resetTransaction: Transaction(animation: Motion.snappy))
    private var phase: DragPhase = .inactive
    @State private var tracker = SwipeTracker()
    private let threshold: CGFloat = 60

    private var dx: CGFloat {
        if case .pulling(let v) = phase { return v }
        return 0
    }

    private func isExcluded(_ point: CGPoint) -> Bool {
        if tracker.horizontalScrollActive { return true }
        return tracker.excludedRects.contains { $0.insetBy(dx: -2, dy: -2).contains(point) }
    }

    var body: some View {
        let stateTracker = tracker
        ZStack(alignment: .trailing) {
            if dx > 4 {
                Image(systemName: "arrowshape.turn.up.left.fill")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(t.primary)
                    .opacity(Double(min(1, dx / threshold)))
                    .padding(.trailing, 8)
            }
            content()
                .offset(x: -dx)
        }
        // Simultaneous gesture with direction lock and horizontal-scroll exclusion so vertical scroll, tables, and edge swipes stay unblocked.
        .simultaneousGesture(
            DragGesture(minimumDistance: 24, coordinateSpace: SwipeToReplySpace.space)
                .updating($phase) { value, state, _ in
                    guard enabled else { return }
                    if stateTracker.startLocation != value.startLocation {
                        stateTracker.startLocation = value.startLocation
                        stateTracker.lock = .none
                        stateTracker.crossed = false
                    }
                    if stateTracker.lock == .rejected { return }
                    switch state {
                    case .inactive:
                        if isExcluded(value.startLocation) {
                            stateTracker.lock = .rejected
                            return
                        }
                        let tx = value.translation.width
                        let ty = value.translation.height
                        if tx < 0 && abs(tx) > abs(ty) * 1.4 {
                            stateTracker.lock = .pulling
                            state = .pulling(min(threshold * 1.25, -tx))
                        } else {
                            stateTracker.lock = .rejected
                        }
                    case .pulling:
                        if stateTracker.horizontalScrollActive {
                            stateTracker.lock = .rejected
                            state = .inactive
                            return
                        }
                        state = .pulling(max(0, min(threshold * 1.25, -value.translation.width)))
                    }
                }
                .onChanged { value in
                    guard enabled else { return }
                    if stateTracker.startLocation != value.startLocation {
                        stateTracker.startLocation = value.startLocation
                        stateTracker.lock = .none
                        stateTracker.crossed = false
                    }
                    if stateTracker.lock == .none {
                        if isExcluded(value.startLocation) {
                            stateTracker.lock = .rejected
                            return
                        }
                        let tx = value.translation.width
                        let ty = value.translation.height
                        stateTracker.lock = (tx < 0 && abs(tx) > abs(ty) * 1.4) ? .pulling : .rejected
                    }
                    if stateTracker.horizontalScrollActive {
                        stateTracker.lock = .rejected
                        stateTracker.crossed = false
                        return
                    }
                    guard stateTracker.lock == .pulling else { return }
                    let pulled = min(threshold * 1.25, max(0, -value.translation.width))
                    if pulled >= threshold && !stateTracker.crossed {
                        stateTracker.crossed = true
                        UIImpactFeedbackGenerator(style: .light).impactOccurred()
                    }
                }
                .onEnded { value in
                    let shouldReply = stateTracker.lock == .pulling && stateTracker.crossed && !stateTracker.horizontalScrollActive
                        && -value.translation.width >= threshold * 0.8
                    stateTracker.lock = .none
                    stateTracker.startLocation = nil
                    stateTracker.crossed = false
                    if shouldReply { onReply() }
                },
            including: enabled ? .all : .subviews
        )
        .coordinateSpace(SwipeToReplySpace.space)
        .onPreferenceChange(HorizontalScrollExclusionKey.self) { rects in
            if phase == .inactive {
                stateTracker.excludedRects = rects
            }
        }
        .onPreferenceChange(HorizontalScrollActiveKey.self) { active in
            stateTracker.horizontalScrollActive = active
            if active && stateTracker.lock == .pulling {
                stateTracker.lock = .rejected
                stateTracker.crossed = false
            }
        }
        .onChange(of: phase) { _, next in
            if next == .inactive {
                stateTracker.lock = .none
                stateTracker.startLocation = nil
                stateTracker.crossed = false
            }
        }
    }
}

// MARK: - Isolated Streaming & Composer Subviews

/// Isolates high-frequency SSE streaming observation from ChatView's message list.
private struct LiveStreamsSection: View {
    var model: Model
    let lane: String
    let onFallbackScroll: () -> Void
    @Environment(\.tokens) private var t

    var body: some View {
        Group {
            if let stream = model.liveStream, stream.lane == lane, !stream.text.isEmpty {
                MarkdownView(text: stream.text, live: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .id("live-stream")
            } else if model.dispatcherBusy && lane == "c" && model.waitingApprovals == 0 {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small).tint(t.primary)
                    Text("Working\u{2026}")
                        .font(.system(size: 13))
                        .foregroundStyle(t.text3)
                }
                .padding(.vertical, 4)
                .id("busy-dot")
                .transition(.opacity)
            }
        }
        .onChange(of: model.liveTextCount) { _, count in
            guard count > 0, model.liveStream?.lane == lane else { return }
            onFallbackScroll()
        }
    }
}

/// Isolates per-keystroke chatDraft observation from ChatView's ScrollView and message rows.
private struct ChatComposerView: View {
    @Bindable var model: Model
    let lane: String
    @Binding var pickingPhotos: Bool
    @Binding var pickingFile: Bool
    @Environment(\.tokens) private var t

    private var canSend: Bool {
        !model.chatDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !model.chatAttachedImages.isEmpty
            || !model.chatAttachedFiles.isEmpty
    }

    private var showStopButton: Bool {
        model.dispatcherBusy && !canSend
    }

    var body: some View {
        VStack(spacing: 8) {
            if let reply = model.replyTo {
                replyBanner(reply)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }

            if !model.chatAttachedImages.isEmpty || !model.chatAttachedFiles.isEmpty {
                attachmentStrip
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }

            composerRow
        }
        .animation(Motion.spring, value: model.replyTo != nil)
        .animation(Motion.spring, value: model.chatAttachedImages.count + model.chatAttachedFiles.count)
    }

    private func replyBanner(_ reply: ReplyTo) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "arrowshape.turn.up.left")
                .font(.caption)
                .foregroundStyle(t.primary)
            Text(anchorText(reply.text))
                .font(.caption)
                .lineLimit(1)
                .foregroundStyle(t.text2)
            Spacer()
            Button {
                withAnimation(Motion.snappy) { model.replyTo = nil }
            } label: {
                Image(systemName: "xmark.circle.fill")
                    .font(.system(size: 17))
                    .foregroundStyle(t.text3)
                    .frame(width: 36, height: 36)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Cancel reply")
        }
        .padding(.leading, 14)
        .padding(.trailing, 4)
        .padding(.vertical, 2)
        .glassSurface(in: Capsule(), tint: t.container)
        .padding(.horizontal, 14)
    }

    private var attachmentStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(Array(model.chatAttachedImages.enumerated()), id: \.offset) { idx, data in
                    imageAttachmentChip(idx: idx, data: data)
                }
                ForEach(Array(model.chatAttachedFiles.enumerated()), id: \.offset) { idx, file in
                    fileAttachmentChip(idx: idx, name: file.name)
                }
            }
            .padding(.horizontal, 16)
        }
    }

    private func imageAttachmentChip(idx: Int, data: Data) -> some View {
        ZStack(alignment: .topTrailing) {
            if let ui = model.thumbnailImage(for: data) {
                Image(uiImage: ui)
                    .resizable()
                    .scaledToFill()
                    .frame(width: 56, height: 56)
                    .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
            Button {
                withAnimation(Motion.snappy) {
                    if model.chatAttachedImages.indices.contains(idx) {
                        model.chatAttachedImages.remove(at: idx)
                    }
                }
            } label: {
                Image(systemName: "xmark.circle.fill")
                    .font(.system(size: 16))
                    .foregroundStyle(t.text, t.surfaceLowest)
                    .padding(3)
                    .frame(width: 36, height: 36, alignment: .topTrailing)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Remove photo")
        }
    }

    private func fileAttachmentChip(idx: Int, name: String) -> some View {
        HStack(spacing: 5) {
            Image(systemName: "doc").foregroundStyle(t.primary)
            Text(name).foregroundStyle(t.text).lineLimit(1)
            Button {
                withAnimation(Motion.snappy) {
                    if model.chatAttachedFiles.indices.contains(idx) {
                        model.chatAttachedFiles.remove(at: idx)
                    }
                }
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(t.text3)
                    .frame(width: 36, height: 36)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Remove \(name)")
        }
        .font(.caption)
        .padding(.leading, 12)
        .padding(.trailing, 2)
        .frame(minHeight: 36)
        .background(t.containerHigh, in: Capsule())
    }

    private var composerRow: some View {
        HStack(alignment: .bottom, spacing: 8) {
            Menu {
                Button {
                    pickingPhotos = true
                } label: {
                    Label("Photo", systemImage: "photo")
                }
                Button {
                    pickingFile = true
                } label: {
                    Label("File", systemImage: "doc")
                }
            } label: {
                Image(systemName: "plus")
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(t.text2)
                    .frame(width: 42, height: 42)
                    .glassSurface(in: Circle(), tint: t.container, interactive: true)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Attach photo or file")

            TextField("Message \(model.brand)", text: $model.chatDraft, axis: .vertical)
                .lineLimit(1...7)
                .font(.system(size: 16))
                .foregroundStyle(t.text)
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .frame(minHeight: 42)
                .glassSurface(in: RoundedRectangle(cornerRadius: 22, style: .continuous), tint: t.containerHigh)

            if showStopButton {
                Button {
                    model.interrupt()
                } label: {
                    Image(systemName: "stop.fill")
                        .font(.system(size: 14, weight: .bold))
                        .foregroundStyle(t.onPrimaryContainer)
                        .frame(width: 42, height: 42)
                        .background(t.primaryContainer, in: Circle())
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Stop")
                .transition(.scale(scale: 0.78).combined(with: .opacity))
            } else {
                Button {
                    model.sendChatComposer()
                } label: {
                    Image(systemName: "arrow.up")
                        .font(.system(size: 16, weight: .bold))
                        .foregroundStyle(canSend ? t.onPrimary : t.text3)
                        .frame(width: 42, height: 42)
                        .background(canSend ? t.primary : t.containerHigh.opacity(0.75), in: Circle())
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .disabled(!canSend)
                .accessibilityLabel("Send")
                .transition(.scale(scale: 0.78).combined(with: .opacity))
            }
        }
        .glassGroup(spacing: 8)
        .padding(.horizontal, 12)
        .padding(.top, 4)
        .padding(.bottom, 4)
        .animation(Motion.snappy, value: showStopButton)
        .animation(Motion.snappy, value: canSend)
    }
}

// MARK: - Chat Row Renderer

struct ChatRowView: View {
    let item: ChatItem
    @Bindable var model: Model
    let lane: String
    var flashing: Bool = false
    var allowRunningSpinner: Bool = true
    var allowReply: Bool = true
    var onOpenImage: ((String) -> Void)? = nil
    var onDownloadFile: ((FileRef) -> Void)? = nil
    var onOpenLocalFile: ((LocalRef) -> Void)? = nil

    @Environment(\.tokens) private var t
    @State private var showTimestamp = false
    @State private var expanded = false
    @State private var expandedCallIds: Set<String> = []
    @State private var expandedWorkerDone = false
    @State private var showNoteField = false
    @State private var noteInput = ""
    @State private var secretInput = ""
    @State private var secretError: String?

    private var userBubbleShape: UnevenRoundedRectangle {
        UnevenRoundedRectangle(
            topLeadingRadius: 20, bottomLeadingRadius: 20,
            bottomTrailingRadius: 4, topTrailingRadius: 20,
            style: .continuous
        )
    }

    var body: some View {
        rowContent
            .padding(.horizontal, flashing ? 6 : 0)
            .padding(.vertical, flashing ? 4 : 0)
            .background(
                flashing ? t.primary.opacity(0.18) : Color.clear,
                in: RoundedRectangle(cornerRadius: 16, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .stroke(flashing ? t.primary.opacity(0.55) : Color.clear, lineWidth: 1.5)
            )
            .animation(Motion.snappy, value: flashing)
    }

    @ViewBuilder
    private var rowContent: some View {
        switch item {
        case .day(_, let ts):
            dayRow(ts)
        case .msg(_, let role, let text, let images, let ts, let files, let anchor, let replyId, let thread, let threadName, let sender, let offer, let voiced, let local):
            if role == "user" {
                userMessageRow(
                    text: text, images: images, ts: ts, files: files, anchor: anchor,
                    thread: thread, threadName: threadName, sender: sender, voiced: voiced, local: local
                )
            } else {
                assistantMessageRow(
                    text: text, ts: ts, anchor: anchor, replyId: replyId,
                    offer: offer, voiced: voiced
                )
            }
        case .fold(_, let text, let goto):
            foldRow(text: text, goto: goto)
        case .trig(_, let text):
            triggerRow(text)
        case .note(_, let text, let level, let count, _):
            noteRow(text: text, level: level, count: count)
        case .activity(_, let steps):
            activityRow(steps: steps)
        case .worker(_, let event, let name, let wid, let text, let wModel, _, let effort, let settled):
            workerRow(event: event, name: name, wid: wid, text: text, wModel: wModel, effort: effort, settled: settled)
        case .shown(_, let file, let caption, let w, let h, let from, let worker):
            shownRow(file: file, caption: caption, w: w, h: h, from: from, worker: worker)
        case .sent(_, let file, let caption, let ts, let from, let worker):
            sentRow(file: file, caption: caption, ts: ts, from: from, worker: worker)
        case .artifact(_, let artifact, _, let from, let worker):
            artifactRow(artifact: artifact, from: from, worker: worker)
        case .approval(_, let aid, let who, let action, let target, let detail, let expires, let outcome, let options, let sub, let subagent, let done, let secret):
            approvalRow(
                aid: aid, who: who, action: action, target: target, detail: detail,
                expires: expires, outcome: outcome, options: options, sub: sub, subagent: subagent,
                done: done, secret: secret
            )
        }
    }

    private func dayRow(_ ts: Double) -> some View {
        Text(dayLabel(ts))
            .font(.system(size: 12, weight: .semibold))
            .foregroundStyle(t.text3)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 6)
    }

    private func userMessageRow(
        text: String, images: [String], ts: Double, files: [FileRef], anchor: SeimeiKit.Anchor?,
        thread: String, threadName: String, sender: String, voiced: Bool, local: [LocalRef]
    ) -> some View {
        let localImages = local.filter { $0.isImage && !$0.isDenied && !$0.isMissing }
        let localFiles = local.filter { !($0.isImage && !$0.isDenied && !$0.isMissing) }
        return VStack(alignment: .trailing, spacing: 4) {
            if !thread.isEmpty {
                Button {
                    model.openThread(thread)
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "text.bubble").font(.system(size: 11))
                        Text("From \(threadName.isEmpty ? "side thread" : threadName)")
                            .font(.system(size: 12, weight: .medium))
                    }
                    .foregroundStyle(t.text3)
                    .padding(.vertical, 4)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }

            if !sender.isEmpty {
                Text(sender)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(t.text3)
            }

            HStack {
                Spacer(minLength: 42)
                VStack(alignment: .leading, spacing: 6) {
                    if let anchor {
                        anchorChip(anchor, onUser: true)
                    }
                    if !images.isEmpty {
                        LazyVGrid(
                            columns: [GridItem(.adaptive(minimum: 84), spacing: 6)],
                            alignment: .leading,
                            spacing: 6
                        ) {
                            ForEach(images, id: \.self) { img in
                                ServerImageView(file: img, thumb: true, model: model, aspectRatio: 1)
                                    .frame(height: 110)
                                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                                    .onTapGesture { onOpenImage?(img) }
                            }
                        }
                    }
                    if !localImages.isEmpty {
                        LazyVGrid(
                            columns: [GridItem(.adaptive(minimum: 84), spacing: 6)],
                            alignment: .leading,
                            spacing: 6
                        ) {
                            ForEach(localImages) { ref in
                                LocalInlineImageView(ref: ref, model: model)
                                    .frame(height: 110)
                                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                                    .onTapGesture { onOpenLocalFile?(ref) }
                            }
                        }
                    }
                    ForEach(files, id: \.id) { f in
                        FileChipView(file: f, expired: expiredUpload(ts), onUser: true) {
                            onDownloadFile?(f)
                        }
                    }
                    ForEach(localFiles) { ref in
                        LocalFileChipView(ref: ref, onUser: true) {
                            onOpenLocalFile?(ref)
                        }
                    }
                    if !text.isEmpty {
                        HStack(alignment: .top, spacing: 6) {
                            if voiced {
                                Image(systemName: "waveform")
                                    .font(.caption)
                                    .foregroundStyle(t.onPrimaryContainer.opacity(0.75))
                                    .padding(.top, 3)
                            }
                            Text(text)
                                .font(.system(size: 16))
                                .foregroundStyle(t.onPrimaryContainer)
                                .textSelection(.enabled)
                        }
                    }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 11)
                .background(t.primaryContainer, in: userBubbleShape)
                .onTapGesture {
                    withAnimation(Motion.snappy) { showTimestamp.toggle() }
                }
            }

            if showTimestamp && ts > 0 {
                Text(shortClock(ts))
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(t.text3)
                    .transition(.opacity)
            }
        }
    }

    private func assistantMessageRow(
        text: String, ts: Double, anchor: SeimeiKit.Anchor?, replyId: Int64,
        offer: Bool, voiced: Bool
    ) -> some View {
        let quote = allowReply ? item.quote(lane: lane) : nil
        return SwipeToReply(enabled: quote != nil) {
            if let q = quote {
                withAnimation(Motion.snappy) { model.replyTo = q }
            }
        } content: {
            VStack(alignment: .leading, spacing: 6) {
                if let anchor {
                    anchorChip(anchor, onUser: false)
                }
                if voiced {
                    HStack(spacing: 5) {
                        Image(systemName: "waveform").font(.caption2)
                        Text("Voice").font(.caption2.weight(.medium))
                    }
                    .foregroundStyle(t.text3)
                }
                MarkdownView(text: text)
                if offer, let q = quote {
                    tonalActionPill("Ask on the side") {
                        model.openDraftThread(quote: q)
                    }
                } else if lane == "t" && replyId > 0, let q = quote {
                    tonalActionPill("Reply in chat") {
                        model.replyTo = q
                        model.showLane("c")
                    }
                }
                if showTimestamp && ts > 0 {
                    Text(shortClock(ts))
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(t.text3)
                        .transition(.opacity)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
            .onTapGesture {
                withAnimation(Motion.snappy) { showTimestamp.toggle() }
            }
            .contextMenu {
                if let q = quote {
                    Button {
                        model.replyTo = q
                        if lane == "t" { model.showLane("c") }
                    } label: {
                        Label("Reply", systemImage: "arrowshape.turn.up.left")
                    }
                    Button {
                        model.openDraftThread(quote: q)
                    } label: {
                        Label("Ask on the side", systemImage: "text.bubble")
                    }
                }
                Button {
                    UIPasteboard.general.string = text
                    model.showToast("Copied")
                } label: {
                    Label("Copy", systemImage: "doc.on.doc")
                }
            }
        }
    }

    private func anchorChip(_ anchor: SeimeiKit.Anchor, onUser: Bool) -> some View {
        let fg = onUser ? t.onPrimaryContainer : t.text3
        let bg = onUser ? t.onPrimaryContainer.opacity(0.12) : t.container
        return Button {
            model.showLane(anchor.lane, goto: anchor.goto)
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "arrowshape.turn.up.left")
                    .font(.system(size: 11))
                    .foregroundStyle(fg.opacity(0.8))
                Text(anchor.text)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(fg)
                    .lineLimit(1)
            }
            .padding(.horizontal, 9)
            .padding(.vertical, 6)
            .background(bg, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    private func tonalActionPill(_ label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(label)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(t.onTonal)
                .padding(.horizontal, 16)
                .frame(minHeight: 40)
                .background(t.tonal, in: Capsule())
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .padding(.top, 4)
    }

    private func foldRow(text: String, goto: String) -> some View {
        Button {
            model.showLane("t", goto: goto)
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "arrow.triangle.branch").font(.caption2)
                Text(text).font(.caption).lineLimit(2)
                Spacer()
                Image(systemName: "chevron.right").font(.caption2)
            }
            .foregroundStyle(t.text3)
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(t.container, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    private func triggerRow(_ text: String) -> some View {
        Text(text)
            .font(.caption.weight(.medium))
            .foregroundStyle(t.text3)
            .padding(.top, 4)
    }

    private func noteRow(text: String, level: String, count: Int) -> some View {
        let fg: Color = level == "error" ? t.error : (level == "warn" ? t.warn : t.text3)
        let label = count > 1 ? "\(text) (\u{00D7}\(count))" : text
        return Text(label)
            .font(.caption)
            .foregroundStyle(fg)
            .frame(maxWidth: .infinity)
            .multilineTextAlignment(.center)
            .padding(.vertical, 3)
    }

    private func activityRow(steps: [ActivityStep]) -> some View {
        let calls = steps.compactMap { s -> ToolCall? in
            if case .tool(let c) = s { return c }
            return nil
        }
        let running = allowRunningSpinner && calls.contains { $0.running }
        let label = activitySummary(steps: steps)

        return VStack(alignment: .leading, spacing: 6) {
            Button {
                withAnimation(Motion.spring) { expanded.toggle() }
            } label: {
                HStack(spacing: 7) {
                    if running {
                        ProgressView().controlSize(.mini).tint(t.primary)
                    } else {
                        Image(systemName: "wrench.and.screwdriver")
                            .font(.caption2)
                            .foregroundStyle(t.text3)
                    }
                    Text(label)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(t.text2)
                        .lineLimit(1)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(t.text3)
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                }
                .padding(.horizontal, 12)
                .frame(minHeight: 36)
                .background(t.container, in: Capsule())
                .contentShape(Capsule())
            }
            .buttonStyle(.plain)

            if expanded {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                        switch step {
                        case .thought(let thought):
                            Text(thought)
                                .font(.caption)
                                .foregroundStyle(t.text2)
                                .padding(.vertical, 2)
                        case .tool(let c):
                            toolCallRow(c)
                        }
                    }
                }
                .padding(10)
                .background(t.container, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .transition(.opacity.combined(with: .move(edge: .top)))
            }
        }
    }

    private func toolCallRow(_ c: ToolCall) -> some View {
        let isOpen = expandedCallIds.contains(c.id)
        let hasDetail = !c.command.isEmpty || !c.out.isEmpty
        return VStack(alignment: .leading, spacing: 4) {
            Button {
                guard hasDetail else { return }
                withAnimation(Motion.snappy) {
                    if isOpen { expandedCallIds.remove(c.id) } else { expandedCallIds.insert(c.id) }
                }
            } label: {
                HStack(alignment: .top, spacing: 6) {
                    Image(systemName: c.running ? "ellipsis.circle" : (c.error ? "xmark.circle.fill" : "checkmark.circle.fill"))
                        .font(.caption2)
                        .foregroundStyle(c.error ? t.error : (c.running ? t.primary : t.ok))
                        .padding(.top, 2)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(c.name).font(.caption.weight(.semibold)).foregroundStyle(t.text)
                        if !c.summary.isEmpty {
                            Text(c.summary)
                                .font(.caption2.monospaced())
                                .foregroundStyle(t.text3)
                                .lineLimit(isOpen ? nil : 2)
                        }
                    }
                    Spacer()
                    if hasDetail {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 9, weight: .semibold))
                            .foregroundStyle(t.text3)
                            .rotationEffect(.degrees(isOpen ? 90 : 0))
                    }
                }
                .padding(.vertical, 4)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if isOpen {
                if !c.command.isEmpty {
                    Text("$ \(c.command)")
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(t.text2)
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 8))
                }
                if !c.out.isEmpty {
                    ScrollView {
                        Text(String(c.out.prefix(4000)))
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(c.error ? t.error : t.text3)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 160)
                    .padding(8)
                    .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 8))
                }
            }
        }
    }

    // MARK: - Worker Cards (4 distinct Android styles)

    @ViewBuilder
    private func workerRow(
        event: String, name: String, wid: String, text: String,
        wModel: String, effort: String, settled: String?
    ) -> some View {
        switch event {
        case "summoned":
            Button {
                model.openWorker(wid)
            } label: {
                let meta = [wModel, effort].filter { !$0.isEmpty }.joined(separator: " \u{00B7} ")
                HStack(spacing: 6) {
                    Image(systemName: "sparkles").font(.caption2).foregroundStyle(t.primary)
                    Text("\(name) summoned" + (meta.isEmpty ? "" : " \u{00B7} \(meta)"))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(t.text3)
                        .lineLimit(1)
                }
                .padding(.vertical, 6)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

        case "failed":
            let first = text.split(separator: "\n", maxSplits: 1).first.map(String.init) ?? "Failed"
            Button {
                model.openWorker(wid)
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.system(size: 15))
                        .foregroundStyle(t.error)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(name) failed")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.onErrorContainer)
                        Text(first)
                            .font(.system(size: 13))
                            .foregroundStyle(t.onErrorContainer.opacity(0.85))
                            .lineLimit(2)
                    }
                    Spacer()
                    Image(systemName: "chevron.right").font(.caption).foregroundStyle(t.onErrorContainer.opacity(0.6))
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(t.errorContainer, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                .contentShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
            }
            .buttonStyle(.plain)

        case "asking":
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 10) {
                    ZStack {
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .fill(t.warn)
                            .frame(width: 30, height: 30)
                        Image(systemName: "questionmark")
                            .font(.system(size: 13, weight: .bold))
                            .foregroundStyle(t.onWarn)
                    }
                    VStack(alignment: .leading, spacing: 1) {
                        Text(name)
                            .font(.system(size: 15, weight: .semibold))
                            .foregroundStyle(t.onWarnContainer)
                        Text(settled ?? "Needs your answer")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(t.onWarnContainer.opacity(0.78))
                    }
                    Spacer()
                    if settled == nil {
                        Button {
                            model.settleWorkerAsk(id: wid)
                        } label: {
                            Image(systemName: "checkmark.circle")
                                .font(.system(size: 20))
                                .foregroundStyle(t.onWarnContainer.opacity(0.8))
                                .frame(width: 40, height: 40)
                                .contentShape(Circle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Mark settled")
                    }
                }
                if !text.isEmpty {
                    MarkdownView(text: text)
                }
                if settled == nil {
                    Button {
                        model.openWorker(wid)
                    } label: {
                        Text("Answer")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.onWarn)
                            .frame(maxWidth: .infinity)
                            .frame(height: 42)
                            .background(t.warn, in: Capsule())
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(settled == nil ? t.warnContainer : t.container, in: RoundedRectangle(cornerRadius: 22, style: .continuous))

        default:
            // "done" card with segmented header + expandable markdown body
            VStack(alignment: .leading, spacing: 2) {
                let doneHeaderShape = segmentShape(index: 0, count: text.isEmpty ? 1 : 2)
                Button {
                    model.openWorker(wid)
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "checkmark.circle.fill").foregroundStyle(t.ok)
                        Text("\(name) finished")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.text)
                        Spacer()
                        Image(systemName: "chevron.right").font(.caption2).foregroundStyle(t.text3)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 11)
                    .background(t.container, in: doneHeaderShape)
                    .contentShape(doneHeaderShape)
                }
                .buttonStyle(.plain)

                if !text.isEmpty {
                    VStack(alignment: .leading, spacing: 8) {
                        let clipped = !expandedWorkerDone && text.count > 260
                        MarkdownView(text: clipped ? String(text.prefix(260)) + "\u{2026}" : text)
                        if text.count > 260 {
                            Button {
                                withAnimation(Motion.spring) { expandedWorkerDone.toggle() }
                            } label: {
                                Text(expandedWorkerDone ? "Show less" : "Show more")
                                    .font(.system(size: 13, weight: .semibold))
                                    .foregroundStyle(t.primary)
                                    .padding(.vertical, 6)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(14)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(t.container, in: segmentShape(index: 1, count: 2))
                }
            }
        }
    }

    private func shownRow(file: String, caption: String, w: Int, h: Int, from: String, worker: String) -> some View {
        let ratio: CGFloat? = (w > 0 && h > 0) ? CGFloat(w) / CGFloat(h) : nil
        return VStack(alignment: .leading, spacing: 5) {
            if !from.isEmpty {
                Button {
                    if !worker.isEmpty { model.openWorker(worker) }
                } label: {
                    Text(from)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(worker.isEmpty ? t.text3 : t.primary)
                }
                .buttonStyle(.plain)
            }
            ServerImageView(file: file, thumb: true, model: model, aspectRatio: ratio)
                .frame(maxHeight: 360)
                .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                .onTapGesture { onOpenImage?(file) }
            if !caption.isEmpty {
                Text(caption).font(.caption).foregroundStyle(t.text3)
            }
        }
    }

    private func artifactRow(artifact: ArtifactRef, from: String, worker: String) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            if !from.isEmpty {
                Button {
                    if !worker.isEmpty { model.openWorker(worker) }
                } label: {
                    Text(from)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(worker.isEmpty ? t.text3 : t.primary)
                }
                .buttonStyle(.plain)
            }
            ArtifactCardView(artifact: artifact) {
                model.openArtifact = artifact
            }
        }
    }

    private func sentRow(file: FileRef, caption: String, ts: Double, from: String, worker: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if !from.isEmpty {
                Button {
                    if !worker.isEmpty { model.openWorker(worker) }
                } label: {
                    Text(from)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(worker.isEmpty ? t.text3 : t.primary)
                }
                .buttonStyle(.plain)
            }
            FileChipView(file: file, expired: expiredUpload(ts), onUser: false) {
                onDownloadFile?(file)
            }
            if !caption.isEmpty {
                Text(caption).font(.caption).foregroundStyle(t.text3)
            }
        }
    }

    private func artifactRow(artifact: ArtifactRef, from: String, worker: String) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            if !from.isEmpty {
                Button {
                    if !worker.isEmpty { model.openWorker(worker) }
                } label: {
                    Text(from)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(worker.isEmpty ? t.text3 : t.primary)
                }
                .buttonStyle(.plain)
            }
            ArtifactCardView(artifact: artifact) {
                model.openArtifact = artifact
            }
        }
    }

    // MARK: - Approval, Question, Plan, Edit & Secret Cards

    @ViewBuilder
    private func approvalRow(
        aid: String, who: String, action: String, target: String, detail: String,
        expires: Double, outcome: String?, options: [ApprovalOption], sub: String, subagent: Bool,
        done: ApprovalDone?, secret: SecretRequest?
    ) -> some View {
        let settled = outcome != nil
        let busy = model.decidingAids.contains(aid)
        let actor = (who.isEmpty || who == "seimei") ? model.brand : who
        let isQuestion = action == "question"

        let iconName: String = {
            if secret != nil { return "key.fill" }
            if isQuestion { return "questionmark" }
            switch action {
            case "plan": return "list.bullet.rectangle"
            case "edit": return "pencil"
            default: return "lock.fill"
            }
        }()

        VStack(alignment: .leading, spacing: 10) {
            // Card header
            HStack(alignment: .center, spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: 11, style: .continuous)
                        .fill(settled ? t.containerHigh : t.primaryContainer)
                        .frame(width: 34, height: 34)
                    Image(systemName: iconName)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(settled ? t.text3 : t.onPrimaryContainer)
                }

                VStack(alignment: .leading, spacing: 2) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        if let secret {
                            Text("\(actor) asks for a secret")
                                .font(.system(size: 15, weight: .semibold))
                                .foregroundStyle(t.text)
                            Spacer(minLength: 4)
                            Text(secret.name)
                                .font(.caption.monospaced())
                                .foregroundStyle(t.text3)
                        } else if isQuestion {
                            Text("\(actor) asks you")
                                .font(.system(size: 15, weight: .semibold))
                                .foregroundStyle(t.text)
                            if !sub.isEmpty {
                                Text(sub)
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(t.text2)
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 2)
                                    .background(t.containerHigh, in: Capsule())
                            }
                            Spacer(minLength: 0)
                        } else {
                            Text("\(actor) wants to \(target)")
                                .font(.system(size: 15, weight: .semibold))
                                .foregroundStyle(t.text)
                            if subagent {
                                Text("subagent")
                                    .font(.caption2.weight(.medium))
                                    .foregroundStyle(t.text3)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(t.containerHigh, in: Capsule())
                            }
                            Spacer(minLength: 0)
                        }
                    }

                    if !sub.isEmpty && !isQuestion && secret == nil {
                        Text(sub)
                            .font(.caption)
                            .foregroundStyle(t.text3)
                    }
                }
            }

            // Detail body: plan markdown, edit diff, or monospace detail
            if !detail.isEmpty && secret == nil {
                if action == "plan" {
                    MarkdownView(text: detail)
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(t.surfaceLow, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                } else if action == "edit" {
                    diffBox(detail)
                } else if isQuestion {
                    Text(detail)
                        .font(.system(size: 15))
                        .foregroundStyle(t.text)
                } else {
                    Text(detail)
                        .font(.system(size: 13, design: .monospaced))
                        .foregroundStyle(t.text2)
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
            }

            if !settled && expires > 0 {
                ApprovalExpiryView(expires: expires)
            }

            if settled {
                settledBadge(action: action, outcome: outcome ?? "", done: done, secret: secret, expires: expires)
            } else if let secret {
                secretCardBody(aid: aid, secret: secret, busy: busy)
            } else {
                approvalActions(aid: aid, action: action, isQuestion: isQuestion, options: options, busy: busy)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(t.container, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .stroke(settled ? t.containerHighest : t.primary, lineWidth: settled ? 1 : 1.5)
        )
        .opacity(busy ? 0.65 : 1.0)
        .animation(Motion.snappy, value: settled)
    }

    private func diffBox(_ raw: String) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            VStack(alignment: .leading, spacing: 1) {
                ForEach(Array(raw.components(separatedBy: "\n").enumerated()), id: \.offset) { _, line in
                    let isAdd = line.hasPrefix("+") && !line.hasPrefix("+++")
                    let isDel = line.hasPrefix("-") && !line.hasPrefix("---")
                    Text(line)
                        .font(.system(size: 12, design: .monospaced))
                        .foregroundStyle(isAdd ? t.ok : (isDel ? t.error : t.text2))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 6)
                        .background(isAdd ? t.okContainer.opacity(0.4) : (isDel ? t.errorContainer.opacity(0.4) : Color.clear))
                }
            }
            .padding(.vertical, 6)
        }
        .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }

    private func settledBadge(
        action: String, outcome: String, done: ApprovalDone?, secret: SecretRequest?, expires: Double
    ) -> some View {
        let ok = outcome == "approved"
        let neutral = outcome == "cancelled" || outcome == "restart"
        let chosen = done?.chosen ?? ""
        let note = done?.note ?? ""
        let by = done?.by ?? ""
        let label: String = {
            if secret != nil || action == "secret" {
                switch outcome {
                case "approved":
                    let name = secret?.name ?? ""
                    return name.isEmpty ? "Given" : "Given, saved as \(name)"
                case "denied": return "Refused"
                case "expired": return "No answer in time, not given"
                default: break
                }
            }
            if action == "question" {
                switch outcome {
                case "approved":
                    if !chosen.isEmpty { return "Answered: \(chosen)" }
                    if !note.isEmpty { return "Answered: \u{201C}\(note)\u{201D}" }
                    return "Answered"
                case "expired": return "No answer in time"
                case "denied": return by == "chat" ? "You answered in the chat" : "Skipped"
                default: break
                }
            }
            if outcome == "approved" {
                if action == "plan" && (chosen.isEmpty || chosen == "Allow") {
                    return "Went ahead"
                }
                if chosen == "Allow" { return "Allowed once" }
                if !chosen.isEmpty {
                    let formatted = chosen
                        .replacingOccurrences(of: "Always allow", with: "Always allowed")
                        .replacingOccurrences(of: "Allow ", with: "Allowed ")
                    return note.isEmpty ? formatted : "\(formatted) \u{2014} \(note)"
                }
                return "Allowed"
            }
            if outcome == "denied" {
                if by == "chat" { return "Denied: you wrote in the chat" }
                if !note.isEmpty { return "Denied: \u{201C}\(note)\u{201D}" }
                return "Denied"
            }
            if outcome == "expired" {
                return expires > 0 ? "No answer in time, denied" : "No answer, denied"
            }
            if outcome == "restart" { return "Canceled by a restart" }
            if outcome == "cancelled" { return "Canceled" }
            return outcome
        }()
        return HStack(spacing: 6) {
            Image(systemName: ok ? "checkmark.circle.fill" : (neutral ? "minus.circle.fill" : "xmark.circle.fill"))
                .foregroundStyle(ok ? t.ok : (neutral ? t.text3 : t.error))
            Text(label)
                .font(.caption.weight(.medium))
                .foregroundStyle(t.text2)
        }
    }

    @ViewBuilder
    private func approvalActions(aid: String, action: String, isQuestion: Bool, options: [ApprovalOption], busy: Bool) -> some View {
        let extra = options.filter { $0.kind != "allow" && $0.kind != "once" && $0.kind != "deny" }
        let allowOpt = options.first { $0.kind == "allow" || $0.kind == "once" }
        let denyOpt = options.first { $0.kind == "deny" }
        let trimmedNote = noteInput.trimmingCharacters(in: .whitespacesAndNewlines)
        let writingDenyNote = !isQuestion && !trimmedNote.isEmpty

        if !extra.isEmpty {
            VStack(spacing: 2) {
                ForEach(Array(extra.enumerated()), id: \.element.id) { idx, opt in
                    let shape = segmentShape(index: idx, count: extra.count, outer: 16, inner: 4)
                    Button {
                        model.decideApproval(aid: aid, approve: true, option: opt.id, note: trimmedNote)
                    } label: {
                        HStack(spacing: 10) {
                            if opt.broad {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .font(.caption)
                                    .foregroundStyle(t.warn)
                            }
                            VStack(alignment: .leading, spacing: 2) {
                                Text(opt.label)
                                    .font(.system(size: 14, weight: .medium))
                                    .foregroundStyle(opt.broad ? t.onWarnContainer : t.text)
                                let meta = [opt.rule, opt.whereText].filter { !$0.isEmpty }.joined(separator: " \u{00B7} ")
                                if !meta.isEmpty {
                                    Text(meta)
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(opt.broad ? t.onWarnContainer.opacity(0.8) : t.text3)
                                        .lineLimit(2)
                                }
                            }
                            Spacer()
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(opt.broad ? t.warnContainer : t.containerHigh, in: shape)
                        .contentShape(shape)
                    }
                    .buttonStyle(.plain)
                    .disabled(busy || writingDenyNote)
                }
            }
        }

        if showNoteField {
            TextField(isQuestion ? "Write an answer" : "Add a note", text: $noteInput)
                .font(.system(size: 14))
                .foregroundStyle(t.text)
                .padding(.horizontal, 12)
                .padding(.vertical, 9)
                .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        }

        HStack(spacing: 8) {
            Button {
                withAnimation(Motion.snappy) { showNoteField.toggle() }
            } label: {
                Image(systemName: "pencil")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(showNoteField ? t.onPrimaryContainer : t.text2)
                    .frame(width: 42, height: 42)
                    .background(showNoteField ? t.primaryContainer : t.containerHigh, in: Circle())
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(isQuestion ? "Write an answer" : "Add a note")

            let denyLabel: String = {
                if writingDenyNote {
                    return action == "plan" ? "Keep planning" : "Deny with note"
                }
                return denyOpt?.label ?? (isQuestion ? "Skip" : "Deny")
            }()
            Button {
                model.decideApproval(aid: aid, approve: false, option: denyOpt?.id ?? "deny", note: trimmedNote)
            } label: {
                Text(denyLabel)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(writingDenyNote ? t.onPrimary : t.onTonal)
                    .frame(maxWidth: .infinity)
                    .frame(height: 42)
                    .background(writingDenyNote ? t.primary : t.tonal, in: Capsule())
                    .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .disabled(busy)

            if !isQuestion || showNoteField || !trimmedNote.isEmpty || allowOpt != nil {
                let allowDisabled = busy || writingDenyNote || (isQuestion && allowOpt == nil && trimmedNote.isEmpty)
                Button {
                    let chosenOption = isQuestion ? (allowOpt?.id ?? "other") : (allowOpt?.id ?? "once")
                    model.decideApproval(aid: aid, approve: true, option: chosenOption, note: trimmedNote)
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "checkmark").font(.system(size: 13, weight: .bold))
                        Text(allowOpt?.label ?? (isQuestion ? "Answer" : "Allow"))
                            .font(.system(size: 14, weight: .semibold))
                    }
                    .foregroundStyle(allowDisabled ? t.text3 : t.onPrimary)
                    .frame(maxWidth: .infinity)
                    .frame(height: 42)
                    .background(allowDisabled ? t.containerHigh : t.primary, in: Capsule())
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(allowDisabled)
            }
        }
    }

    @ViewBuilder
    private func secretCardBody(aid: String, secret: SecretRequest, busy: Bool) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if !secret.label.isEmpty {
                Text(secret.label)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(t.text)
            }
            if !secret.reason.isEmpty {
                Text(secret.reason)
                    .font(.caption)
                    .foregroundStyle(t.text2)
            }
            if secret.replaces {
                Text("Replaces the existing \(secret.name) file.")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(t.warn)
            }
            if secret.multiline {
                TextEditor(text: $secretInput)
                    .font(.system(size: 13, design: .monospaced))
                    .frame(minHeight: 72)
                    .scrollContentBackground(.hidden)
                    .padding(8)
                    .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            } else {
                SecureField("Secret value", text: $secretInput)
                    .font(.system(size: 14, design: .monospaced))
                    .padding(10)
                    .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
            if let err = secretError {
                Text(err).font(.caption).foregroundStyle(t.error)
            }
            HStack(spacing: 8) {
                Button {
                    secretInput = ""
                    secretError = nil
                    model.decideApproval(aid: aid, approve: false)
                } label: {
                    Text("Refuse")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(t.onTonal)
                        .frame(maxWidth: .infinity)
                        .frame(height: 42)
                        .background(t.tonal, in: Capsule())
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(busy)

                Button {
                    let val = secretInput
                    Task {
                        let err = await model.submitSecret(aid: aid, value: val)
                        if let err {
                            secretError = err
                        } else {
                            secretInput = ""
                            secretError = nil
                        }
                    }
                } label: {
                    Text("Give")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(t.onPrimary)
                        .frame(maxWidth: .infinity)
                        .frame(height: 42)
                        .background(t.primary, in: Capsule())
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(busy || secretInput.isEmpty)
            }
        }
    }
}

// MARK: - Approval Expiry Countdown

private struct ApprovalExpiryView: View {
    let expires: Double
    @Environment(\.tokens) private var t

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1.0)) { context in
            let rem = Int(ceil(expires - context.date.timeIntervalSince1970))
            let color: Color = rem <= 10 ? t.error : (rem <= 30 ? t.warn : t.text3)
            HStack(spacing: 4) {
                Image(systemName: "clock")
                    .font(.system(size: 11))
                Text(Self.format(remaining: rem))
                    .font(.caption.monospacedDigit())
            }
            .foregroundStyle(color)
        }
    }

    private static func format(remaining: Int) -> String {
        if remaining <= 0 { return "Expiring\u{2026}" }
        if remaining < 60 { return "\(remaining)s left" }
        if remaining < 3600 {
            return String(format: "%d:%02d left", remaining / 60, remaining % 60)
        }
        return "\(remaining / 3600)h \((remaining % 3600) / 60)m left"
    }
}

// MARK: - Interactive HTML/SVG Artifact Card & Sandboxed Viewer

/// Lightweight static preview card for an HTML or SVG artifact; never mounts a WebView inside the chat list.
struct ArtifactCardView: View {
    let artifact: ArtifactRef
    let onOpen: () -> Void
    @Environment(\.tokens) private var t

    var body: some View {
        Button(action: onOpen) {
            HStack(spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .fill(t.tonal)
                        .frame(width: 40, height: 40)
                    Image(systemName: artifact.isSvg ? "square.on.circle" : "chevron.left.forwardslash.chevron.right")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(t.onTonal)
                }
                VStack(alignment: .leading, spacing: 3) {
                    Text(artifact.displayTitle)
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(t.text)
                        .lineLimit(1)
                    HStack(spacing: 6) {
                        Text(artifact.badge)
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(t.onTonal)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(t.tonal, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                        Text(artifact.sizeText)
                            .font(.caption)
                            .foregroundStyle(t.text3)
                    }
                }
                Spacer(minLength: 4)
                Image(systemName: "arrow.up.right.square")
                    .font(.system(size: 16))
                    .foregroundStyle(t.text3)
            }
            .padding(.leading, 10)
            .padding(.trailing, 14)
            .padding(.vertical, 10)
            .frame(maxWidth: 340, alignment: .leading)
            .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        }
        .buttonStyle(.plain)
    }
}

/// Ephemeral sandboxed WKWebView sheet for HTML/SVG artifacts. Blocks all network/external loads and tears down on dismiss or background.
struct ArtifactSheetView: View {
    let artifact: ArtifactRef
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dismiss) private var dismiss

    @State private var content: String?
    @State private var loadError: String?
    @State private var shareURL: URL?

    var body: some View {
        NavigationStack {
            ZStack {
                t.surface.ignoresSafeArea()
                if let err = loadError {
                    Text(err)
                        .font(.system(size: 14))
                        .foregroundStyle(t.error)
                        .multilineTextAlignment(.center)
                        .padding(20)
                } else if let body = content {
                    if scenePhase != .background {
                        SandboxedArtifactWebView(content: body, isSvg: artifact.isSvg)
                    }
                } else {
                    ProgressView().tint(t.primary)
                }
            }
            .navigationTitle(artifact.displayTitle)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItemGroup(placement: .topBarLeading) {
                    Text(artifact.badge)
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(t.onTonal)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 3)
                        .background(t.tonal, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    if let body = content {
                        Button {
                            UIPasteboard.general.string = body
                            model.showToast("Copied artifact source")
                        } label: {
                            Image(systemName: "doc.on.doc")
                        }
                        .accessibilityLabel("Copy source")
                    }
                    Button {
                        Task {
                            if let url = try? await model.downloadArtifact(artifact) {
                                shareURL = url
                            } else {
                                model.showToast("Couldn't download artifact")
                            }
                        }
                    } label: {
                        Image(systemName: "square.and.arrow.up")
                    }
                    .accessibilityLabel("Download")
                    Button("Done") { dismiss() }
                }
            }
        }
        .presentationDetents([.large])
        .task(id: artifact.id) {
            content = nil
            loadError = nil
            do {
                content = try await model.fetchArtifact(artifact)
            } catch ApiError.status(404, _) {
                loadError = "Artifact not found on server"
            } catch ApiError.unauthorized {
                loadError = "Authentication required"
            } catch {
                loadError = "Could not load artifact"
            }
        }
        .sheet(isPresented: Binding(get: { shareURL != nil }, set: { if !$0 { shareURL = nil } })) {
            if let url = shareURL { ShareSheet(items: [url]) }
        }
    }
}

private struct SandboxedArtifactWebView: UIViewRepresentable {
    let content: String
    let isSvg: Bool

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = !isSvg
        config.allowsInlineMediaPlayback = false
        let webView = WKWebView(frame: .zero, configuration: config)
        webView.navigationDelegate = context.coordinator
        webView.isOpaque = false
        webView.backgroundColor = .clear
        loadSandboxed(into: webView, coordinator: context.coordinator)
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {}

    static func dismantleUIView(_ webView: WKWebView, coordinator: Coordinator) {
        webView.stopLoading()
        webView.navigationDelegate = nil
        webView.loadHTMLString("", baseURL: nil)
    }

    private func loadSandboxed(into webView: WKWebView, coordinator: Coordinator) {
        // Inject the server's strict CSP as a meta tag as defense in depth beside the navigation delegate.
        let csp = "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:;"
        let html: String
        if isSvg {
            html = "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta http-equiv=\"Content-Security-Policy\" content=\"\(csp)\"><style>html,body{margin:0;padding:12px;display:flex;align-items:center;justify-content:center;min-height:100vh;box-sizing:border-box;background:transparent;}svg{max-width:100%;height:auto;}</style></head><body>\(content)</body></html>"
        } else {
            let metaTag = "<meta http-equiv=\"Content-Security-Policy\" content=\"\(csp)\">"
            if let headRange = content.range(of: "<head>", options: .caseInsensitive) {
                var injected = content
                injected.insert(contentsOf: metaTag, at: headRange.upperBound)
                html = injected
            } else {
                html = "<!doctype html><html><head><meta charset=\"utf-8\">\(metaTag)</head><body>\(content)</body></html>"
            }
        }
        coordinator.allowInitialLoad = true
        webView.loadHTMLString(html, baseURL: nil)
    }

    final class Coordinator: NSObject, WKNavigationDelegate {
        var allowInitialLoad = true

        func webView(
            _ webView: WKWebView,
            decidePolicyFor navigationAction: WKNavigationAction,
            decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
        ) {
            let scheme = navigationAction.request.url?.scheme?.lowercased()
            if allowInitialLoad, navigationAction.navigationType == .other,
               scheme == nil || scheme == "about" {
                allowInitialLoad = false
                decisionHandler(.allow)
                return
            }
            decisionHandler(.cancel)
        }
    }
}

// MARK: - Downloadable File Chip

struct FileChipView: View {
    let file: FileRef
    let expired: Bool
    var onUser: Bool = false
    let onTap: () -> Void
    @Environment(\.tokens) private var t

    var body: some View {
        Button {
            if !expired { onTap() }
        } label: {
            HStack(spacing: 10) {
                Image(systemName: "doc.fill")
                    .font(.system(size: 16))
                    .foregroundStyle(onUser ? t.onPrimaryContainer : t.primary)
                VStack(alignment: .leading, spacing: 1) {
                    Text(file.name.isEmpty ? file.id : file.name)
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(onUser ? t.onPrimaryContainer : t.text)
                        .lineLimit(1)
                    Text(expired ? "Expired" : file.sizeText)
                        .font(.caption2)
                        .foregroundStyle(onUser ? t.onPrimaryContainer.opacity(0.75) : t.text3)
                }
                Spacer(minLength: 4)
                if !expired {
                    Image(systemName: "arrow.down.circle")
                        .font(.system(size: 16))
                        .foregroundStyle(onUser ? t.onPrimaryContainer.opacity(0.8) : t.text3)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(
                onUser ? t.onPrimaryContainer.opacity(0.14) : t.container,
                in: RoundedRectangle(cornerRadius: 14, style: .continuous)
            )
            .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            .opacity(expired ? 0.55 : 1)
        }
        .buttonStyle(.plain)
        .disabled(expired)
    }
}

/// Host file chip shown on external session user messages (backed by GET /api/local).
struct LocalFileChipView: View {
    let ref: LocalRef
    var onUser: Bool = false
    let onTap: () -> Void
    @Environment(\.tokens) private var t

    private var unavailable: Bool { ref.isDenied || ref.isMissing }

    private var subtitle: String {
        if ref.isDenied { return "Denied path" }
        if ref.isMissing { return "Missing" }
        return ref.sizeText
    }

    var body: some View {
        Button {
            if !unavailable { onTap() }
        } label: {
            HStack(spacing: 10) {
                Image(systemName: ref.isDenied ? "lock.slash" : (ref.isImage ? "photo" : "doc.fill"))
                    .font(.system(size: 16))
                    .foregroundStyle(onUser ? t.onPrimaryContainer : t.primary)
                VStack(alignment: .leading, spacing: 1) {
                    Text(ref.displayName)
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(onUser ? t.onPrimaryContainer : t.text)
                        .lineLimit(1)
                    if !subtitle.isEmpty {
                        Text(subtitle)
                            .font(.caption2)
                            .foregroundStyle(onUser ? t.onPrimaryContainer.opacity(0.75) : t.text3)
                    }
                }
                Spacer(minLength: 4)
                if !unavailable {
                    Image(systemName: "arrow.down.circle")
                        .font(.system(size: 16))
                        .foregroundStyle(onUser ? t.onPrimaryContainer.opacity(0.8) : t.text3)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(
                onUser ? t.onPrimaryContainer.opacity(0.14) : t.container,
                in: RoundedRectangle(cornerRadius: 14, style: .continuous)
            )
            .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            .opacity(unavailable ? 0.55 : 1)
        }
        .buttonStyle(.plain)
        .disabled(unavailable)
    }
}

/// Inline preview for a local image attachment served from GET /api/local?path=...&raw=1.
struct LocalInlineImageView: View {
    let ref: LocalRef
    let model: Model
    @Environment(\.tokens) private var t
    @State private var image: UIImage?
    @State private var failed = false

    private var cacheKey: String {
        "api/local?path=\(Api.escape(ref.path))&raw=1"
    }

    var body: some View {
        Group {
            if let img = image ?? model.cachedImage(for: cacheKey) {
                Image(uiImage: img)
                    .resizable()
                    .scaledToFill()
            } else if failed {
                HStack(spacing: 5) {
                    Image(systemName: "photo")
                    Text(ref.displayName).lineLimit(1)
                }
                .font(.caption2)
                .foregroundStyle(t.onPrimaryContainer.opacity(0.8))
                .padding(.horizontal, 8)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(t.onPrimaryContainer.opacity(0.12))
            } else {
                ZStack {
                    t.onPrimaryContainer.opacity(0.12)
                    ProgressView().tint(t.onPrimaryContainer)
                }
            }
        }
        .task(id: cacheKey) {
            if let hit = model.cachedImage(for: cacheKey) {
                image = hit
                return
            }
            if let loaded = await model.loadLocalImage(path: ref.path) {
                image = loaded
            } else {
                failed = true
            }
        }
    }
}

// MARK: - Cached Server Image & Pinch-to-Zoom Lightbox

struct ServerImageView: View {
    let file: String
    var thumb: Bool = true
    let model: Model
    var aspectRatio: CGFloat? = nil
    var contentMode: ContentMode = .fill

    @Environment(\.tokens) private var t
    @State private var image: UIImage?
    @State private var failed = false

    private var cacheKey: String {
        thumb ? "api/files/\(Api.escape(file))?w=thumb" : "api/files/\(Api.escape(file))"
    }

    var body: some View {
        Group {
            if let img = image ?? model.cachedImage(for: cacheKey) {
                Image(uiImage: img)
                    .resizable()
                    .aspectRatio(contentMode: contentMode)
            } else if failed {
                HStack(spacing: 6) {
                    Image(systemName: "photo")
                    Text("Couldn't load image")
                }
                .font(.caption)
                .foregroundStyle(t.text3)
                .frame(maxWidth: .infinity, minHeight: 120)
                .background(t.container)
            } else {
                ZStack {
                    t.container
                    ProgressView().tint(t.primary)
                }
                .frame(maxWidth: .infinity)
                .aspectRatio(aspectRatio ?? 1.5, contentMode: .fit)
                .frame(minHeight: 120, maxHeight: 320)
            }
        }
        .task(id: cacheKey) {
            if let hit = model.cachedImage(for: cacheKey) {
                image = hit
                return
            }
            if let loaded = await model.loadImage(file: file, thumb: thumb) {
                image = loaded
            } else {
                failed = true
            }
        }
    }
}

struct ImageLightboxView: View {
    let file: String
    let model: Model
    let close: () -> Void
    @Environment(\.tokens) private var t

    @State private var image: UIImage?
    @State private var scale: CGFloat = 1
    @State private var lastScale: CGFloat = 1
    @State private var saved = false
    @GestureState(resetTransaction: Transaction(animation: Motion.spring))
    private var dismissOffset: CGFloat = 0

    var body: some View {
        ZStack {
            Color.black
                .opacity(max(0.25, 1.0 - Double(abs(dismissOffset)) / 360.0))
                .ignoresSafeArea()

            Group {
                if let image {
                    Image(uiImage: image)
                        .resizable()
                        .scaledToFit()
                        .scaleEffect(scale)
                        .gesture(
                            MagnifyGesture()
                                .onChanged { value in
                                    scale = min(5, max(1, lastScale * value.magnification))
                                }
                                .onEnded { _ in
                                    lastScale = scale
                                }
                        )
                        .onTapGesture(count: 2) {
                            withAnimation(Motion.spring) {
                                scale = scale > 1.1 ? 1 : 2.5
                                lastScale = scale
                            }
                        }
                } else {
                    ProgressView().tint(.white)
                }
            }
            .offset(y: dismissOffset)
            .simultaneousGesture(
                DragGesture(minimumDistance: 24)
                    .updating($dismissOffset) { value, state, _ in
                        guard scale <= 1.01 else { return }
                        let dy = value.translation.height
                        let dx = value.translation.width
                        if dy > 0 && abs(dy) > abs(dx) {
                            state = dy
                        }
                    }
                    .onEnded { value in
                        guard scale <= 1.01 else { return }
                        let dy = value.translation.height
                        let dx = value.translation.width
                        guard dy > 0 && abs(dy) > abs(dx) else { return }
                        if dy > 90 || value.predictedEndTranslation.height > 160 {
                            close()
                        }
                    },
                including: scale <= 1.01 ? .all : .subviews
            )

            VStack {
                HStack {
                    Button(action: close) {
                        Image(systemName: "xmark")
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(.white)
                            .frame(width: 44, height: 44)
                            .background(.ultraThinMaterial, in: Circle())
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Close")
                    Spacer()
                    if let image {
                        Button {
                            UIImageWriteToSavedPhotosAlbum(image, nil, nil, nil)
                            withAnimation(Motion.snappy) { saved = true }
                        } label: {
                            HStack(spacing: 5) {
                                Image(systemName: saved ? "checkmark" : "square.and.arrow.down")
                                Text(saved ? "Saved" : "Save")
                            }
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(.white)
                            .padding(.horizontal, 14)
                            .frame(height: 42)
                            .background(.ultraThinMaterial, in: Capsule())
                            .contentShape(Capsule())
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.horizontal, 16)
                .padding(.top, 12)
                Spacer()
            }
        }
        .task(id: file) {
            image = await model.loadImage(file: file, thumb: false)
        }
    }
}

// MARK: - Bottom-Pinned Scroll Tracking

/// Non-observed holder for BottomPinState so 60-120 Hz scroll updates never invalidate ScrollView bodies.
@MainActor
final class BottomPinTracker {
    var state: BottomPinState

    init(pinned: Bool = true) {
        self.state = BottomPinState(pinned: pinned)
    }

    func beginPin(now: Double, settleFor: Double = 0.9) {
        state.beginPin(now: now, settleFor: settleFor)
    }

    func unpin(onPinnedChange: ((Bool) -> Void)? = nil) {
        let wasPinned = state.pinned
        state.unpin()
        if state.pinned != wasPinned { onPinnedChange?(state.pinned) }
    }

    func setPinned(_ pinned: Bool) {
        state.pinned = pinned
    }

    func setUserInteracting(_ active: Bool, onPinnedChange: ((Bool) -> Void)? = nil) {
        let wasPinned = state.pinned
        state.setUserInteracting(active)
        if state.pinned != wasPinned { onPinnedChange?(state.pinned) }
    }

    func updateGeometry(
        oldContentHeight: Double,
        newContentHeight: Double,
        oldViewportHeight: Double,
        newViewportHeight: Double,
        distanceFromBottom: Double,
        loadingOlder: Bool,
        now: Double,
        onPinnedChange: ((Bool) -> Void)? = nil
    ) -> Bool {
        let wasPinned = state.pinned
        let needsRepin = state.updateGeometry(
            oldContentHeight: oldContentHeight,
            newContentHeight: newContentHeight,
            oldViewportHeight: oldViewportHeight,
            newViewportHeight: newViewportHeight,
            distanceFromBottom: distanceFromBottom,
            loadingOlder: loadingOlder,
            now: now
        )
        if state.pinned != wasPinned { onPinnedChange?(state.pinned) }
        return needsRepin
    }
}

private struct ScrollBottomMetrics: Equatable {
    let contentHeight: Double
    let viewportHeight: Double
    let distanceFromBottom: Double
}

@MainActor
func runBottomSettle(
    proxy: ScrollViewProxy,
    isPinned: @escaping @MainActor () -> Bool,
    isInteracting: @escaping @MainActor () -> Bool,
    isLoadingOlder: @escaping @MainActor () -> Bool = { false },
    needsTick: @escaping @MainActor () -> Bool
) -> Task<Void, Never> {
    Task { @MainActor in
        // Re-anchor across initial LazyVStack measurement passes so tall markdown/image rows settle at the real bottom.
        for delayMs in [30 as UInt64, 90, 220, 450] {
            try? await Task.sleep(nanoseconds: delayMs * 1_000_000)
            guard !Task.isCancelled, isPinned(), !isInteracting(), !isLoadingOlder() else { return }
            if needsTick() {
                proxy.scrollTo("bottom", anchor: .bottom)
            }
        }
    }
}

extension View {
    /// Tracks bottom-pinning cleanly on iOS 18+ via ScrollGeometry/ScrollPhase and falls back to drag-aware tracking on iOS 17.
    @ViewBuilder
    func trackBottomScroll(
        tracker: BottomPinTracker,
        loadingOlder: Bool = false,
        onPinnedChange: ((Bool) -> Void)? = nil,
        onUserScrollStart: @escaping () -> Void,
        onRepin: @escaping () -> Void
    ) -> some View {
        if #available(iOS 18.0, *) {
            self
                .onScrollPhaseChange { _, newPhase in
                    let active = newPhase == .tracking || newPhase == .interacting || newPhase == .decelerating
                    if active { onUserScrollStart() }
                    tracker.setUserInteracting(active, onPinnedChange: onPinnedChange)
                }
                .onScrollGeometryChange(for: ScrollBottomMetrics.self) { geo in
                    let contentHeight = Double(geo.contentSize.height).rounded()
                    let viewportHeight = BottomPinState.visibleViewportHeight(
                        containerHeight: Double(geo.containerSize.height),
                        contentInsetTop: Double(geo.contentInsets.top),
                        contentInsetBottom: Double(geo.contentInsets.bottom)
                    )
                    let distance = BottomPinState.distanceFromBottom(
                        contentHeight: Double(geo.contentSize.height),
                        contentInsetTop: Double(geo.contentInsets.top),
                        contentInsetBottom: Double(geo.contentInsets.bottom),
                        containerHeight: Double(geo.containerSize.height),
                        contentOffsetY: Double(geo.contentOffset.y)
                    )
                    return ScrollBottomMetrics(
                        contentHeight: contentHeight,
                        viewportHeight: viewportHeight,
                        distanceFromBottom: distance
                    )
                } action: { old, new in
                    let needsRepin = tracker.updateGeometry(
                        oldContentHeight: old.contentHeight,
                        newContentHeight: new.contentHeight,
                        oldViewportHeight: old.viewportHeight,
                        newViewportHeight: new.viewportHeight,
                        distanceFromBottom: new.distanceFromBottom,
                        loadingOlder: loadingOlder,
                        now: Date().timeIntervalSinceReferenceDate,
                        onPinnedChange: onPinnedChange
                    )
                    if needsRepin {
                        DispatchQueue.main.async {
                            onRepin()
                        }
                    }
                }
        } else {
            self.simultaneousGesture(
                DragGesture(minimumDistance: 8)
                    .onChanged { value in
                        if !tracker.state.userInteracting {
                            onUserScrollStart()
                            tracker.setUserInteracting(true, onPinnedChange: onPinnedChange)
                        }
                        // Finger dragging down scrolls content up toward older messages.
                        if value.translation.height > 12 {
                            tracker.unpin(onPinnedChange: onPinnedChange)
                        }
                    }
                    .onEnded { _ in
                        tracker.setUserInteracting(false, onPinnedChange: onPinnedChange)
                    }
            )
        }
    }
}
