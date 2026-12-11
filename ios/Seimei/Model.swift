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

/// What a notification's action sends once the app is unlocked.
struct Answer {
    let post: Post
    /// What the user is told when it does not land.
    let failed: String
}

/// Top-level native destinations in the app's navigation drawer, matching Android's tabs.
enum Destination: Hashable {
    case chat
    case search
    case threads
    case agents
    case watches
    case files
    case usage
    case settings
}

/// Pushed detail route inside the main navigation stack.
enum DetailRoute: Hashable {
    case thread(String)
    case draftThread(quoteId: Int64, quoteText: String)
    case worker(String)
    case session(Int64)
}

/// A pending outgoing message before the server echoes it back on the stream.
struct PendingMessage: Identifiable, Equatable {
    let id: String
    let text: String
    let imageData: [Data]
    let fileNames: [String]
    let filesData: [(name: String, data: Data)]
    let reply: ReplyTo?
    var failed = false

    static func == (lhs: PendingMessage, rhs: PendingMessage) -> Bool {
        lhs.id == rhs.id && lhs.text == rhs.text && lhs.failed == rhs.failed
            && lhs.imageData.count == rhs.imageData.count && lhs.fileNames == rhs.fileNames
            && lhs.reply == rhs.reply
    }
}

/// Live streaming reply from SSE `delta` events.
struct LiveStream: Equatable {
    var text: String
    var lane: String
    var re: Int64
}

/// A non-blocking bottom toast/snackbar with an optional action button (Undo / Retry).
struct ToastItem: Identifiable, Equatable {
    let id = UUID()
    let message: String
    let actionLabel: String?
    let action: (@MainActor () -> Void)?

    static func == (lhs: ToastItem, rhs: ToastItem) -> Bool {
        lhs.id == rhs.id
    }
}

/// Ensures each BGAppRefreshTask completes exactly once across expiration and async fetch.
@MainActor
private final class BackgroundRefreshRunner {
    private var task: BGAppRefreshTask?
    private var fetchTask: Task<Void, Never>?

    init(task: BGAppRefreshTask) {
        self.task = task
    }

    func attach(_ fetch: Task<Void, Never>) {
        fetchTask = fetch
    }

    func finish(success: Bool) {
        guard let activeTask = task else { return }
        task = nil
        fetchTask?.cancel()
        fetchTask = nil
        activeTask.setTaskCompleted(success: success)
    }
}

/// Thread-safe timestamp updated by SSE pings and events without waking the main actor.
private final class StreamClock: @unchecked Sendable {
    private let lock = NSLock()
    private var lastActivity: Date = .distantPast

    func touch() {
        lock.lock()
        lastActivity = Date()
        lock.unlock()
    }

    var age: TimeInterval {
        lock.lock()
        let last = lastActivity
        lock.unlock()
        return Date().timeIntervalSince(last)
    }
}

/// The app's state: pairing in UserDefaults, session token in memory, live SSE stream and native screen models.
@MainActor
@Observable
final class Model {
    static let shared = Model()

    enum Phase: Equatable {
        case unpaired, locked, open
    }

    // Auth & lifecycle
    private(set) var phase: Phase
    private(set) var server: String
    private(set) var pairServer: String?
    private(set) var name: String
    private(set) var faceID: Bool
    private(set) var token: String?
    private(set) var cookie: String?
    private(set) var busy = false
    var error: String?
    var toast: ToastItem?
    private var toastTask: Task<Void, Never>?

    // Navigation & appearance
    var destination: Destination = .chat {
        didSet {
            if destination == .chat && navPath.isEmpty { unreadChat = 0 }
            sendPresence(focused: true)
        }
    }
    /// Active lane inside Chat: "c" (Chat), "t" (Trajectory), "k" (Tasks).
    var chatLane: String = "c" {
        didSet {
            if chatLane == "c" && destination == .chat && navPath.isEmpty { unreadChat = 0 }
        }
    }
    var navPath: [DetailRoute] = [] {
        didSet {
            if destination == .chat && navPath.isEmpty { unreadChat = 0 }
            sendPresence(focused: true)
        }
    }
    var showArchivedThreads = false
    var composerHeight: CGFloat = 68
    /// Server-configured brand name from `/api/hello` and `/api/history` (default "seimei").
    private(set) var brand: String
    /// Configured harnesses and their selectable models/efforts from `/api/hello` and `/api/history`.
    private(set) var harnesses: ParsedHarnesses = .empty
    /// Optional server `[theme]` defaults and custom palette from `/api/hello` and `/api/history`.
    private(set) var serverTheme: ServerThemeConfig?
    var customTheme: SeimeiTheme? {
        serverTheme?.custom.map(SeimeiTheme.fromServerCustom)
    }
    var openArtifact: ArtifactRef?
    var themeId: String {
        didSet {
            guard !applyingServerTheme else { return }
            UserDefaults.standard.set(themeId, forKey: "themeId")
        }
    }
    var themeMode: ThemeMode {
        didSet {
            guard !applyingServerTheme else { return }
            UserDefaults.standard.set(themeMode.rawValue, forKey: "themeMode")
        }
    }
    var catppuccinAccent: String {
        didSet {
            guard !applyingServerTheme else { return }
            UserDefaults.standard.set(catppuccinAccent, forKey: "catppuccinAccent")
        }
    }
    @ObservationIgnored private var applyingServerTheme = false
    var backgroundLiveUpdates: Bool {
        didSet {
            UserDefaults.standard.set(backgroundLiveUpdates, forKey: "backgroundLiveUpdates")
            if backgroundLiveUpdates {
                keepAliveTimedOut = false
                reconcileBackgroundKeepAlive()
            } else {
                backgroundKeepAlive.stop()
                stopBackgroundSync()
            }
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
        if !info.harnesses.map.isEmpty || !info.harnesses.defaultHarness.isEmpty {
            harnesses = info.harnesses
        }
        if let st = info.theme {
            applyServerTheme(st)
        }
    }

    private func applyServerTheme(_ config: ServerThemeConfig) {
        serverTheme = config
        let defaults = UserDefaults.standard
        applyingServerTheme = true
        defer { applyingServerTheme = false }
        if defaults.string(forKey: "themeId") == nil, let preset = config.preset {
            if preset == "custom", config.custom != nil {
                themeId = "custom"
            } else if SeimeiTheme.all.contains(where: { $0.id == preset }) {
                themeId = preset
            }
        }
        if defaults.string(forKey: "themeMode") == nil,
           let modeStr = config.mode,
           let parsedMode = ThemeMode(rawValue: modeStr) {
            themeMode = parsedMode
        }
        if defaults.string(forKey: "catppuccinAccent") == nil,
           let acc = config.accent,
           CatppuccinAccent.all.contains(where: { $0.id == acc }) {
            catppuccinAccent = acc
        }
    }

    func resolvedTokens(for systemScheme: ColorScheme) -> Tokens {
        let effective: ColorScheme = themeMode.preferredColorScheme ?? systemScheme
        return theme.tokens(for: effective, accent: catppuccinAccent)
    }

    // Live connection & dispatcher state
    private(set) var online = false
    private(set) var awaySince: Date?
    private(set) var dispatcherConnected = false
    private(set) var dispatcherBusy = false
    private(set) var harness = ""
    private(set) var liveStream: LiveStream?
    private(set) var unreadChat = 0

    var liveTextCount: Int {
        liveStream?.text.count ?? 0
    }

    func quoteText(for id: Int64) -> String? {
        chatLog.said[id]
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
    var chatDraft: String {
        didSet { scheduleDraftSave() }
    }
    var chatAttachedImages: [Data] = []
    var chatAttachedFiles: [(name: String, data: Data)] = []

    // Live detail feed for an open side thread, shikigami worker, or user session
    private(set) var detailKind: String?
    private(set) var detailId: String?
    private(set) var detailItems: [ChatItem] = []
    private(set) var detailLoadGeneration = 0
    private(set) var detailPending: [PendingMessage] = []
    private(set) var detailLoading = false
    private(set) var detailReach: String?
    private(set) var detailVia: String?
    private(set) var detailLiveTool: String?
    private(set) var detailLiveWhat: String?
    private(set) var detailLiveLines: [String] = []
    private(set) var detailMetrics: [String: Any]?

    // Secondary screens
    private(set) var workers: [WorkerInfo] = []
    private(set) var allWorkers: [WorkerInfo]?
    private(set) var sessions: [SessionInfo] = []
    private(set) var threads: [ThreadInfo] = []
    private(set) var allThreads: [ThreadInfo]?
    private(set) var threadsArchived = 0
    private(set) var lastThreadCwd = ""
    private(set) var taskBoard: TaskBoard?
    private(set) var taskArchive: [TaskItem] = []
    var tasks: [TaskItem] { taskBoard?.tasks ?? [] }
    private(set) var watches: [WatchRule] = []
    private(set) var gallery: [GalleryItem]?
    private(set) var secrets: [SecretEntry] = []
    private(set) var auditEntries: [AuditEntry] = []
    private(set) var usageJSON: [String: Any] = [:]
    private(set) var usageTodayJSON: [String: Any] = [:]
    private(set) var costJSON: [String: Any] = [:]
    var usageSnapshot: UsageSnapshot { UsageSnapshot(json: usageJSON) }
    var usageTodaySnapshot: UsageTodaySnapshot { UsageTodaySnapshot(json: usageTodayJSON) }
    var costSnapshot: CostSnapshot { CostSnapshot(json: costJSON) }
    private(set) var searchHits: [SearchHit] = []
    private(set) var searchMore = false
    private(set) var searchedQuery = ""
    private(set) var searching = false
    private(set) var pushSending: Bool?
    private(set) var pushTestStatus: String?

    // Internal stream, cache & log state (non-UI, excluded from @Observable tracking).
    @ObservationIgnored private var device: String?
    @ObservationIgnored private var pendingPushToken: Data?
    @ObservationIgnored private var pendingAnswers: [Answer] = []
    @ObservationIgnored private var away: Date? = .distantPast
    @ObservationIgnored private let http: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        return URLSession(configuration: config)
    }()
    @ObservationIgnored private let imageCache = NSCache<NSString, UIImage>()
    @ObservationIgnored private let thumbCache = NSCache<NSString, UIImage>()
    @ObservationIgnored private let pathMonitor = NWPathMonitor()
    @ObservationIgnored private var networkAvailable = true
    @ObservationIgnored private var networkInterfaceMask: UInt8 = 0
    @ObservationIgnored private var networkWaiters: [CheckedContinuation<Void, Never>] = []
    @ObservationIgnored private var streamTask: Task<Void, Never>?
    @ObservationIgnored private let streamClock = StreamClock()
    @ObservationIgnored private var consecutiveBehindSyncs = 0
    @ObservationIgnored private var backgroundSyncTask: Task<Void, Never>?
    @ObservationIgnored private var sendGraceTask: Task<Void, Never>?
    @ObservationIgnored private var sendGraceActive = false
    @ObservationIgnored private var awayGraceTask: Task<Void, Never>?
    @ObservationIgnored private var seenTask: Task<Void, Never>?
    @ObservationIgnored private var searchTask: Task<Void, Never>?
    @ObservationIgnored private var sessionPollTask: Task<Void, Never>?
    @ObservationIgnored private var sessionRefreshTask: Task<Void, Never>?
    @ObservationIgnored private var deltaFlushTask: Task<Void, Never>?
    @ObservationIgnored private var draftSaveTask: Task<Void, Never>?
    @ObservationIgnored private var presenceTask: Task<Void, Never>?
    @ObservationIgnored private var presenceBgTask: UIBackgroundTaskIdentifier = .invalid
    @ObservationIgnored private var liveActivityBgTask: UIBackgroundTaskIdentifier = .invalid
    @ObservationIgnored private let liveActivity = LiveActivityManager()
    @ObservationIgnored private let backgroundKeepAlive = BackgroundKeepAlive()
    @ObservationIgnored private var keepAliveTimedOut = false
    @ObservationIgnored private var currentScenePhase: ScenePhase = .inactive
    @ObservationIgnored private var pendingDeepLink: LiveActivityRoute?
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

    private init() {
        let defaults = UserDefaults.standard
        let device = defaults.string(forKey: "device")
        self.device = device
        server = defaults.string(forKey: "server") ?? ""
        name = defaults.string(forKey: "name") ?? ""
        brand = defaults.string(forKey: "brand").flatMap { $0.isEmpty ? nil : $0 } ?? "seimei"
        faceID = defaults.object(forKey: "faceID") as? Bool ?? true
        themeId = defaults.string(forKey: "themeId") ?? "catppuccin"
        themeMode = ThemeMode(rawValue: defaults.string(forKey: "themeMode") ?? "") ?? .system
        catppuccinAccent = defaults.string(forKey: "catppuccinAccent") ?? CatppuccinAccent.defaultId
        backgroundLiveUpdates = defaults.object(forKey: "backgroundLiveUpdates") as? Bool ?? true
        chatDraft = defaults.string(forKey: "chatDraft") ?? ""
        imageCache.countLimit = 64
        imageCache.totalCostLimit = 64 * 1024 * 1024
        thumbCache.countLimit = 32
        phase = device == nil ? .unpaired : .locked
        pathMonitor.pathUpdateHandler = { [weak self] path in
            let available = path.status == .satisfied
            var mask: UInt8 = 0
            if path.usesInterfaceType(.wifi) { mask |= 1 }
            if path.usesInterfaceType(.cellular) { mask |= 2 }
            if path.usesInterfaceType(.wiredEthernet) { mask |= 4 }
            Task { @MainActor [weak self] in
                self?.updateNetworkAvailability(available, interfaceMask: mask)
            }
        }
        pathMonitor.start(queue: DispatchQueue(label: "seimei.net", qos: .utility))
    }

    private func updateNetworkAvailability(_ available: Bool, interfaceMask: UInt8) {
        let prevMask = networkInterfaceMask
        networkAvailable = available
        if available {
            networkInterfaceMask = interfaceMask
            let waiters = networkWaiters
            networkWaiters.removeAll()
            for w in waiters { w.resume() }
            // Reconnect immediately on Wi-Fi <-> cellular handoff instead of waiting on a dead socket.
            if prevMask != 0 && interfaceMask != 0 && prevMask != interfaceMask,
               phase == .open, isAuthenticated, streamTask != nil,
               currentScenePhase != .background || backgroundKeepAlive.isActive || liveActivityBgTask != .invalid {
                startStream()
            }
        }
    }

    private func waitForNetwork() async {
        guard !networkAvailable else { return }
        await withCheckedContinuation { cont in
            if networkAvailable {
                cont.resume()
            } else {
                networkWaiters.append(cont)
            }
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
        draftSaveTask?.cancel()
        draftSaveTask = nil
        UserDefaults.standard.set(chatDraft, forKey: "chatDraft")
    }

    static var canFaceID: Bool {
        LAContext().canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
    }

    var api: Api {
        Api(server: server, token: token, cookie: cookie, session: http)
    }

    var isAuthenticated: Bool {
        token != nil || cookie != nil
    }

    /// Total waiting items for the drawer badge: unread threads, asking agents, and unread chat out of view.
    var drawerBadgeCount: Int {
        let unreadThreads = threads.filter { !$0.archived }.reduce(0) { $0 + $1.unreadCount }
        let askingWorkers = workers.filter { !$0.archived && $0.state == "asking" }.count
        let askingSessions = sessions.filter { !$0.archived && $0.uiState == "ask" }.count
        let chatNotInView = !(destination == .chat && chatLane == "c" && navPath.isEmpty)
        return unreadThreads + askingWorkers + askingSessions + (chatNotInView ? unreadChat : 0)
    }

    /// Five-hour utilization fraction (0...1) for the drawer UsageRing.
    var fiveHourUtilization: Double? {
        usageSnapshot.fiveHourUtilization
    }

    // MARK: - Non-blocking Toast / Snackbar

    func showToast(_ message: String, actionLabel: String? = nil, action: (@MainActor () -> Void)? = nil) {
        toastTask?.cancel()
        withAnimation(Motion.snappy) {
            toast = ToastItem(message: message, actionLabel: actionLabel, action: action)
        }
        let currentId = toast?.id
        let durationNs: UInt64 = action == nil ? 3_200_000_000 : 5_000_000_000
        toastTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: durationNs)
            guard let self, self.toast?.id == currentId else { return }
            withAnimation(Motion.snappy) { self.toast = nil }
        }
    }

