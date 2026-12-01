import Foundation
import LocalAuthentication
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
    private(set) var brand: String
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
            if chatLane == "k" { Task { await refreshTasks() } }
        }
    }
    var navPath: [DetailRoute] = [] {
        didSet {
            if destination == .chat && navPath.isEmpty { unreadChat = 0 }
            sendPresence(focused: true)
        }
    }
    var themeId: String {
        didSet { UserDefaults.standard.set(themeId, forKey: "themeId") }
    }
    var themeMode: ThemeMode {
        didSet { UserDefaults.standard.set(themeMode.rawValue, forKey: "themeMode") }
    }
    var catppuccinAccent: String {
        didSet { UserDefaults.standard.set(catppuccinAccent, forKey: "catppuccinAccent") }
    }
    var theme: SeimeiTheme { SeimeiTheme.named(themeId) }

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
    private(set) var liveText = ""
    private(set) var liveLane = "c"
    private(set) var unreadChat = 0

    // Chat & trajectory feeds + persisted composer state
    private(set) var chatItems: [ChatItem] = []
    private(set) var trajectoryItems: [ChatItem] = []
    private(set) var pendingMessages: [PendingMessage] = []
    private(set) var hasOlder = false
    private(set) var loadingOlder = false
    private(set) var waitingApprovals = 0
    private(set) var decidingAids: Set<String> = []
    var replyTo: ReplyTo?
    var gotoItemKey: String?
    var flashingItemKey: String?
    var chatDraft: String {
        didSet { UserDefaults.standard.set(chatDraft, forKey: "chatDraft") }
    }
    var chatAttachedImages: [Data] = []
    var chatAttachedFiles: [(name: String, data: Data)] = []

    // Live detail feed for an open side thread, shikigami worker, or user session
    private(set) var detailKind: String?
    private(set) var detailId: String?
    private(set) var detailItems: [ChatItem] = []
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
    private(set) var searchHits: [SearchHit] = []
    private(set) var searchMore = false
    private(set) var searchedQuery = ""
    private(set) var searching = false
    private(set) var pushTestStatus: String?

    // Internal stream, cache & log state
    private var device: String?
    private var pendingPushToken: Data?
    private var pendingAnswers: [Answer] = []
    private var away: Date? = .distantPast
    private let http = URLSession(configuration: .ephemeral)
    private let imageCache = NSCache<NSString, UIImage>()
    private var streamTask: Task<Void, Never>?
    private var awayGraceTask: Task<Void, Never>?
    private var seenTask: Task<Void, Never>?
    private var searchTask: Task<Void, Never>?
    private var sessionPollTask: Task<Void, Never>?
    private var searchSeq = 0
    private var detailGen = 0
    private var rawEvents: [[String: Any]] = []
    private var lastEventId: Int64 = 0
    private var firstEventId: Int64 = 0
    private var chatLog = ChatLog(lane: "c")
    private var trajLog = ChatLog(lane: "t")
    private var asks = AsksTracker()
    private var detailLog = ChatLog(lane: "c")
    private var detailRawEvents: [[String: Any]] = []
    private var detailLastEventId: Int64 = 0
    private var detailGapAt: Int64 = 0

    private init() {
        let defaults = UserDefaults.standard
        let device = defaults.string(forKey: "device")
        self.device = device
        server = defaults.string(forKey: "server") ?? ""
        name = defaults.string(forKey: "name") ?? ""
        brand = Brand.normalize(defaults.string(forKey: "brand"))
        faceID = defaults.object(forKey: "faceID") as? Bool ?? true
        themeId = defaults.string(forKey: "themeId") ?? "catppuccin"
        themeMode = ThemeMode(rawValue: defaults.string(forKey: "themeMode") ?? "") ?? .system
        catppuccinAccent = defaults.string(forKey: "catppuccinAccent") ?? CatppuccinAccent.defaultId
        chatDraft = defaults.string(forKey: "chatDraft") ?? ""
        imageCache.countLimit = 64
        imageCache.totalCostLimit = 64 * 1024 * 1024
        phase = device == nil ? .unpaired : .locked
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
        if let windows = usageJSON["windows"] as? [String: Any],
           let five = windows["five_hour"] as? [String: Any],
           let u = (five["utilization"] as? NSNumber)?.doubleValue {
            return min(max(u, 0), 1)
        }
        if let byH = usageJSON["by_harness"] as? [String: Any] {
            for (_, v) in byH {
                if let h = v as? [String: Any],
                   let windows = h["windows"] as? [String: Any],
                   let five = windows["five_hour"] as? [String: Any],
                   let u = (five["utilization"] as? NSNumber)?.doubleValue {
                    return min(max(u, 0), 1)
                }
            }
        }
        return nil
    }

    // MARK: - Non-blocking Toast / Snackbar

    func showToast(_ message: String, actionLabel: String? = nil, action: (@MainActor () -> Void)? = nil) {
        toastTask?.cancel()
        withAnimation(Motion.snappy) {
            toast = ToastItem(message: message, actionLabel: actionLabel, action: action)
        }
        let currentId = toast?.id
        if action == nil {
            toastTask = Task { [weak self] in
                try? await Task.sleep(nanoseconds: 3_200_000_000)
                guard let self, self.toast?.id == currentId else { return }
                withAnimation(Motion.snappy) { self.toast = nil }
            }
        }
    }

    func dismissToast() {
        toastTask?.cancel()
        withAnimation(Motion.snappy) { toast = nil }
    }

    // MARK: - Scene lifecycle

    func scene(_ scene: ScenePhase) {
        switch scene {
        case .background:
            away = Date()
            stopStream()
            sendPresence(focused: false)
        case .active:
            UNUserNotificationCenter.current().removeAllDeliveredNotifications()
            guard away != nil else { return }
            lockIfStale()
            away = nil
            if phase == .locked {
                unlock()
            } else if phase == .open {
                startStream()
                if detailKind == "session", let pid = detailId {
                    startSessionPolling(pid: pid, gen: detailGen)
                }
            }
        default:
            break
        }
    }

    private func lockIfStale() {
        if phase == .open, let since = away, Date().timeIntervalSince(since) > lockAfter {
            lock()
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
                let serverBrand = try await pairing.hello()
                setBrand(serverBrand)
                pairServer = origin
                busy = false
            } catch {
                busy = false
                switch error as? ApiError {
                case .wrongHost:
                    self.error = "\(place) is \(brand), but its config.toml gives another address as origin. Use that one."
                case .network:
                    self.error = "Couldn't reach \(place)"
                default:
                    self.error = "\(place) answers, but it isn't \(brand)"
                }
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
                let serverBrand = try await pairing.hello()
                setBrand(serverBrand)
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
                let serverBrand = try await Pairing(api: baseApi).hello()
                setBrand(serverBrand)
                let (_, sessionCookie) = try await baseApi.postAsPage("api/auth/password", ["password": password])
                let authed = Api(server: origin, cookie: sessionCookie, session: http)
                let key = try PhoneKey.create(faceID: faceID)
                let ans = try await authed.post("api/devices/pair", [
                    "name": name.trimmingCharacters(in: .whitespacesAndNewlines),
                    "public_key": Base64URL.encode(key.publicKeyDER),
                ])
                guard let device = ans["device"] as? String, !device.isEmpty else {
                    throw ApiError.badAnswer
                }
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
                let (ans, sessionCookie) = try await Api(server: server, session: http).postAsPage(
                    "api/auth/password", ["password": password]
                )
                if let tok = ans["token"] as? String, !tok.isEmpty {
                    token = tok
                } else {
                    cookie = sessionCookie
                }
                busy = false
                phase = .open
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
            return "The server's answer made no sense. Is this \(brand)?"
        }
    }

    func unlock() {
        guard phase == .locked, !busy, let device else { return }
        guard UIApplication.shared.applicationState != .background else { return }
        guard let key = PhoneKey.load(brand: brand) else {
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

    func lock() {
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
        PhoneKey.delete()
        setBrand(nil)
        remember(server: server, device: nil, name: name, faceID: faceID)
        pairServer = nil
        token = nil
        cookie = nil
        pendingAnswers = []
        pendingMessages = []
        rawEvents = []
        lastEventId = 0
        firstEventId = 0
        hasOlder = false
        loadingOlder = false
        asks = AsksTracker()
        chatLog = ChatLog(lane: "c", asks: asks)
        trajLog = ChatLog(lane: "t", asks: asks)
        chatItems = []
        trajectoryItems = []
        waitingApprovals = 0
        decidingAids = []
        replyTo = nil
        liveText = ""
        dispatcherBusy = false
        dispatcherConnected = false
        online = false
        awaySince = nil
        unreadChat = 0
        detailKind = nil
        detailId = nil
        detailItems = []
        detailPending = []
        detailRawEvents = []
        detailLastEventId = 0
        detailGapAt = 0
        detailLoading = false
        detailMetrics = nil
        navPath = []
        destination = .chat
        chatLane = "c"
        workers = []
        allWorkers = nil
        sessions = []
        threads = []
        allThreads = nil
        threadsArchived = 0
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
        imageCache.removeAllObjects()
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

    private func setBrand(_ raw: String?) {
        let next = Brand.normalize(raw)
        if next != brand {
            brand = next
        }
        UserDefaults.standard.set(next, forKey: "brand")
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
            var backoff: UInt64 = 1
            while !Task.isCancelled {
                guard let self else { return }
                do {
                    try await self.loadHistory()
                    let after = self.lastEventId
                    let currentApi = self.api
                    try await currentApi.stream(
                        after: after,
                        onOpen: { [weak self] in
                            await MainActor.run {
                                guard let self else { return }
                                self.awayGraceTask?.cancel()
                                self.awaySince = nil
                                self.online = true
                                self.sendPresence(focused: true)
                            }
                            await self?.refreshTasks()
                            await self?.refreshWatches()
                            if await self?.detailId != nil {
                                await self?.refreshDetail(reset: false)
                            }
                        },
                        onEvent: { [weak self] ev in
                            await MainActor.run {
                                self?.handleEvent(ev)
                            }
                        }
                    )
                    backoff = 1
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
                    do {
                        try await Task.sleep(nanoseconds: backoff * 1_000_000_000)
                    } catch {
                        return
                    }
                    backoff = min(backoff * 2, 10)
                }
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
        online = false
    }

    private func loadHistory() async throws {
        let r = try await api.get("api/history?limit=200")
        if let serverBrand = r["name"] as? String { setBrand(serverBrand) }
        let evs = (r["events"] as? [[String: Any]]) ?? []
        rawEvents = evs
        lastEventId = jsonInt64(r, "last")
        firstEventId = evs.first.map { jsonInt64($0, "id") } ?? 0
        hasOlder = firstEventId > 1
        if let st = r["state"] as? [String: Any] { applyState(st) }
        if let ws = r["workers"] as? [[String: Any]] { workers = ws.compactMap(WorkerInfo.init) }
        if let ss = r["sessions"] as? [[String: Any]] { sessions = ss.compactMap(SessionInfo.init) }
        if let th = r["threads"] as? [String: Any] { applyThreads(th) }
        if let u = r["usage"] as? [String: Any] { usageJSON = u }
        if let tb = r["tasks"] as? [String: Any] { taskBoard = TaskBoard(json: tb) }
        let echoed = Set(evs.map { jsonStr($0, "cid") }.filter { !$0.isEmpty })
        pendingMessages.removeAll { echoed.contains($0.id) }
        rebuildLogs()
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

    /// Routes events to their lane matching Android (`Seimei.kt:860-865`): `"t"` events go to Trajectory and fold into Chat; chat events stay in Chat.
    private func routeEvent(_ ev: [String: Any]) {
        if jsonStr(ev, "lane") == "t" {
            trajLog.add(ev)
            chatLog.fold(ev)
        } else {
            chatLog.add(ev)
        }
    }

    private func publishLogs() {
        chatItems = chatLog.items
        trajectoryItems = trajLog.items
        waitingApprovals = chatLog.waitingApprovals
    }

    private func applyState(_ st: [String: Any]) {
        dispatcherConnected = (st["connected"] as? Bool) ?? false
        dispatcherBusy = (st["busy"] as? Bool) ?? false
        harness = jsonStr(st, "harness")
        if !dispatcherBusy { liveText = "" }
    }

    private func applyThreads(_ obj: [String: Any]) {
        let list = (obj["list"] as? [[String: Any]]) ?? (obj["threads"] as? [[String: Any]]) ?? []
        threads = list.compactMap(ThreadInfo.init)
        if let n = (obj["archived"] as? NSNumber)?.intValue {
            threadsArchived = max(0, n)
        }
    }

    private func handleEvent(_ ev: [String: Any]) {
        let type = jsonStr(ev, "type")
        if ev["id"] != nil {
            let id = jsonInt64(ev, "id")
            if id <= lastEventId { return }
            lastEventId = id
            if type == "assistant" { liveText = "" }
            if type == "user" {
                let cid = jsonStr(ev, "cid")
                if !cid.isEmpty { pendingMessages.removeAll { $0.id == cid } }
            }
            if type == "approval_done" {
                let aid = jsonStr(ev, "aid")
                decidingAids.remove(aid)
                if !aid.isEmpty {
                    UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [aid])
                }
            }
            if (type == "assistant" || type == "approval") && jsonStr(ev, "lane") != "t" {
                let chatVisible = destination == .chat && chatLane == "c" && navPath.isEmpty
                if !chatVisible { unreadChat += 1 }
            }
            rawEvents.append(ev)
            routeEvent(ev)
            publishLogs()
            return
        }
        switch type {
        case "state":
            applyState(ev)
        case "delta":
            if liveText.isEmpty { liveLane = jsonStr(ev, "lane") == "t" ? "t" : "c" }
            liveText += jsonStr(ev, "text")
        case "workers":
            if let list = ev["list"] as? [[String: Any]] {
                workers = list.compactMap(WorkerInfo.init)
            }
        case "sessions":
            if let list = (ev["list"] as? [[String: Any]]) ?? (ev["sessions"] as? [[String: Any]]) {
                sessions = list.compactMap(SessionInfo.init)
            }
        case "w":
            handleWorkerEvent(ev)
        case "s":
            if detailKind == "session", let pidStr = detailId, jsonStr(ev, "pid") == pidStr || "\(jsonInt64(ev, "pid"))" == pidStr {
                Task { await refreshDetail(reset: false) }
            }
        case "threads":
            applyThreads(ev)
        case "tasks":
            taskBoard = TaskBoard(json: ev)
        case "usage":
            usageJSON = ev
        default:
            break
        }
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

    // MARK: - Navigation & Jumping

    func navigate(to dest: Destination) {
        navPath = []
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
        destination = .threads
        navPath = [.thread(id)]
    }

    func openDraftThread(quote: ReplyTo? = nil) {
        destination = .threads
        navPath = [.draftThread(quoteId: quote?.id ?? 0, quoteText: quote?.text ?? "")]
    }

    func openWorker(_ id: String) {
        destination = .agents
        navPath = [.worker(id)]
    }

    func openSession(_ pid: Int64) {
        destination = .agents
        navPath = [.session(pid)]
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
        detailPending = []
        detailRawEvents = []
        detailLastEventId = 0
        detailGapAt = 0
        detailReach = nil
        detailVia = nil
        detailLiveTool = nil
        detailLiveWhat = nil
        detailLiveLines = []
        detailMetrics = nil
        detailLoading = false
    }

    private func startSessionPolling(pid: String, gen: Int) {
        sessionPollTask?.cancel()
        sessionPollTask = Task { [weak self] in
            while !Task.isCancelled {
                let isWorking = self?.sessions.first(where: { String($0.pid) == pid })?.uiState == "work"
                let interval: UInt64 = isWorking ? 4_000_000_000 : 15_000_000_000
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
        if reset || kind == "session" {
            path = base
        } else {
            let cursor = after ?? detailLastEventId
            path = cursor > 0 ? "\(base)?after=\(cursor)" : base
        }
        defer {
            if detailGen == gen && detailKind == kind && detailId == id {
                detailLoading = false
            }
        }
        guard let r = try? await api.get(path), detailGen == gen, detailKind == kind && detailId == id else { return }
        if kind == "thread", let row = r["thread"] as? [String: Any], let updated = ThreadInfo(json: row) {
            upsertThread(updated)
        } else if kind == "worker", let row = r["worker"] as? [String: Any], let updated = WorkerInfo(json: row) {
            upsertWorker(updated)
        } else if kind == "session" {
            if let row = r["session"] as? [String: Any], let updated = SessionInfo(json: row) {
                upsertSession(updated)
            }
            let reach = jsonStr(r, "reach")
            detailReach = reach.isEmpty ? nil : reach
            let via = jsonStr(r, "via")
            detailVia = via.isEmpty ? nil : via
            if let live = r["live"] as? [String: Any] {
                detailLiveTool = jsonStr(live, "tool")
                detailLiveWhat = jsonStr(live, "what")
                detailLiveLines = (live["lines"] as? [String]) ?? []
            } else {
                detailLiveTool = nil
                detailLiveWhat = nil
                detailLiveLines = []
            }
        }
        let evs = (r["events"] as? [[String: Any]]) ?? []
        let serverReset = (r["reset"] as? Bool) ?? false
        applyDetailEvents(evs, reset: reset || serverReset || kind == "session")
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
        postDetailPending(kind: kind, id: id, pending: pending)
    }

    func retryDetailPending(kind: String, id: String, _ pending: PendingMessage) {
        if let idx = detailPending.firstIndex(where: { $0.id == pending.id }) {
            detailPending[idx].failed = false
        }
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
                let encodedImages: [[String: String]] = pending.imageData.compactMap { encodePhotoPayload($0) }
                var body: [String: Any] = ["text": pending.text]
                if !encodedImages.isEmpty { body["images"] = encodedImages }
                if !uploadedIds.isEmpty { body["files"] = uploadedIds }
                _ = try await api.post(path, body)
                if detailKind == kind && detailId == id {
                    await refreshDetail(reset: false)
                }
            } catch {
                if let idx = detailPending.firstIndex(where: { $0.id == pending.id }) {
                    detailPending[idx].failed = true
                }
            }
        }
    }

    func stopDetail(kind: String, id: String) {
        let path = kind == "thread" ? "api/threads/\(Api.escape(id))/stop" : "api/workers/\(Api.escape(id))/stop"
        Task { _ = try? await api.post(path) }
    }

    func loadWorkerMetrics(id: String) async {
        if let r = try? await api.get("api/workers/\(Api.escape(id))/metrics"), detailId == id {
            detailMetrics = r
        }
    }

    func workerTune(id: String, model: String, effort: String) async -> String? {
        do {
            _ = try await api.post("api/workers/\(Api.escape(id))/tune", ["model": model, "effort": effort])
            await refreshDetail(reset: false)
            return nil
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
        let action = archived ? "archive" : "unarchive"
        Task {
            do {
                _ = try await api.post("api/workers/\(Api.escape(id))/\(action)")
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
            allWorkers = list.compactMap(WorkerInfo.init)
            workers = (allWorkers ?? []).filter { !$0.archived }
        }
    }

    func refreshThreads(includeArchived: Bool = false) async {
        let path = includeArchived ? "api/threads?archived=1" : "api/threads"
        if let r = try? await api.get(path) {
            if includeArchived {
                let list = (r["list"] as? [[String: Any]]) ?? (r["threads"] as? [[String: Any]]) ?? []
                allThreads = list.compactMap(ThreadInfo.init)
                if let n = (r["archived"] as? NSNumber)?.intValue {
                    threadsArchived = max(0, n)
                }
            } else {
                applyThreads(r)
            }
        }
    }

    @discardableResult
    func createThread(text: String, quoteId: Int64 = 0, quoteText: String = "") async -> ThreadInfo? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        var body: [String: Any] = ["text": trimmed]
        if quoteId > 0 { body["quote_id"] = quoteId }
        if !quoteText.isEmpty { body["quote"] = quoteText }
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
            return .success(jsonStr(r, "summary"))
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
            _ = try await api.post("api/threads/\(Api.escape(id))/tune", ["model": model])
            await refreshDetail(reset: false)
            return nil
        } catch {
            return "Couldn't change model."
        }
    }

    func threadShikigami(id: String, name: String, cwd: String, model: String, effort: String, task: String) async -> String? {
        do {
            _ = try await api.post("api/threads/\(Api.escape(id))/shikigami", [
                "name": name, "cwd": cwd, "model": model, "effort": effort, "task": task,
            ])
            await refreshDetail(reset: false)
            showToast("Summoned \(name)")
            return nil
        } catch {
            return "Couldn't make this a shikigami."
        }
    }

    func setThreadArchived(id: String, archived: Bool) {
        let action = archived ? "archive" : "unarchive"
        Task {
            do {
                _ = try await api.post("api/threads/\(Api.escape(id))/\(action)")
                await refreshThreads(includeArchived: true)
                await refreshThreads(includeArchived: false)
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
    }

    private func upsertWorker(_ row: WorkerInfo) {
        if let idx = workers.firstIndex(where: { $0.id == row.id }) {
            workers[idx] = row
        } else if !row.archived {
            workers.insert(row, at: 0)
        }
    }

    private func upsertSession(_ row: SessionInfo) {
        if let idx = sessions.firstIndex(where: { $0.pid == row.pid }) {
            sessions[idx] = row
        } else {
            sessions.insert(row, at: 0)
        }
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
            detailLastEventId = 0
            detailGapAt = 0
            detailLog = ChatLog(lane: "c")
            for e in evs {
                let eid = jsonInt64(e, "id")
                if eid > detailLastEventId { detailLastEventId = eid }
                clearMatchingDetailPending(for: e, exactOnly: true)
                detailLog.add(e)
            }
            detailItems = detailLog.items
            return
        }
        guard !evs.isEmpty else { return }
        var byId: [Int64: Int] = [:]
        for (idx, existing) in detailRawEvents.enumerated() {
            let eid = jsonInt64(existing, "id")
            if eid > 0 { byId[eid] = idx }
        }
        var fresh: [[String: Any]] = []
        var replaced = false
        var outOfOrder = false
        for e in evs {
            clearMatchingDetailPending(for: e, exactOnly: false)
            let eid = jsonInt64(e, "id")
            if eid > 0, let pos = byId[eid] {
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
                    byId[eid] = detailRawEvents.count
                }
                detailRawEvents.append(e)
                fresh.append(e)
            }
        }
        if outOfOrder {
            detailRawEvents.sort { jsonInt64($0, "id") < jsonInt64($1, "id") }
        }
        if outOfOrder || replaced {
            detailLog = ChatLog(lane: "c")
            for e in detailRawEvents { detailLog.add(e) }
        } else {
            for e in fresh { detailLog.add(e) }
        }
        detailItems = detailLog.items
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

    private func sendPresence(focused: Bool) {
        guard phase == .open, isAuthenticated else { return }
        let currentApi = api
        let view = currentPresenceView
        Task { _ = try? await currentApi.post("api/presence", ["view": view, "focused": focused]) }
    }

    // MARK: - Chat Actions

    /// Scales an image down to max 1568 px and encodes JPEG 0.85 as raw base64 (server rejects data-URL prefixes).
    private func encodePhotoPayload(_ data: Data) -> [String: String]? {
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
        guard let jpeg = target.jpegData(compressionQuality: 0.85) else { return nil }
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
        chatDraft = ""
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
        postChatPending(pending)
    }

    func retryPending(_ pending: PendingMessage) {
        if let idx = pendingMessages.firstIndex(where: { $0.id == pending.id }) {
            pendingMessages[idx].failed = false
        }
        postChatPending(pending)
    }

    func dismissPending(_ id: String) {
        pendingMessages.removeAll { $0.id == id }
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
                let encodedImages: [[String: String]] = pending.imageData.compactMap { encodePhotoPayload($0) }
                var body: [String: Any] = [
                    "text": pending.text,
                    "cid": pending.id,
                    "images": encodedImages,
                    "files": uploadedIds,
                ]
                if let reply = pending.reply { body["reply"] = reply.id }
                _ = try await api.post("api/send", body)
            } catch {
                if let idx = pendingMessages.firstIndex(where: { $0.id == pending.id }) {
                    pendingMessages[idx].failed = true
                }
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
            taskBoard = TaskBoard(json: r)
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

    func refreshWatches() async {
        if let r = try? await api.get("api/watches"), let list = r["watches"] as? [[String: Any]] {
            watches = list.compactMap(WatchRule.init)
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

    func downloadExport() async throws -> URL {
        let (data, response) = try await api.bytes("api/export")
        let suggested = response.suggestedFilename ?? "\(Brand.slug(brand))-export.jsonl.gz"
        let url = URL.temporaryDirectory.appendingPathComponent(suggested)
        try data.write(to: url, options: .atomic)
        return url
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
        guard phase == .open, isAuthenticated, let deviceToken = pendingPushToken else { return }
        #if DEBUG
        let sandbox = true
        #else
        let sandbox = false
        #endif
        let body = PushNote.registration(deviceToken: deviceToken, sandbox: sandbox)
        let currentApi = api
        Task { _ = try? await currentApi.post("api/devices/push", body) }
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
