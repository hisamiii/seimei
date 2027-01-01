import SeimeiKit
import SwiftUI

/// Root authenticated shell: Liquid Glass top controls, Chat/Trajectory/Tasks lanes, full-height edge-swipe drawer, and detail stack.
struct MainView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    private enum DrawerDragState: Equatable { case inactive, opening(CGFloat), closing(CGFloat) }
    private enum DragLock { case none, tracking, rejected }

    // Non-observed gesture tracker so rejected vertical scrolls never invalidate MainView.body.
    private final class DrawerGestureTracker {
        var openLock: DragLock = .none
        var openStart: CGPoint?
        var closeLock: DragLock = .none
        var closeStart: CGPoint?
    }

    @State private var drawerOpen = false
    @State private var containerWidth: CGFloat = 390
    @State private var visitedTrajectory = false
    @State private var visitedTasks = false
    @GestureState(resetTransaction: Transaction(animation: Motion.spring))
    private var dragState: DrawerDragState = .inactive
    @State private var gestureTracker = DrawerGestureTracker()

    var body: some View {
        let width = min(312, max(280, containerWidth * 0.82))
        let progress = drawerProgress(width: width)
        ZStack(alignment: .leading) {
            mainStack
                .simultaneousGesture(openDrawerGesture(width: width), including: (!drawerOpen && model.navPath.isEmpty) ? .all : .subviews)
            if drawerOpen || progress > 0 {
                drawerOverlay(progress: progress, width: width, drawerOffset: (progress - 1) * (width + 2))
            }
        }
        .background {
            GeometryReader { geo in
                Color.clear
                    .onAppear { containerWidth = geo.size.width }
                    .onChange(of: geo.size.width) { _, w in containerWidth = w }
            }
        }
        .sensoryFeedback(.impact(weight: .light), trigger: drawerOpen)
        .sensoryFeedback(.selection, trigger: model.destination)
        .onChange(of: drawerOpen) { _, isOpen in if isOpen { Task { await model.refreshWatches(force: false) } } }
        .onChange(of: dragState) { _, next in
            if next == .inactive {
                gestureTracker.openLock = .none; gestureTracker.openStart = nil
                gestureTracker.closeLock = .none; gestureTracker.closeStart = nil
            }
        }
        .sheet(item: $model.openArtifact) { ArtifactSheetView(artifact: $0, model: model) }
    }

    // MARK: - Navigation Stack & Header

    private var mainStack: some View {
        NavigationStack(path: $model.navPath) {
            destinationHost
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(t.surfaceLow, ignoresSafeAreaEdges: .bottom)
                .safeAreaInset(edge: .top, spacing: 0) {
                    VStack(spacing: 0) {
                        topHeader
                        if model.destination == .chat { laneTabs }
                        Rectangle().fill(t.containerHighest.opacity(0.6)).frame(height: 0.5)
                    }
                    .background(t.surface)
                }
                .toolbar(.hidden, for: .navigationBar)
                .background(
                    InteractivePopEnabler(enabled: !drawerOpen && !model.navPath.isEmpty, depth: model.navPath.count)
                        .frame(width: 0, height: 0).allowsHitTesting(false)
                )
                .navigationDestination(for: DetailRoute.self) { destinationView(for: $0) }
        }
        .tint(t.primary)
    }

    @ViewBuilder
    private func destinationView(for route: DetailRoute) -> some View {
        switch route {
        case .thread(let id): ThreadDetailView(threadId: id, model: model)
        case .draftThread(let quoteId, let quoteText): DraftThreadView(quoteId: quoteId, quoteText: quoteText, model: model)
        case .worker(let id): WorkerDetailView(workerId: id, model: model)
        case .session(let pid): SessionDetailView(pid: pid, model: model)
        }
    }

    private var harnessSubtitle: String? {
        let trimmed = model.harness.trimmingCharacters(in: .whitespacesAndNewlines)
        let name = trimmed.hasPrefix("acp:") ? String(trimmed.dropFirst(4)) : trimmed
        return name.isEmpty ? nil : "on \(name)"
    }

    private var headerStatus: (text: String, color: Color)? {
        if model.destination != .chat && !model.online, let since = model.awaySince {
            return ("Offline since \(shortClock(since.timeIntervalSince1970))", t.error)
        }
        if !model.online && model.awaySince == nil { return ("Connecting\u{2026}", t.primary) }
        if model.online && !model.dispatcherConnected && model.destination == .chat { return ("Session starting\u{2026}", t.primary) }
        return nil
    }

    private var topHeader: some View {
        HStack(spacing: 10) {
            MenuBadgeButton(model: model, action: openDrawer)
            VStack(alignment: .leading, spacing: 1) {
                HStack(alignment: .firstTextBaseline, spacing: 7) {
                    Text(title).font(.system(size: 20, weight: .semibold)).foregroundStyle(t.text).lineLimit(1)
                    if model.destination == .chat, let h = harnessSubtitle {
                        Text(h).font(.system(size: 12, weight: .medium)).foregroundStyle(t.text3).lineLimit(1)
                    }
                }
                if let st = headerStatus {
                    Text(st.text).font(.system(size: 12, weight: .medium).monospacedDigit()).foregroundStyle(st.color).lineLimit(1)
                }
            }
            Spacer(minLength: 8)
            if !model.online && model.awaySince == nil {
                ProgressView().controlSize(.small).tint(t.text3)
                    .frame(width: 34, height: 34).glassSurface(in: Circle(), tint: t.container)
                    .transition(.scale(scale: 0.8).combined(with: .opacity))
            }
            if model.destination == .chat || model.destination == .threads {
                Button { model.openDraftThread() } label: {
                    Image(systemName: "square.and.pencil").font(.system(size: 16, weight: .semibold)).foregroundStyle(t.text)
                        .frame(width: 42, height: 42).glassSurface(in: Circle(), tint: t.container, interactive: true).contentShape(Circle())
                }
                .buttonStyle(.plain).accessibilityLabel("New side thread")
            }
        }
        .padding(.horizontal, 14).padding(.top, 4).padding(.bottom, 6)
        .animation(Motion.snappy, value: model.online)
    }

    private var laneTabs: some View {
        HStack(spacing: 4) {
            ForEach([("Chat", "c"), ("Trajectory", "t"), ("Tasks", "k")], id: \.1) { label, id in
                let selected = model.chatLane == id
                Button { withAnimation(Motion.spring) { model.chatLane = id } } label: {
                    VStack(spacing: 0) {
                        Text(label).font(.system(size: 14, weight: selected ? .semibold : .medium))
                            .foregroundStyle(selected ? t.text : t.text3).padding(.horizontal, 12).frame(height: 38)
                        UnevenRoundedRectangle(topLeadingRadius: 3, bottomLeadingRadius: 0, bottomTrailingRadius: 0, topTrailingRadius: 3)
                            .fill(selected ? t.primary : Color.clear).frame(height: 3).padding(.horizontal, 8)
                    }
                    .fixedSize(horizontal: true, vertical: false).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
            Spacer()
        }
        .padding(.horizontal, 12).padding(.bottom, 2)
    }

    // MARK: - Scrim & Interactive Drawer Gestures

    private func drawerOverlay(progress: CGFloat, width: CGFloat, drawerOffset: CGFloat) -> some View {
        ZStack(alignment: .leading) {
            Color.black.opacity(0.45 * Double(progress)).ignoresSafeArea().contentShape(Rectangle()).onTapGesture(perform: closeDrawer)
            DrawerSheet(model: model, progress: progress, drawerWidth: width, close: closeDrawer).offset(x: drawerOffset)
        }
        .allowsHitTesting(drawerOpen).accessibilityHidden(!drawerOpen)
        .simultaneousGesture(closeDrawerGesture(width: width), including: drawerOpen ? .all : .subviews)
    }

    private func drawerProgress(width: CGFloat) -> CGFloat {
        guard width > 0 else { return 0 }
        let delta: CGFloat = switch dragState { case .opening(let dx), .closing(let dx): dx; case .inactive: 0 }
        return min(1, max(0, ((drawerOpen ? width : 0) + delta) / width))
    }

    private func openDrawerGesture(width: CGFloat) -> some Gesture {
        let tracker = gestureTracker
        func syncStart(_ v: DragGesture.Value) {
            if tracker.openStart != v.startLocation { tracker.openStart = v.startLocation; tracker.openLock = .none }
        }
        func checkLock(_ v: DragGesture.Value) -> Bool {
            v.startLocation.x <= 48 && v.translation.width > 0 && abs(v.translation.width) > abs(v.translation.height) * 1.15
        }
        return DragGesture(minimumDistance: 20, coordinateSpace: .global)
            .updating($dragState) { value, state, _ in
                guard !drawerOpen && model.navPath.isEmpty else { return }
                syncStart(value)
                if tracker.openLock == .rejected { return }
                switch state {
                case .inactive:
                    if checkLock(value) { tracker.openLock = .tracking; state = .opening(max(0, min(width, value.translation.width))) }
                    else { tracker.openLock = .rejected }
                case .opening: state = .opening(max(0, min(width, value.translation.width)))
                case .closing: break
                }
            }
            .onChanged { value in
                guard !drawerOpen && model.navPath.isEmpty else { return }
                syncStart(value)
                if tracker.openLock == .none { tracker.openLock = checkLock(value) ? .tracking : .rejected }
                if tracker.openLock == .tracking { dismissKeyboard() }
            }
            .onEnded { value in
                let was = tracker.openLock == .tracking; tracker.openLock = .none; tracker.openStart = nil
                guard was, value.translation.width > width * 0.30 || value.predictedEndTranslation.width > width * 0.48 else { return }
                withAnimation(Motion.spring) { drawerOpen = true }
            }
    }

    private func closeDrawerGesture(width: CGFloat) -> some Gesture {
        let tracker = gestureTracker
        func syncStart(_ v: DragGesture.Value) {
            if tracker.closeStart != v.startLocation { tracker.closeStart = v.startLocation; tracker.closeLock = .none }
        }
        func checkLock(_ v: DragGesture.Value) -> Bool { v.translation.width < 0 && abs(v.translation.width) > abs(v.translation.height) }
        return DragGesture(minimumDistance: 20, coordinateSpace: .global)
            .updating($dragState) { value, state, _ in
                guard drawerOpen else { return }
                syncStart(value)
                if tracker.closeLock == .rejected { return }
                switch state {
                case .inactive:
                    if checkLock(value) { tracker.closeLock = .tracking; state = .closing(min(0, max(-width, value.translation.width))) }
                    else { tracker.closeLock = .rejected }
                case .closing: state = .closing(min(0, max(-width, value.translation.width)))
                case .opening: break
                }
            }
            .onChanged { value in
                guard drawerOpen else { return }
                syncStart(value)
                if tracker.closeLock == .none { tracker.closeLock = checkLock(value) ? .tracking : .rejected }
            }
            .onEnded { value in
                let was = tracker.closeLock == .tracking; tracker.closeLock = .none; tracker.closeStart = nil
                guard was, value.translation.width < -width * 0.28 || value.predictedEndTranslation.width < -width * 0.45 else { return }
                withAnimation(Motion.spring) { drawerOpen = false }
            }
    }

    private func openDrawer() { dismissKeyboard(); withAnimation(Motion.spring) { drawerOpen = true } }
    private func closeDrawer() { withAnimation(Motion.spring) { drawerOpen = false } }

    // MARK: - Destination Content

    @ViewBuilder
    private var destinationHost: some View {
        ZStack {
            switch model.destination {
            case .chat: chatLanesContent
            case .search: SearchView(model: model)
            case .threads: ThreadsView(model: model)
            case .agents: AgentsView(model: model)
            case .watches: WatchesView(model: model)
            case .files: FilesView(model: model)
            case .usage: UsageView(model: model)
            case .settings: SettingsView(model: model)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(t.surfaceLow, ignoresSafeAreaEdges: .bottom)
        .animation(Motion.snappy, value: model.destination)
    }

    @ViewBuilder
    private var chatLanesContent: some View {
        ZStack {
            let isChat = model.chatLane != "t" && model.chatLane != "k"
            ChatView(model: model, lane: "c")
                .opacity(isChat ? 1 : 0).allowsHitTesting(isChat).accessibilityHidden(!isChat).zIndex(isChat ? 1 : 0)
            if visitedTrajectory || model.chatLane == "t" {
                let isTraj = model.chatLane == "t"
                ChatView(model: model, lane: "t")
                    .opacity(isTraj ? 1 : 0).allowsHitTesting(isTraj).accessibilityHidden(!isTraj).zIndex(isTraj ? 1 : 0)
            }
            if visitedTasks || model.chatLane == "k" {
                let isTasks = model.chatLane == "k"
                TasksView(model: model)
                    .opacity(isTasks ? 1 : 0).allowsHitTesting(isTasks).accessibilityHidden(!isTasks).zIndex(isTasks ? 1 : 0)
            }
        }
        .onChange(of: model.chatLane, initial: true) { _, lane in
            if lane == "t" { visitedTrajectory = true }
            if lane == "k" { visitedTasks = true }
        }
    }

    private var title: String {
        switch model.destination {
        case .chat: return model.brand
        case .search: return "Search"; case .threads: return "Side threads"; case .agents: return "Agents"
        case .watches: return "Watches"; case .files: return "Files"; case .usage: return "Usage"; case .settings: return "Settings"
        }
    }
}

/// Full-height edge-to-edge navigation sidebar matching Android's DrawerSheet.
struct DrawerSheet: View {
    @Bindable var model: Model
    let progress: CGFloat
    let drawerWidth: CGFloat
    let close: () -> Void
    @Environment(\.tokens) private var t

    private var recentThreads: [ThreadInfo] { Array(model.threads.filter { !$0.archived }.prefix(3)) }

    private enum RecentAgent: Identifiable {
        case worker(WorkerInfo)
        case session(SessionInfo)
        var id: String { switch self { case .worker(let w): "w:\(w.id)"; case .session(let s): "s:\(s.pid)" } }
        var name: String { switch self { case .worker(let w): w.name; case .session(let s): s.name } }
        var project: String { switch self { case .worker(let w): w.project; case .session(let s): s.project } }
        var updated: Double { switch self { case .worker(let w): w.updated; case .session(let s): s.updated } }
        var uiState: String {
            switch self {
            case .worker(let w): w.state == "asking" ? "ask" : ((w.state == "running" || w.state == "starting") ? "work" : "done")
            case .session(let s): s.uiState
            }
        }
        var rank: Int { uiState == "ask" ? 0 : (uiState == "work" ? 1 : 2) }
    }

    private var recentAgents: [RecentAgent] {
        let all = model.workers.filter { !$0.archived && $0.state != "released" }.map(RecentAgent.worker)
            + model.sessions.filter { !$0.archived }.map(RecentAgent.session)
        return Array(all.sorted { $0.rank != $1.rank ? $0.rank < $1.rank : $0.updated > $1.updated }.prefix(4))
    }

    var body: some View {
        ZStack(alignment: .leading) {
            UnevenRoundedRectangle(topLeadingRadius: 0, bottomLeadingRadius: 0, bottomTrailingRadius: 20, topTrailingRadius: 20, style: .continuous)
                .fill(t.container).padding(.leading, -36)
                .shadow(color: .black.opacity(0.32 * Double(progress)), radius: 22, x: 4, y: 0)
                .ignoresSafeArea()

            VStack(spacing: 0) {
                ScrollView(showsIndicators: false) {
                    VStack(alignment: .leading, spacing: 2) {
                        primarySection; drawerRule; threadsSection; drawerRule; agentsSection; drawerRule; watchesSection; drawerRule
                        drawerItem(label: "Files", selected: model.destination == .files && model.navPath.isEmpty) {
                            Image(systemName: "photo.on.rectangle.angled").font(.system(size: 16))
                        } action: { select(.files) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading).padding(12)
                }
                drawerFooter
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(width: drawerWidth).contentShape(Rectangle())
    }

    @ViewBuilder
    private var primarySection: some View {
        let chatBadge = model.unreadChat
        drawerItem(label: model.brand, selected: model.destination == .chat && model.navPath.isEmpty, badge: chatBadge > 0 ? (chatBadge > 99 ? "99+" : "\(chatBadge)") : nil) {
            ZStack { Circle().fill(t.primaryContainer).frame(width: 26, height: 26); SeimanGlyph(size: 16, color: t.onPrimaryContainer) }
        } action: { select(.chat) }
        drawerItem(label: "Search", selected: model.destination == .search && model.navPath.isEmpty) {
            Image(systemName: "magnifyingglass").font(.system(size: 16))
        } action: { select(.search) }
    }

    @ViewBuilder
    private var threadsSection: some View {
        sectionHeader("Side threads", selected: model.destination == .threads && model.navPath.isEmpty) { select(.threads) }
        ForEach(recentThreads) { th in
            drawerItem(
                label: th.name, sub: th.busy ? (th.doing.isEmpty ? "Working\u{2026}" : th.doing) : "",
                selected: model.navPath.last == .thread(th.id),
                badge: th.unreadCount > 0 ? (th.unreadCount > 99 ? "99+" : "\(th.unreadCount)") : nil, busy: th.busy
            ) { Image(systemName: "text.bubble").font(.system(size: 16)) } action: {
                withAnimation(Motion.snappy) { model.openThread(th.id) }; close()
            }
        }
        if model.threadsArchived > 0 {
            drawerItem(label: "Archived", selected: model.destination == .threads && model.showArchivedThreads && model.navPath.isEmpty) {
                Image(systemName: "archivebox").font(.system(size: 16))
            } action: {
                withAnimation(Motion.snappy) { model.navigate(to: .threads, archivedThreads: true) }
                close(); Task { await model.refreshThreads() }
            }
        }
    }

    @ViewBuilder
    private var agentsSection: some View {
        sectionHeader("Agents", selected: model.destination == .agents && model.navPath.isEmpty) { select(.agents) }
        ForEach(recentAgents) { agent in
            let isSelected: Bool = switch agent {
            case .worker(let w): model.navPath.last == .worker(w.id)
            case .session(let s): model.navPath.last == .session(s.pid)
            }
            let timeText = agent.updated > 0 ? (agent.uiState == "done" ? whenText(agent.updated) : shortAge(agent.updated)) : ""
            drawerItem(label: agent.name, sub: (agent.project.isEmpty || agent.project == agent.name) ? "" : agent.project, selected: isSelected, trailText: timeText) {
                agentMiniTile(agent)
            } action: {
                withAnimation(Motion.snappy) {
                    switch agent { case .worker(let w): model.openWorker(w.id); case .session(let s): model.openSession(s.pid) }
                }
                close()
            }
        }
    }

    @ViewBuilder
    private var watchesSection: some View {
        sectionHeader("Watches", selected: model.destination == .watches && model.navPath.isEmpty) { select(.watches) }
        ForEach(Array(model.watches.prefix(3))) { rule in
            drawerItem(label: rule.title.isEmpty ? rule.sub : rule.title, selected: false, trailText: (rule.group == "time" && rule.at > 0) ? dueLabel(rule.at) : "") {
                Image(systemName: watchIcon(rule.group)).font(.system(size: 16))
            } action: { select(.watches) }
        }
    }

    private var drawerFooter: some View {
        VStack(alignment: .leading, spacing: 2) {
            drawerRule
            let pctText = model.fiveHourUtilization.map { "\(Int(($0 * 100).rounded()))%" } ?? ""
            drawerItem(label: "Usage", selected: model.destination == .usage && model.navPath.isEmpty, trailText: pctText) {
                UsageRing(fraction: model.fiveHourUtilization ?? 0)
            } action: { select(.usage) }
            drawerItem(label: "Settings", selected: model.destination == .settings && model.navPath.isEmpty) {
                Image(systemName: "slider.horizontal.3").font(.system(size: 16))
            } action: { select(.settings) }
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 12).padding(.bottom, 10)
    }

    private func select(_ dest: Destination) { withAnimation(Motion.snappy) { model.navigate(to: dest) }; close() }
    private var drawerRule: some View { Rectangle().fill(t.containerHighest).frame(height: 1).padding(.horizontal, 14).padding(.vertical, 6) }

    private func sectionHeader(_ label: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Text(label).font(.system(size: 13, weight: .semibold)).foregroundStyle(selected ? t.primary : t.text2)
                Spacer(minLength: 8)
                Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(selected ? t.primary : t.text3)
            }
            .padding(.horizontal, 14).frame(maxWidth: .infinity, minHeight: 42, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(DrawerRowButtonStyle(selected: selected, tokens: t))
    }

    private func drawerItem<Icon: View>(
        label: String, sub: String = "", selected: Bool, badge: String? = nil,
        trailText: String = "", busy: Bool = false, @ViewBuilder icon: () -> Icon, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                icon().frame(width: 26, height: 26).foregroundStyle(selected ? t.onPrimaryContainer : t.text2)
                VStack(alignment: .leading, spacing: 1) {
                    Text(label).font(.system(size: 14, weight: selected ? .semibold : .medium))
                        .foregroundStyle(selected ? t.onPrimaryContainer : t.text).lineLimit(1)
                    if !sub.isEmpty {
                        Text(sub).font(.system(size: 11))
                            .foregroundStyle(selected ? t.onPrimaryContainer.opacity(0.75) : t.text3).lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                if busy { ProgressView().controlSize(.mini).tint(selected ? t.onPrimaryContainer : t.primary) }
                else if let badge { Text(badge).font(.system(size: 12, weight: .semibold).monospacedDigit()).foregroundStyle(selected ? t.onPrimaryContainer : t.primary) }
                else if !trailText.isEmpty { Text(trailText).font(.system(size: 12).monospacedDigit()).foregroundStyle(selected ? t.onPrimaryContainer.opacity(0.8) : t.text3) }
            }
            .padding(.horizontal, 14).frame(maxWidth: .infinity, minHeight: 48, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(DrawerRowButtonStyle(selected: selected, tokens: t))
    }

    private func agentMiniTile(_ agent: RecentAgent) -> some View {
        let (bg, fg, sym): (Color, Color, String) = switch agent {
        case .worker(let w):
            switch w.state {
            case "asking": (t.warn, t.onWarn, "questionmark")
            case "running", "starting": (t.primary, t.onPrimary, "sparkles")
            case "failed": (t.containerHigh, t.error, "exclamationmark")
            case "stopped": (t.containerHigh, t.text2, "stop.fill")
            default: (t.containerHigh, t.text2, "checkmark")
            }
        case .session(let s):
            switch s.uiState {
            case "ask": (t.warn, t.onWarn, "questionmark")
            case "work": (t.primary, t.onPrimary, "terminal")
            default: (t.containerHighest, t.text2, "clock")
            }
        }
        return ZStack {
            Circle().fill(bg).frame(width: 24, height: 24)
            Image(systemName: sym).font(.system(size: 11, weight: .bold)).foregroundStyle(fg)
        }
    }
}

struct UsageRing: View {
    let fraction: Double
    @Environment(\.tokens) private var t
    var body: some View {
        let clamped = min(max(fraction, 0), 1)
        let color = clamped >= 0.85 ? t.error : (clamped >= 0.65 ? t.warn : t.primary)
        ZStack {
            Circle().stroke(t.containerHighest, lineWidth: 2.5)
            Circle().trim(from: 0, to: clamped).stroke(color, style: StrokeStyle(lineWidth: 2.5, lineCap: .round)).rotationEffect(.degrees(-90))
        }
        .frame(width: 20, height: 20)
    }
}

func watchIcon(_ group: String) -> String {
    switch group { case "time": "clock"; case "exits": "terminal"; case "reboot": "arrow.clockwise"; default: "bell.badge" }
}

private struct DrawerRowButtonStyle: ButtonStyle {
    let selected: Bool
    let tokens: Tokens
    func makeBody(configuration: Configuration) -> some View {
        let fill: Color = selected
            ? (configuration.isPressed ? tokens.primaryContainer.opacity(0.8) : tokens.primaryContainer)
            : (configuration.isPressed ? tokens.containerHigh.opacity(0.85) : .clear)
        configuration.label
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(fill, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
            .scaleEffect(configuration.isPressed ? 0.985 : 1.0)
            .animation(Motion.snappy, value: configuration.isPressed)
    }
}

/// Isolates drawer badge observation (threads, workers, sessions, unreadChat) from MainView.body.
private struct MenuBadgeButton: View {
    var model: Model
    let action: () -> Void
    @Environment(\.tokens) private var t

    var body: some View {
        let count = model.drawerBadgeCount
        Button(action: action) {
            Image(systemName: "line.3.horizontal").font(.system(size: 17, weight: .semibold)).foregroundStyle(t.text)
                .frame(width: 42, height: 42).glassSurface(in: Circle(), tint: t.container, interactive: true).contentShape(Circle())
                .overlay(alignment: .topTrailing) {
                    if count > 0 {
                        Text(count > 99 ? "99+" : "\(count)").font(.system(size: 10, weight: .bold).monospacedDigit())
                            .foregroundStyle(t.onPrimary).padding(.horizontal, 5).frame(minWidth: 18, minHeight: 18)
                            .background(t.primary, in: Capsule()).offset(x: 4, y: -3).allowsHitTesting(false)
                            .transition(.scale.combined(with: .opacity))
                    }
                }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(count > 0 ? "Open sidebar, \(count) waiting" : "Open sidebar")
        .animation(Motion.snappy, value: count)
    }
}