    func dismissToast() {
        toastTask?.cancel()
        withAnimation(Motion.snappy) { toast = nil }
    }

    // MARK: - Scene lifecycle

    func scene(_ scene: ScenePhase) {
        currentScenePhase = scene
        switch scene {
        case .inactive:
            flushDraftSave()
            sessionPollTask?.cancel()
            sessionPollTask = nil
            reconcileBackgroundKeepAlive()
        case .background:
            away = Date()
            keepAliveTimedOut = false
            flushDraftSave()
            sendPresence(focused: false, immediate: true)
            if shouldKeepAlive {
                syncLiveActivity()
                liveActivity.flushPendingUpdateIfNeeded()
                liveActivity.scheduleBackgroundRefresh()
                beginLiveActivityBackgroundGrace()
                if backgroundLiveUpdates {
                    backgroundKeepAlive.enterBackground { [weak self] in
                        self?.handleKeepAliveTimeout()
                    }
                }
                if streamTask == nil {
                    startStream()
                }
                startBackgroundSync()
            } else {
                backgroundKeepAlive.stop()
                stopBackgroundSync()
                endLiveActivityBgTask()
                stopStream()
            }
        case .active:
            keepAliveTimedOut = false
            stopBackgroundSync()
            backgroundKeepAlive.disarmTimeout()
            endLiveActivityBgTask()
            liveActivity.cancelBackgroundRefresh()
            UNUserNotificationCenter.current().removeAllDeliveredNotifications()
            if away != nil {
                lockIfStale()
                away = nil
                if phase == .locked {
                    unlock()
                } else if phase == .open {
                    if streamTask == nil || !online {
                        startStream()
                    } else {
                        sendPresence(focused: true, immediate: true)
                    }
                    if detailKind == "session", let pid = detailId {
                        startSessionPolling(pid: pid, gen: detailGen)
                    }
                }
            } else if phase == .open, detailKind == "session", let pid = detailId, sessionPollTask == nil {
                startSessionPolling(pid: pid, gen: detailGen)
            }
            if phase == .open {
                syncLiveActivity()
            } else {
                backgroundKeepAlive.stop()
            }
        @unknown default:
            break
        }
    }

    private func lockIfStale() {
        if phase == .open, let since = away, Date().timeIntervalSince(since) > lockAfter {
            lock(clearLiveActivity: false)
        }
    }

    // MARK: - Pairing, Login, Lock, Unpair

    func checkServer(_ typed: String) {
        guard !busy else { return }
        let origin: String
        do {
            origin = try Server.normalize(typed)
        } catch {
            self.error = (error as? Server.Refusal)?.why
            return
        }
        error = nil
        busy = true
        Task {
            let place = Server.shown(origin)
            let pairing = Pairing(api: Api(server: origin, session: http))
            do {
                let hello = try await pairing.hello()
                applyHello(hello)
                pairServer = origin
                busy = false
            } catch {
                busy = false
                self.error = pairHelloError(error, place: place)
            }
        }
    }

    func changeServer() {
        error = nil
        pairServer = nil
    }

    func pair(server typed: String, code: String, name: String, faceID: Bool) {
        guard !busy else { return }
        let origin: String
        do {
            origin = try Server.normalize(typed)
        } catch {
            self.error = (error as? Server.Refusal)?.why
            return
        }
        if PairCode.normalize(code).isEmpty {
            error = "Type the pairing code"
            return
        }
        if faceID && !Model.canFaceID {
            error = "Set up Face ID on this iPhone first, or turn off Unlock with Face ID."
            return
        }
        error = nil
        busy = true
        Task {
            let place = Server.shown(origin)
            let pairing = Pairing(api: Api(server: origin, session: http))
            do {
                let hello = try await pairing.hello()
                applyHello(hello)
            } catch {
                busy = false
                self.error = pairHelloError(error, place: place)
                return
            }
            do {
                let key = try PhoneKey.create(faceID: faceID)
                let device = try await pairing.claim(code: code, name: name, key: key)
                remember(server: origin, device: device, name: name, faceID: faceID)
            } catch {
                PhoneKey.delete()
                busy = false
                self.error = pairClaimError(error, place: place)
                return
            }
            pairServer = nil
            busy = false
            phase = .locked
            unlock()
        }
    }

    func pairWithPassword(server typed: String, password: String, name: String, faceID: Bool) {
        guard !busy else { return }
        let origin: String
        do {
            origin = try Server.normalize(typed)
        } catch {
            self.error = (error as? Server.Refusal)?.why
            return
        }
        guard !password.isEmpty else {
            error = "Type the password"
            return
        }
        if faceID && !Model.canFaceID {
            error = "Set up Face ID on this iPhone first, or turn off Unlock with Face ID."
            return
        }
        error = nil
        busy = true
        Task {
            let place = Server.shown(origin)
            let baseApi = Api(server: origin, session: http)
            do {
                let hello = try await Pairing(api: baseApi).hello()
                applyHello(hello)
                let (_, sessionCookie) = try await baseApi.postAsPage("api/auth/password", ["password": password])
                guard let sessionCookie, !sessionCookie.isEmpty else {
                    throw ApiError.badAnswer
                }
                let authed = Api(server: origin, cookie: sessionCookie, session: http)
                let pairAns = try await authed.post("api/devices/pair")
                guard let code = pairAns["code"] as? String, !code.isEmpty else {
                    throw ApiError.badAnswer
                }
                let key = try PhoneKey.create(faceID: faceID)
                let device = try await Pairing(api: baseApi).claim(code: code, name: name, key: key)
                _ = try? await authed.post("api/auth/logout")
                remember(server: origin, device: device, name: name, faceID: faceID)
            } catch {
                PhoneKey.delete()
                busy = false
                switch error as? ApiError {
                case .unauthorized:
                    self.error = "Wrong password"
                case .network:
                    self.error = "Couldn't reach \(place)"
                case .status(_, let said):
                    self.error = "The server said: \(said)"
                default:
                    self.error = "Couldn't pair with password."
                }
                return
            }
            pairServer = nil
            busy = false
            phase = .locked
            unlock()
        }
    }

