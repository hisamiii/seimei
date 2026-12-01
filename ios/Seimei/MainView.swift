import SeimeiKit
import SwiftUI

/// Root authenticated shell: Liquid Glass top controls, Chat/Trajectory/Tasks lanes, full-height edge-swipe drawer, and detail stack.
struct MainView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    @State private var drawerOpen = false
    @State private var dragTranslation: CGFloat?
    @State private var trackingOpen = false
    @State private var rejectedOpen = false
    @State private var trackingClose = false
    @State private var rejectedClose = false

    var body: some View {
        GeometryReader { geo in
            let width = min(312, max(280, geo.size.width * 0.82))
            let progress = drawerProgress(width: width)
            let drawerOffset = (progress - 1) * width

            ZStack(alignment: .leading) {
                mainStack
                    .simultaneousGesture(
                        openDrawerGesture(width: width),
                        including: (!drawerOpen && model.navPath.isEmpty) ? .all : .subviews
                    )

                drawerScrim(progress: progress, width: width)

                if drawerOpen || dragTranslation != nil {
                    DrawerSheet(
                        model: model,
                        progress: progress,
                        drawerWidth: width,
                        close: closeDrawer
                    )
                    .offset(x: drawerOffset)
                    .simultaneousGesture(
                        closeDrawerGesture(width: width),
                        including: drawerOpen ? .all : .subviews
                    )
                }
            }
            .sensoryFeedback(.impact(weight: .light), trigger: drawerOpen)
            .sensoryFeedback(.selection, trigger: model.destination)
            .onChange(of: drawerOpen) { _, isOpen in
                if isOpen {
                    Task { await model.refreshWatches() }
                }
            }
        }
    }

    // MARK: - Navigation Stack & Header

    private var mainStack: some View {
        NavigationStack(path: $model.navPath) {
            destinationHost
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(t.surface.ignoresSafeArea())
                .safeAreaInset(edge: .top, spacing: 0) {
                    VStack(spacing: 0) {
                        topHeader
                        if model.destination == .chat {
                            laneTabs
                        }
                    }
                    .background(t.surface)
                }
                .toolbar(.hidden, for: .navigationBar)
                .navigationDestination(for: DetailRoute.self) { route in
                    destinationView(for: route)
                }
        }
        .tint(t.primary)
    }

    @ViewBuilder
    private func destinationView(for route: DetailRoute) -> some View {
        switch route {
        case .thread(let id):
            ThreadDetailView(threadId: id, model: model)
        case .draftThread(let quoteId, let quoteText):
            DraftThreadView(quoteId: quoteId, quoteText: quoteText, model: model)
        case .worker(let id):
            WorkerDetailView(workerId: id, model: model)
        case .session(let pid):
            SessionDetailView(pid: pid, model: model)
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
        if !model.online && model.awaySince == nil {
            return ("Connecting\u{2026}", t.primary)
        }
        if model.online && !model.dispatcherConnected && model.destination == .chat {
            return ("Session starting\u{2026}", t.primary)
        }
        return nil
    }

    private var topHeader: some View {
        HStack(spacing: 10) {
            menuButton

            VStack(alignment: .leading, spacing: 1) {
                HStack(alignment: .firstTextBaseline, spacing: 7) {
                    Text(title)
                        .font(.system(size: 20, weight: .semibold))
                        .foregroundStyle(t.text)
                        .lineLimit(1)
                    if model.destination == .chat, let h = harnessSubtitle {
                        Text(h)
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(t.text3)
                            .lineLimit(1)
                    }
                }
                if let st = headerStatus {
                    Text(st.text)
                        .font(.system(size: 12, weight: .medium).monospacedDigit())
                        .foregroundStyle(st.color)
                        .lineLimit(1)
                }
            }

            Spacer(minLength: 8)

            if !model.online && model.awaySince == nil {
                ProgressView()
                    .controlSize(.small)
                    .tint(t.text3)
                    .frame(width: 34, height: 34)
                    .glassSurface(in: Circle(), tint: t.container)
                    .transition(.scale(scale: 0.8).combined(with: .opacity))
            }

            if model.destination == .chat || model.destination == .threads {
                Button {
                    model.openDraftThread()
                } label: {
                    Image(systemName: "square.and.pencil")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(t.text)
                        .frame(width: 40, height: 40)
                        .glassSurface(in: Circle(), tint: t.container, interactive: true)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("New side thread")
            }
        }
        .padding(.horizontal, 14)
        .padding(.top, 4)
        .padding(.bottom, 6)
        .animation(Motion.snappy, value: model.online)
    }

    private var menuButton: some View {
        let count = model.drawerBadgeCount
        return Button {
            openDrawer()
        } label: {
            Image(systemName: "line.3.horizontal")
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(t.text)
                .frame(width: 40, height: 40)
                .glassSurface(in: Circle(), tint: t.container, interactive: true)
                .overlay(alignment: .topTrailing) {
                    if count > 0 {
                        Text(count > 99 ? "99+" : "\(count)")
                            .font(.system(size: 10, weight: .bold).monospacedDigit())
                            .foregroundStyle(t.onPrimary)
                            .padding(.horizontal, 5)
                            .frame(minWidth: 18, minHeight: 18)
                            .background(t.primary, in: Capsule())
                            .offset(x: 4, y: -3)
                            .transition(.scale.combined(with: .opacity))
                    }
                }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(count > 0 ? "Open sidebar, \(count) waiting" : "Open sidebar")
        .animation(Motion.snappy, value: count)
    }

    /// Chat | Trajectory | Tasks lane tabs matching Android's LaneTabs.
    private var laneTabs: some View {
        HStack(spacing: 4) {
            laneTab(label: "Chat", id: "c")
            laneTab(label: "Trajectory", id: "t")
            laneTab(label: "Tasks", id: "k")
            Spacer()
        }
        .padding(.horizontal, 12)
        .padding(.bottom, 2)
    }

    private func laneTab(label: String, id: String) -> some View {
        let selected = model.chatLane == id
        return Button {
            withAnimation(Motion.spring) {
                model.chatLane = id
            }
        } label: {
            VStack(spacing: 0) {
                Text(label)
                    .font(.system(size: 14, weight: selected ? .semibold : .medium))
                    .foregroundStyle(selected ? t.text : t.text3)
                    .padding(.horizontal, 12)
                    .frame(height: 38)
                UnevenRoundedRectangle(
                    topLeadingRadius: 3, bottomLeadingRadius: 0,
                    bottomTrailingRadius: 0, topTrailingRadius: 3
                )
                .fill(selected ? t.primary : Color.clear)
                .frame(height: 3)
                .padding(.horizontal, 8)
            }
            .fixedSize(horizontal: true, vertical: false)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    // MARK: - Scrim & Interactive Drawer Gestures

    private func drawerScrim(progress: CGFloat, width: CGFloat) -> some View {
        Color.black
            .opacity(0.45 * Double(progress))
            .ignoresSafeArea()
            .allowsHitTesting(progress > 0.01)
            .onTapGesture {
                closeDrawer()
            }
            .gesture(closeDrawerGesture(width: width))
    }

    private func drawerProgress(width: CGFloat) -> CGFloat {
        guard width > 0 else { return 0 }
        let base: CGFloat = drawerOpen ? width : 0
        let raw = base + (dragTranslation ?? 0)
        return min(1, max(0, raw / width))
    }

    private func openDrawerGesture(width: CGFloat) -> some Gesture {
        DragGesture(minimumDistance: 14, coordinateSpace: .global)
            .onChanged { value in
                guard !drawerOpen && model.navPath.isEmpty else { return }
                if !trackingOpen && !rejectedOpen {
                    let nearEdge = value.startLocation.x <= 56
                    let horizontal = value.translation.width > 0
                        && abs(value.translation.width) > abs(value.translation.height) * 1.2
                    if nearEdge && horizontal {
                        trackingOpen = true
                        dismissKeyboard()
                    } else {
                        rejectedOpen = true
                    }
                }
                guard trackingOpen else { return }
                dragTranslation = max(0, min(width, value.translation.width))
            }
            .onEnded { value in
                let wasTracking = trackingOpen
                trackingOpen = false
                rejectedOpen = false
                guard wasTracking else { return }
                let shouldOpen = value.translation.width > width * 0.32
                    || value.predictedEndTranslation.width > width * 0.52
                withAnimation(Motion.spring) {
                    drawerOpen = shouldOpen
                    dragTranslation = nil
                }
            }
    }

    private func closeDrawerGesture(width: CGFloat) -> some Gesture {
        DragGesture(minimumDistance: 10, coordinateSpace: .global)
            .onChanged { value in
                guard drawerOpen else { return }
                if !trackingClose && !rejectedClose {
                    let horizontalLeft = value.translation.width < 0
                        && abs(value.translation.width) > abs(value.translation.height) * 1.1
                    if horizontalLeft {
                        trackingClose = true
                    } else if abs(value.translation.height) > 8 {
                        rejectedClose = true
                    }
                }
                guard trackingClose else { return }
                dragTranslation = min(0, max(-width, value.translation.width))
            }
            .onEnded { value in
                let wasTracking = trackingClose
                trackingClose = false
                rejectedClose = false
                guard wasTracking else { return }
                let shouldClose = value.translation.width < -width * 0.30
                    || value.predictedEndTranslation.width < -width * 0.48
                withAnimation(Motion.spring) {
                    drawerOpen = !shouldClose
                    dragTranslation = nil
                }
            }
    }

    private func openDrawer() {
        dismissKeyboard()
        withAnimation(Motion.spring) {
            drawerOpen = true
            dragTranslation = nil
        }
    }

    private func closeDrawer() {
        withAnimation(Motion.spring) {
            drawerOpen = false
            dragTranslation = nil
        }
    }

    // MARK: - Destination Content (sheet surfaceLow with 28 pt top corners)

    @ViewBuilder
    private var destinationHost: some View {
        ZStack {
            switch model.destination {
            case .chat:
                chatLanesContent
            case .search:
                SearchView(model: model)
            case .threads:
                ThreadsView(model: model)
            case .agents:
                AgentsView(model: model)
            case .watches:
                WatchesView(model: model)
            case .files:
                FilesView(model: model)
            case .usage:
                UsageView(model: model)
            case .settings:
                SettingsView(model: model)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(t.surfaceLow)
        .clipShape(
            UnevenRoundedRectangle(
                topLeadingRadius: 28, bottomLeadingRadius: 0,
                bottomTrailingRadius: 0, topTrailingRadius: 28,
                style: .continuous
            )
        )
        .animation(Motion.snappy, value: model.destination)
    }

    @ViewBuilder
    private var chatLanesContent: some View {
        switch model.chatLane {
        case "t":
            ChatView(model: model, lane: "t")
        case "k":
            TasksView(model: model)
        default:
            ChatView(model: model, lane: "c")
        }
    }

    private var title: String {
        switch model.destination {
        case .chat: return model.brand
        case .search: return "Search"
        case .threads: return "Side threads"
        case .agents: return "Agents"
        case .watches: return "Watches"
        case .files: return "Files"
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

    private var recentThreads: [ThreadInfo] {
        Array(model.threads.filter { !$0.archived }.prefix(3))
    }

    private enum RecentAgent: Identifiable {
        case worker(WorkerInfo)
        case session(SessionInfo)

        var id: String {
            switch self {
            case .worker(let w): return "w:\(w.id)"
            case .session(let s): return "s:\(s.pid)"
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
        var updated: Double {
            switch self {
            case .worker(let w): return w.updated
            case .session(let s): return s.updated
            }
        }
        var rank: Int {
            switch uiState {
            case "ask": return 0
            case "work": return 1
            default: return 2
            }
        }
    }

    private var recentAgents: [RecentAgent] {
        let ws = model.workers.filter { !$0.archived && $0.state != "released" }.map(RecentAgent.worker)
        let ss = model.sessions.filter { !$0.archived }.map(RecentAgent.session)
        return Array((ws + ss).sorted {
            if $0.rank != $1.rank { return $0.rank < $1.rank }
            return $0.updated > $1.updated
        }.prefix(4))
    }

    private var recentWatches: [WatchRule] {
        Array(model.watches.prefix(3))
    }

    var body: some View {
        ZStack(alignment: .leading) {
            drawerBackground

            VStack(spacing: 0) {
                ScrollView(showsIndicators: false) {
                    VStack(alignment: .leading, spacing: 2) {
                        primarySection
                        drawerRule
                        threadsSection
                        drawerRule
                        agentsSection
                        drawerRule
                        watchesSection
                        drawerRule
                        filesItem
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 12)
                    .padding(.top, 12)
                    .padding(.bottom, 12)
                }

                drawerFooter
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(width: drawerWidth)
    }

    private var drawerBackground: some View {
        UnevenRoundedRectangle(
            topLeadingRadius: 0,
            bottomLeadingRadius: 0,
            bottomTrailingRadius: 20,
            topTrailingRadius: 20,
            style: .continuous
        )
        .fill(t.container)
        .padding(.leading, -36)
        .shadow(color: .black.opacity(0.32 * Double(progress)), radius: 22, x: 4, y: 0)
        .ignoresSafeArea()
    }

    // MARK: - Sections

    @ViewBuilder
    private var primarySection: some View {
        let chatBadge = model.unreadChat
        drawerItem(
            label: model.brand,
            selected: model.destination == .chat && model.navPath.isEmpty,
            badge: chatBadge > 0 ? (chatBadge > 99 ? "99+" : "\(chatBadge)") : nil
        ) {
            ZStack {
                Circle().fill(t.primaryContainer).frame(width: 26, height: 26)
                SeimanGlyph(size: 16, color: t.onPrimaryContainer)
            }
        } action: {
            select(.chat)
        }

        drawerItem(label: "Search", selected: model.destination == .search && model.navPath.isEmpty) {
            Image(systemName: "magnifyingglass").font(.system(size: 16))
        } action: {
            select(.search)
        }
    }

    @ViewBuilder
    private var threadsSection: some View {
        sectionHeader("Side threads", selected: model.destination == .threads && model.navPath.isEmpty) {
            select(.threads)
        }
        ForEach(recentThreads) { th in
            let isSelected = model.navPath.last == .thread(th.id)
            drawerItem(
                label: th.name,
                sub: th.busy ? (th.doing.isEmpty ? "Working\u{2026}" : th.doing) : "",
                selected: isSelected,
                badge: th.unreadCount > 0 ? (th.unreadCount > 99 ? "99+" : "\(th.unreadCount)") : nil,
                busy: th.busy
            ) {
                Image(systemName: "text.bubble").font(.system(size: 16))
            } action: {
                withAnimation(Motion.snappy) { model.openThread(th.id) }
                close()
            }
        }
        if model.threadsArchived > 0 {
            drawerItem(label: "Archived", selected: false) {
                Image(systemName: "archivebox").font(.system(size: 16))
            } action: {
                select(.threads)
                Task { await model.refreshThreads(includeArchived: true) }
            }
        }
    }

    @ViewBuilder
    private var agentsSection: some View {
        sectionHeader("Agents", selected: model.destination == .agents && model.navPath.isEmpty) {
            select(.agents)
        }
        ForEach(recentAgents) { agent in
            let isSelected: Bool = {
                switch agent {
                case .worker(let w): return model.navPath.last == .worker(w.id)
                case .session(let s): return model.navPath.last == .session(s.pid)
                }
            }()
            let timeText: String = {
                guard agent.updated > 0 else { return "" }
                return agent.uiState == "done" ? whenText(agent.updated) : shortAge(agent.updated)
            }()
            drawerItem(
                label: agent.name,
                sub: (agent.project.isEmpty || agent.project == agent.name) ? "" : agent.project,
                selected: isSelected,
                trailText: timeText
            ) {
                agentMiniTile(agent)
            } action: {
                withAnimation(Motion.snappy) {
                    switch agent {
                    case .worker(let w): model.openWorker(w.id)
                    case .session(let s): model.openSession(s.pid)
                    }
                }
                close()
            }
        }
    }

    @ViewBuilder
    private var watchesSection: some View {
        sectionHeader("Watches", selected: model.destination == .watches && model.navPath.isEmpty) {
            select(.watches)
        }
        ForEach(recentWatches) { rule in
            drawerItem(
                label: rule.title.isEmpty ? rule.sub : rule.title,
                selected: false,
                trailText: (rule.group == "time" && rule.at > 0) ? dueLabel(rule.at) : ""
            ) {
                Image(systemName: watchIcon(rule.group)).font(.system(size: 16))
            } action: {
                select(.watches)
            }
        }
    }

    private var filesItem: some View {
        drawerItem(label: "Files", selected: model.destination == .files && model.navPath.isEmpty) {
            Image(systemName: "photo.on.rectangle.angled").font(.system(size: 16))
        } action: {
            select(.files)
        }
    }

    private var drawerFooter: some View {
        VStack(alignment: .leading, spacing: 2) {
            drawerRule
            let pctText = model.fiveHourUtilization.map { "\(Int(($0 * 100).rounded()))%" } ?? ""
            drawerItem(
                label: "Usage",
                selected: model.destination == .usage && model.navPath.isEmpty,
                trailText: pctText
            ) {
                UsageRing(fraction: model.fiveHourUtilization ?? 0)
            } action: {
                select(.usage)
            }
            drawerItem(label: "Settings", selected: model.destination == .settings && model.navPath.isEmpty) {
                Image(systemName: "slider.horizontal.3").font(.system(size: 16))
            } action: {
                select(.settings)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 12)
        .padding(.bottom, 10)
    }

    // MARK: - Row Builders

    private func select(_ dest: Destination) {
        withAnimation(Motion.snappy) {
            model.navigate(to: dest)
        }
        close()
    }

    private var drawerRule: some View {
        Rectangle()
            .fill(t.containerHighest)
            .frame(height: 1)
            .padding(.horizontal, 14)
            .padding(.vertical, 6)
    }

    private func sectionHeader(_ label: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Text(label)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(selected ? t.primary : t.text2)
                Spacer(minLength: 8)
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(selected ? t.primary : t.text3)
            }
            .padding(.horizontal, 14)
            .frame(maxWidth: .infinity, minHeight: 42, alignment: .leading)
        }
        .buttonStyle(DrawerRowButtonStyle(selected: selected, tokens: t))
    }

    private func drawerItem<Icon: View>(
        label: String,
        sub: String = "",
        selected: Bool,
        badge: String? = nil,
        trailText: String = "",
        busy: Bool = false,
        @ViewBuilder icon: () -> Icon,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                icon()
                    .frame(width: 26, height: 26)
                    .foregroundStyle(selected ? t.onPrimaryContainer : t.text2)
                VStack(alignment: .leading, spacing: 1) {
                    Text(label)
                        .font(.system(size: 14, weight: selected ? .semibold : .medium))
                        .foregroundStyle(selected ? t.onPrimaryContainer : t.text)
                        .lineLimit(1)
                    if !sub.isEmpty {
                        Text(sub)
                            .font(.system(size: 11))
                            .foregroundStyle(selected ? t.onPrimaryContainer.opacity(0.75) : t.text3)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                if busy {
                    ProgressView()
                        .controlSize(.mini)
                        .tint(selected ? t.onPrimaryContainer : t.primary)
                } else if let badge {
                    Text(badge)
                        .font(.system(size: 12, weight: .semibold).monospacedDigit())
                        .foregroundStyle(selected ? t.onPrimaryContainer : t.primary)
                } else if !trailText.isEmpty {
                    Text(trailText)
                        .font(.system(size: 12).monospacedDigit())
                        .foregroundStyle(selected ? t.onPrimaryContainer.opacity(0.8) : t.text3)
                }
            }
            .padding(.horizontal, 14)
            .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
        }
        .buttonStyle(DrawerRowButtonStyle(selected: selected, tokens: t))
    }

    private func agentMiniTile(_ agent: RecentAgent) -> some View {
        let (bg, fg, sym): (Color, Color, String) = {
            switch agent {
            case .worker(let w):
                switch w.state {
                case "asking": return (t.warn, t.onWarn, "questionmark")
                case "running", "starting": return (t.primary, t.onPrimary, "sparkles")
                case "failed": return (t.containerHigh, t.error, "exclamationmark")
                case "stopped": return (t.containerHigh, t.text2, "stop.fill")
                default: return (t.containerHigh, t.text2, "checkmark")
                }
            case .session(let s):
                switch s.uiState {
                case "ask": return (t.warn, t.onWarn, "questionmark")
                case "work": return (t.primary, t.onPrimary, "terminal")
                default: return (t.containerHighest, t.text2, "clock")
                }
            }
        }()
        return ZStack {
            Circle().fill(bg).frame(width: 24, height: 24)
            Image(systemName: sym).font(.system(size: 11, weight: .bold)).foregroundStyle(fg)
        }
    }
}

/// Circular usage progress ring matching Android's UsageRing in the drawer footer.
struct UsageRing: View {
    let fraction: Double
    @Environment(\.tokens) private var t

    var body: some View {
        let clamped = min(max(fraction, 0), 1)
        let color = clamped >= 0.85 ? t.error : (clamped >= 0.65 ? t.warn : t.primary)
        ZStack {
            Circle()
                .stroke(t.containerHighest, lineWidth: 2.5)
            Circle()
                .trim(from: 0, to: clamped)
                .stroke(color, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
                .rotationEffect(.degrees(-90))
        }
        .frame(width: 20, height: 20)
    }
}

func watchIcon(_ group: String) -> String {
    switch group {
    case "time": return "clock"
    case "exits": return "terminal"
    case "hook": return "link"
    case "reboot": return "arrow.clockwise"
    default: return "bell.badge"
    }
}

/// Full-width tactile button style for sidebar rows and section headers.
private struct DrawerRowButtonStyle: ButtonStyle {
    let selected: Bool
    let tokens: Tokens

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                fill(pressed: configuration.isPressed),
                in: RoundedRectangle(cornerRadius: 24, style: .continuous)
            )
            .contentShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
            .scaleEffect(configuration.isPressed ? 0.985 : 1.0)
            .animation(Motion.snappy, value: configuration.isPressed)
    }

    private func fill(pressed: Bool) -> Color {
        if selected {
            return pressed ? tokens.primaryContainer.opacity(0.8) : tokens.primaryContainer
        }
        return pressed ? tokens.containerHigh.opacity(0.85) : Color.clear
    }
}
