import BackgroundTasks
import Foundation
import LocalAuthentication
import Network
import Observation
import SeimeiKit
import SwiftUI
import UIKit
import UserNotifications

/// Back after this long in the background, the app locks and asks for Face ID again.
private let lockAfter: TimeInterval = 5 * 60

struct Answer {
    let post: Post
    let failed: String
}

enum Destination: Hashable {
    case chat, trajectory, tasks, search, projects, agents, usage, settings
}

enum DetailRoute: Hashable {
    case thread(String)
    case draftThread(quoteId: Int64, quoteText: String)
    case worker(String)
    case session(Int64)
}

struct PendingMessage: Identifiable, Equatable {
    let id, text: String
    let imageData: [Data]
    let fileNames: [String]
    let filesData: [(name: String, data: Data)]
    let reply: ReplyTo?
    var failed = false

    static func == (lhs: PendingMessage, rhs: PendingMessage) -> Bool {
        lhs.id == rhs.id && lhs.text == rhs.text && lhs.failed == rhs.failed
            && lhs.imageData.count == rhs.imageData.count && lhs.fileNames == rhs.fileNames && lhs.reply == rhs.reply
    }
}

struct LiveStream: Equatable {
    var text, lane: String
    var re: Int64
}

struct ToastItem: Identifiable, Equatable {
    let id = UUID()
    let message: String
    let actionLabel: String?
    let action: (@MainActor () -> Void)?
    static func == (lhs: ToastItem, rhs: ToastItem) -> Bool { lhs.id == rhs.id }
}

@MainActor
private final class BackgroundRefreshRunner {
    private var task: BGAppRefreshTask?
    private var fetchTask: Task<Void, Never>?
    init(task: BGAppRefreshTask) { self.task = task }
    func attach(_ fetch: Task<Void, Never>) { fetchTask = fetch }
    func finish(success: Bool) {
        guard let active = task else { return }
        task = nil; fetchTask?.cancel(); fetchTask = nil
        active.setTaskCompleted(success: success)
    }
}

/// Thread-safe timestamp updated by SSE pings and events without waking the main actor.
private final class StreamClock: @unchecked Sendable {
    private let lock = NSLock()
    private var lastActivity: Date = .distantPast
    func touch() { lock.lock(); lastActivity = Date(); lock.unlock() }
    var age: TimeInterval { lock.lock(); defer { lock.unlock() }; return Date().timeIntervalSince(lastActivity) }
}

/// The app's state: pairing in UserDefaults, session token in memory, live SSE stream and native screen models.
@MainActor
@Observable
final class Model {
    static let shared = Model()

    enum Phase: Equatable { case unpaired, locked, open }

    // Auth & lifecycle
    private(set) var phase: Phase
    private(set) var server: String
    private(set) var name: String
    private(set) var pairServer: String?
    private(set) var token: String?
    private(set) var cookie: String?
    private(set) var faceID: Bool
    private(set) var busy = false
    var error: String?
    var toast: ToastItem?
    @ObservationIgnored private var toastTask: Task<Void, Never>?

    // Navigation & appearance
    var destination: Destination = .chat {
        didSet {
            if destination == .chat && navPath.isEmpty { unreadChat = 0 }
            sendPresence(focused: true)
        }
    }
    var chatLane: String = "c" {
        didSet { if chatLane == "c" && destination == .chat && navPath.isEmpty { unreadChat = 0 } }
    }
    var navPath: [DetailRoute] = [] {
        didSet {
            if destination == .chat && navPath.isEmpty { unreadChat = 0 }
            sendPresence(focused: true)
        }
    }
    var showArchivedThreads = false
    var tasksFilter = "now"
    var composerHeight: CGFloat = 68
    private(set) var brand: String
    private(set) var harnesses: ParsedHarnesses = .empty
    private(set) var serverTheme: ServerThemeConfig?
    var customTheme: SeimeiTheme? { serverTheme?.custom.map(SeimeiTheme.fromServerCustom) }
    var openArtifact: ArtifactRef?
    var themeId: String { didSet { if !applyingServerTheme { UserDefaults.standard.set(themeId, forKey: "themeId") } } }
    var themeMode: ThemeMode { didSet { if !applyingServerTheme { UserDefaults.standard.set(themeMode.rawValue, forKey: "themeMode") } } }
    var catppuccinAccent: String { didSet { if !applyingServerTheme { UserDefaults.standard.set(catppuccinAccent, forKey: "catppuccinAccent") } } }
    @ObservationIgnored private var applyingServerTheme = false
    var backgroundLiveUpdates: Bool {
        didSet {
            UserDefaults.standard.set(backgroundLiveUpdates, forKey: "backgroundLiveUpdates")
            if backgroundLiveUpdates { keepAliveTimedOut = false; reconcileBackgroundKeepAlive() }
            else { backgroundKeepAlive.stop(); stopBackgroundSync() }
        }
    }
    var theme: SeimeiTheme { SeimeiTheme.named(themeId, custom: customTheme) }

    func modelsFor(harness rowHarness: String, model rowModel: String, thread: Bool = false) -> [String] {
        harnesses.modelsFor(harness: rowHarness, model: rowModel, thread: thread, fallback: harness)
    }

    func effortsFor(harness rowHarness: String, model rowModel: String, thread: Bool = false) -> [String] {
        harnesses.effortsFor(harness: rowHarness, model: rowModel, thread: thread, fallback: harness)
    }

    func applyHello(_ info: HelloInfo) {
        if !info.brand.isEmpty && brand != info.brand {
            brand = info.brand
            UserDefaults.standard.set(info.brand, forKey: "brand")
        }
        if !info.harnesses.items.isEmpty || !info.harnesses.defaultHarness.isEmpty { harnesses = info.harnesses }
        if let st = info.theme { applyServerTheme(st) }
    }

    private func applyHarnesses(_ raw: [String: Any]) {
        let parsed = HarnessRegistry(json: ["harnesses": raw])
        if !parsed.items.isEmpty || !parsed.defaultHarness.isEmpty { harnesses = parsed }
    }

    private func applyServerTheme(_ config: ServerThemeConfig) {
        serverTheme = config
        let d = UserDefaults.standard
        applyingServerTheme = true
        defer { applyingServerTheme = false }
        if d.string(forKey: "themeId") == nil, let preset = config.preset {
            if preset == "custom", config.custom != nil { themeId = "custom" }
            else if SeimeiTheme.all.contains(where: { $0.id == preset }) { themeId = preset }
        }
        if d.string(forKey: "themeMode") == nil, let mode = config.mode.flatMap(ThemeMode.init) { themeMode = mode }
        if d.string(forKey: "catppuccinAccent") == nil, let acc = config.accent, CatppuccinAccent.all.contains(where: { $0.id == acc }) { catppuccinAccent = acc }
    }

    func resolvedTokens(for systemScheme: ColorScheme) -> Tokens {
        theme.tokens(for: themeMode.preferredColorScheme ?? systemScheme, accent: catppuccinAccent)
    }

    // Live connection & dispatcher state
    private(set) var online = false
    private(set) var awaySince: Date?
    private(set) var dispatcherConnected = false
    private(set) var dispatcherBusy = false
    private(set) var harness = ""
    private(set) var liveStream: LiveStream?
    private(set) var unreadChat = 0

    var liveTextCount: Int { liveStream?.text.count ?? 0 }
    func quoteText(for id: Int64) -> String? { chatLog.said[id] }

    /// Streaming live bubble placement in chat lane: -1 for bottom, 0 above pending, >0 hoisted before a newer user turn.
    func liveInsertIndex(for lane: String) -> Int {
        guard lane == "c", let live = liveStream, live.lane == "c" else { return -1 }
        return chatLog.liveInsertIndex(re: live.re, hasPending: !pendingMessages.isEmpty)
    }

    // Chat & trajectory feeds + persisted composer state
    private(set) var chatItems: [ChatItem] = []
    private(set) var trajectoryItems: [ChatItem] = []
    private(set) var historyGeneration = 0
    private(set) var pendingMessages: [PendingMessage] = []
    private(set) var hasOlder = false
    private(set) var loadingOlder = false
    private(set) var waitingApprovals = 0
    private(set) var decidingAids: Set<String> = []
    var replyTo: ReplyTo?
    var gotoItemKey: String?
    var flashingItemKey: String?
    var chatDraft: String { didSet { scheduleDraftSave() } }
    var chatAttachedImages: [Data] = []
    var chatAttachedFiles: [(name: String, data: Data)] = []

    // Live detail feed for an open side thread, shikigami worker, or user session
    private(set) var detailKind: String?
    private(set) var detailId: String?
    private(set) var detailReach: String?
    private(set) var detailVia: String?
    private(set) var detailLiveTool: String?
    private(set) var detailLiveWhat: String?
    private(set) var detailItems: [ChatItem] = []
    private(set) var detailLoadGeneration = 0
    private(set) var detailPending: [PendingMessage] = []
    private(set) var detailLoading = false
    private(set) var detailLiveLines: [String] = []
    private(set) var detailMetrics: [String: Any]?

    // Secondary screens
    private(set) var workers: [WorkerInfo] = []
    private(set) var allWorkers: [WorkerInfo]?
    private(set) var slashCommands: [SlashCommand] = []
    private(set) var sessions: [SessionInfo] = []
    private(set) var threads: [ThreadInfo] = []
    private(set) var allThreads: [ThreadInfo]?
    private(set) var threadsArchived = 0
    private(set) var lastThreadCwd = ""
    private(set) var taskBoard: TaskBoard?
    private(set) var taskArchive: [TaskItem] = []
    var tasks: [TaskItem] { taskBoard?.tasks ?? [] }
    private(set) var panels: [Panel] = []
    private(set) var watches: [WatchRule] = []
    private(set) var gallery: [GalleryItem]?
    private(set) var secrets: [SecretEntry] = []
    private(set) var auditEntries: [AuditEntry] = []
    private(set) var usageSnapshot = UsageSnapshot(json: [:])
    private(set) var usageTodaySnapshot = UsageTodaySnapshot(json: [:])
    private(set) var costSnapshot = CostSnapshot(json: [:])
    private(set) var searchHits: [SearchHit] = []
    private(set) var searchMore = false
    private(set) var searchedQuery = ""
    private(set) var searching = false
    private(set) var pushSending: Bool?
    private(set) var pushTestStatus: String?