    func passwordLogin(password: String) {
        guard !busy, !password.isEmpty, !server.isEmpty else { return }
        error = nil
        busy = true
        Task {
            do {
                let (_, sessionCookie) = try await Api(server: server, session: http).postAsPage(
                    "api/auth/password", ["password": password]
                )
                guard let sessionCookie, !sessionCookie.isEmpty else {
                    throw ApiError.badAnswer
                }
                token = nil
                cookie = sessionCookie
                busy = false
                phase = .open
                applyPendingDeepLink()
                registerPush()
                flushPendingPushToken()
                sendPendingAnswers()
                startStream()
            } catch {
                busy = false
                switch error as? ApiError {
                case .unauthorized:
                    self.error = "Wrong password"
                case .network:
                    self.error = "Couldn't reach \(Server.shown(server))"
                default:
                    self.error = "Login failed. Try again."
                }
            }
        }
    }

    private func pairHelloError(_ error: Error, place: String) -> String {
        switch error as? ApiError {
        case .wrongHost:
            return "\(place) is \(brand), but its config.toml gives another address as origin. Use that one."
        case .network:
            return "Couldn't reach \(place)"
        default:
            return "\(place) answers, but it isn't \(brand)"
        }
    }

    private func pairClaimError(_ error: Error, place: String) -> String {
        switch error as? ApiError {
        case .unauthorized:
            return "Wrong or expired code"
        case .network:
            return "Couldn't reach \(place)"
        case .status(_, let said):
            return "The server said: \(said)"
        case nil:
            return "Couldn't make this iPhone's key: \(error.localizedDescription)"
        default:
            return "The server's answer made no sense. Is this seimei?"
        }
    }

    func unlock() {
        guard phase == .locked, !busy, let device else { return }
        guard UIApplication.shared.applicationState != .background else { return }
        guard let key = PhoneKey.load() else {
            forget(why: "This iPhone's key is gone. Pair it again with a new code.")
            return
        }
        error = nil
        busy = true
        Task {
            do {
                token = try await Pairing(api: api).login(device: device, key: key)
                cookie = nil
                busy = false
                phase = .open
                applyPendingDeepLink()
                registerPush()
                flushPendingPushToken()
                sendPendingAnswers()
                startStream()
            } catch {
                busy = false
                switch error as? ApiError {
                case .unpaired:
                    forget(why: "This iPhone was unpaired on the server. Pair it again with a new code.")
                case .network:
                    self.error = "Couldn't reach \(Server.shown(server))"
                case nil:
                    self.error =
                        "Face ID didn't unlock the key. If Face ID changed since pairing, unpair and pair again."
                default:
                    self.error = "Login failed. Try again, or unpair and pair again."
                }
            }
        }
    }

    func lock(clearLiveActivity: Bool = true) {
        clearSendGrace()
        consecutiveBehindSyncs = 0
        backgroundKeepAlive.stop()
        stopBackgroundSync()
        endLiveActivityBgTask()
        if clearLiveActivity {
            liveActivity.endImmediately()
        }
        stopStream()
        if isAuthenticated {
            let old = api
            Task { _ = try? await old.post("api/auth/logout") }
        }
        token = nil
        cookie = nil
        online = false
        awaySince = nil
        phase = .locked
    }

    func unpair() {
        guard !busy else { return }
        stopStream()
        let currentDevice = device
        let existingApi = isAuthenticated ? api : nil
        busy = true
        Task {
            if let currentDevice, let existingApi {
                _ = try? await existingApi.post("api/devices/\(Api.escape(currentDevice))/revoke")
            }
            busy = false
            forget(why: nil)
        }
    }

    private func forget(why: String?) {
        clearSendGrace()
        consecutiveBehindSyncs = 0
        backgroundKeepAlive.stop()
        stopBackgroundSync()
        endLiveActivityBgTask()
        liveActivity.endImmediately()
        pendingDeepLink = nil
        PhoneKey.delete()
        remember(server: server, device: nil, name: name, faceID: faceID)
        pairServer = nil
        token = nil
        cookie = nil
        pendingAnswers = []
        pendingMessages = []
        rawEvents = []
        seenEventIds = []
        lastEventId = 0
        firstEventId = 0
        hasOlder = false
        loadingOlder = false
        asks = AsksTracker()
        chatLog = ChatLog(lane: "c", asks: asks)
        trajLog = ChatLog(lane: "t", asks: asks)
        chatItems = []
        trajectoryItems = []
        historyGeneration = 0
        waitingApprovals = 0
        decidingAids = []
        replyTo = nil
        liveStream = nil
        dispatcherBusy = false
        dispatcherConnected = false
        online = false
        awaySince = nil
        unreadChat = 0
        detailKind = nil
        detailId = nil
        detailItems = []
        detailLoadGeneration = 0
        detailPending = []
        detailRawEvents = []
        detailLastEventId = 0
        detailGapAt = 0
        detailSessionNext = nil
        detailSessionId = nil
        detailLoading = false
        detailMetrics = nil
        navPath = []
        showArchivedThreads = false
        destination = .chat
        chatLane = "c"
        workers = []
        allWorkers = nil
        sessions = []
        threads = []
        allThreads = nil
        threadsArchived = 0
        lastThreadCwd = ""
        taskBoard = nil
        taskArchive = []
        watches = []
        gallery = nil
        secrets = []
        auditEntries = []
        usageJSON = [:]
        usageTodayJSON = [:]
        costJSON = [:]
        searchHits = []
        searchMore = false
        searchedQuery = ""
        pushSending = nil
        pushTestStatus = nil
        imageCache.removeAllObjects()
        brand = "seimei"
        UserDefaults.standard.removeObject(forKey: "brand")
        harnesses = .empty
        serverTheme = nil
        openArtifact = nil
        phase = .unpaired
        error = why
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
    }

    private func remember(server: String, device: String?, name: String, faceID: Bool) {
        self.server = server
        self.device = device
        self.name = name
        self.faceID = faceID
        let defaults = UserDefaults.standard
        defaults.set(server, forKey: "server")
        defaults.set(device, forKey: "device")
        defaults.set(name, forKey: "name")
        defaults.set(faceID, forKey: "faceID")
    }

    // MARK: - Live SSE Stream & History

    func retryNow() {
        startStream()
    }

