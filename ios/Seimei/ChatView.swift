import PhotosUI
import SeimeiKit
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Native chat and trajectory feed anchored to the bottom, matching Android's ChatUi with Liquid Glass controls.
struct ChatView: View {
    @Bindable var model: Model
    let lane: String
    @Environment(\.tokens) private var t

    @State private var pickingPhotos = false
    @State private var selectedPhotos: [PhotosPickerItem] = []
    @State private var pickingFile = false
    @State private var nearBottom = true
    @State private var lightboxFile: String?
    @State private var downloadShareURL: URL?

    private var items: [ChatItem] {
        lane == "t" ? model.trajectoryItems : model.chatItems
    }

    private var lastItemId: String? { items.last?.id }

    private var canSend: Bool {
        !model.chatDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !model.chatAttachedImages.isEmpty
            || !model.chatAttachedFiles.isEmpty
    }

    private var showStopButton: Bool {
        model.dispatcherBusy && !canSend
    }

    var body: some View {
        ScrollViewReader { proxy in
            ZStack(alignment: .bottomTrailing) {
                messageScroll(proxy: proxy)
                    .safeAreaInset(edge: .bottom, spacing: 0) {
                        if lane == "c" || lane == "t" {
                            composer
                        }
                    }

                if !nearBottom && !items.isEmpty {
                    latestButton(proxy: proxy)
                        .padding(.trailing, 16)
                        .padding(.bottom, 74)
                        .transition(.scale(scale: 0.85).combined(with: .opacity))
                }
            }
            .animation(Motion.snappy, value: nearBottom)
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
    }

    private func latestButton(proxy: ScrollViewProxy) -> some View {
        Button {
            nearBottom = true
            withAnimation(Motion.spring) {
                proxy.scrollTo("bottom", anchor: .bottom)
            }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "arrow.down")
                    .font(.system(size: 13, weight: .semibold))
                Text("Latest")
                    .font(.system(size: 13, weight: .semibold))
            }
            .foregroundStyle(t.text)
            .padding(.horizontal, 14)
            .frame(height: 36)
            .glassSurface(in: Capsule(), tint: t.containerHigh, interactive: true)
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
                        onOpenImage: { lightboxFile = $0 },
                        onDownloadFile: { downloadFile($0) }
                    )
                    .id(item.id)
                }

                if lane == "c" {
                    pendingBubbles
                }

                liveOrBusyRow

                if !model.online, let since = model.awaySince {
                    awayCard(since: since)
                }

                Color.clear
                    .frame(height: 8)
                    .id("bottom")
                    .onAppear { nearBottom = true }
                    .onDisappear { nearBottom = false }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
        }
        .defaultScrollAnchor(.bottom)
        .scrollDismissesKeyboard(.interactively)
        .background(t.surfaceLow)
        .onAppear {
            if let target = model.gotoItemKey {
                model.gotoItemKey = nil
                proxy.scrollTo(target, anchor: .center)
            } else {
                proxy.scrollTo("bottom", anchor: .bottom)
                DispatchQueue.main.async {
                    proxy.scrollTo("bottom", anchor: .bottom)
                }
            }
        }
        .onChange(of: model.gotoItemKey) { _, target in
            guard let target else { return }
            model.gotoItemKey = nil
            withAnimation(Motion.spring) {
                proxy.scrollTo(target, anchor: .center)
            }
        }
        .onChange(of: lastItemId) { oldId, newId in
            guard newId != nil else { return }
            let isOpenApproval: Bool = {
                if case .approval(_, _, _, _, _, _, _, let outcome, _, _, _, _, _) = items.last {
                    return outcome == nil
                }
                return false
            }()
            if oldId == nil {
                proxy.scrollTo("bottom", anchor: .bottom)
            } else if nearBottom || isOpenApproval {
                withAnimation(Motion.spring) {
                    proxy.scrollTo("bottom", anchor: .bottom)
                }
            }
        }
        .onChange(of: model.pendingMessages.count) { oldCount, newCount in
            guard newCount > oldCount else { return }
            nearBottom = true
            withAnimation(Motion.spring) {
                proxy.scrollTo("bottom", anchor: .bottom)
            }
        }
        .onChange(of: model.liveText) { _, text in
            guard !text.isEmpty, model.liveLane == lane, nearBottom else { return }
            proxy.scrollTo("bottom", anchor: .bottom)
        }
        .onChange(of: model.dispatcherBusy) { _, busy in
            guard busy, lane == "c", nearBottom else { return }
            withAnimation(Motion.spring) {
                proxy.scrollTo("bottom", anchor: .bottom)
            }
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
                    .padding(.vertical, 8)
                    .background(t.tonal, in: Capsule())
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
            model.loadOlder()
        } label: {
            if model.loadingOlder {
                ProgressView().controlSize(.small).tint(t.primary)
            } else {
                Text("Load earlier")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(t.primary)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 8)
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
                                    if let ui = UIImage(data: data) {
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
                        HStack(spacing: 12) {
                            Button("Retry") { model.retryPending(pending) }
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(t.primary)
                            Button("Dismiss") { model.dismissPending(pending.id) }
                                .font(.caption)
                                .foregroundStyle(t.text3)
                        }
                    }
                }
            }
            .transition(.move(edge: .bottom).combined(with: .opacity))
        }
    }

    @ViewBuilder
    private var liveOrBusyRow: some View {
        if !model.liveText.isEmpty && model.liveLane == lane {
            MarkdownView(text: model.liveText, live: true)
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

    private var userBubbleShape: UnevenRoundedRectangle {
        UnevenRoundedRectangle(
            topLeadingRadius: 20, bottomLeadingRadius: 20,
            bottomTrailingRadius: 4, topTrailingRadius: 20,
            style: .continuous
        )
    }

    // MARK: - Floating Liquid Glass Composer

    private var composer: some View {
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
                    .foregroundStyle(t.text3)
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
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
            if let ui = UIImage(data: data) {
                Image(uiImage: ui)
                    .resizable()
                    .scaledToFill()
                    .frame(width: 52, height: 52)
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
                    .font(.caption)
                    .foregroundStyle(t.text, t.surfaceLowest)
            }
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
                Image(systemName: "xmark").foregroundStyle(t.text3)
            }
            .buttonStyle(.plain)
        }
        .font(.caption)
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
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
            }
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
                }
                .buttonStyle(.plain)
                .disabled(!canSend)
                .accessibilityLabel("Send")
                .transition(.scale(scale: 0.78).combined(with: .opacity))
            }
        }
        .glassGroup(spacing: 8)
        .padding(.horizontal, 12)
        .padding(.top, 6)
        .padding(.bottom, 8)
        .animation(Motion.snappy, value: showStopButton)
        .animation(Motion.snappy, value: canSend)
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
}