    // Internal stream, cache & log state (non-UI, excluded from @Observable tracking).
    @ObservationIgnored private var device: String?
    @ObservationIgnored private var pendingPushToken: Data?
    @ObservationIgnored private var pushTask: Task<Void, Never>?
    @ObservationIgnored private var pushEpoch = 0
    @ObservationIgnored private var pushPaused = false
    @ObservationIgnored private var pendingAnswers: [Answer] = []
    @ObservationIgnored private var away: Date? = .distantPast
    @ObservationIgnored private let http: URLSession = {
        let c = URLSessionConfiguration.ephemeral
        c.urlCache = nil; c.requestCachePolicy = .reloadIgnoringLocalCacheData
        return URLSession(configuration: c)
    }()
    @ObservationIgnored private let imageCache = NSCache<NSString, UIImage>()
    @ObservationIgnored private let thumbCache = NSCache<NSString, UIImage>()
    @ObservationIgnored private var harnessAccountCache: [String: [HarnessAccount]] = [:]
    @ObservationIgnored private let pathMonitor = NWPathMonitor()
    @ObservationIgnored private var networkAvailable = true
    @ObservationIgnored private var networkInterfaceMask: UInt8 = 0
    @ObservationIgnored private var networkWaiters: [CheckedContinuation<Void, Never>] = []
    @ObservationIgnored private var streamTask: Task<Void, Never>?
    @ObservationIgnored private var backgroundSyncTask: Task<Void, Never>?
    @ObservationIgnored private var sendGraceTask: Task<Void, Never>?
    @ObservationIgnored private var awayGraceTask: Task<Void, Never>?
    @ObservationIgnored private var seenTask: Task<Void, Never>?
    @ObservationIgnored private var searchTask: Task<Void, Never>?
    @ObservationIgnored private var sessionPollTask: Task<Void, Never>?
    @ObservationIgnored private var sessionRefreshTask: Task<Void, Never>?
    @ObservationIgnored private var deltaFlushTask: Task<Void, Never>?
    @ObservationIgnored private var draftSaveTask: Task<Void, Never>?
    @ObservationIgnored private var presenceTask: Task<Void, Never>?
    @ObservationIgnored private let streamClock = StreamClock()
    @ObservationIgnored private var consecutiveBehindSyncs = 0
    @ObservationIgnored private var sendGraceActive = false
    @ObservationIgnored private var presenceBgTask: UIBackgroundTaskIdentifier = .invalid
    @ObservationIgnored private var liveActivityBgTask: UIBackgroundTaskIdentifier = .invalid
    @ObservationIgnored private let liveActivity = LiveActivityManager()
    @ObservationIgnored private let backgroundKeepAlive = BackgroundKeepAlive()
    @ObservationIgnored private var keepAliveTimedOut = false
    @ObservationIgnored private var currentScenePhase: ScenePhase = .inactive
    @ObservationIgnored private var pendingDeepLink: DeepLinkRoute?
    @ObservationIgnored private var loadingHistory = false
    @ObservationIgnored private var batchingLiveActivitySync = false
    @ObservationIgnored private var lastPresenceKey: String?
    @ObservationIgnored private var watchesFetchedAt: Date = .distantPast
    @ObservationIgnored private var pendingDelta: (text: String, lane: String, re: Int64)?
    @ObservationIgnored private var searchSeq = 0
    @ObservationIgnored private var detailGen = 0
    @ObservationIgnored private var rawEvents: [[String: Any]] = []
    @ObservationIgnored private var seenEventIds: Set<Int64> = []
    @ObservationIgnored private var lastEventId: Int64 = 0
    @ObservationIgnored private var firstEventId: Int64 = 0
    @ObservationIgnored private var replayingReset = false
    @ObservationIgnored private var chatLog = ChatLog(lane: "c")
    @ObservationIgnored private var trajLog = ChatLog(lane: "t")
    @ObservationIgnored private var asks = AsksTracker()
    @ObservationIgnored private var detailLog = ChatLog(lane: "c")
    @ObservationIgnored private var detailRawEvents: [[String: Any]] = []
    @ObservationIgnored private var detailIndexById: [Int64: Int] = [:]
    @ObservationIgnored private var detailLastEventId: Int64 = 0
    @ObservationIgnored private var detailGapAt: Int64 = 0
    @ObservationIgnored private var detailSessionNext: Int64?
    @ObservationIgnored private var detailSessionId: String?
    @ObservationIgnored private var detailOpening = false
    @ObservationIgnored private var detailEventBuffer: [[String: Any]] = []

    private init() {
        let d = UserDefaults.standard
        let dev = d.string(forKey: "device")
        device = dev
        server = d.string(forKey: "server") ?? ""
        name = d.string(forKey: "name") ?? ""
        brand = d.string(forKey: "brand").flatMap { $0.isEmpty ? nil : $0 } ?? "seimei"
        faceID = d.object(forKey: "faceID") as? Bool ?? true
        themeId = d.string(forKey: "themeId") ?? "catppuccin"
        themeMode = ThemeMode(rawValue: d.string(forKey: "themeMode") ?? "") ?? .system
        catppuccinAccent = d.string(forKey: "catppuccinAccent") ?? CatppuccinAccent.defaultId
        backgroundLiveUpdates = d.object(forKey: "backgroundLiveUpdates") as? Bool ?? true
        chatDraft = d.string(forKey: "chatDraft") ?? ""
        imageCache.countLimit = 64; imageCache.totalCostLimit = 64 * 1024 * 1024; thumbCache.countLimit = 32
        phase = dev == nil ? .unpaired : .locked
        pathMonitor.pathUpdateHandler = { [weak self] path in
            let ok = path.status == .satisfied
            var mask: UInt8 = 0
            if path.usesInterfaceType(.wifi) { mask |= 1 }
            if path.usesInterfaceType(.cellular) { mask |= 2 }
            if path.usesInterfaceType(.wiredEthernet) { mask |= 4 }
            Task { @MainActor [weak self] in self?.updateNetworkAvailability(ok, interfaceMask: mask) }
        }
        pathMonitor.start(queue: DispatchQueue(label: "seimei.net", qos: .utility))
    }

    private func updateNetworkAvailability(_ available: Bool, interfaceMask: UInt8) {
        let prev = networkInterfaceMask
        networkAvailable = available
        guard available else { return }
        networkInterfaceMask = interfaceMask
        let waiters = networkWaiters; networkWaiters.removeAll()
        for w in waiters { w.resume() }
        // Reconnect immediately on Wi-Fi <-> cellular handoff instead of waiting on a dead socket.
        if prev != 0 && interfaceMask != 0 && prev != interfaceMask,
           phase == .open, isAuthenticated, streamTask != nil,
           currentScenePhase != .background || backgroundKeepAlive.isActive || liveActivityBgTask != .invalid {
            startStream()
        }
    }

    private func waitForNetwork() async {
        guard !networkAvailable else { return }
        await withCheckedContinuation { cont in
            if networkAvailable { cont.resume() } else { networkWaiters.append(cont) }
        }
    }