    func startStream() {
        guard phase == .open, isAuthenticated else { return }
        stopStream()
        scheduleAwayGrace()
        streamTask = Task { [weak self] in
            var backoff: Double = 1
            while !Task.isCancelled {
                guard let self else { return }
                await self.waitForNetwork()
                guard !Task.isCancelled else { return }
                let openedAt = Date()
                var didOpen = false
                do {
                    // Only download full history on cold start; subsequent reconnects resume incrementally via ?after=.
                    if self.lastEventId == 0 {
                        try await self.loadHistory()
                    }
                    let after = self.lastEventId
                    let currentApi = self.api
                    let clock = self.streamClock
                    try await currentApi.stream(
                        after: after,
                        onOpen: { [weak self] in
                            clock.touch()
                            await MainActor.run {
                                guard let self else { return }
                                self.awayGraceTask?.cancel()
                                self.awaySince = nil
                                self.online = true
                                self.sendPresence(focused: self.currentScenePhase == .active, immediate: true)
                            }
                            if let hello = try? await Pairing(api: currentApi).hello() {
                                await MainActor.run { self?.applyHello(hello) }
                            }
                            await self?.refreshTasks()
                            if await self?.detailId != nil {
                                await self?.refreshDetail(reset: false)
                            }
                        },
                        onPing: {
                            clock.touch()
                        },
                        onEvent: { [weak self] ev in
                            clock.touch()
                            await MainActor.run {
                                self?.handleEvent(ev)
                            }
                        }
                    )
                    didOpen = true
                } catch ApiError.unauthorized {
                    self.lock()
                    return
                } catch is CancellationError {
                    return
                } catch {
                    self.online = false
                    if self.awaySince == nil {
                        self.scheduleAwayGrace()
                    }
                }
                if didOpen && Date().timeIntervalSince(openedAt) > 10 {
                    backoff = 1
                }
                let jittered = backoff * Double.random(in: 0.8...1.2)
                do {
                    try await Task.sleep(nanoseconds: UInt64(jittered * 1_000_000_000))
                } catch {
                    return
                }
                let maxBackoff: Double = self.hasActiveWork ? 15 : 60
                backoff = min(backoff * 2, maxBackoff)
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
        streamTask?.cancel()
        streamTask = nil
        awayGraceTask?.cancel()
        awayGraceTask = nil
        sessionPollTask?.cancel()
        sessionPollTask = nil
        sessionRefreshTask?.cancel()
        sessionRefreshTask = nil
        deltaFlushTask?.cancel()
        deltaFlushTask = nil
        pendingDelta = nil
        searchTask?.cancel()
        searchTask = nil
        presenceTask?.cancel()
        presenceTask = nil
        online = false
    }

    private func loadHistory() async throws {
        let r = try await api.get("api/history?limit=200")
        loadingHistory = true
        defer {
            loadingHistory = false
            syncLiveActivity()
        }
        let evs = (r["events"] as? [[String: Any]]) ?? []
        rawEvents = evs
        seenEventIds = Set(evs.compactMap {
            let id = jsonInt64($0, "id")
            return id > 0 ? id : nil
        })
        lastEventId = jsonInt64(r, "last")
        firstEventId = evs.first.map { jsonInt64($0, "id") } ?? 0
        hasOlder = firstEventId > 1
        if let st = r["state"] as? [String: Any] { applyState(st) }
        if let ws = r["workers"] as? [[String: Any]] { workers = ws.compactMap(WorkerInfo.init) }
        if let ss = r["sessions"] as? [[String: Any]] { sessions = ss.compactMap(SessionInfo.init) }
        if let th = r["threads"] as? [String: Any] { applyThreads(th) }
        if let u = r["usage"] as? [String: Any] { usageJSON = u }
        if let tb = r["tasks"] as? [String: Any] { taskBoard = TaskBoard(json: tb) }
        if r["name"] != nil || r["harnesses"] != nil || r["theme"] != nil {
            applyHello(HelloInfo(json: r))
        }
        let echoed = Set(evs.map { jsonStr($0, "cid") }.filter { !$0.isEmpty })
        pendingMessages.removeAll { echoed.contains($0.id) }
        rebuildLogs()
        historyGeneration += 1
    }

    func loadOlder() {
        guard !loadingOlder, hasOlder, firstEventId > 1 else { return }
        loadingOlder = true
        Task {
            defer { loadingOlder = false }
            do {
                let r = try await api.get("api/history?before=\(firstEventId)&limit=200")
                let evs = (r["events"] as? [[String: Any]]) ?? []
                if evs.isEmpty {
                    hasOlder = false
                } else {
                    rawEvents.insert(contentsOf: evs, at: 0)
                    for ev in evs {
                        let id = jsonInt64(ev, "id")
                        if id > 0 { seenEventIds.insert(id) }
                    }
                    firstEventId = jsonInt64(rawEvents[0], "id")
                    hasOlder = firstEventId > 1
                    rebuildLogs()
                }
            } catch {
                // Keep hasOlder intact on transient network failure so the user can retry.
            }
        }
    }

    private func rebuildLogs() {
        asks = AsksTracker()
        chatLog = ChatLog(lane: "c", asks: asks)
        trajLog = ChatLog(lane: "t", asks: asks)
        for ev in rawEvents {
            routeEvent(ev)
        }
        publishLogs()
    }

    /// Routes events to their lane matching Android (`Seimei.kt`): `"t"` events go to Trajectory and fold into Chat; chat events stay in Chat.
    private func routeEvent(_ ev: [String: Any]) {
        if jsonStr(ev, "lane") == "t" {
            trajLog.add(ev)
            chatLog.fold(ev)
        } else {
            chatLog.add(ev)
        }
    }

    private func publishLogs() {
        let nextChat = chatLog.items
        if chatItems != nextChat { chatItems = nextChat }
        let nextTraj = trajLog.items
        if trajectoryItems != nextTraj { trajectoryItems = nextTraj }
        let nextWaiting = chatLog.waitingApprovals
        if waitingApprovals != nextWaiting { waitingApprovals = nextWaiting }
        syncLiveActivity()
    }

    private func flushPendingDeltas() {
        deltaFlushTask?.cancel()
        deltaFlushTask = nil
        guard let batch = pendingDelta else { return }
        pendingDelta = nil
        if var cur = liveStream, cur.lane == batch.lane {
            cur.text += batch.text
            liveStream = cur
        } else {
            liveStream = LiveStream(text: batch.text, lane: batch.lane, re: batch.re)
        }
    }

    private func applyState(_ st: [String: Any]) {
        let nextConnected = (st["connected"] as? Bool) ?? false
        let nextBusy = (st["busy"] as? Bool) ?? false
        let nextHarness = jsonStr(st, "harness")
        if dispatcherConnected != nextConnected { dispatcherConnected = nextConnected }
        if dispatcherBusy != nextBusy { dispatcherBusy = nextBusy }
        if harness != nextHarness { harness = nextHarness }
        if !dispatcherBusy {
            pendingDelta = nil
            if liveStream != nil { liveStream = nil }
        }
        syncLiveActivity()
    }

    private func applyThreads(_ obj: [String: Any]) {
        let list = (obj["list"] as? [[String: Any]]) ?? (obj["threads"] as? [[String: Any]]) ?? []
        let parsed = list.compactMap(ThreadInfo.init)
        let open = parsed.filter { !$0.archived }
        if threads != open { threads = open }
        if let n = (obj["archived"] as? NSNumber)?.intValue {
            let clamped = max(0, n)
            if threadsArchived != clamped { threadsArchived = clamped }
        } else {
            let count = parsed.filter(\.archived).count
            if threadsArchived != count { threadsArchived = count }
        }
        syncLiveActivity()
    }

    private func insertRawEvent(_ ev: [String: Any], id: Int64) {
        if id <= 0 || (rawEvents.last.map { jsonInt64($0, "id") } ?? 0) < id {
            rawEvents.append(ev)
            return
        }
        var idx = rawEvents.count
        while idx > 0 && jsonInt64(rawEvents[idx - 1], "id") > id {
            idx -= 1
        }
        rawEvents.insert(ev, at: idx)
    }

    private func handleEvent(_ ev: [String: Any]) {
        let type = jsonStr(ev, "type")
        if ev["id"] != nil {
            let id = jsonInt64(ev, "id")
            if id <= lastEventId { return }
            lastEventId = id
            if id > 0 && seenEventIds.contains(id) {
                if type == "user" {
                    let cid = jsonStr(ev, "cid")
                    if !cid.isEmpty && pendingMessages.contains(where: { $0.id == cid }) {
                        pendingMessages.removeAll { $0.id == cid }
                    }
                }
                return
            }
            if id > 0 { seenEventIds.insert(id) }
            if type == "assistant" {
                clearSendGrace()
                pendingDelta = nil
                if liveStream != nil { liveStream = nil }
            }
            if type == "user" {
                let cid = jsonStr(ev, "cid")
                if !cid.isEmpty && pendingMessages.contains(where: { $0.id == cid }) {
                    pendingMessages.removeAll { $0.id == cid }
                }
            }
            if type == "approval_done" {
                let aid = jsonStr(ev, "aid")
                if decidingAids.contains(aid) { decidingAids.remove(aid) }
                if !aid.isEmpty {
                    UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [aid])
                }
            }
            let unreadTypes: Set<String> = ["assistant", "approval", "worker", "image", "file", "artifact"]
            if unreadTypes.contains(type) && jsonStr(ev, "lane") != "t" {
                let chatVisible = destination == .chat && chatLane == "c" && navPath.isEmpty
                if !chatVisible { unreadChat += 1 }
            }
            insertRawEvent(ev, id: id)
            routeEvent(ev)
            publishLogs()
            return
        }
        switch type {
        case "state":
            applyState(ev)
        case "delta":
            let deltaLane = jsonStr(ev, "lane") == "t" ? "t" : "c"
            let chunk = jsonStr(ev, "text")
            if var existing = pendingDelta, existing.lane == deltaLane {
                existing.text += chunk
                pendingDelta = existing
            } else {
                pendingDelta = (text: chunk, lane: deltaLane, re: jsonInt64(ev, "re"))
            }
            // Coalesce high-frequency token deltas to ~15 Hz so Markdown/SwiftUI does not re-render per token.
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
                if workers != next {
                    workers = next
                    syncLiveActivity()
                }
            }
        case "sessions":
            if let list = (ev["list"] as? [[String: Any]]) ?? (ev["sessions"] as? [[String: Any]]) {
                let next = list.compactMap(SessionInfo.init)
                if sessions != next {
                    sessions = next
                    syncLiveActivity()
                }
            }
        case "w":
            handleWorkerEvent(ev)
        case "s":
            if detailKind == "session", let pidStr = detailId, jsonStr(ev, "pid") == pidStr || "\(jsonInt64(ev, "pid"))" == pidStr {
                scheduleSessionRefresh()
            }
        case "threads":
            applyThreads(ev)
        case "tasks":
            let next = TaskBoard(json: ev)
            if taskBoard != next {
                taskBoard = next
                syncLiveActivity()
            }
        case "usage":
            usageJSON = ev
        default:
            break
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

    /// Returns a cached downsampled thumbnail for local photo attachment Data so SwiftUI body never decodes multi-MB JPEGs repeatedly.
    func thumbnailImage(for data: Data) -> UIImage? {
        let head = data.prefix(16).base64EncodedString()
        let key = "\(data.count):\(head)" as NSString
        if let cached = thumbCache.object(forKey: key) {
            return cached
        }
        guard let full = UIImage(data: data) else { return nil }
        let maxSide: CGFloat = 160
        let scale = min(1.0, maxSide / max(full.size.width, full.size.height, 1))
        let thumb: UIImage
        if scale < 1.0 {
            let sz = CGSize(width: (full.size.width * scale).rounded(), height: (full.size.height * scale).rounded())
            thumb = UIGraphicsImageRenderer(size: sz).image { _ in
                full.draw(in: CGRect(origin: .zero, size: sz))
            }
        } else {
            thumb = full
        }
        thumbCache.setObject(thumb, forKey: key)
        return thumb
    }

    // MARK: - Image Cache & File Downloads

    func cachedImage(for key: String) -> UIImage? {
        imageCache.object(forKey: key as NSString)
    }

    func loadImage(file: String, thumb: Bool) async -> UIImage? {
        let path = thumb ? "api/files/\(Api.escape(file))?w=thumb" : "api/files/\(Api.escape(file))"
        if let hit = imageCache.object(forKey: path as NSString) {
            return hit
        }
        guard let (data, _) = try? await api.bytes(path) else {
            return nil
        }
        let img = await Task.detached(priority: .utility) {
            UIImage(data: data)
        }.value
        guard let img else { return nil }
        let cost = Int(img.size.width * img.size.height * img.scale * img.scale * 4)
        imageCache.setObject(img, forKey: path as NSString, cost: max(cost, data.count))
        return img
    }

    func downloadUpload(_ file: FileRef) async throws -> URL {
        let (data, _) = try await api.bytes("api/uploads/\(Api.escape(file.id))")
        let safeName = file.name.isEmpty ? file.id : URL(fileURLWithPath: file.name).lastPathComponent
        let url = URL.temporaryDirectory.appendingPathComponent(safeName)
        try data.write(to: url, options: .atomic)
        return url
    }

    func loadLocalImage(path: String) async -> UIImage? {
        guard !path.isEmpty else { return nil }
        let apiPath = "api/local?path=\(Api.escape(path))&raw=1"
        if let hit = imageCache.object(forKey: apiPath as NSString) {
            return hit
        }
        guard let (data, _) = try? await api.bytes(apiPath) else {
            return nil
        }
        let img = await Task.detached(priority: .utility) {
            UIImage(data: data)
        }.value
        guard let img else { return nil }
        let cost = Int(img.size.width * img.size.height * img.scale * img.scale * 4)
        imageCache.setObject(img, forKey: apiPath as NSString, cost: max(cost, data.count))
        return img
    }

    func downloadLocalFile(_ file: LocalRef) async throws -> URL {
        guard !file.path.isEmpty else { throw ApiError.status(403, "path is denied") }
        let (data, _) = try await api.bytes("api/local?path=\(Api.escape(file.path))&download=1")
        let safeName = file.name.isEmpty ? URL(fileURLWithPath: file.path).lastPathComponent : URL(fileURLWithPath: file.name).lastPathComponent
        let url = URL.temporaryDirectory.appendingPathComponent(safeName.isEmpty ? "file" : safeName)
        try data.write(to: url, options: .atomic)
        return url
    }

    func fetchArtifact(_ artifact: ArtifactRef) async throws -> String {
        try await api.text(artifact.fetchPath)
    }

    func downloadArtifact(_ artifact: ArtifactRef) async throws -> URL {
        let (data, _) = try await api.bytes(artifact.downloadPath)
        let url = URL.temporaryDirectory.appendingPathComponent(artifact.suggestedFilename)
        try data.write(to: url, options: .atomic)
        return url
    }

    // MARK: - Navigation & Jumping

    func navigate(to dest: Destination, archivedThreads: Bool = false) {
        navPath = []
        showArchivedThreads = dest == .threads ? archivedThreads : false
        destination = dest
    }

    func showLane(_ lane: String, goto key: String? = nil) {
        navPath = []
        destination = .chat
        chatLane = lane
        if let key {
            jumpToItem(key)
        }
    }

    func jumpToItem(_ key: String) {
        gotoItemKey = key
        flashingItemKey = key
        Task { [weak self] in
            try? await Task.sleep(nanoseconds: 1_400_000_000)
            if self?.flashingItemKey == key {
                self?.flashingItemKey = nil
            }
        }
    }

    func openThread(_ id: String) {
        let route = DetailRoute.thread(id)
        if navPath.last != route { navPath.append(route) }
    }

    func openDraftThread(quote: ReplyTo? = nil) {
        let route = DetailRoute.draftThread(quoteId: quote?.id ?? 0, quoteText: quote?.text ?? "")
        if navPath.last != route { navPath.append(route) }
    }

    func openWorker(_ id: String) {
        let route = DetailRoute.worker(id)
        if navPath.last != route { navPath.append(route) }
    }

    func openSession(_ pid: Int64) {
        let route = DetailRoute.session(pid)
        if navPath.last != route { navPath.append(route) }
    }

    func openHit(_ hit: SearchHit) {
        switch hit.place {
        case "thread":
            openThread(hit.log)
        case "worker":
            openWorker(hit.log)
        default:
            showLane(hit.lane == "t" ? "t" : "c", goto: "e\(hit.eventId)")
        }
    }

    func thread(id: String) -> ThreadInfo? {
        threads.first { $0.id == id } ?? allThreads?.first { $0.id == id }
    }

    func worker(id: String) -> WorkerInfo? {
        workers.first { $0.id == id } ?? allWorkers?.first { $0.id == id }
    }

    func session(pid: Int64) -> SessionInfo? {
        sessions.first { $0.pid == pid }
    }

    // MARK: - Live Side Thread, Worker & Session Detail

    func openDetail(kind: String, id: String) async {
        detailGen += 1
        let gen = detailGen
        sessionPollTask?.cancel()
        sessionPollTask = nil
        detailKind = kind
        detailId = id
        detailItems = []
        detailPending = []
        detailRawEvents = []
        detailLastEventId = 0
        detailGapAt = 0
        detailSessionNext = nil
        detailSessionId = nil
        detailReach = nil
        detailVia = nil
        detailLiveTool = nil
        detailLiveWhat = nil
        detailLiveLines = []
        detailMetrics = nil
        detailLog = ChatLog(lane: "c")
        detailLoading = true
        await refreshDetail(reset: true, expectedGen: gen)
        if kind == "session" && detailGen == gen {
            startSessionPolling(pid: id, gen: gen)
        }
    }

    func closeDetail(id: String) {
        guard detailId == id else { return }
        detailGen += 1
        sessionPollTask?.cancel()
        sessionPollTask = nil
        seenTask?.cancel()
        seenTask = nil
        detailKind = nil
        detailId = nil
        detailItems = []
        detailLoadGeneration = 0
        detailPending = []
        detailRawEvents = []
        detailIndexById = [:]
        detailLastEventId = 0
        detailGapAt = 0
        detailSessionNext = nil
        detailSessionId = nil
        detailReach = nil
        detailVia = nil
        detailLiveTool = nil
        detailLiveWhat = nil
        detailLiveLines = []
        detailMetrics = nil
        detailLoading = false
        sessionRefreshTask?.cancel()
        sessionRefreshTask = nil
    }

    private func startSessionPolling(pid: String, gen: Int) {
        sessionPollTask?.cancel()
        sessionPollTask = Task { [weak self] in
            while !Task.isCancelled {
                // SSE "s" events poke refresh immediately; this timer is only a low-frequency safety net.
                let isWorking = self?.sessions.first(where: { String($0.pid) == pid })?.uiState == "work"
                let interval: UInt64 = isWorking ? 12_000_000_000 : 45_000_000_000
                do {
                    try await Task.sleep(nanoseconds: interval)
                } catch {
                    return
                }
                guard !Task.isCancelled, let self,
                      self.detailGen == gen, self.detailKind == "session", self.detailId == pid else { return }
                await self.refreshDetail(reset: false, expectedGen: gen)
            }
        }
    }

    func refreshDetail(after: Int64? = nil, reset: Bool = false, expectedGen: Int? = nil) async {
        guard let kind = detailKind, let id = detailId else { return }
        let gen = expectedGen ?? detailGen
        let base: String
        switch kind {
        case "thread": base = "api/threads/\(Api.escape(id))"
        case "session": base = "api/sessions/\(Api.escape(id))"
        default: base = "api/workers/\(Api.escape(id))"
        }
        let path: String
        if reset {
            path = base
        } else if kind == "session" {
            if let next = detailSessionNext {
                path = "\(base)?from=\(next)"
            } else {
                path = base
            }
        } else {
            let cursor = after ?? detailLastEventId
            path = cursor > 0 ? "\(base)?after=\(cursor)" : base
        }
        defer {
            if detailGen == gen && detailKind == kind && detailId == id {
                detailLoading = false
            }
        }
        guard var r = try? await api.get(path), detailGen == gen, detailKind == kind && detailId == id else { return }
        var forceReset = reset
        if kind == "session" {
            let row = r["session"] as? [String: Any]
            let incomingSid = row.map { jsonStr($0, "session_id") } ?? ""
            let incomingNext = (r["next"] as? NSNumber)?.int64Value
            let serverReset = (r["reset"] as? Bool) ?? false
            let sidChanged = !incomingSid.isEmpty && detailSessionId != nil && detailSessionId != incomingSid
            let shrunk: Bool
            if let prevNext = detailSessionNext, let next = incomingNext {
                shrunk = next < prevNext
            } else {
                shrunk = false
            }
            if (sidChanged || shrunk) && !serverReset && !reset {
                // Transcript switched or truncated: refetch from the beginning in place.
                guard let fresh = try? await api.get(base), detailGen == gen, detailKind == kind && detailId == id else { return }
                r = fresh
                forceReset = true
            }
            if let freshRow = r["session"] as? [String: Any] {
                let sid = jsonStr(freshRow, "session_id")
                if !sid.isEmpty { detailSessionId = sid }
                if let updated = SessionInfo(json: freshRow) {
                    upsertSession(updated)
                }
            }
            if let next = (r["next"] as? NSNumber)?.int64Value {
                detailSessionNext = next
            }
            let reach = jsonStr(r, "reach")
            detailReach = reach.isEmpty ? nil : reach
            let via = jsonStr(r, "via")
            detailVia = via.isEmpty ? nil : via
            let doing = r["doing"] as? [String: Any]
            let live = r["live"] as? [String: Any]
            let tool = doing.map { jsonStr($0, "tool") } ?? ""
            let what = doing.map { jsonStr($0, "what") } ?? ""
            let outputStr = live.map { jsonStr($0, "output") } ?? ""
            let outputLines: [String]
            if !outputStr.isEmpty {
                outputLines = outputStr.components(separatedBy: "\n").filter { !$0.isEmpty }
            } else if let lines = live?["lines"] as? [String] {
                outputLines = lines
            } else {
                outputLines = []
            }
            detailLiveTool = tool.isEmpty ? nil : tool
            detailLiveWhat = what.isEmpty ? nil : what
            detailLiveLines = outputLines
        } else if kind == "thread", let row = r["thread"] as? [String: Any], let updated = ThreadInfo(json: row) {
            upsertThread(updated)
        } else if kind == "worker", let row = r["worker"] as? [String: Any], let updated = WorkerInfo(json: row) {
            upsertWorker(updated)
        }
        let evs = (r["events"] as? [[String: Any]]) ?? []
        let serverReset = (r["reset"] as? Bool) ?? false
        let initialSessionReset = kind == "session" && detailRawEvents.isEmpty
        applyDetailEvents(evs, reset: forceReset || serverReset || initialSessionReset)
        if kind == "thread" && detailLastEventId > 0 {
            scheduleMarkThreadSeen(id: id, last: detailLastEventId)
        }
    }

    func sendDetailMessage(
        kind: String, id: String, text: String,
        images: [Data] = [], files: [(name: String, data: Data)] = []
    ) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !images.isEmpty || !files.isEmpty else { return }
        if !online {
            showToast("Offline: couldn't send")
            return
        }
        let cid = UUID().uuidString
        let pending = PendingMessage(
            id: cid, text: trimmed, imageData: images,
            fileNames: files.map(\.name), filesData: files, reply: nil
        )
        if detailKind == kind && detailId == id {
            detailPending.append(pending)
        }
        syncLiveActivity()
        postDetailPending(kind: kind, id: id, pending: pending)
    }

    func retryDetailPending(kind: String, id: String, _ pending: PendingMessage) {
        if let idx = detailPending.firstIndex(where: { $0.id == pending.id }) {
            detailPending[idx].failed = false
        }
        syncLiveActivity()
        postDetailPending(kind: kind, id: id, pending: pending)
    }

    private func postDetailPending(kind: String, id: String, pending: PendingMessage) {
        let path: String
        switch kind {
        case "thread": path = "api/threads/\(Api.escape(id))/send"
        case "session": path = "api/sessions/\(Api.escape(id))/send"
        default: path = "api/workers/\(Api.escape(id))/send"
        }
        Task {
            do {
                var uploadedIds: [String] = []
                for f in pending.filesData {
                    let res = try await api.upload(name: f.name, data: f.data)
                    let fid = jsonStr(res, "id")
                    if !fid.isEmpty { uploadedIds.append(fid) }
                }
                let rawImages = pending.imageData
                let preparedImages: [Data] = await Task.detached(priority: .userInitiated) {
                    rawImages.map { Model.encodePhotoJPEG($0) ?? $0 }
                }.value
                for (idx, jpegData) in preparedImages.enumerated() {
                    let res = try await api.upload(name: "photo-\(idx + 1).jpg", data: jpegData)
                    let fid = jsonStr(res, "id")
                    if !fid.isEmpty { uploadedIds.append(fid) }
                }
                var body: [String: Any] = ["text": pending.text]
                if !uploadedIds.isEmpty { body["files"] = uploadedIds }
                _ = try await api.post(path, body)
                startSendGrace()
                if detailKind == kind && detailId == id {
                    await refreshDetail(reset: false)
                }
            } catch {
                if let idx = detailPending.firstIndex(where: { $0.id == pending.id }) {
                    detailPending[idx].failed = true
                }
                clearSendGrace()
                syncLiveActivity()
            }
        }
    }

    func stopDetail(kind: String, id: String) {
        let path: String
        switch kind {
        case "thread": path = "api/threads/\(Api.escape(id))/stop"
        case "session": path = "api/sessions/\(Api.escape(id))/stop"
        default: path = "api/workers/\(Api.escape(id))/stop"
        }
        Task {
            do {
                _ = try await api.post(path)
            } catch ApiError.status(_, let msg) where !msg.isEmpty {
                showToast(msg)
            } catch {
                showToast("Couldn't stop right now")
            }
        }
    }

    func setSessionArchived(pid: Int64, archived: Bool) {
        Task {
            do {
                _ = try await api.post("api/sessions/\(pid)/archive", ["archived": archived])
                if let idx = sessions.firstIndex(where: { $0.pid == pid }) {
                    sessions[idx] = sessions[idx].withArchived(archived)
                    syncLiveActivity()
                }
                showToast(archived ? "Archived" : "Unarchived", actionLabel: "Undo") { [weak self] in
                    self?.setSessionArchived(pid: pid, archived: !archived)
                }
            } catch {
                showToast("Couldn't update archive state")
            }
        }
    }

    func loadWorkerMetrics(id: String) async {
        if let r = try? await api.get("api/workers/\(Api.escape(id))/metrics"), detailId == id {
            detailMetrics = (r["metrics"] as? [String: Any]) ?? r
        }
    }

    func workerTune(
        id: String,
        model: String? = nil,
        effort: String? = nil,
        mode: String? = nil,
        quiet: Bool? = nil
    ) async -> String? {
        var body: [String: Any] = [:]
        if let model, !model.isEmpty { body["model"] = model }
        if let effort, !effort.isEmpty { body["effort"] = effort }
        if let mode, !mode.isEmpty { body["mode"] = mode }
        if let quiet { body["quiet"] = quiet }
        guard !body.isEmpty else { return nil }
        do {
            let res = try await api.post("api/workers/\(Api.escape(id))/tune", body)
            if let updated = WorkerInfo(json: res) {
                upsertWorker(updated)
                if var list = allWorkers, let idx = list.firstIndex(where: { $0.id == updated.id }) {
                    list[idx] = updated.preservingContext(from: list[idx])
                    allWorkers = list
                }
            }
            return nil
        } catch ApiError.status(_, let msg) where !msg.isEmpty {
            return msg
        } catch {
            return "Couldn't update settings."
        }
    }

    func settleWorkerAsk(id: String) {
        Task {
            _ = try? await api.post("api/workers/\(Api.escape(id))/settle")
            await refreshWorkers()
        }
    }

    func setWorkerArchived(id: String, archived: Bool) {
        Task {
            do {
                _ = try await api.post("api/workers/\(Api.escape(id))/archive", ["archived": archived])
                await refreshWorkers()
                showToast(archived ? "Archived" : "Unarchived", actionLabel: "Undo") { [weak self] in
                    self?.setWorkerArchived(id: id, archived: !archived)
                }
            } catch {
                showToast("Couldn't update archive state")
            }
        }
    }

    func refreshWorkers() async {
        if let r = try? await api.get("api/workers") {
            let list = (r["workers"] as? [[String: Any]]) ?? (r["list"] as? [[String: Any]]) ?? []
            let existingById = Dictionary(uniqueKeysWithValues: workers.map { ($0.id, $0) })
            let nextAll = list.compactMap(WorkerInfo.init).map { w in
                existingById[w.id].map { w.preservingContext(from: $0) } ?? w
            }
            if allWorkers != nextAll { allWorkers = nextAll }
            // Keep live workers' context and avoid expanding the live list with historical rows.
            let nextById = Dictionary(uniqueKeysWithValues: nextAll.map { ($0.id, $0) })
            var updatedLive = workers.compactMap { current -> WorkerInfo? in
                guard let fresh = nextById[current.id] else { return current }
                return fresh.archived ? nil : fresh
            }
            let liveIds = Set(updatedLive.map(\.id))
            for fresh in nextAll where !fresh.archived && !liveIds.contains(fresh.id) && fresh.isActive {
                updatedLive.append(fresh)
            }
            if workers != updatedLive {
                workers = updatedLive
                syncLiveActivity()
            }
        }
    }

    func refreshThreads() async {
        if let r = try? await api.get("api/threads") {
            let list = (r["threads"] as? [[String: Any]]) ?? (r["list"] as? [[String: Any]]) ?? []
            let all = list.compactMap(ThreadInfo.init)
            let cwd = jsonStr(r, "cwd")
            if !cwd.isEmpty { lastThreadCwd = cwd }
            if allThreads != all { allThreads = all }
            let open = all.filter { !$0.archived }
            let archivedCount = all.count - open.count
            if threadsArchived != archivedCount { threadsArchived = archivedCount }
            if threads != open {
                threads = open
                syncLiveActivity()
            }
        }
    }

    @discardableResult
    func createThread(text: String, quoteId: Int64 = 0, quoteText: String = "") async -> ThreadInfo? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        var body: [String: Any] = ["text": trimmed]
        if quoteId > 0 { body["quote"] = quoteId }
        guard let r = try? await api.post("api/threads", body),
              let row = r["thread"] as? [String: Any],
              let created = ThreadInfo(json: row) else {
            showToast("Couldn't start side thread")
            return nil
        }
        upsertThread(created)
        return created
    }