// MARK: - Swipe Left To Reply

struct SwipeToReply<Content: View>: View {
    let enabled: Bool
    let onReply: () -> Void
    @ViewBuilder let content: () -> Content
    @Environment(\.tokens) private var t

    @State private var dx: CGFloat = 0
    @State private var crossed = false
    private let threshold: CGFloat = 60

    var body: some View {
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
        .highPriorityGesture(
            DragGesture(minimumDistance: 16)
                .onChanged { value in
                    guard enabled else { return }
                    guard value.translation.width < 0,
                          abs(value.translation.width) > abs(value.translation.height) * 1.4 else { return }
                    let pulled = min(threshold * 1.25, -value.translation.width)
                    dx = pulled
                    if !crossed && pulled >= threshold {
                        crossed = true
                        UIImpactFeedbackGenerator(style: .light).impactOccurred()
                    }
                }
                .onEnded { _ in
                    let shouldReply = dx >= threshold
                    crossed = false
                    withAnimation(Motion.snappy) { dx = 0 }
                    if shouldReply { onReply() }
                }
        )
    }
}

// MARK: - Chat Row Renderer

struct ChatRowView: View {
    let item: ChatItem
    @Bindable var model: Model
    let lane: String
    var flashing: Bool = false
    var onOpenImage: ((String) -> Void)? = nil
    var onDownloadFile: ((FileRef) -> Void)? = nil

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
            .animation(Motion.snappy, value: flashing)
    }

    @ViewBuilder
    private var rowContent: some View {
        switch item {
        case .day(_, let ts):
            dayRow(ts)
        case .msg(_, let role, let text, let images, let ts, let files, let anchor, let replyId, let thread, let threadName, let sender, let offer, let voiced):
            if role == "user" {
                userMessageRow(
                    text: text, images: images, ts: ts, files: files, anchor: anchor,
                    thread: thread, threadName: threadName, sender: sender, voiced: voiced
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
        case .approval(_, let aid, let who, let action, let target, let detail, _, let outcome, let options, let sub, let subagent, let done, let secret):
            approvalRow(
                aid: aid, who: who, action: action, target: target, detail: detail,
                outcome: outcome, options: options, sub: sub, subagent: subagent,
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
        thread: String, threadName: String, sender: String, voiced: Bool
    ) -> some View {
        VStack(alignment: .trailing, spacing: 4) {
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
                    ForEach(files, id: \.id) { f in
                        FileChipView(file: f, expired: expiredUpload(ts), onUser: true) {
                            onDownloadFile?(f)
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
        let quote = item.quote(lane: lane)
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
            .padding(.vertical, 4)
            .background(bg, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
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
        return Text(count > 1 ? "\(text) (\u{00D7}\(count))" : text)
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
        let running = calls.contains { $0.running }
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
                .padding(.vertical, 7)
                .background(t.container, in: Capsule())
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
                .padding(.vertical, 2)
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
                    .background(t.container, in: segmentShape(index: 0, count: text.isEmpty ? 1 : 2))
                }
                .buttonStyle(.plain)

                if !text.isEmpty {
                    VStack(alignment: .leading, spacing: 8) {
                        let clipped = !expandedWorkerDone && text.count > 260
                        MarkdownView(text: clipped ? String(text.prefix(260)) + "\u{2026}" : text)
                        if text.count > 260 {
                            Button(expandedWorkerDone ? "Show less" : "Show more") {
                                withAnimation(Motion.spring) { expandedWorkerDone.toggle() }
                            }
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(t.primary)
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

    // MARK: - Approval, Question, Plan, Edit & Secret Cards

    @ViewBuilder
    private func approvalRow(
        aid: String, who: String, action: String, target: String, detail: String,
        outcome: String?, options: [ApprovalOption], sub: String, subagent: Bool,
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

            if settled {
                settledBadge(outcome: outcome ?? "", done: done)
            } else if let secret {
                secretCardBody(aid: aid, secret: secret, busy: busy)
            } else {
                approvalActions(aid: aid, isQuestion: isQuestion, options: options, busy: busy)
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

    private func settledBadge(outcome: String, done: ApprovalDone?) -> some View {
        let ok = outcome == "approved"
        let label: String = {
            if let d = done, !d.chosen.isEmpty {
                return d.note.isEmpty ? d.chosen : "\(d.chosen) \u{2014} \(d.note)"
            }
            return ok ? "Allowed" : (outcome == "expired" ? "Expired" : "Denied")
        }()
        return HStack(spacing: 6) {
            Image(systemName: ok ? "checkmark.circle.fill" : "xmark.circle.fill")
                .foregroundStyle(ok ? t.ok : t.error)
            Text(label)
                .font(.caption.weight(.medium))
                .foregroundStyle(t.text2)
        }
    }

    @ViewBuilder
    private func approvalActions(aid: String, isQuestion: Bool, options: [ApprovalOption], busy: Bool) -> some View {
        let extra = options.filter { $0.kind != "allow" && $0.kind != "once" && $0.kind != "deny" }
        let allowOpt = options.first { $0.kind == "allow" || $0.kind == "once" }
        let denyOpt = options.first { $0.kind == "deny" }

        if !extra.isEmpty {
            VStack(spacing: 2) {
                ForEach(Array(extra.enumerated()), id: \.element.id) { idx, opt in
                    let shape = segmentShape(index: idx, count: extra.count, outer: 16, inner: 4)
                    Button {
                        model.decideApproval(aid: aid, approve: true, option: opt.id, note: noteInput)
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
                    }
                    .buttonStyle(.plain)
                    .disabled(busy)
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
                    .frame(width: 40, height: 40)
                    .background(showNoteField ? t.primaryContainer : t.containerHigh, in: Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(isQuestion ? "Write an answer" : "Add a note")

            Button {
                model.decideApproval(aid: aid, approve: false, option: denyOpt?.id, note: noteInput)
            } label: {
                Text(denyOpt?.label ?? (isQuestion ? "Skip" : "Deny"))
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(t.onTonal)
                    .frame(maxWidth: .infinity)
                    .frame(height: 40)
                    .background(t.tonal, in: Capsule())
            }
            .buttonStyle(.plain)
            .disabled(busy)

            if !isQuestion || !noteInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || allowOpt != nil {
                Button {
                    model.decideApproval(aid: aid, approve: true, option: allowOpt?.id, note: noteInput)
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "checkmark").font(.system(size: 13, weight: .bold))
                        Text(allowOpt?.label ?? (isQuestion ? "Send" : "Allow"))
                            .font(.system(size: 14, weight: .semibold))
                    }
                    .foregroundStyle(t.onPrimary)
                    .frame(maxWidth: .infinity)
                    .frame(height: 40)
                    .background(t.primary, in: Capsule())
                }
                .buttonStyle(.plain)
                .disabled(busy)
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
                        .frame(height: 40)
                        .background(t.tonal, in: Capsule())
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
                        .frame(height: 40)
                        .background(t.primary, in: Capsule())
                }
                .buttonStyle(.plain)
                .disabled(busy || secretInput.isEmpty)
            }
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
            .opacity(expired ? 0.55 : 1)
        }
        .buttonStyle(.plain)
        .disabled(expired)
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

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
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

            VStack {
                HStack {
                    Button(action: close) {
                        Image(systemName: "xmark")
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(.white)
                            .frame(width: 40, height: 40)
                            .background(.ultraThinMaterial, in: Circle())
                    }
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
                            .frame(height: 40)
                            .background(.ultraThinMaterial, in: Capsule())
                        }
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