    private func scheduleDraftSave() {
        draftSaveTask?.cancel()
        draftSaveTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 500_000_000)
            guard let self, !Task.isCancelled else { return }
            UserDefaults.standard.set(self.chatDraft, forKey: "chatDraft")
        }
    }

    private func flushDraftSave() {
        draftSaveTask?.cancel(); draftSaveTask = nil
        UserDefaults.standard.set(chatDraft, forKey: "chatDraft")
    }

    static var canFaceID: Bool { LAContext().canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil) }
    var api: Api { Api(server: server, token: token, cookie: cookie, session: http) }
    var isAuthenticated: Bool { token != nil || cookie != nil }

    var drawerBadgeCount: Int {
        let unreadThreads = threads.filter { !$0.archived }.reduce(0) { $0 + $1.unreadCount }
        let askingW = workers.filter { !$0.archived && $0.state == "asking" }.count
        let askingS = sessions.filter { !$0.archived && $0.uiState == "ask" }.count
        let chatHidden = !(destination == .chat && navPath.isEmpty)
        return unreadThreads + askingW + askingS + (chatHidden ? unreadChat : 0)
    }

    var fiveHourUtilization: Double? { usageSnapshot.fiveHourUtilization }

    // MARK: - Helpers for API actions

    private func detailApiPath(_ kind: String, _ id: String, _ suffix: String = "") -> String {
        let root = kind == "thread" ? "threads" : (kind == "session" ? "sessions" : "workers")
        return "api/\(root)/\(Api.escape(id))\(suffix)"
    }

    private func postAction(
        _ path: String, _ body: [String: Any] = [:],
        failMessage: String? = nil,
        onSuccess: (@MainActor ([String: Any]) async -> Void)? = nil
    ) {
        Task {
            do {
                let res = try await api.post(path, body)
                if let onSuccess { await onSuccess(res) }
            } catch ApiError.status(_, let msg) where !msg.isEmpty {
                if failMessage != nil { showToast(msg) }
            } catch {
                if let failMessage { showToast(failMessage) }
            }
        }
    }

    private func postError(_ path: String, _ body: [String: Any], fallback: String, onSuccess: (@MainActor ([String: Any]) async -> Void)? = nil) async -> String? {
        do {
            let res = try await api.post(path, body)
            if let onSuccess { await onSuccess(res) }
            return nil
        } catch ApiError.status(_, let msg) where !msg.isEmpty {
            return msg
        } catch {
            return fallback
        }
    }

    private func setArchived(path: String, archived: Bool, onUpdate: @escaping @MainActor () async -> Void, undo: @escaping @MainActor () -> Void) {
        postAction(path, ["archived": archived], failMessage: "Couldn't update archive state") { [weak self] _ in
            await onUpdate()
            self?.showToast(archived ? "Archived" : "Unarchived", actionLabel: "Undo", action: undo)
        }
    }

    // MARK: - Non-blocking Toast / Snackbar

    func showToast(_ message: String, actionLabel: String? = nil, action: (@MainActor () -> Void)? = nil) {
        toastTask?.cancel()
        withAnimation(Motion.snappy) { toast = ToastItem(message: message, actionLabel: actionLabel, action: action) }
        let currentId = toast?.id
        let ns: UInt64 = action == nil ? 3_200_000_000 : 5_000_000_000
        toastTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: ns)
            guard let self, self.toast?.id == currentId else { return }
            withAnimation(Motion.snappy) { self.toast = nil }
        }
    }

    func dismissToast() { toastTask?.cancel(); withAnimation(Motion.snappy) { toast = nil } }

    // MARK: - Scene lifecycle

    func scene(_ scene: ScenePhase) {
        currentScenePhase = scene
        switch scene {
        case .inactive:
            flushDraftSave(); sessionPollTask?.cancel(); sessionPollTask = nil
            reconcileBackgroundKeepAlive()
        case .background:
            away = Date(); keepAliveTimedOut = false; flushDraftSave()
            sendPresence(focused: false, immediate: true)
            if shouldKeepAlive {
                syncLiveActivity(); liveActivity.flushPendingUpdateIfNeeded()
                liveActivity.scheduleBackgroundRefresh(); beginLiveActivityBackgroundGrace()
                if backgroundLiveUpdates { backgroundKeepAlive.enterBackground { [weak self] in self?.handleKeepAliveTimeout() } }
                if streamTask == nil { startStream() }
                startBackgroundSync()
            } else {
                backgroundKeepAlive.stop(); stopBackgroundSync(); endLiveActivityBgTask(); stopStream()
            }
        case .active:
            keepAliveTimedOut = false; stopBackgroundSync(); backgroundKeepAlive.disarmTimeout()
            endLiveActivityBgTask(); liveActivity.cancelBackgroundRefresh()
            UNUserNotificationCenter.current().removeAllDeliveredNotifications()
            if away != nil {
                if phase == .open, let since = away, Date().timeIntervalSince(since) > lockAfter { lock(clearLiveActivity: false) }
                away = nil
                if phase == .locked { unlock() }
                else if phase == .open {
                    if streamTask == nil || !online { startStream() } else { sendPresence(focused: true, immediate: true) }
                    if detailKind == "session", let pid = detailId { startSessionPolling(pid: pid, gen: detailGen) }
                }
            } else if phase == .open, detailKind == "session", let pid = detailId, sessionPollTask == nil {
                startSessionPolling(pid: pid, gen: detailGen)
            }
            if phase == .open { syncLiveActivity() } else { backgroundKeepAlive.stop() }
        @unknown default: break
        }
    }

    // MARK: - Pairing, Login, Lock, Unpair

    private func normalizeOrigin(_ typed: String) -> String? {
        do { return try Server.normalize(typed) }
        catch { self.error = (error as? Server.Refusal)?.why; return nil }
    }

    private func checkFaceIDReady(_ wantFaceID: Bool) -> Bool {
        if wantFaceID && !Model.canFaceID {
            error = "Set up Face ID on this iPhone first, or turn off Unlock with Face ID."
            return false
        }
        return true
    }

    private func finishOpenSession(token: String?, cookie: String?) {
        if self.token != token || self.cookie != cookie { ETagStore.shared.clear() }
        self.token = token; self.cookie = cookie; busy = false; phase = .open
        pushPaused = false
        applyPendingDeepLink(); registerPush(); flushPendingPushToken(); sendPendingAnswers(); startStream()
    }

    func checkServer(_ typed: String) {
        guard !busy, let origin = normalizeOrigin(typed) else { return }
        error = nil; busy = true
        Task {
            let place = Server.shown(origin)
            do {
                applyHello(try await Pairing(api: Api(server: origin, session: http)).hello())
                pairServer = origin; busy = false
            } catch {
                busy = false; self.error = pairHelloError(error, place: place)
            }
        }
    }

    func changeServer() {
        error = nil; pairServer = nil; ETagStore.shared.clear(); harnessAccountCache = [:]
    }

    func pair(server typed: String, code: String, name: String, faceID: Bool) {
        guard !busy, let origin = normalizeOrigin(typed) else { return }
        guard !PairCode.normalize(code).isEmpty else { error = "Type the pairing code"; return }
        guard checkFaceIDReady(faceID) else { return }
        error = nil; busy = true
        Task {
            let place = Server.shown(origin)
            let pairing = Pairing(api: Api(server: origin, session: http))
            do { applyHello(try await pairing.hello()) }
            catch { busy = false; self.error = pairHelloError(error, place: place); return }
            do {
                let key = try PhoneKey.create(faceID: faceID)
                let dev = try await pairing.claim(code: code, name: name, key: key)
                remember(server: origin, device: dev, name: name, faceID: faceID)
            } catch {
                PhoneKey.delete(); busy = false; self.error = pairClaimError(error, place: place); return
            }
            pairServer = nil; busy = false; phase = .locked; unlock()
        }
    }

    func pairWithPassword(server typed: String, password: String, name: String, faceID: Bool) {
        guard !busy, let origin = normalizeOrigin(typed) else { return }
        guard !password.isEmpty else { error = "Type the password"; return }
        guard checkFaceIDReady(faceID) else { return }
        error = nil; busy = true
        Task {
            let place = Server.shown(origin), baseApi = Api(server: origin, session: http)
            do {
                applyHello(try await Pairing(api: baseApi).hello())
                let (_, sc) = try await baseApi.postAsPage("api/auth/password", ["password": password])
                guard let sc, !sc.isEmpty else { throw ApiError.badAnswer }
                let authed = Api(server: origin, cookie: sc, session: http)
                guard let code = (try await authed.post("api/devices/pair"))["code"] as? String, !code.isEmpty else { throw ApiError.badAnswer }
                let key = try PhoneKey.create(faceID: faceID)
                let dev = try await Pairing(api: baseApi).claim(code: code, name: name, key: key)
                _ = try? await authed.post("api/auth/logout")
                remember(server: origin, device: dev, name: name, faceID: faceID)
            } catch {
                PhoneKey.delete(); busy = false
                self.error = passwordError(error, place: place, fallback: "Couldn't pair with password.")
                return
            }
            pairServer = nil; busy = false; phase = .locked; unlock()
        }
    }

    func passwordLogin(password: String) {
        guard !busy, !password.isEmpty, !server.isEmpty else { return }
        error = nil; busy = true
        Task {
            do {
                let (_, sc) = try await Api(server: server, session: http).postAsPage("api/auth/password", ["password": password])
                guard let sc, !sc.isEmpty else { throw ApiError.badAnswer }
                finishOpenSession(token: nil, cookie: sc)
            } catch {
                busy = false
                self.error = passwordError(error, place: Server.shown(server), fallback: "Login failed. Try again.")
            }
        }
    }

    private func passwordError(_ error: Error, place: String, fallback: String) -> String {
        switch error as? ApiError {
        case .unauthorized: return "Wrong password"
        case .network: return "Couldn't reach \(place)"
        case .status(_, let said): return "The server said: \(said)"
        default: return fallback
        }
    }

    private func pairHelloError(_ error: Error, place: String) -> String {
        switch error as? ApiError {
        case .wrongHost: return "\(place) is \(brand), but its config.toml gives another address as origin. Use that one."
        case .network: return "Couldn't reach \(place)"
        default: return "\(place) answers, but it isn't \(brand)"
        }
    }

    private func pairClaimError(_ error: Error, place: String) -> String {
        switch error as? ApiError {
        case .unauthorized: return "Wrong or expired code"
        case .network: return "Couldn't reach \(place)"
        case .status(_, let said): return "The server said: \(said)"
        case nil: return "Couldn't make this iPhone's key: \(error.localizedDescription)"
        default: return "The server's answer made no sense. Is this seimei?"
        }
    }

    func unlock() {
        guard phase == .locked, !busy, let device, UIApplication.shared.applicationState != .background else { return }
        guard let key = PhoneKey.load() else { forget(why: "This iPhone's key is gone. Pair it again with a new code."); return }
        error = nil; busy = true
        Task {
            do {
                finishOpenSession(token: try await Pairing(api: api).login(device: device, key: key), cookie: nil)
            } catch {
                busy = false
                switch error as? ApiError {
                case .unpaired: forget(why: "This iPhone was unpaired on the server. Pair it again with a new code.")
                case .network: self.error = "Couldn't reach \(Server.shown(server))"
                case nil: self.error = "Face ID didn't unlock the key. If Face ID changed since pairing, unpair and pair again."
                default: self.error = "Login failed. Try again, or unpair and pair again."
                }
            }
        }
    }

    func lock(clearLiveActivity: Bool = true) {
        clearSendGrace(); consecutiveBehindSyncs = 0; backgroundKeepAlive.stop(); stopBackgroundSync(); endLiveActivityBgTask()
        ETagStore.shared.clear()
        harnessAccountCache = [:]
        pushPaused = true; pushEpoch += 1
        if clearLiveActivity { liveActivity.endImmediately() }
        stopStream()
        if isAuthenticated {
            let old = api
            Task { _ = try? await old.post("api/auth/logout") }
        }
        token = nil; cookie = nil; online = false; awaySince = nil; phase = .locked
    }

    /// Explicit logout from Settings: clear the APNs record before dropping credentials.
    func logout() {
        guard !busy else { return }
        busy = true
        pushPaused = true; pushEpoch += 1
        let pendingPush = pushTask
        let oldApi = isAuthenticated ? api : nil
        Task {
            await pendingPush?.value
            if let oldApi { _ = try? await oldApi.post(PushNote.registrationPath, PushNote.clearRegistration()) }
            busy = false
            lock()
        }
    }

    func unpair() {
        guard !busy else { return }
        stopStream()
        pushPaused = true; pushEpoch += 1
        let pendingPush = pushTask
        let curDev = device, existingApi = isAuthenticated ? api : nil
        busy = true
        Task {
            UIApplication.shared.unregisterForRemoteNotifications()
            await pendingPush?.value
            if let curDev, let existingApi {
                _ = try? await existingApi.post(PushNote.registrationPath, PushNote.clearRegistration())
                _ = try? await existingApi.post("api/devices/\(Api.escape(curDev))/revoke")
            }
            busy = false; forget(why: nil)
        }
    }

    private func forget(why: String?) {
        ETagStore.shared.clear()
        clearSendGrace(); consecutiveBehindSyncs = 0; backgroundKeepAlive.stop(); stopBackgroundSync()
        endLiveActivityBgTask(); liveActivity.endImmediately()
        UIApplication.shared.unregisterForRemoteNotifications()
        pushPaused = true; pushEpoch += 1; pushTask = nil
        pendingPushToken = nil; harnessAccountCache = [:]
        pendingDeepLink = nil; PhoneKey.delete()
        remember(server: server, device: nil, name: name, faceID: faceID)
        pairServer = nil; token = nil; cookie = nil; pendingAnswers = []; pendingMessages = []
        rawEvents = []; seenEventIds = []; lastEventId = 0; firstEventId = 0; hasOlder = false; loadingOlder = false
        asks = AsksTracker(); chatLog = ChatLog(lane: "c", asks: asks); trajLog = ChatLog(lane: "t", asks: asks)
        chatItems = []; trajectoryItems = []; historyGeneration = 0; waitingApprovals = 0; decidingAids = []
        replyTo = nil; liveStream = nil; dispatcherBusy = false; dispatcherConnected = false; online = false; awaySince = nil; unreadChat = 0
        resetDetailState(); detailLoadGeneration = 0
        navPath = []; showArchivedThreads = false; destination = .chat; chatLane = "c"
        workers = []; allWorkers = nil; slashCommands = []; sessions = []; threads = []; allThreads = nil
        threadsArchived = 0; lastThreadCwd = ""; taskBoard = nil; taskArchive = []; panels = []; watches = []
        tasksFilter = "now"
        gallery = nil; secrets = []; auditEntries = []
        usageSnapshot = UsageSnapshot(json: [:]); usageTodaySnapshot = UsageTodaySnapshot(json: [:]); costSnapshot = CostSnapshot(json: [:])
        searchHits = []; searchMore = false; searchedQuery = ""; pushSending = nil; pushTestStatus = nil
        imageCache.removeAllObjects(); brand = "seimei"; UserDefaults.standard.removeObject(forKey: "brand")
        harnesses = .empty; serverTheme = nil; openArtifact = nil; phase = .unpaired; error = why
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
    }

    private func remember(server: String, device: String?, name: String, faceID: Bool) {
        if self.server != server { ETagStore.shared.clear() }
        self.server = server; self.device = device; self.name = name; self.faceID = faceID
        let d = UserDefaults.standard
        d.set(server, forKey: "server"); d.set(device, forKey: "device"); d.set(name, forKey: "name"); d.set(faceID, forKey: "faceID")
    }

    // MARK: - Live SSE Stream & History

    func retryNow() { startStream() }

    func startStream() {
        guard phase == .open, isAuthenticated else { return }
        stopStream(); scheduleAwayGrace()
        streamTask = Task { [weak self] in
            var backoff: Double = 1
            while !Task.isCancelled {
                guard let self else { return }
                await self.waitForNetwork()
                guard !Task.isCancelled else { return }
                let openedAt = Date(); var didOpen = false
                do {
                    if self.lastEventId == 0 { try await self.loadHistory() }
                    let after = self.lastEventId, currentApi = self.api, clock = self.streamClock
                    try await currentApi.stream(
                        after: after,
                        onOpen: { [weak self] in
                            clock.touch()
                            await MainActor.run {
                                guard let self else { return }
                                self.replayingReset = false; self.awayGraceTask?.cancel(); self.awaySince = nil; self.online = true
                                self.sendPresence(focused: self.currentScenePhase == .active, immediate: true)
                            }
                            if let hello = try? await Pairing(api: currentApi).hello() { await MainActor.run { self?.applyHello(hello) } }
                            await self?.refreshState()
                            await self?.refreshTasks()
                            if await self?.detailId != nil { await self?.refreshDetail(reset: false) }
                        },
                        onPing: { clock.touch() },
                        onEvent: { [weak self] ev in clock.touch(); await MainActor.run { self?.handleEvent(ev) } }
                    )
                    didOpen = true
                } catch ApiError.unauthorized { self.lock(); return }
                catch is CancellationError { return }
                catch { self.online = false; if self.awaySince == nil { self.scheduleAwayGrace() } }
                if didOpen && Date().timeIntervalSince(openedAt) > 10 { backoff = 1 }
                do { try await Task.sleep(nanoseconds: UInt64(backoff * Double.random(in: 0.8...1.2) * 1_000_000_000)) } catch { return }
                backoff = min(backoff * 2, self.hasActiveWork ? 15 : 60)
            }
        }
    }

    private func scheduleAwayGrace() {
        awayGraceTask?.cancel()
        awayGraceTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 8_000_000_000)
            guard let self, !Task.isCancelled, !self.online else { return }
            self.awaySince = Date()
        }
    }

    private func stopStream() {
        for t in [streamTask, awayGraceTask, sessionPollTask, sessionRefreshTask, deltaFlushTask, searchTask, presenceTask] { t?.cancel() }
        streamTask = nil; awayGraceTask = nil; sessionPollTask = nil; sessionRefreshTask = nil
        deltaFlushTask = nil; pendingDelta = nil; searchTask = nil; presenceTask = nil; online = false
    }

    private func loadHistory() async throws {
        let r = try await api.get("api/history?limit=200")
        loadingHistory = true
        defer { loadingHistory = false; syncLiveActivity() }
        let evs = (r["events"] as? [[String: Any]]) ?? []
        rawEvents = evs
        seenEventIds = Set(evs.compactMap { let id = jsonInt64($0, "id"); return id > 0 ? id : nil })
        lastEventId = jsonInt64(r, "last")
        firstEventId = evs.first.map { jsonInt64($0, "id") } ?? 0
        hasOlder = firstEventId > 1
        if let st = r["state"] as? [String: Any] { applyState(st) }
        if let ws = r["workers"] as? [[String: Any]] { workers = ws.compactMap(WorkerInfo.init) }
        if let ss = r["sessions"] as? [[String: Any]] { sessions = ss.compactMap(SessionInfo.init) }
        if let th = r["threads"] as? [String: Any] { applyThreads(th) }
        if let u = r["usage"] as? [String: Any] { updateUsage(u) }
        if let tb = r["tasks"] as? [String: Any] { taskBoard = TaskBoard(json: tb) }
        if r["name"] != nil || r["harnesses"] != nil || r["theme"] != nil { applyHello(HelloInfo(json: r)) }
        if let rawPanels = r["panels"] { applyPanels(rawPanels) }
        if let rawCmds = r["commands"] { let parsed = SlashCommand.list(from: rawCmds); if !parsed.isEmpty { slashCommands = parsed } }
        if slashCommands.isEmpty { refreshCommands() }
        let echoed = Set(evs.filter { jsonStr($0, "from_worker").isEmpty }.map { jsonStr($0, "cid") }.filter { !$0.isEmpty })
        pendingMessages.removeAll { echoed.contains($0.id) }
        rebuildLogs(); historyGeneration += 1
    }

    func refreshCommands() {
        let currentApi = api
        Task { if let list = try? await currentApi.commands(), !list.isEmpty { slashCommands = list } }
    }

    func loadOlder() {
        guard !loadingOlder, hasOlder, firstEventId > 1 else { return }
        loadingOlder = true
        Task {
            defer { loadingOlder = false }
            guard let r = try? await api.get("api/history?before=\(firstEventId)&limit=200") else { return }
            let evs = (r["events"] as? [[String: Any]]) ?? []
            if evs.isEmpty { hasOlder = false; return }
            rawEvents.insert(contentsOf: evs, at: 0)
            for ev in evs { let id = jsonInt64(ev, "id"); if id > 0 { seenEventIds.insert(id) } }
            firstEventId = jsonInt64(rawEvents[0], "id")
            hasOlder = firstEventId > 1
            rebuildLogs()
        }
    }

    private func rebuildLogs() {
        asks = AsksTracker(); chatLog = ChatLog(lane: "c", asks: asks); trajLog = ChatLog(lane: "t", asks: asks)
        for ev in rawEvents { routeEvent(ev) }
        publishLogs()
    }

    private func routeEvent(_ ev: [String: Any]) {
        if jsonStr(ev, "lane") == "t" { trajLog.add(ev); chatLog.fold(ev) } else { chatLog.add(ev) }
    }

    private func publishLogs() {
        if chatItems != chatLog.items { chatItems = chatLog.items }
        if trajectoryItems != trajLog.items { trajectoryItems = trajLog.items }
        if waitingApprovals != chatLog.waitingApprovals { waitingApprovals = chatLog.waitingApprovals }
        syncLiveActivity()
    }

    private func flushPendingDeltas() {
        deltaFlushTask?.cancel(); deltaFlushTask = nil
        guard let b = pendingDelta else { return }
        pendingDelta = nil
        if var cur = liveStream, cur.lane == b.lane { cur.text += b.text; liveStream = cur }
        else { liveStream = LiveStream(text: b.text, lane: b.lane, re: b.re) }
    }

    private func applyState(_ st: [String: Any]) {
        let nextConn = (st["connected"] as? Bool) ?? false, nextBusy = (st["busy"] as? Bool) ?? false, nextH = canonicalHarnessId(jsonStr(st, "harness"))
        if dispatcherConnected != nextConn { dispatcherConnected = nextConn }
        if dispatcherBusy != nextBusy { dispatcherBusy = nextBusy }
        if harness != nextH { harness = nextH }
        if !dispatcherBusy { pendingDelta = nil; if liveStream != nil { liveStream = nil } }
        syncLiveActivity()
    }

    private func applyThreads(_ obj: [String: Any]) {
        let parsed = ThreadInfo.list(from: obj)
        let open = parsed.filter { !$0.archived }
        if threads != open { threads = open }
        let archived = (obj["archived"] as? NSNumber).map { max(0, $0.intValue) } ?? parsed.filter(\.archived).count
        if threadsArchived != archived { threadsArchived = archived }
        syncLiveActivity()
    }

    private func applyPanels(_ raw: Any?) {
        let next = Panel.list(from: raw)
        if panels != next { panels = next }
        if let watchesPanel = next.first(where: { $0.id == "watches" }) {
            let rules = watchesPanel.watchRules
            if watches != rules { watches = rules }
        }
        watchesFetchedAt = Date()
    }

    /// Refreshes the v1.0 `/api/state` snapshot; falls back to legacy endpoints if absent.
    func refreshState() async {
        guard let r = try? await api.get("api/state") else {
            await refreshPanels(force: false)
            return
        }
        if let st = r["state"] as? [String: Any] { applyState(st) }
        if let h = r["harnesses"] as? [String: Any] { applyHarnesses(h) }
        if let p = r["panels"] { applyPanels(p) }
        if let ws = r["workers"] as? [[String: Any]] {
            let next = ws.compactMap(WorkerInfo.init)
            if workers != next { workers = next; syncLiveActivity() }
        }
        if let th = r["threads"] as? [String: Any] { applyThreads(th) }
    }

    private func updateUsage(_ raw: [String: Any]) {
        let next = UsageSnapshot(json: raw)
        if usageSnapshot != next { usageSnapshot = next }
    }

    private func insertRawEvent(_ ev: [String: Any], id: Int64) {
        if id <= 0 || (rawEvents.last.map { jsonInt64($0, "id") } ?? 0) < id { rawEvents.append(ev); return }
        var idx = rawEvents.count
        while idx > 0 && jsonInt64(rawEvents[idx - 1], "id") > id { idx -= 1 }
        rawEvents.insert(ev, at: idx)
    }

    private func clearEchoedChatPending(_ ev: [String: Any]) {
        guard jsonStr(ev, "type") == "user", jsonStr(ev, "from_worker").isEmpty else { return }
        let cid = jsonStr(ev, "cid")
        if !cid.isEmpty && pendingMessages.contains(where: { $0.id == cid }) { pendingMessages.removeAll { $0.id == cid } }
    }

    private func handleEvent(_ ev: [String: Any]) {
        let type = jsonStr(ev, "type")
        if ev["id"] != nil {
            let id = jsonInt64(ev, "id")
            if id <= lastEventId { return }
            lastEventId = id
            if id > 0 && seenEventIds.contains(id) { clearEchoedChatPending(ev); return }
            if id > 0 { seenEventIds.insert(id) }
            if type == "assistant" {
                let isCommand = (ev["command"] as? String).map { !$0.isEmpty } ?? false
                if !isCommand { clearSendGrace(); pendingDelta = nil; if liveStream != nil { liveStream = nil } }
            }
            clearEchoedChatPending(ev)
            if type == "approval_done" {
                let aid = jsonStr(ev, "aid")
                decidingAids.remove(aid)
                if !aid.isEmpty { UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [aid]) }
            }
            let unreadTypes: Set<String> = ["assistant", "approval", "worker", "image", "file", "artifact"]
            if !replayingReset && unreadTypes.contains(type) && jsonStr(ev, "lane") != "t" {
                if !(destination == .chat && chatLane == "c" && navPath.isEmpty) { unreadChat += 1 }
            }
            insertRawEvent(ev, id: id); routeEvent(ev); publishLogs()
            if replayingReset {
                if firstEventId == 0 || id < firstEventId { firstEventId = id }
                hasOlder = firstEventId > 1
            }
            return
        }
        switch type {
        case "reset":
            replayingReset = true; lastEventId = 0; rawEvents = []; seenEventIds = []; firstEventId = 0
            hasOlder = false; unreadChat = 0; pendingDelta = nil; liveStream = nil; rebuildLogs()
        case "state":
            if replayingReset { replayingReset = false }
            applyState(ev)
        case "delta":
            let deltaLane = jsonStr(ev, "lane") == "t" ? "t" : "c", chunk = jsonStr(ev, "text")
            if var cur = pendingDelta, cur.lane == deltaLane { cur.text += chunk; pendingDelta = cur }
            else { pendingDelta = (text: chunk, lane: deltaLane, re: jsonInt64(ev, "re")) }
            if deltaFlushTask == nil {
                deltaFlushTask = Task { [weak self] in
                    try? await Task.sleep(nanoseconds: 66_000_000)
                    guard let self, !Task.isCancelled else { return }
                    self.flushPendingDeltas()
                }
            }
        case "workers":
            if let list = ev["list"] as? [[String: Any]] {
                let next = list.compactMap(WorkerInfo.init)
                if workers != next { workers = next; syncLiveActivity() }
            }
        case "sessions":
            if let list = (ev["list"] as? [[String: Any]]) ?? (ev["sessions"] as? [[String: Any]]) {
                let next = list.compactMap(SessionInfo.init)
                if sessions != next { sessions = next; syncLiveActivity() }
            }
        case "w": handleWorkerEvent(ev)
        case "s":
            if detailKind == "session", let pidStr = detailId, jsonStr(ev, "pid") == pidStr || "\(jsonInt64(ev, "pid"))" == pidStr {
                scheduleSessionRefresh()
            }
        case "threads": applyThreads(ev)
        case "tasks":
            let next = TaskBoard(json: ev)
            if taskBoard != next { taskBoard = next; syncLiveActivity() }
        case "usage": updateUsage(ev)
        case "panels": applyPanels(ev["panels"])
        default: break
        }
    }

    private func scheduleSessionRefresh() {
        guard sessionRefreshTask == nil else { return }
        sessionRefreshTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 500_000_000)
            guard let self, !Task.isCancelled else { return }
            self.sessionRefreshTask = nil
            await self.refreshDetail(reset: false)
        }
    }

    // MARK: - Image Cache & File Downloads

    func thumbnailImage(for data: Data) -> UIImage? {
        let key = "\(data.count):\(data.prefix(16).base64EncodedString())" as NSString
        if let cached = thumbCache.object(forKey: key) { return cached }
        guard let full = UIImage(data: data) else { return nil }
        let scale = min(1.0, 160.0 / max(full.size.width, full.size.height, 1))
        let sz = CGSize(width: (full.size.width * scale).rounded(), height: (full.size.height * scale).rounded())
        let thumb: UIImage = scale < 1.0 ? UIGraphicsImageRenderer(size: sz).image { _ in full.draw(in: CGRect(origin: .zero, size: sz)) } : full
        thumbCache.setObject(thumb, forKey: key)
        return thumb
    }

    func cachedImage(for key: String) -> UIImage? { imageCache.object(forKey: key as NSString) }

    private func fetchCachedImage(path: String) async -> UIImage? {
        if let hit = imageCache.object(forKey: path as NSString) { return hit }
        guard let (data, _) = try? await api.bytes(path) else { return nil }
        guard let img = await Task.detached(priority: .utility, operation: { UIImage(data: data) }).value else { return nil }
        let cost = Int(img.size.width * img.size.height * img.scale * img.scale * 4)
        imageCache.setObject(img, forKey: path as NSString, cost: max(cost, data.count))
        return img
    }

    private func downloadTempFile(path: String, filename: String) async throws -> URL {
        let (data, _) = try await api.bytes(path)
        let url = URL.temporaryDirectory.appendingPathComponent(filename.isEmpty ? "file" : filename)
        try data.write(to: url, options: .atomic)
        return url
    }

    func loadImage(file: String, thumb: Bool) async -> UIImage? {
        await fetchCachedImage(path: Api.filePath(file, thumb: thumb))
    }

    func downloadUpload(_ file: FileRef) async throws -> URL {
        let safe = file.name.isEmpty ? file.id : URL(fileURLWithPath: file.name).lastPathComponent
        return try await downloadTempFile(path: "api/uploads/\(Api.escape(file.id))", filename: safe)
    }

    func loadLocalImage(path: String, thumb: Bool = true) async -> UIImage? {
        guard !path.isEmpty else { return nil }
        return await fetchCachedImage(path: Api.localPath(path, raw: true, thumb: thumb))
    }

    func downloadLocalFile(_ file: LocalRef) async throws -> URL {
        guard !file.path.isEmpty else { throw ApiError.status(403, "path is denied") }
        let safe = URL(fileURLWithPath: file.name.isEmpty ? file.path : file.name).lastPathComponent
        return try await downloadTempFile(path: Api.localPath(file.path, raw: true, thumb: false, download: true), filename: safe)
    }

    func fetchArtifact(_ artifact: ArtifactRef) async throws -> String { try await api.text(artifact.fetchPath) }

    func downloadArtifact(_ artifact: ArtifactRef) async throws -> URL {
        try await downloadTempFile(path: artifact.downloadPath, filename: artifact.suggestedFilename)
    }

    // MARK: - Navigation & Jumping

    func navigate(to dest: Destination, archivedThreads: Bool = false) {
        navPath = []
        showArchivedThreads = dest == .projects ? archivedThreads : false
        chatLane = dest == .trajectory ? "t" : "c"
        destination = dest
    }

    func showLane(_ lane: String, goto key: String? = nil) {
        switch lane {
        case "t": navigate(to: .trajectory)
        case "k": navigate(to: .tasks)
        default: navigate(to: .chat)
        }
        if let key { jumpToItem(key) }
    }

    func jumpToItem(_ key: String) {
        gotoItemKey = key; flashingItemKey = key
        Task { [weak self] in
            try? await Task.sleep(nanoseconds: 1_400_000_000)
            if self?.flashingItemKey == key { self?.flashingItemKey = nil }
        }
    }

    private func pushRoute(_ route: DetailRoute) { if navPath.last != route { navPath.append(route) } }
    func openThread(_ id: String) { pushRoute(.thread(id)) }
    func openDraftThread(quote: ReplyTo? = nil) { pushRoute(.draftThread(quoteId: quote?.id ?? 0, quoteText: quote?.text ?? "")) }
    func openWorker(_ id: String) { pushRoute(.worker(id)) }
    func openSession(_ pid: Int64) { pushRoute(.session(pid)) }

    func openHit(_ hit: SearchHit) {
        switch hit.place {
        case "thread": openThread(hit.log)
        case "worker": openWorker(hit.log)
        default: showLane(hit.lane == "t" ? "t" : "c", goto: "e\(hit.eventId)")
        }
    }

    func thread(id: String) -> ThreadInfo? { threads.first { $0.id == id } ?? allThreads?.first { $0.id == id } }
    func worker(id: String) -> WorkerInfo? { workers.first { $0.id == id } ?? allWorkers?.first { $0.id == id } }
    func session(pid: Int64) -> SessionInfo? { sessions.first { $0.pid == pid } }

    // MARK: - Live Side Thread, Worker & Session Detail

    private func resetDetailState() {
        sessionPollTask?.cancel(); sessionPollTask = nil
        seenTask?.cancel(); seenTask = nil
        sessionRefreshTask?.cancel(); sessionRefreshTask = nil
        detailKind = nil; detailId = nil; detailItems = []; detailPending = []
        detailRawEvents = []; detailIndexById = [:]; detailLastEventId = 0; detailGapAt = 0
        detailSessionNext = nil; detailSessionId = nil
        detailReach = nil; detailVia = nil; detailLiveTool = nil; detailLiveWhat = nil
        detailLiveLines = []; detailMetrics = nil; detailLoading = false
        detailOpening = false; detailEventBuffer = []
    }

    func openDetail(kind: String, id: String) async {
        detailGen += 1; let gen = detailGen
        resetDetailState()
        detailKind = kind; detailId = id; detailLog = ChatLog(lane: "c")
        detailLoading = true; detailOpening = true
        await refreshDetail(reset: true, expectedGen: gen)
        guard detailGen == gen, detailKind == kind, detailId == id else { return }
        detailOpening = false
        let buffered = detailEventBuffer; detailEventBuffer = []
        for ev in buffered { handleWorkerEvent(ev) }
        if kind == "session" { startSessionPolling(pid: id, gen: gen) }
    }

    func closeDetail(id: String) {
        guard detailId == id else { return }
        detailGen += 1; detailLoadGeneration = 0; resetDetailState()
    }

    private func startSessionPolling(pid: String, gen: Int) {
        sessionPollTask?.cancel()
        sessionPollTask = Task { [weak self] in
            while !Task.isCancelled {
                let isWorking = self?.sessions.first(where: { String($0.pid) == pid })?.uiState == "work"
                do { try await Task.sleep(nanoseconds: isWorking ? 12_000_000_000 : 45_000_000_000) } catch { return }
                guard !Task.isCancelled, let self, self.detailGen == gen, self.detailKind == "session", self.detailId == pid else { return }
                await self.refreshDetail(reset: false, expectedGen: gen)
            }
        }
    }

    func refreshDetail(after: Int64? = nil, reset: Bool = false, expectedGen: Int? = nil) async {
        guard let kind = detailKind, let id = detailId else { return }
        let gen = expectedGen ?? detailGen
        let base = detailApiPath(kind, id)
        let path: String
        if reset { path = base }
        else if kind == "session" { path = detailSessionNext.map { "\(base)?from=\($0)" } ?? base }
        else { let cursor = after ?? detailLastEventId; path = cursor > 0 ? "\(base)?after=\(cursor)" : base }
        defer { if detailGen == gen && detailKind == kind && detailId == id { detailLoading = false } }
        guard var r = try? await api.get(path), detailGen == gen, detailKind == kind, detailId == id else { return }
        var forceReset = reset
        if kind == "session" {
            let row = r["session"] as? [String: Any]
            let incomingSid = row.map { jsonStr($0, "session_id") } ?? ""
            let incomingNext = (r["next"] as? NSNumber)?.int64Value
            let serverReset = (r["reset"] as? Bool) ?? false
            let sidChanged = !incomingSid.isEmpty && detailSessionId != nil && detailSessionId != incomingSid
            let shrunk = detailSessionNext.flatMap { prev in incomingNext.map { $0 < prev } } ?? false
            if (sidChanged || shrunk) && !serverReset && !reset {
                guard let fresh = try? await api.get(base), detailGen == gen, detailKind == kind, detailId == id else { return }
                r = fresh; forceReset = true
            }
            if let freshRow = r["session"] as? [String: Any] {
                let sid = jsonStr(freshRow, "session_id"); if !sid.isEmpty { detailSessionId = sid }
                if let updated = SessionInfo(json: freshRow) { upsertSession(updated) }
            }
            if let next = (r["next"] as? NSNumber)?.int64Value { detailSessionNext = next }
            let reach = jsonStr(r, "reach"); detailReach = reach.isEmpty ? nil : reach
            let via = jsonStr(r, "via"); detailVia = via.isEmpty ? nil : via
            let doing = r["doing"] as? [String: Any], live = r["live"] as? [String: Any]
            let tool = doing.map { jsonStr($0, "tool") } ?? "", what = doing.map { jsonStr($0, "what") } ?? ""
            let outputStr = live.map { jsonStr($0, "output") } ?? ""
            detailLiveTool = tool.isEmpty ? nil : tool; detailLiveWhat = what.isEmpty ? nil : what
            detailLiveLines = !outputStr.isEmpty ? outputStr.components(separatedBy: "\n").filter { !$0.isEmpty } : ((live?["lines"] as? [String]) ?? [])
        } else if kind == "thread",
                  let row = (r["thread"] as? [String: Any]) ?? (r["workspace"] as? [String: Any]),
                  let updated = ThreadInfo(json: row) {
            upsertThread(updated)
        } else if kind == "worker", let row = r["worker"] as? [String: Any], let updated = WorkerInfo(json: row) {
            upsertWorker(updated)
        }
        let evs = (r["events"] as? [[String: Any]]) ?? []
        let serverReset = (r["reset"] as? Bool) ?? false
        applyDetailEvents(evs, reset: forceReset || serverReset || (kind == "session" && detailRawEvents.isEmpty))
        if kind == "thread" && detailLastEventId > 0 { scheduleMarkThreadSeen(id: id, last: detailLastEventId) }
    }

    func sendDetailMessage(kind: String, id: String, text: String, images: [Data] = [], files: [(name: String, data: Data)] = []) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !images.isEmpty || !files.isEmpty else { return }
        guard online else { showToast("Offline: couldn't send"); return }
        let pending = PendingMessage(id: UUID().uuidString, text: trimmed, imageData: images, fileNames: files.map(\.name), filesData: files, reply: nil)
        if detailKind == kind && detailId == id { detailPending.append(pending) }
        syncLiveActivity()
        postPending(pending, detailTarget: (kind, id))
    }

    func retryDetailPending(kind: String, id: String, _ pending: PendingMessage) {
        if let idx = detailPending.firstIndex(where: { $0.id == pending.id }) { detailPending[idx].failed = false }
        syncLiveActivity()
        postPending(pending, detailTarget: (kind, id))
    }

    func stopDetail(kind: String, id: String) {
        postAction(detailApiPath(kind, id, "/stop"), failMessage: "Couldn't stop right now")
    }

    func setSessionArchived(pid: Int64, archived: Bool) {
        setArchived(
            path: "api/sessions/\(pid)/archive", archived: archived,
            onUpdate: { [weak self] in
                guard let self, let idx = self.sessions.firstIndex(where: { $0.pid == pid }) else { return }
                self.sessions[idx] = self.sessions[idx].withArchived(archived)
                self.syncLiveActivity()
            },
            undo: { [weak self] in self?.setSessionArchived(pid: pid, archived: !archived) }
        )
    }

    func loadWorkerMetrics(id: String) async {
        if let r = try? await api.get("api/workers/\(Api.escape(id))/metrics"), detailId == id {
            detailMetrics = (r["metrics"] as? [String: Any]) ?? r
        }
    }

    func workerTune(id: String, model: String? = nil, effort: String? = nil, mode: String? = nil, quiet: Bool? = nil) async -> String? {
        var body: [String: Any] = [:]
        if let model, !model.isEmpty { body["model"] = model }
        if let effort, !effort.isEmpty { body["effort"] = effort }
        if let mode, !mode.isEmpty { body["mode"] = mode }
        if let quiet { body["quiet"] = quiet }
        guard !body.isEmpty else { return nil }
        return await postError(WorkerActions.tunePath(id), body, fallback: "Couldn't update settings.") { [weak self] res in
            guard let self, let updated = WorkerInfo(json: res) else { return }
            self.upsertWorker(updated)
            if var list = self.allWorkers, let idx = list.firstIndex(where: { $0.id == updated.id }) {
                list[idx] = updated.preservingContext(from: list[idx]); self.allWorkers = list
            }
        }
    }

    func workerRetry(id: String) {
        postAction(WorkerActions.retryPath(id), WorkerActions.retryBody(), failMessage: "Couldn't retry") { [weak self] _ in
            self?.showToast("Retrying\u{2026}")
        }
    }

    func workerPeekOutput(id: String) async -> String {
        guard let r = try? await api.get("api/workers/\(Api.escape(id))") else { return "" }
        return AgentPeek.latestOutput(from: (r["events"] as? [[String: Any]]) ?? [])
    }

    func harnessAccounts(for harness: String) async -> [HarnessAccount] {
        let clean = canonicalHarnessId(harness)
        guard !clean.isEmpty else { return [] }
        if let hit = harnessAccountCache[clean] { return hit }
        guard let list = try? await api.harnessAccounts(id: clean) else { return [] }
        harnessAccountCache[clean] = list
        return list
    }

    func setWorkerArchived(id: String, archived: Bool) {
        setArchived(
            path: "api/workers/\(Api.escape(id))/archive", archived: archived,
            onUpdate: { [weak self] in await self?.refreshWorkers() },
            undo: { [weak self] in self?.setWorkerArchived(id: id, archived: !archived) }
        )
    }

    func refreshWorkers() async {
        guard let r = try? await api.get("api/workers") else { return }
        let list = (r["workers"] as? [[String: Any]]) ?? (r["list"] as? [[String: Any]]) ?? []
        let existingById = Dictionary(uniqueKeysWithValues: workers.map { ($0.id, $0) })
        let nextAll = list.compactMap(WorkerInfo.init).map { w in existingById[w.id].map { w.preservingContext(from: $0) } ?? w }
        if allWorkers != nextAll { allWorkers = nextAll }
        let nextById = Dictionary(uniqueKeysWithValues: nextAll.map { ($0.id, $0) })
        var updatedLive = workers.compactMap { cur -> WorkerInfo? in
            guard let fresh = nextById[cur.id] else { return cur }
            return fresh.archived ? nil : fresh
        }
        let liveIds = Set(updatedLive.map(\.id))
        updatedLive.append(contentsOf: nextAll.filter { !$0.archived && !liveIds.contains($0.id) && $0.isActive })
        if workers != updatedLive { workers = updatedLive; syncLiveActivity() }
    }

    func refreshThreads() async {
        guard let r = try? await api.get("api/threads") else { return }
        let all = ThreadInfo.list(from: r)
        let cwd = jsonStr(r, "cwd"); if !cwd.isEmpty { lastThreadCwd = cwd }
        if allThreads != all { allThreads = all }
        let open = all.filter { !$0.archived }
        if threadsArchived != all.count - open.count { threadsArchived = all.count - open.count }
        if threads != open { threads = open; syncLiveActivity() }
    }

    @discardableResult
    func createThread(text: String, quoteId: Int64 = 0, quoteText: String = "") async -> ThreadInfo? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        var body: [String: Any] = ["text": trimmed, "cid": UUID().uuidString]
        if quoteId > 0 { body["quote"] = quoteId }
        guard let r = try? await api.post("api/threads", body), let created = ThreadInfo.row(from: r) else {
            showToast("Couldn't start project"); return nil
        }
        upsertThread(created); return created
    }

    func threadSummary(id: String) async -> Result<String, Error> {
        do {
            let r = try await api.post("api/threads/\(Api.escape(id))/summary")
            let text = jsonStr(r, "text")
            return .success(text.isEmpty ? jsonStr(r, "summary") : text)
        } catch { return .failure(error) }
    }

    func threadPost(id: String, text: String) async -> String? {
        await postError("api/threads/\(Api.escape(id))/post", ["text": text], fallback: "Couldn't send to \(brand).") { [weak self] _ in
            if let self { self.showToast("Sent to \(self.brand)") }
        }
    }

    func threadTune(id: String, model: String) async -> String? {
        await postError("api/threads/\(Api.escape(id))/tune", ["model": model], fallback: "Couldn't change model.") { [weak self] res in
            guard let self else { return }
            if let updated = ThreadInfo(json: res) { self.upsertThread(updated) } else { await self.refreshDetail(reset: false) }
        }
    }

    func threadShikigami(
        id: String, name: String, cwd: String, picker: HarnessPickerState, task: String,
        parentId: String = "", project: String = "", role: String = ""
    ) async -> String? {
        let body = picker.spawnBody(
            name: name, cwd: cwd, task: task,
            parentId: parentId, threadId: id, project: project, role: role
        )
        return await postError("api/threads/\(Api.escape(id))/shikigami", body, fallback: "Couldn't make this an agent.") { [weak self] _ in
            await self?.refreshDetail(reset: false)
            self?.showToast("Summoned \(name.isEmpty ? "agent" : name)")
        }
    }

    func setThreadArchived(id: String, archived: Bool) {
        setArchived(
            path: "api/threads/\(Api.escape(id))/archive", archived: archived,
            onUpdate: { [weak self] in await self?.refreshThreads() },
            undo: { [weak self] in self?.setThreadArchived(id: id, archived: !archived) }
        )
    }

    private func scheduleMarkThreadSeen(id: String, last: Int64) {
        guard last > 0 else { return }
        seenTask?.cancel()
        seenTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 800_000_000)
            guard let self, !Task.isCancelled else { return }
            _ = try? await self.api.post("api/threads/\(Api.escape(id))/seen", ["last": last])
        }
    }

    private func upsertThread(_ row: ThreadInfo) {
        if let i = threads.firstIndex(where: { $0.id == row.id }) { threads[i] = row } else if !row.archived { threads.insert(row, at: 0) }
        syncLiveActivity()
    }

    private func upsertWorker(_ row: WorkerInfo) {
        if let i = workers.firstIndex(where: { $0.id == row.id }) { workers[i] = row.preservingContext(from: workers[i]) } else if !row.archived { workers.insert(row, at: 0) }
        syncLiveActivity()
    }

    private func upsertSession(_ row: SessionInfo) {
        if let i = sessions.firstIndex(where: { $0.pid == row.pid }) { sessions[i] = row } else { sessions.insert(row, at: 0) }
        syncLiveActivity()
    }

    private func handleWorkerEvent(_ ev: [String: Any]) {
        guard let openId = detailId, detailKind != "session", jsonStr(ev, "worker") == openId, let inner = ev["ev"] as? [String: Any] else { return }
        if detailOpening { detailEventBuffer.append(ev); return }
        let prev = detailLastEventId, hasId = inner["id"] != nil, eid = hasId ? jsonInt64(inner, "id") : 0
        let gapped = hasId && prev > 0 && eid > prev + 1 && detailGapAt != eid
        applyDetailEvents([inner], reset: false)
        if detailKind == "thread" && detailLastEventId > 0 { scheduleMarkThreadSeen(id: openId, last: detailLastEventId) }
        if gapped { detailGapAt = eid; Task { await refreshDetail(after: prev, reset: false) } }
    }

    private func applyDetailEvents(_ evs: [[String: Any]], reset: Bool) {
        if reset {
            detailRawEvents = evs; detailIndexById = [:]; detailLastEventId = 0; detailGapAt = 0; detailLog = ChatLog(lane: "c")
            for (idx, e) in evs.enumerated() {
                let eid = jsonInt64(e, "id")
                if eid > 0 { detailIndexById[eid] = idx; detailLastEventId = max(detailLastEventId, eid) }
                clearMatchingDetailPending(for: e)
                detailLog.add(e)
            }
            if detailItems != detailLog.items { detailItems = detailLog.items }
            detailLoadGeneration += 1
            return
        }
        guard !evs.isEmpty else { return }
        var fresh: [[String: Any]] = [], replaced = false, outOfOrder = false
        for e in evs {
            clearMatchingDetailPending(for: e)
            let eid = jsonInt64(e, "id")
            if eid > 0, let pos = detailIndexById[eid] {
                let prev = detailRawEvents[pos]
                if jsonStr(e, "text") != jsonStr(prev, "text") || jsonStr(e, "summary") != jsonStr(prev, "summary") || jsonStr(e, "command") != jsonStr(prev, "command") {
                    detailRawEvents[pos] = e; replaced = true
                }
            } else {
                if eid > 0 {
                    if eid < detailLastEventId { outOfOrder = true }
                    detailLastEventId = max(detailLastEventId, eid)
                    detailIndexById[eid] = detailRawEvents.count
                }
                detailRawEvents.append(e); fresh.append(e)
            }
        }
        guard !fresh.isEmpty || replaced else { return }
        if outOfOrder {
            detailRawEvents.sort { jsonInt64($0, "id") < jsonInt64($1, "id") }
            detailIndexById = [:]
            for (idx, e) in detailRawEvents.enumerated() { let eid = jsonInt64(e, "id"); if eid > 0 { detailIndexById[eid] = idx } }
        }
        if outOfOrder || replaced {
            detailLog = ChatLog(lane: "c")
            for e in detailRawEvents { detailLog.add(e) }
        } else {
            for e in fresh { detailLog.add(e) }
        }
        if detailItems != detailLog.items { detailItems = detailLog.items }
    }

    private func clearMatchingDetailPending(for ev: [String: Any]) {
        guard jsonStr(ev, "type") == "user", jsonStr(ev, "from_worker").isEmpty, !detailPending.isEmpty else { return }
        let cid = jsonStr(ev, "cid")
        if !cid.isEmpty, let idx = detailPending.firstIndex(where: { $0.id == cid }) { detailPending.remove(at: idx); return }
        let txt = jsonStr(ev, "text")
        if !txt.isEmpty {
            if let idx = detailPending.firstIndex(where: { $0.text == txt }) { detailPending.remove(at: idx) }
        } else if !((ev["files"] as? [[String: Any]]) ?? []).isEmpty || !((ev["images"] as? [String]) ?? []).isEmpty {
            if let idx = detailPending.firstIndex(where: { !$0.imageData.isEmpty || !$0.fileNames.isEmpty }) { detailPending.remove(at: idx) }
        }
    }

    private var currentPresenceView: String {
        if !navPath.isEmpty { return "page" }
        switch destination {
        case .chat: return "chat"; case .trajectory: return "trajectory"; case .tasks: return "tasks"
        case .search: return "search"; case .projects: return "projects"; case .agents: return "agents"
        case .usage: return "usage"; case .settings: return "settings"
        }
    }

    private func sendPresence(focused: Bool, immediate: Bool = false) {
        guard phase == .open, isAuthenticated else { return }
        let view = currentPresenceView, key = "\(view):\(focused)"
        if !immediate && key == lastPresenceKey { return }
        presenceTask?.cancel()
        let currentApi = api
        if immediate {
            lastPresenceKey = key
            if !focused {
                endPresenceBgTask()
                presenceBgTask = UIApplication.shared.beginBackgroundTask(withName: "presence") { [weak self] in
                    Task { @MainActor in self?.endPresenceBgTask() }
                }
            }
            Task { [weak self] in
                _ = try? await currentApi.post("api/presence", ["view": focused ? view : "away"])
                if !focused { self?.endPresenceBgTask() }
            }
            return
        }
        presenceTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 150_000_000)
            guard let self, !Task.isCancelled else { return }
            let v = self.currentPresenceView, k = "\(v):\(focused)"
            guard k != self.lastPresenceKey else { return }
            self.lastPresenceKey = k
            _ = try? await currentApi.post("api/presence", ["view": focused ? v : "away"])
        }
    }

    private func endPresenceBgTask() {
        if presenceBgTask != .invalid { UIApplication.shared.endBackgroundTask(presenceBgTask); presenceBgTask = .invalid }
    }

    // MARK: - Chat Actions

    private nonisolated static func isGIF(_ data: Data) -> Bool { data.count >= 4 && data.prefix(4) == Data("GIF8".utf8) }

    /// Scales an image down to max 1568 px and encodes JPEG 0.85 bytes; GIFs pass through unchanged.
    private nonisolated static func encodePhotoJPEG(_ data: Data) -> Data? {
        if isGIF(data) { return data }
        guard let image = UIImage(data: data) else { return nil }
        let scale = min(1.0, 1568.0 / max(image.size.width, image.size.height, 1))
        let sz = CGSize(width: (image.size.width * scale).rounded(), height: (image.size.height * scale).rounded())
        let target: UIImage = scale < 1.0 ? UIGraphicsImageRenderer(size: sz).image { _ in image.draw(in: CGRect(origin: .zero, size: sz)) } : image
        return target.jpegData(compressionQuality: 0.85)
    }

    private nonisolated static func encodePhotoPayload(_ data: Data) -> [String: String]? {
        if isGIF(data) { return ["data": data.base64EncodedString(), "media_type": "image/gif"] }
        guard let jpeg = encodePhotoJPEG(data) else { return nil }
        return ["data": jpeg.base64EncodedString(), "media_type": "image/jpeg"]
    }

    func sendChatComposer() {
        let trimmed = chatDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let images = chatAttachedImages, files = chatAttachedFiles
        guard !trimmed.isEmpty || !images.isEmpty || !files.isEmpty else { return }
        guard online else { showToast("Can't reach the server yet"); return }
        if destination == .trajectory { navigate(to: .chat) }
        chatDraft = ""; flushDraftSave(); chatAttachedImages = []; chatAttachedFiles = []
        sendMessage(text: trimmed, images: images, files: files)
    }

    func sendMessage(text: String, images: [Data] = [], files: [(name: String, data: Data)] = []) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !images.isEmpty || !files.isEmpty else { return }
        let reply = replyTo; replyTo = nil
        let pending = PendingMessage(id: UUID().uuidString, text: trimmed, imageData: images, fileNames: files.map(\.name), filesData: files, reply: reply)
        pendingMessages.append(pending); syncLiveActivity()
        postPending(pending, detailTarget: nil)
    }

    func retryPending(_ pending: PendingMessage) {
        if let idx = pendingMessages.firstIndex(where: { $0.id == pending.id }) { pendingMessages[idx].failed = false }
        syncLiveActivity()
        postPending(pending, detailTarget: nil)
    }

    func dismissPending(_ id: String) { pendingMessages.removeAll { $0.id == id }; syncLiveActivity() }

    /// Unified upload + send pipeline for both main chat (`detailTarget == nil`) and thread/worker/session detail feeds.
    private func postPending(_ pending: PendingMessage, detailTarget: (kind: String, id: String)?) {
        Task {
            do {
                var uploadedIds: [String] = []
                for f in pending.filesData {
                    let fid = jsonStr(try await api.upload(name: f.name, data: f.data), "id")
                    if !fid.isEmpty { uploadedIds.append(fid) }
                }
                let rawImages = pending.imageData
                var body: [String: Any] = ["text": pending.text, "cid": pending.id]
                if let target = detailTarget {
                    let prepared: [(Data, String)] = await Task.detached(priority: .userInitiated) {
                        rawImages.map { (Model.encodePhotoJPEG($0) ?? $0, Model.isGIF($0) ? "gif" : "jpg") }
                    }.value
                    for (idx, img) in prepared.enumerated() {
                        let fid = jsonStr(try await api.upload(name: "photo-\(idx + 1).\(img.1)", data: img.0), "id")
                        if !fid.isEmpty { uploadedIds.append(fid) }
                    }
                    if !uploadedIds.isEmpty { body["files"] = uploadedIds }
                    _ = try await api.post(detailApiPath(target.kind, target.id, "/send"), body)
                    startSendGrace()
                    if detailKind == target.kind && detailId == target.id { await refreshDetail(reset: false) }
                } else {
                    let encoded: [[String: String]] = await Task.detached(priority: .userInitiated) {
                        rawImages.compactMap { Model.encodePhotoPayload($0) }
                    }.value
                    let sendBody = SendPayload.body(
                        text: pending.text, images: encoded, files: uploadedIds,
                        cid: pending.id, reply: pending.reply?.id
                    )
                    _ = try await api.post(SendPayload.path, sendBody)
                    startSendGrace()
                }
            } catch {
                if detailTarget != nil {
                    if let i = detailPending.firstIndex(where: { $0.id == pending.id }) { detailPending[i].failed = true }
                } else {
                    if let i = pendingMessages.firstIndex(where: { $0.id == pending.id }) { pendingMessages[i].failed = true }
                }
                clearSendGrace(); syncLiveActivity()
            }
        }
    }

    func interrupt() { postAction("api/interrupt") }

    func decideApproval(aid: String, approve: Bool, option: String? = nil, note: String? = nil) {
        guard !decidingAids.contains(aid) else { return }
        decidingAids.insert(aid)
        var body: [String: Any] = ["decision": approve ? "approve" : "deny"]
        if let option { body["option"] = option }
        if let note, !note.isEmpty { body["note"] = note }
        Task {
            defer { decidingAids.remove(aid) }
            do { _ = try await api.post("api/approvals/\(Api.escape(aid))", body) }
            catch ApiError.status(409, _) {}
            catch { showToast("Couldn't send your answer") }
        }
    }

    func submitSecret(aid: String, value: String) async -> String? {
        guard !decidingAids.contains(aid) else { return nil }
        decidingAids.insert(aid); defer { decidingAids.remove(aid) }
        do { _ = try await api.post("api/approvals/\(Api.escape(aid))/secret", ["value": value]); return nil }
        catch ApiError.status(409, _) { return nil }
        catch ApiError.status(_, let said) { return said.isEmpty ? "Couldn't send the secret." : said }
        catch { return "Couldn't send the secret." }
    }

    // MARK: - Secondary Screens

    func refreshTasks() async {
        guard let r = try? await api.get("api/tasks") else { return }
        let next = TaskBoard(json: r)
        if taskBoard != next { taskBoard = next; syncLiveActivity() }
    }

    func refreshTaskArchive() async {
        if let r = try? await api.get("api/tasks/archive"), let list = r["tasks"] as? [[String: Any]] {
            taskArchive = list.compactMap { TaskItem(json: $0) }
        }
    }

    func toggleTask(_ task: TaskItem) {
        let nextDone = !task.isDone, cleanId = task.id.hasPrefix("#") ? String(task.id.dropFirst()) : task.id
        postAction("api/tasks/\(Api.escape(cleanId))/tick", ["done": nextDone], failMessage: "Couldn't update task") { [weak self] _ in
            await self?.refreshTasks()
            self?.showToast(nextDone ? "Done: \(task.title)" : "Reopened: \(task.title)", actionLabel: "Undo") { [weak self] in
                self?.postAction("api/tasks/\(Api.escape(cleanId))/tick", ["done": !nextDone]) { _ in await self?.refreshTasks() }
            }
        }
    }

    func refreshUsage() async {
        async let u = try? api.get("api/usage")
        async let td = try? api.get("api/usage/today")
        async let c = try? api.get("api/cost")
        if let res = await u { updateUsage(res) }
        if let res = await td { let next = UsageTodaySnapshot(json: res); if usageTodaySnapshot != next { usageTodaySnapshot = next } }
        if let res = await c { let next = CostSnapshot(json: res); if costSnapshot != next { costSnapshot = next } }
    }

    func refreshPanels(force: Bool = true) async {
        if !force && Date().timeIntervalSince(watchesFetchedAt) < 30 { return }
        if let r = try? await api.get("api/panels") {
            applyPanels(r["panels"])
            return
        }
        await refreshLegacyWatches()
    }

    private func refreshLegacyWatches() async {
        if let r = try? await api.get("api/watches"), let list = r["watches"] as? [[String: Any]] {
            watchesFetchedAt = Date()
            let next = list.compactMap(WatchRule.init)
            if watches != next { watches = next }
        }
    }

    func refreshWatches(force: Bool = true) async {
        await refreshPanels(force: force)
    }

    func removeWatch(_ id: String) {
        Task { [weak self] in
            guard let self else { return }
            do {
                _ = try await self.api.panelAction(panel: "watches", action: "remove", id: id)
            } catch {
                do {
                    _ = try await self.api.post("api/watches/\(Api.escape(id))/remove")
                } catch {
                    self.showToast("Couldn't remove watch")
                    return
                }
            }
            await self.refreshPanels()
            self.showToast("Watch removed")
        }
    }

    func performPanelAction(panel: String, id: String, action: PanelAction) async -> String? {
        do {
            _ = try await api.panelAction(panel: panel, action: action.id, id: id)
            await refreshPanels()
            return nil
        } catch ApiError.status(_, let msg) where !msg.isEmpty {
            return msg
        } catch {
            return "Couldn't run \(action.label.lowercased())"
        }
    }

    func refreshGallery() async {
        if let r = try? await api.get("api/gallery"), let list = r["items"] as? [[String: Any]] { gallery = list.compactMap(GalleryItem.init) }
        else if gallery == nil { gallery = [] }
    }

    func refreshSecrets() async {
        if let r = try? await api.get("api/secrets"), let list = r["secrets"] as? [[String: Any]] { secrets = list.compactMap(SecretEntry.init) }
    }

    func deleteSecret(_ name: String) {
        postAction("api/secrets/\(Api.escape(name))/delete") { [weak self] _ in
            await self?.refreshSecrets(); self?.showToast("Deleted \(name)")
        }
    }

    func refreshAudit() async {
        if let r = try? await api.get("api/audit?limit=300"), let list = r["calls"] as? [[String: Any]] {
            auditEntries = list.enumerated().compactMap { AuditEntry(json: $1, index: $0) }
        }
    }

    func sendTestPush() {
        pushTestStatus = "Sending\u{2026}"
        Task {
            pushTestStatus = await postError(PushNote.testPath, [:], fallback: "Couldn't send test notification") ?? "Sent"
        }
    }

    func search(query: String, more: Bool = false, debounceMs: UInt64 = 0) {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        searchTask?.cancel()
        guard !q.isEmpty else { searchedQuery = ""; searchHits = []; searchMore = false; searching = false; return }
        searchSeq += 1; let seq = searchSeq
        searchTask = Task { [weak self] in
            if debounceMs > 0 { try? await Task.sleep(nanoseconds: debounceMs * 1_000_000); if Task.isCancelled { return } }
            guard let self, self.searchSeq == seq else { return }
            self.searching = true; defer { if self.searchSeq == seq { self.searching = false } }
            var path = "api/search?q=" + Api.escape(q)
            if more, let lastT = self.searchHits.last?.t, lastT > 0 { path += "&before=\(lastT)" }
            guard let r = try? await self.api.get(path), self.searchSeq == seq else { return }
            let parsed = ((r["hits"] as? [[String: Any]]) ?? (r["results"] as? [[String: Any]]) ?? []).compactMap(SearchHit.init)
            self.searchedQuery = q; self.searchMore = (r["more"] as? Bool) ?? false
            if more { self.searchHits.append(contentsOf: parsed) } else { self.searchHits = parsed }
        }
    }

    // MARK: - Live Activity, Deep Links & Background Refresh

    private var hasActiveWork: Bool {
        dispatcherBusy || waitingApprovals > 0
            || workers.contains { !$0.archived && $0.isActive }
            || sessions.contains { !$0.archived && ($0.uiState == "work" || $0.uiState == "ask") }
            || threads.contains { !$0.archived && $0.busy }
    }

    private var hasPendingOutgoing: Bool {
        sendGraceActive || pendingMessages.contains { !$0.failed } || detailPending.contains { !$0.failed }
    }

    private var shouldKeepAlive: Bool {
        phase == .open && isAuthenticated && (hasActiveWork || liveActivity.hasPendingCompletion || hasPendingOutgoing)
    }

    private func startSendGrace() {
        sendGraceTask?.cancel(); sendGraceActive = true
        sendGraceTask = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: .seconds(5)) } catch { return }
            guard let self, !Task.isCancelled else { return }
            self.sendGraceActive = false; self.sendGraceTask = nil; self.syncLiveActivity()
        }
    }

    private func clearSendGrace() { sendGraceTask?.cancel(); sendGraceTask = nil; sendGraceActive = false }

    private func makeLiveActivityInput() -> LiveActivityInput {
        LiveActivityInput(
            dispatcherBusy: dispatcherBusy, turnSteps: LiveActivityInput.extractChatStepCount(from: chatItems),
            workers: workers, sessions: sessions, threads: threads, tasks: tasks,
            pendingApprovals: PendingApprovalInfo.fromChatItems(chatItems), pendingApprovalCount: waitingApprovals,
            chatToolDetail: LiveActivityInput.extractChatDetail(from: chatItems),
            chatError: LiveActivityInput.extractChatError(from: chatItems), hasPendingOutgoing: hasPendingOutgoing
        )
    }

    private func syncLiveActivity() {
        guard !loadingHistory, !batchingLiveActivitySync, phase == .open else { return }
        if hasActiveWork && sendGraceActive { clearSendGrace() }
        liveActivity.sync(input: makeLiveActivityInput(), isForeground: currentScenePhase != .background) { [weak self] in
            self?.finishBackgroundWorkIfIdle()
        }
        reconcileBackgroundKeepAlive()
    }

    private func reconcileBackgroundKeepAlive() {
        guard backgroundLiveUpdates, shouldKeepAlive, !keepAliveTimedOut else {
            backgroundKeepAlive.stop()
            if currentScenePhase == .background { finishBackgroundWorkIfIdle() }
            return
        }
        if currentScenePhase == .background {
            backgroundKeepAlive.enterBackground { [weak self] in self?.handleKeepAliveTimeout() }
            if backgroundSyncTask == nil { startBackgroundSync() }
        } else {
            backgroundKeepAlive.start()
        }
    }

    private func startBackgroundSync() {
        stopBackgroundSync()
        backgroundSyncTask = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(12)) } catch { return }
                guard let self, !Task.isCancelled else { return }
                await self.performBackgroundSync()
            }
        }
    }

    private func stopBackgroundSync() { backgroundSyncTask?.cancel(); backgroundSyncTask = nil }

    private func performBackgroundSync() async {
        guard currentScenePhase == .background, phase == .open, isAuthenticated,
              backgroundKeepAlive.isActive || liveActivityBgTask != .invalid else { stopBackgroundSync(); return }
        guard hasActiveWork || liveActivity.hasPendingCompletion || hasPendingOutgoing else { finishBackgroundWorkIfIdle(); return }
        if backgroundKeepAlive.isActive { backgroundKeepAlive.ensurePlaying() }
        if streamTask == nil || (online && streamClock.age >= Api.streamReadTimeout) { startStream() }
        let currentApi = api
        async let summaryResp = try? currentApi.get("api/history?limit=0")
        async let tasksResp = try? currentApi.get("api/tasks")
        let (summary, tasksJSON) = await (summaryResp, tasksResp)
        guard currentScenePhase == .background, phase == .open, isAuthenticated else { return }

        batchingLiveActivitySync = true
        var needsRestart = false
        if let r = summary {
            if let st = r["state"] as? [String: Any] { applyState(st) }
            if let ws = r["workers"] as? [[String: Any]] { let next = ws.compactMap(WorkerInfo.init); if workers != next { workers = next } }
            if let th = r["threads"] as? [String: Any] { applyThreads(th) }
            let serverLast = jsonInt64(r, "last")
            if !online { needsRestart = true; consecutiveBehindSyncs = 0 }
            else if serverLast > lastEventId {
                consecutiveBehindSyncs += 1
                if streamClock.age > 10 || consecutiveBehindSyncs >= 2 { needsRestart = true; consecutiveBehindSyncs = 0 }
            } else { consecutiveBehindSyncs = 0 }
        }
        if let tb = tasksJSON { let next = TaskBoard(json: tb); if taskBoard != next { taskBoard = next } }
        batchingLiveActivitySync = false
        if needsRestart { startStream() }
        syncLiveActivity()
        if !hasActiveWork && !liveActivity.hasPendingCompletion && !hasPendingOutgoing { finishBackgroundWorkIfIdle() }
    }

    private func beginLiveActivityBackgroundGrace() {
        endLiveActivityBgTask()
        liveActivityBgTask = UIApplication.shared.beginBackgroundTask(withName: "seimei.live-activity") { [weak self] in
            Task { @MainActor [weak self] in
                guard let self else { return }
                if self.backgroundKeepAlive.isActive { self.backgroundKeepAlive.ensurePlaying() }
                if !self.backgroundKeepAlive.isPlaying {
                    if self.liveActivity.hasPendingCompletion { self.liveActivity.flushPendingCompletionToSystem() }
                    await self.liveActivity.waitForPendingOperations()
                    self.stopBackgroundSync(); self.stopStream()
                    if self.hasActiveWork { self.liveActivity.scheduleBackgroundRefresh() }
                }
                self.endLiveActivityBgTask()
            }
        }
    }

    private func endLiveActivityBgTask() {
        if liveActivityBgTask != .invalid { UIApplication.shared.endBackgroundTask(liveActivityBgTask); liveActivityBgTask = .invalid }
    }

    private func handleKeepAliveTimeout() {
        guard currentScenePhase == .background else { return }
        keepAliveTimedOut = true; stopBackgroundSync()
        if liveActivity.hasPendingCompletion { liveActivity.flushPendingCompletionToSystem() }
        if hasActiveWork { liveActivity.scheduleBackgroundRefresh() }
        stopStream(); endLiveActivityBgTask()
    }

    private func finishBackgroundWorkIfIdle() {
        guard !hasActiveWork, !liveActivity.hasPendingCompletion, !hasPendingOutgoing else { return }
        backgroundKeepAlive.stop(); stopBackgroundSync()
        guard currentScenePhase == .background else { return }
        stopStream(); endLiveActivityBgTask()
    }

    func handleDeepLink(_ url: URL) {
        guard let route = DeepLinkRoute.parse(url) else { return }
        if phase == .open { applyDeepLink(route) } else { pendingDeepLink = route; if phase == .locked { unlock() } }
    }

    private func applyPendingDeepLink() { if let route = pendingDeepLink { applyDeepLink(route) } }

    private func applyDeepLink(_ route: DeepLinkRoute) {
        pendingDeepLink = nil
        switch route {
        case .chat(let threadId):
            if let tid = threadId?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
                navigate(to: .projects)
                openThread(tid)
            } else {
                showLane("c")
            }
        case .agents:
            navigate(to: .agents)
        case .tasks:
            tasksFilter = "now"
            navigate(to: .tasks)
        case .watches:
            tasksFilter = "watches"
            navigate(to: .tasks)
        }
    }

    func handleBackgroundRefresh(_ task: BGAppRefreshTask) {
        let runner = BackgroundRefreshRunner(task: task)
        task.expirationHandler = { Task { @MainActor in runner.finish(success: false) } }
        guard isAuthenticated, !server.isEmpty else { runner.finish(success: false); return }
        let currentApi = api
        let activeSessions = sessions.filter { !$0.archived && ($0.uiState == "work" || $0.uiState == "ask") }
        runner.attach(Task { @MainActor [weak self] in
            do {
                async let historyReq = currentApi.get("api/history?limit=100")
                async let tasksReq = try? currentApi.get("api/tasks")
                var response = try await historyReq
                if let tasksJSON = await tasksReq { response["tasks"] = tasksJSON }
                var refreshed: [SessionInfo] = []
                for s in activeSessions {
                    if let d = try? await currentApi.get("api/sessions/\(s.pid)"), let row = d["session"] as? [String: Any], let p = SessionInfo(json: row) {
                        refreshed.append(p)
                    } else { refreshed.append(s) }
                }
                guard let self, !Task.isCancelled else { runner.finish(success: false); return }
                self.liveActivity.sync(input: LiveActivityInput.fromHistoryJSON(response, fallbackSessions: refreshed), isForeground: false, allowDeferredDismissal: false)
                await self.liveActivity.waitForPendingOperations()
                if self.liveActivity.isWorking { self.liveActivity.scheduleBackgroundRefresh() }
                runner.finish(success: true)
            } catch { runner.finish(success: false) }
        })
    }

    // MARK: - Push & Notification Actions

    private func registerPush() {
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
        UIApplication.shared.registerForRemoteNotifications()
    }

    func pushToken(_ deviceToken: Data) { pendingPushToken = deviceToken; flushPendingPushToken() }

    private func flushPendingPushToken() {
        guard !pushPaused, phase == .open, token != nil, let deviceToken = pendingPushToken else { return }
        #if DEBUG
        let sandbox = true
        #else
        let sandbox = false
        #endif
        let body = PushNote.registration(deviceToken: deviceToken, sandbox: sandbox), currentApi = api
        let epoch = pushEpoch, previous = pushTask
        pushTask = Task { [weak self] in
            await previous?.value
            guard let self, self.pushEpoch == epoch, !self.pushPaused, self.phase == .open, self.token != nil else { return }
            if let res = try? await currentApi.post(PushNote.registrationPath, body) { self.pushSending = res["sending"] as? Bool }
        }
    }

    func act(on note: PushNote, action: String, text: String?) {
        switch action {
        case "allow":
            if let post = note.decision(true) { answer(Answer(post: post, failed: "Couldn't send your answer. Answer the card in the chat.")) }
        case "always", "approval_always":
            if let post = note.decision(true, always: true) { answer(Answer(post: post, failed: "Couldn't send your answer. Answer the card in the chat.")) }
        case "deny":
            if let post = note.decision(false) { answer(Answer(post: post, failed: "Couldn't send your answer. Answer the card in the chat.")) }
        case "reply":
            let said = (text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if !said.isEmpty { answer(Answer(post: note.replyRequest(text: said), failed: "Couldn't send your reply.")) }
        default:
            if let thread = note.thread { openThread(thread) } else { navigate(to: .chat) }
        }
    }

    private func answer(_ item: Answer) {
        pendingAnswers.append(item)
        if phase == .open { sendPendingAnswers() } else { unlock() }
    }

    private func sendPendingAnswers() {
        guard phase == .open, !pendingAnswers.isEmpty else { return }
        let items = pendingAnswers; pendingAnswers = []
        Task {
            for item in items {
                do { _ = try await api.post(item.post.path, item.post.body) }
                catch ApiError.unauthorized { pendingAnswers.append(item); lock(); return }
                catch ApiError.status(409, _) {}
                catch { showToast(item.failed) }
            }
        }
    }
}