    func threadSummary(id: String) async -> Result<String, Error> {
        do {
            let r = try await api.post("api/threads/\(Api.escape(id))/summary")
            let text = jsonStr(r, "text")
            return .success(text.isEmpty ? jsonStr(r, "summary") : text)
        } catch {
            return .failure(error)
        }
    }

    func threadPost(id: String, text: String) async -> String? {
        do {
            _ = try await api.post("api/threads/\(Api.escape(id))/post", ["text": text])
            showToast("Sent to \(brand)")
            return nil
        } catch {
            return "Couldn't send to \(brand)."
        }
    }

    func threadTune(id: String, model: String) async -> String? {
        do {
            let res = try await api.post("api/threads/\(Api.escape(id))/tune", ["model": model])
            if let updated = ThreadInfo(json: res) {
                upsertThread(updated)
            } else {
                await refreshDetail(reset: false)
            }
            return nil
        } catch ApiError.status(_, let msg) where !msg.isEmpty {
            return msg
        } catch {
            return "Couldn't change model."
        }
    }

    func threadShikigami(id: String, name: String, cwd: String, model: String, effort: String, task: String) async -> String? {
        var body: [String: Any] = ["name": name, "cwd": cwd, "model": model, "task": task]
        if !effort.isEmpty { body["effort"] = effort }
        do {
            _ = try await api.post("api/threads/\(Api.escape(id))/shikigami", body)
            await refreshDetail(reset: false)
            showToast("Summoned \(name)")
            return nil
        } catch ApiError.status(_, let msg) where !msg.isEmpty {
            return msg
        } catch {
            return "Couldn't make this a shikigami."
        }
    }

