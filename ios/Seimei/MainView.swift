import SeimeiKit
import SwiftUI

/// Root authenticated shell: Liquid Glass top controls, single-header destinations, edge-swipe drawer, and detail stack.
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
        guard !trimmed.isEmpty else { return nil }
        return "on \(model.harnesses.label(for: trimmed))"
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
                    Text(title).font(.title3.weight(.semibold)).foregroundStyle(t.text).lineLimit(1)
                    if model.destination == .chat, let h = harnessSubtitle {
                        Text(h).font(.caption.weight(.medium)).foregroundStyle(t.text3).lineLimit(1)
                    }
                }
                if let st = headerStatus {
                    Text(st.text).font(.caption.weight(.medium).monospacedDigit()).foregroundStyle(st.color).lineLimit(1)
                }
            }
            Spacer(minLength: 8)
            if !model.online && model.awaySince == nil {
                ProgressView().controlSize(.small).tint(t.text3)
                    .frame(width: 34, height: 34).glassSurface(in: Circle(), tint: t.container)
                    .transition(.scale(scale: 0.8).combined(with: .opacity))
            }
            if model.destination == .chat || model.destination == .projects || model.destination == .trajectory {
                Button { model.openDraftThread() } label: {
                    Image(systemName: "square.and.pencil").font(.system(size: 16, weight: .semibold)).foregroundStyle(t.text)
                        .frame(width: 42, height: 42).glassSurface(in: Circle(), tint: t.container, interactive: true).contentShape(Circle())
                }
                .buttonStyle(.plain).accessibilityLabel("New project")
            }
        }
        .padding(.horizontal, 14).padding(.top, 4).padding(.bottom, 6)
        .animation(Motion.snappy, value: model.online)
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
            case .chat: ChatView(model: model, lane: "c")
            case .trajectory: ChatView(model: model, lane: "t")
            case .tasks: TasksView(model: model)
            case .search: SearchView(model: model)
            case .projects: ThreadsView(model: model)
            case .agents: AgentsView(model: model)
            case .usage: UsageView(model: model)
            case .settings: SettingsView(model: model)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(t.surfaceLow, ignoresSafeAreaEdges: .bottom)
        .animation(Motion.snappy, value: model.destination)
    }

    private var title: String {
        switch model.destination {
        case .chat: return model.brand
        case .trajectory: return "Trajectory"
        case .tasks: return "Tasks"
        case .search: return "Search"
        case .projects: return "Projects"
        case .agents: return "Agents"
        case .usage: return "Usage"
        case .settings: return "Settings"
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

    private var recentThreads: [ThreadInfo] { Array(model.threads.filter { !$0.archived }.prefix(4)) }

    private enum RecentAgent: Identifiable {
        case worker(WorkerInfo)
        case session(SessionInfo)
        var id: String { switch self { case .worker(let w): "w:\(w.id)"; case .session(let s): "s:\(s.pid)" } }
        var name: String { switch self { case .worker(let w): w.name; case .session(let s): s.name } }
        var project: String { switch self { case .worker(let w): w.workspaceName.isEmpty ? w.project : w.workspaceName; case .session(let s): s.project } }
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

    private var projectCount: Int { model.threads.count }
    private var agentCount: Int {
        model.workers.filter { !$0.archived && $0.state != "released" }.count + model.sessions.filter { !$0.archived }.count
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
                        primarySection; drawerRule; threadsSection; drawerRule; agentsSection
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
        drawerItem(label: "Tasks", selected: model.destination == .tasks && model.navPath.isEmpty) {
            Image(systemName: "checklist").font(.system(size: 16))
        } action: { select(.tasks) }
        drawerItem(label: "Trajectory", selected: model.destination == .trajectory && model.navPath.isEmpty) {
            Image(systemName: "arrow.triangle.branch").font(.system(size: 16))
        } action: { select(.trajectory) }
    }

    @ViewBuilder
    private var threadsSection: some View {
        sectionHeader("Projects", icon: "folder", count: projectCount, selected: model.destination == .projects && model.navPath.isEmpty) { select(.projects) }
        ForEach(recentThreads) { th in
            drawerItem(
                label: th.name, sub: th.busy ? (th.doing.isEmpty ? "Working\u{2026}" : th.doing) : "",
                selected: model.navPath.last == .thread(th.id),
                badge: th.unreadCount > 0 ? (th.unreadCount > 99 ? "99+" : "\(th.unreadCount)") : nil, busy: th.busy
            ) { Image(systemName: "folder").font(.system(size: 16)) } action: {
                withAnimation(Motion.snappy) { model.openThread(th.id) }; close()
            }
        }
    }

    @ViewBuilder
    private var agentsSection: some View {
        sectionHeader("Agents", icon: "person.2", count: agentCount, selected: model.destination == .agents && model.navPath.isEmpty) { select(.agents) }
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

    private func sectionHeader(_ label: String, icon: String, count: Int, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: icon).font(.system(size: 13, weight: .semibold)).foregroundStyle(selected ? t.primary : t.text2).frame(width: 18)
                Text(label).font(.footnote.weight(.semibold)).foregroundStyle(selected ? t.primary : t.text2)
                Spacer(minLength: 8)
                Text("\(count)").font(.caption.monospacedDigit()).foregroundStyle(selected ? t.primary : t.text3)
                Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(selected ? t.primary : t.text3)
            }
            .padding(.horizontal, 14).frame(maxWidth: .infinity, minHeight: 40, alignment: .leading).contentShape(Rectangle())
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
                    Text(label).font(.subheadline.weight(selected ? .semibold : .medium))
                        .foregroundStyle(selected ? t.onPrimaryContainer : t.text).lineLimit(1)
                    if !sub.isEmpty {
                        Text(sub).font(.caption)
                            .foregroundStyle(selected ? t.onPrimaryContainer.opacity(0.75) : t.text3).lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                if busy { ProgressView().controlSize(.mini).tint(selected ? t.onPrimaryContainer : t.primary) }
                else if let badge { Text(badge).font(.caption.weight(.semibold).monospacedDigit()).foregroundStyle(selected ? t.onPrimaryContainer : t.primary) }
                else if !trailText.isEmpty { Text(trailText).font(.caption.monospacedDigit()).foregroundStyle(selected ? t.onPrimaryContainer.opacity(0.8) : t.text3) }
            }
            .padding(.horizontal, 14).frame(maxWidth: .infinity, minHeight: 46, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(DrawerRowButtonStyle(selected: selected, tokens: t))
    }

    private func agentMiniTile(_ agent: RecentAgent) -> some View {
        let (bg, fg, sym): (Color, Color, String) = switch agent {
        case .worker(let w):
            switch w.state {
            case "asking": (t.warn, t.onWarn, "questionmark")
            case "running", "starting": (t.primary, t.onPrimary, "person.fill")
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