    func setThreadArchived(id: String, archived: Bool) {
        Task {
            do {
                _ = try await api.post("api/threads/\(Api.escape(id))/archive", ["archived": archived])
                await refreshThreads()
                showToast(archived ? "Archived" : "Unarchived", actionLabel: "Undo") { [weak self] in
                    self?.setThreadArchived(id: id, archived: !archived)
                }
            } catch {
                showToast("Couldn't update archive state")
            }
        }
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
        if let idx = threads.firstIndex(where: { $0.id == row.id }) {
            threads[idx] = row
        } else if !row.archived {
            threads.insert(row, at: 0)
        }
        syncLiveActivity()
    }

    private func upsertWorker(_ row: WorkerInfo) {
        if let idx = workers.firstIndex(where: { $0.id == row.id }) {
            workers[idx] = row.preservingContext(from: workers[idx])
        } else if !row.archived {
            workers.insert(row, at: 0)
        }
        syncLiveActivity()
    }

    private func upsertSession(_ row: SessionInfo) {
        if let idx = sessions.firstIndex(where: { $0.pid == row.pid }) {
            sessions[idx] = row
        } else {
            sessions.insert(row, at: 0)
        }
        syncLiveActivity()
    }

    private func handleWorkerEvent(_ ev: [String: Any]) {
        guard let openId = detailId,
              jsonStr(ev, "worker") == openId,
              let inner = ev["ev"] as? [String: Any] else {
            return
        }
        let prev = detailLastEventId
        let hasId = inner["id"] != nil
        let eid = hasId ? jsonInt64(inner, "id") : 0
        if hasId && eid > 0 && eid <= prev { return }
        let gapped = hasId && prev > 0 && eid > prev + 1 && detailGapAt != eid
        applyDetailEvents([inner], reset: false)
        if detailKind == "thread" && detailLastEventId > 0 {
            scheduleMarkThreadSeen(id: openId, last: detailLastEventId)
        }
        if gapped {
            detailGapAt = eid
            Task { await refreshDetail(after: prev, reset: false) }
        }
    }

    private func applyDetailEvents(_ evs: [[String: Any]], reset: Bool) {
        if reset {
            detailRawEvents = evs
            detailIndexById = [:]
            detailLastEventId = 0
            detailGapAt = 0
            detailLog = ChatLog(lane: "c")
            for (idx, e) in evs.enumerated() {
                let eid = jsonInt64(e, "id")
                if eid > 0 { detailIndexById[eid] = idx }
                if eid > detailLastEventId { detailLastEventId = eid }
                clearMatchingDetailPending(for: e, exactOnly: true)
                detailLog.add(e)
            }
            let nextItems = detailLog.items
            if detailItems != nextItems { detailItems = nextItems }
            detailLoadGeneration += 1
            return
        }
        guard !evs.isEmpty else { return }
        var fresh: [[String: Any]] = []
        var replaced = false
        var outOfOrder = false
        for e in evs {
            clearMatchingDetailPending(for: e, exactOnly: false)
            let eid = jsonInt64(e, "id")
            if eid > 0, let pos = detailIndexById[eid] {
                let prev = detailRawEvents[pos]
                if jsonStr(e, "text") != jsonStr(prev, "text")
                    || jsonStr(e, "summary") != jsonStr(prev, "summary")
                    || jsonStr(e, "command") != jsonStr(prev, "command") {
                    detailRawEvents[pos] = e
                    replaced = true
                }
            } else {
                if eid > 0 {
                    if eid < detailLastEventId { outOfOrder = true }
                    if eid > detailLastEventId { detailLastEventId = eid }
                    detailIndexById[eid] = detailRawEvents.count
                }
                detailRawEvents.append(e)
                fresh.append(e)
            }
        }
        guard !fresh.isEmpty || replaced else { return }
        if outOfOrder {
            detailRawEvents.sort { jsonInt64($0, "id") < jsonInt64($1, "id") }
            detailIndexById = [:]
            for (idx, e) in detailRawEvents.enumerated() {
                let eid = jsonInt64(e, "id")
                if eid > 0 { detailIndexById[eid] = idx }
            }
        }
        if outOfOrder || replaced {
            detailLog = ChatLog(lane: "c")
            for e in detailRawEvents { detailLog.add(e) }
        } else {
            for e in fresh { detailLog.add(e) }
        }
        let nextItems = detailLog.items
        if detailItems != nextItems { detailItems = nextItems }
    }

    private func clearMatchingDetailPending(for ev: [String: Any], exactOnly: Bool) {
        guard jsonStr(ev, "type") == "user", !detailPending.isEmpty else { return }
        let txt = jsonStr(ev, "text")
        if let idx = detailPending.firstIndex(where: { $0.text == txt }) {
            detailPending.remove(at: idx)
        } else if !exactOnly {
            detailPending.removeFirst()
        }
    }

    private var currentPresenceView: String {
        if !navPath.isEmpty { return "page" }
        switch destination {
        case .chat: return chatLane == "c" ? "chat" : (chatLane == "t" ? "trajectory" : "tasks")
        case .search: return "search"
        case .threads: return "threads"
        case .agents: return "agents"
        case .watches: return "watches"
        case .files: return "files"
        case .usage: return "usage"
        case .settings: return "settings"
        }
    }

    private func sendPresence(focused: Bool, immediate: Bool = false) {
        guard phase == .open, isAuthenticated else { return }
        let view = currentPresenceView
        let key = "\(view):\(focused)"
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
            let latestView = self.currentPresenceView
            let latestKey = "\(latestView):\(focused)"
            guard latestKey != self.lastPresenceKey else { return }
            self.lastPresenceKey = latestKey
            _ = try? await currentApi.post("api/presence", ["view": focused ? latestView : "away"])
        }
    }

    private func endPresenceBgTask() {
        if presenceBgTask != .invalid {
            UIApplication.shared.endBackgroundTask(presenceBgTask)
            presenceBgTask = .invalid
        }
    }

    // MARK: - Chat Actions

    /// Scales an image down to max 1568 px and encodes JPEG 0.85 bytes.
    private nonisolated static func encodePhotoJPEG(_ data: Data) -> Data? {
        guard let image = UIImage(data: data) else { return nil }
        let maxDim: CGFloat = 1568
        let size = image.size
        let scale = min(1.0, maxDim / max(size.width, size.height, 1))
        let target: UIImage
        if scale < 1.0 {
            let newSize = CGSize(width: (size.width * scale).rounded(), height: (size.height * scale).rounded())
            let renderer = UIGraphicsImageRenderer(size: newSize)
            target = renderer.image { _ in image.draw(in: CGRect(origin: .zero, size: newSize)) }
        } else {
            target = image
        }
        return target.jpegData(compressionQuality: 0.85)
    }

    /// Scales an image down to max 1568 px and encodes JPEG 0.85 as raw base64 (server rejects data-URL prefixes).
    private nonisolated static func encodePhotoPayload(_ data: Data) -> [String: String]? {
        guard let jpeg = encodePhotoJPEG(data) else { return nil }
        return ["data": jpeg.base64EncodedString(), "media_type": "image/jpeg"]
    }

    func sendChatComposer() {
        let text = chatDraft
        let images = chatAttachedImages
        let files = chatAttachedFiles
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !images.isEmpty || !files.isEmpty else { return }
        if !online {
            showToast("Can't reach the server yet")
            return
        }
        if destination == .chat && chatLane == "t" {
            chatLane = "c"
        }
        chatDraft = ""
        flushDraftSave()
        chatAttachedImages = []
        chatAttachedFiles = []
        sendMessage(text: trimmed, images: images, files: files)
    }

    func sendMessage(text: String, images: [Data] = [], files: [(name: String, data: Data)] = []) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !images.isEmpty || !files.isEmpty else { return }
        let cid = UUID().uuidString
        let reply = replyTo
        replyTo = nil
        let pending = PendingMessage(
            id: cid, text: trimmed, imageData: images,
            fileNames: files.map(\.name), filesData: files, reply: reply
        )
        pendingMessages.append(pending)
        syncLiveActivity()
        postChatPending(pending)
    }

    func retryPending(_ pending: PendingMessage) {
        if let idx = pendingMessages.firstIndex(where: { $0.id == pending.id }) {
            pendingMessages[idx].failed = false
        }
        syncLiveActivity()
        postChatPending(pending)
    }

    func dismissPending(_ id: String) {
        pendingMessages.removeAll { $0.id == id }
        syncLiveActivity()
    }

    private func postChatPending(_ pending: PendingMessage) {
        Task {
            do {
                var uploadedIds: [String] = []
                for f in pending.filesData {
                    let res = try await api.upload(name: f.name, data: f.data)
                    let fid = jsonStr(res, "id")
                    if !fid.isEmpty { uploadedIds.append(fid) }
                }
                let rawImages = pending.imageData
                let encodedImages: [[String: String]] = await Task.detached(priority: .userInitiated) {
                    rawImages.compactMap { Model.encodePhotoPayload($0) }
                }.value
                var body: [String: Any] = [
                    "text": pending.text,
                    "cid": pending.id,
                    "images": encodedImages,
                    "files": uploadedIds,
                ]
                if let reply = pending.reply { body["reply"] = reply.id }
                _ = try await api.post("api/send", body)
                startSendGrace()
            } catch {
                if let idx = pendingMessages.firstIndex(where: { $0.id == pending.id }) {
                    pendingMessages[idx].failed = true
                }
                clearSendGrace()
                syncLiveActivity()
            }
        }
    }

    func interrupt() {
        Task { _ = try? await api.post("api/interrupt") }
    }

    func decideApproval(aid: String, approve: Bool, option: String? = nil, note: String? = nil) {
        guard !decidingAids.contains(aid) else { return }
        decidingAids.insert(aid)
        var body: [String: Any] = ["decision": approve ? "approve" : "deny"]
        if let option { body["option"] = option }
        if let note, !note.isEmpty { body["note"] = note }
        Task {
            defer { decidingAids.remove(aid) }
            do {
                _ = try await api.post("api/approvals/\(Api.escape(aid))", body)
            } catch ApiError.status(409, _) {
                // Already settled elsewhere.
            } catch {
                showToast("Couldn't send your answer")
            }
        }
    }

    func submitSecret(aid: String, value: String) async -> String? {
        guard !decidingAids.contains(aid) else { return nil }
        decidingAids.insert(aid)
        defer { decidingAids.remove(aid) }
        do {
            _ = try await api.post("api/approvals/\(Api.escape(aid))/secret", ["value": value])
            return nil
        } catch ApiError.status(409, _) {
            return nil
        } catch ApiError.status(_, let said) {
            return said.isEmpty ? "Couldn't send the secret." : said
        } catch {
            return "Couldn't send the secret."
        }
    }

    // MARK: - Secondary Screens (all async for pull-to-refresh)

    func refreshTasks() async {
        if let r = try? await api.get("api/tasks") {
            let next = TaskBoard(json: r)
            if taskBoard != next {
                taskBoard = next
                syncLiveActivity()
            }
        }
    }

    func refreshTaskArchive() async {
        if let r = try? await api.get("api/tasks/archive"),
           let list = r["tasks"] as? [[String: Any]] {
            taskArchive = list.compactMap { TaskItem(json: $0) }
        }
    }

    func toggleTask(_ task: TaskItem) {
        let nextDone = !task.isDone
        let cleanId = task.id.hasPrefix("#") ? String(task.id.dropFirst()) : task.id
        Task {
            do {
                _ = try await api.post("api/tasks/\(Api.escape(cleanId))/tick", ["done": nextDone])
                await refreshTasks()
                showToast(nextDone ? "Done: \(task.title)" : "Reopened: \(task.title)", actionLabel: "Undo") { [weak self] in
                    self?.setTaskDone(cleanId: cleanId, done: !nextDone)
                }
            } catch {
                showToast("Couldn't update task")
            }
        }
    }

    private func setTaskDone(cleanId: String, done: Bool) {
        Task {
            _ = try? await api.post("api/tasks/\(Api.escape(cleanId))/tick", ["done": done])
            await refreshTasks()
        }
    }

    func refreshUsage() async {
        async let u = try? api.get("api/usage")
        async let td = try? api.get("api/usage/today")
        async let c = try? api.get("api/cost")
        if let res = await u { usageJSON = res }
        if let res = await td { usageTodayJSON = res }
        if let res = await c { costJSON = res }
    }

    func refreshWatches(force: Bool = true) async {
        if !force && Date().timeIntervalSince(watchesFetchedAt) < 30 { return }
        if let r = try? await api.get("api/watches"), let list = r["watches"] as? [[String: Any]] {
            watchesFetchedAt = Date()
            let next = list.compactMap(WatchRule.init)
            if watches != next { watches = next }
        }
    }

    func removeWatch(_ id: String) {
        Task {
            _ = try? await api.post("api/watches/\(Api.escape(id))/remove")
            await refreshWatches()
            showToast("Watch removed")
        }
    }

    func refreshGallery() async {
        if let r = try? await api.get("api/gallery"), let list = r["items"] as? [[String: Any]] {
            gallery = list.compactMap(GalleryItem.init)
        } else if gallery == nil {
            gallery = []
        }
    }

    func refreshSecrets() async {
        if let r = try? await api.get("api/secrets"), let list = r["secrets"] as? [[String: Any]] {
            secrets = list.compactMap(SecretEntry.init)
        }
    }

    func deleteSecret(_ name: String) {
        Task {
            _ = try? await api.post("api/secrets/\(Api.escape(name))/delete")
            await refreshSecrets()
            showToast("Deleted \(name)")
        }
    }

    func refreshAudit() async {
        if let r = try? await api.get("api/audit?limit=300"),
           let list = r["calls"] as? [[String: Any]] {
            auditEntries = list.enumerated().compactMap { AuditEntry(json: $1, index: $0) }
        }
    }

    func sendTestPush() {
        pushTestStatus = "Sending\u{2026}"
        Task {
            do {
                _ = try await api.post("api/devices/push/test")
                pushTestStatus = "Sent"
            } catch ApiError.status(_, let msg) where !msg.isEmpty {
                pushTestStatus = msg
            } catch {
                pushTestStatus = "Couldn't send test notification"
            }
        }
    }

    func search(query: String, more: Bool = false, debounceMs: UInt64 = 0) {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        searchTask?.cancel()
        if q.isEmpty {
            searchedQuery = ""
            searchHits = []
            searchMore = false
            searching = false
            return
        }
        searchSeq += 1
        let seq = searchSeq
        searchTask = Task { [weak self] in
            if debounceMs > 0 {
                try? await Task.sleep(nanoseconds: debounceMs * 1_000_000)
                if Task.isCancelled { return }
            }
            guard let self, self.searchSeq == seq else { return }
            self.searching = true
            defer { if self.searchSeq == seq { self.searching = false } }
            var path = "api/search?q=" + Api.escape(q)
            if more, let lastT = self.searchHits.last?.t, lastT > 0 {
                path += "&before=\(lastT)"
            }
            if let r = try? await self.api.get(path), self.searchSeq == seq {
                let raw = (r["hits"] as? [[String: Any]]) ?? (r["results"] as? [[String: Any]]) ?? []
                let parsed = raw.compactMap(SearchHit.init)
                self.searchedQuery = q
                self.searchMore = (r["more"] as? Bool) ?? false
                if more {
                    self.searchHits.append(contentsOf: parsed)
                } else {
                    self.searchHits = parsed
                }
            }
        }
    }

    // MARK: - Live Activity, Deep Links & Background Refresh

    private var hasActiveWork: Bool {
        if dispatcherBusy || waitingApprovals > 0 { return true }
        if workers.contains(where: { !$0.archived && $0.isActive }) { return true }
        if sessions.contains(where: { !$0.archived && ($0.uiState == "work" || $0.uiState == "ask") }) { return true }
        if threads.contains(where: { !$0.archived && $0.busy }) { return true }
        return false
    }

    private var hasPendingOutgoing: Bool {
        sendGraceActive
            || pendingMessages.contains(where: { !$0.failed })
            || detailPending.contains(where: { !$0.failed })
    }

    private var shouldKeepAlive: Bool {
        phase == .open && isAuthenticated && (hasActiveWork || liveActivity.hasPendingCompletion || hasPendingOutgoing)
    }

    /// Bridges the brief gap after POST /api/send returns before SSE delivers busy state.
    private func startSendGrace() {
        sendGraceTask?.cancel()
        sendGraceActive = true
        sendGraceTask = Task { @MainActor [weak self] in
            do {
                try await Task.sleep(for: .seconds(5))
            } catch {
                return
            }
            guard let self, !Task.isCancelled else { return }
            self.sendGraceActive = false
            self.sendGraceTask = nil
            self.syncLiveActivity()
        }
    }

    private func clearSendGrace() {
        sendGraceTask?.cancel()
        sendGraceTask = nil
        sendGraceActive = false
    }

    private func makeLiveActivityInput() -> LiveActivityInput {
        LiveActivityInput(
            dispatcherBusy: dispatcherBusy,
            turnSteps: LiveActivityInput.extractChatStepCount(from: chatItems),
            workers: workers,
            sessions: sessions,
            threads: threads,
            tasks: tasks,
            pendingApprovals: PendingApprovalInfo.fromChatItems(chatItems),
            pendingApprovalCount: waitingApprovals,
            chatToolDetail: LiveActivityInput.extractChatDetail(from: chatItems),
            chatError: LiveActivityInput.extractChatError(from: chatItems),
            hasPendingOutgoing: hasPendingOutgoing
        )
    }

    private func syncLiveActivity() {
        guard !loadingHistory, !batchingLiveActivitySync, phase == .open else { return }
        if hasActiveWork && sendGraceActive {
            clearSendGrace()
        }
        let input = makeLiveActivityInput()
        let isForeground = currentScenePhase != .background
        liveActivity.sync(input: input, isForeground: isForeground) { [weak self] in
            self?.finishBackgroundWorkIfIdle()
        }
        reconcileBackgroundKeepAlive()
    }

    /// Primes silent mixed audio while still foregrounded so iOS allows playback to continue into background.
    private func reconcileBackgroundKeepAlive() {
        guard backgroundLiveUpdates, shouldKeepAlive, !keepAliveTimedOut else {
            backgroundKeepAlive.stop()
            if currentScenePhase == .background {
                finishBackgroundWorkIfIdle()
            }
            return
        }
        if currentScenePhase == .background {
            backgroundKeepAlive.enterBackground { [weak self] in
                self?.handleKeepAliveTimeout()
            }
            if backgroundSyncTask == nil {
                startBackgroundSync()
            }
        } else {
            backgroundKeepAlive.start()
        }
    }

    private func startBackgroundSync() {
        stopBackgroundSync()
        backgroundSyncTask = Task { [weak self] in
            while !Task.isCancelled {
                do {
                    try await Task.sleep(for: .seconds(12))
                } catch {
                    return
                }
                guard let self, !Task.isCancelled else { return }
                await self.performBackgroundSync()
            }
        }
    }

    private func stopBackgroundSync() {
        backgroundSyncTask?.cancel()
        backgroundSyncTask = nil
    }

    /// Periodically refreshes state, workers, threads, and task steps while backgrounded and recovers stalled SSE.
    private func performBackgroundSync() async {
        guard currentScenePhase == .background, phase == .open, isAuthenticated else {
            stopBackgroundSync()
            return
        }
        guard backgroundKeepAlive.isActive || liveActivityBgTask != .invalid else {
            stopBackgroundSync()
            return
        }
        guard hasActiveWork || liveActivity.hasPendingCompletion || hasPendingOutgoing else {
            finishBackgroundWorkIfIdle()
            return
        }
        if backgroundKeepAlive.isActive {
            backgroundKeepAlive.ensurePlaying()
        }
        if streamTask == nil || (online && streamClock.age > 45) {
            startStream()
        }
        let currentApi = api
        async let summaryResp = try? currentApi.get("api/history?limit=0")
        async let tasksResp = try? currentApi.get("api/tasks")
        let summary = await summaryResp
        let tasksJSON = await tasksResp
        guard currentScenePhase == .background, phase == .open, isAuthenticated else { return }

        batchingLiveActivitySync = true
        var needsStreamRestart = false
        if let r = summary {
            if let st = r["state"] as? [String: Any] {
                applyState(st)
            }
            if let ws = r["workers"] as? [[String: Any]] {
                let next = ws.compactMap(WorkerInfo.init)
                if workers != next { workers = next }
            }
            if let th = r["threads"] as? [String: Any] {
                applyThreads(th)
            }
            let serverLast = jsonInt64(r, "last")
            if !online {
                needsStreamRestart = true
                consecutiveBehindSyncs = 0
            } else if serverLast > lastEventId {
                consecutiveBehindSyncs += 1
                if streamClock.age > 10 || consecutiveBehindSyncs >= 2 {
                    needsStreamRestart = true
                    consecutiveBehindSyncs = 0
                }
            } else {
                consecutiveBehindSyncs = 0
            }
        }
        if let tb = tasksJSON {
            let next = TaskBoard(json: tb)
            if taskBoard != next { taskBoard = next }
        }
        batchingLiveActivitySync = false
        if needsStreamRestart {
            startStream()
        }
        syncLiveActivity()
        if !hasActiveWork && !liveActivity.hasPendingCompletion && !hasPendingOutgoing {
            finishBackgroundWorkIfIdle()
        }
    }

    private func beginLiveActivityBackgroundGrace() {
        endLiveActivityBgTask()
        liveActivityBgTask = UIApplication.shared.beginBackgroundTask(withName: "seimei.live-activity") { [weak self] in
            Task { @MainActor [weak self] in
                guard let self else { return }
                if self.backgroundKeepAlive.isActive {
                    self.backgroundKeepAlive.ensurePlaying()
                }
                if !self.backgroundKeepAlive.isPlaying {
                    if self.liveActivity.hasPendingCompletion {
                        self.liveActivity.flushPendingCompletionToSystem()
                    }
                    await self.liveActivity.waitForPendingOperations()
                    self.stopBackgroundSync()
                    self.stopStream()
                    if self.hasActiveWork {
                        self.liveActivity.scheduleBackgroundRefresh()
                    }
                }
                self.endLiveActivityBgTask()
            }
        }
    }

    private func endLiveActivityBgTask() {
        if liveActivityBgTask != .invalid {
            UIApplication.shared.endBackgroundTask(liveActivityBgTask)
            liveActivityBgTask = .invalid
        }
    }

    private func handleKeepAliveTimeout() {
        guard currentScenePhase == .background else { return }
        keepAliveTimedOut = true
        stopBackgroundSync()
        if liveActivity.hasPendingCompletion {
            liveActivity.flushPendingCompletionToSystem()
        }
        if hasActiveWork {
            liveActivity.scheduleBackgroundRefresh()
        }
        stopStream()
        endLiveActivityBgTask()
    }

    private func finishBackgroundWorkIfIdle() {
        guard !hasActiveWork, !liveActivity.hasPendingCompletion, !hasPendingOutgoing else { return }
        backgroundKeepAlive.stop()
        stopBackgroundSync()
        guard currentScenePhase == .background else { return }
        stopStream()
        endLiveActivityBgTask()
    }

    func handleDeepLink(_ url: URL) {
        guard let route = LiveActivityRoute.parse(url) else { return }
        if phase == .open {
            applyDeepLink(route)
        } else {
            pendingDeepLink = route
            if phase == .locked {
                unlock()
            }
        }
    }

    private func applyPendingDeepLink() {
        guard let route = pendingDeepLink else { return }
        applyDeepLink(route)
    }

    private func applyDeepLink(_ route: LiveActivityRoute) {
        pendingDeepLink = nil
        switch route {
        case .chat:
            showLane("c")
        case .agents:
            navigate(to: .agents)
        }
    }

    /// Runs when iOS wakes the app for BGAppRefreshTask to sync or end the Live Activity.
    func handleBackgroundRefresh(_ task: BGAppRefreshTask) {
        let runner = BackgroundRefreshRunner(task: task)
        task.expirationHandler = {
            Task { @MainActor in
                runner.finish(success: false)
            }
        }

        guard isAuthenticated, !server.isEmpty else {
            runner.finish(success: false)
            return
        }

        let currentApi = api
        let activeSessions = sessions.filter { !$0.archived && ($0.uiState == "work" || $0.uiState == "ask") }
        let fetch = Task { @MainActor [weak self] in
            do {
                async let historyReq = currentApi.get("api/history?limit=100")
                async let tasksReq = try? currentApi.get("api/tasks")
                var response = try await historyReq
                if let tasksJSON = await tasksReq {
                    response["tasks"] = tasksJSON
                }
                var refreshedSessions: [SessionInfo] = []
                for session in activeSessions {
                    if let detail = try? await currentApi.get("api/sessions/\(session.pid)"),
                       let row = detail["session"] as? [String: Any],
                       let parsed = SessionInfo(json: row) {
                        refreshedSessions.append(parsed)
                    } else {
                        refreshedSessions.append(session)
                    }
                }
                guard let self, !Task.isCancelled else {
                    runner.finish(success: false)
                    return
                }
                let input = LiveActivityInput.fromHistoryJSON(response, fallbackSessions: refreshedSessions)
                self.liveActivity.sync(input: input, isForeground: false, allowDeferredDismissal: false)
                await self.liveActivity.waitForPendingOperations()
                if self.liveActivity.isWorking {
                    self.liveActivity.scheduleBackgroundRefresh()
                }
                runner.finish(success: true)
            } catch {
                runner.finish(success: false)
            }
        }
        runner.attach(fetch)
    }

    // MARK: - Push & Notification Actions

    private func registerPush() {
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
        UIApplication.shared.registerForRemoteNotifications()
    }

    func pushToken(_ deviceToken: Data) {
        pendingPushToken = deviceToken
        flushPendingPushToken()
    }

    private func flushPendingPushToken() {
        // Only a device bearer session can register push tokens; a password cookie session gets 403.
        guard phase == .open, token != nil, let deviceToken = pendingPushToken else { return }
        #if DEBUG
        let sandbox = true
        #else
        let sandbox = false
        #endif
        let body = PushNote.registration(deviceToken: deviceToken, sandbox: sandbox)
        let currentApi = api
        Task { [weak self] in
            if let res = try? await currentApi.post("api/devices/push", body) {
                self?.pushSending = res["sending"] as? Bool
            }
        }
    }

    func act(on note: PushNote, action: String, text: String?) {
        switch action {
        case "allow", "deny":
            guard let post = note.decision(action == "allow") else { return }
            answer(Answer(post: post, failed: "Couldn't send your answer. Answer the card in the chat."))
        case "reply":
            let said = (text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !said.isEmpty else { return }
            answer(Answer(post: note.replyRequest(text: said), failed: "Couldn't send your reply."))
        default:
            if let thread = note.thread {
                openThread(thread)
            } else {
                navigate(to: .chat)
            }
        }
    }

    private func answer(_ item: Answer) {
        pendingAnswers.append(item)
        if phase == .open {
            sendPendingAnswers()
        } else {
            unlock()
        }
    }

    private func sendPendingAnswers() {
        guard phase == .open, !pendingAnswers.isEmpty else { return }
        let items = pendingAnswers
        pendingAnswers = []
        Task {
            for item in items {
                do {
                    _ = try await api.post(item.post.path, item.post.body)
                } catch ApiError.unauthorized {
                    pendingAnswers.append(item)
                    lock()
                    return
                } catch ApiError.status(409, _) {
                    // Already answered.
                } catch {
                    showToast(item.failed)
                }
            }
        }
    }
}
