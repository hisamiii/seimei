package com.hisamiowo.seimei

import android.app.Activity
import android.app.Application
import android.content.ActivityNotFoundException
import android.content.ContentValues
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.graphics.drawable.AnimatedImageDrawable
import android.net.Uri
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.UserNotAuthenticatedException
import android.util.Log
import android.util.LruCache
import android.webkit.MimeTypeMap
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.core.content.FileProvider
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONException
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.ProviderException
import java.util.Base64

enum class Phase { Pair, Locked, Ready }

/** Text and files another app handed over through the share sheet. */
data class Shared(val text: String, val uris: List<Uri>)

class Seimei(app: Application) : BaseSeimeiModel<Prefs>(app, Prefs(app)) {
    private val storedBoard = viewModelScope.async(Dispatchers.IO) { if (prefs.device != null) store.read(Store.TASKS) else null }
    private var boardSave: Job? = null

    var phase by mutableStateOf(if (prefs.device != null && DeviceKey.exists()) Phase.Locked else Phase.Pair)
        private set
    var authBusy by mutableStateOf(false)
        private set
    var authError by mutableStateOf<String?>(null)
    /** The server being paired with: the server step's answer, the built-in one, or the last one paired. */
    var pairServer by mutableStateOf(prefs.server.ifEmpty { null })
    var serverError by mutableStateOf<String?>(null)
    /** What the server step's field starts with: the saved server, or the one Change went back from. */
    var lastServer = prefs.server

    var themeMode by mutableStateOf(prefs.themeMode)
        private set
    var accent by mutableStateOf(prefs.accent)
        private set
    var flavor by mutableStateOf(prefs.flavor)
        private set

    private fun applyHello(hello: JSONObject?) {
        val parsed = parseHarnesses(hello)
        if (parsed.map.isNotEmpty()) harnesses = parsed.map
        if (parsed.default.isNotEmpty()) defaultHarness = parsed.default
        if (parsed.thread.isNotEmpty()) threadHarness = parsed.thread
    }

    /** Refreshes server-provided theme defaults and harness capabilities after a live config save. */
    fun refreshServerMeta() {
        viewModelScope.launch {
            runCatching { api.get("api/auth/me") }.getOrNull()?.let { r ->
                setServerTheme(r.optJSONObject("theme"))
            }
            runCatching { api.get("api/hello") }.getOrNull()?.let(::applyHello)
        }
    }

    var awaySince by mutableStateOf<Long?>(null)
        private set
    var harnesses by mutableStateOf<Map<String, HarnessCaps>>(emptyMap())
        private set
    var defaultHarness by mutableStateOf("")
        private set
    var threadHarness by mutableStateOf("")
        private set

    fun modelsFor(row: JSONObject, thread: Boolean = false): List<String> =
        harnessModels(row, harnesses, (if (thread) threadHarness else "").ifEmpty { defaultHarness }.ifEmpty { harness })
    fun effortsFor(row: JSONObject, thread: Boolean = false): List<String> =
        harnessEfforts(row, harnesses, (if (thread) threadHarness else "").ifEmpty { defaultHarness }.ifEmpty { harness })
    /** Which of the two the chat tab shows: "c" (chat) or "t" (trajectory). */
    var lane by mutableStateOf("c")
    /** The screen has moved off its rest (the chat off its end, a list off its top): the top bar fills. */
    var lifted by mutableStateOf(false)
    /** Where each chat lane was left: first row, its offset, and whether the reader was following the end. */
    val laneSpot = HashMap<String, Triple<Int, Int, Boolean>>()
    /** The task board (tasks.rs): {"tasks": [...], "projects": [...]}, the kept copy until the server sends it. */
    var board by mutableStateOf<JSONObject?>(null)
    /** Board sections opened or shut by hand (project name -> open); the rest follow their default. */
    var boardOpen by mutableStateOf(try { JSONObject(prefs.boardOpen) } catch (e: JSONException) { JSONObject() })
        private set
    /** The message of seimei's or the card that the next send answers (a swipe, or "Reply in chat"). */
    var replyTo by mutableStateOf<ReplyTo?>(null)
        private set
    /** Set by a reply: the composer takes the focus and opens the keyboard, then clears it. */
    var focusComposer by mutableStateOf(false)
    /** A row to scroll to and flash, by key, in the lane on screen. */
    var goto by mutableStateOf<String?>(null)
    var hasOlder by mutableStateOf(false)
        private set
    var loadingOlder by mutableStateOf(false)
        private set
    /** Today per harness and per session, seimei's and the user's own (api/usage/today). */
    var usageToday by mutableStateOf<JSONObject?>(null)
        private set
    /** The Usage tab's harness: "all" or one harness key. */
    var usageHarness by mutableStateOf(prefs.usageHarness)
        private set
    /** Every shikigami, finished ones from days ago too; fetched while the Agents tab shows. */
    var allWorkers by mutableStateOf<List<JSONObject>?>(null)
        private set
    var tab by mutableStateOf("chat")
        private set
    /** The line TalkBack reads (one polite live region): a card that arrives, a reply, a card that settles. */
    var said by mutableStateOf("")

    private fun spoken(ev: JSONObject): String? = when (ev.str("type")) {
        "assistant" -> "$brand replied"
        "approval" -> {
            val who = ev.str("who").let { if (it.isEmpty() || it == "seimei") brand else it }
            when (ev.str("action")) {
                "question" -> "$who asked a question"
                "secret" -> "$who requested a secret"
                else -> "$who wants to ${ev.str("target").ifEmpty { ev.str("action") }}"
            }
        }
        "approval_done" -> when (ev.str("outcome")) { "approved" -> "Allowed"; "denied" -> "Denied"; else -> "Canceled" }
        "worker" -> when (ev.str("event")) {
            "asking" -> "${ev.str("name")} asks: ${firstSentence(ev.str("text"))}"
            "done" -> "${ev.str("name")} finished"
            "failed" -> "${ev.str("name")} failed"
            else -> null
        }
        else -> null
    }

    override fun tell(text: String, retry: (() -> Unit)?) {
        if (retry != null) {
            undo = retry
            snackAction = "Retry"
        }
        snack = text
    }

    /** What the snack's Undo does, set together with snack. */
    var undo: (() -> Unit)? = null
    /** The label of the snackbar's action that runs undo. */
    var snackAction = "Undo"
    /** The heights of what holds the bottom edge (the composer and navigation bar; a page's composer): snackbars sit above it. */
    var barPx by mutableStateOf(0)
    var pageBarPx by mutableStateOf(0)
    /** The Archived list is open, and what it is searched for. */
    var archOpen by mutableStateOf(false)
    var archQuery by mutableStateOf("")

    /** An event the chat should scroll to (a tapped "reply ready"), once it has loaded. */
    var focus by mutableStateOf<Long?>(null)
    /** seimei's chat messages that came while the chat was not on screen. */
    var unread by mutableStateOf(0)

    var threadArchOpen by mutableStateOf(false)
    var threadArchQuery by mutableStateOf("")
    /** Whether the chat itself is in front of the user: its tab, no page over it, the app on screen. */
    val chatInView get() = tab == "chat" && page == null && foreground
    var attachments by mutableStateOf<List<Attachment>>(emptyList())
        private set

    private var firstId = 0L
    private var backgroundSince = 0L
    private val imageCacheKb = (Runtime.getRuntime().maxMemory() / 1024L / 8L).toInt().coerceIn(16_384, 49_152)
    private val images = object : LruCache<String, ImageBitmap>(imageCacheKb) {
        override fun sizeOf(key: String, value: ImageBitmap): Int =
            maxOf(1, value.asAndroidBitmap().allocationByteCount / 1024)
    }
    private var allFetched = 0L
    private var tasksStale = true
    private var lastSavedBoard: String? = null

    override val policy = StreamPolicy(maxChatEvents = 800)
    override val isReady get() = phase == Phase.Ready
    override val clientName = "phone"
    override fun currentView() = when {
        page?.kind == "session" -> "session"
        page != null -> "page"
        else -> tab
    }
    override fun asrScreen() = if (page != null) "agents" else tab
    override fun onPresenceView(view: String) { Push.onChat = view == "chat"; if (view == "chat") Push.cancel(getApplication(), "reply") }
    override fun onBrandChanged(brand: String) = Push.syncChannels(getApplication())
    override fun onServerThemeChanged() { themeMode = prefs.themeMode; accent = prefs.accent }
    override fun onSpeedChanged(speed: Double) { CallService.call?.changeSpeed(speed) }
    override fun onStreamOpen() {
        awaySince = null
        tasksStale = true
        if (tab == "tasks") ensureBoard()
    }
    override suspend fun onBeforeRestore() {
        if (board == null) {
            board = storedBoard.await()
            lastSavedBoard = board?.toString()
        }
    }
    override fun onHistoryMeta(r: JSONObject) { if (r.has("harnesses")) applyHello(r) }
    override fun onHistoryLoaded() = shown()
    override fun onChatReset() {
        firstId = 0
        hasOlder = false
    }
    override fun onChatTrimmed(firstKeptId: Long) {
        if (firstKeptId > 0L) {
            firstId = firstKeptId
            hasOlder = firstId > 1L
        }
    }
    override fun onExtraStreamEvent(type: String, ev: JSONObject) { if (type == "tasks") takeBoard(ev) }
    override fun onWorkersTaken() { if (tab == "agents") refreshAll() }
    override fun onThreadsTaken(moved: Boolean) { if (tab == "threads" && (threadArchOpen || moved)) loadThreads() }
    override fun onThreadViewed(pg: Page) = seenSoon(pg)
    override fun onPageClosed() { if (tab == "chat") unread = 0; presence() }

    override fun onConnectStart(scope: CoroutineScope, began: Long): Job {
        awaySince = null
        // Quiet reconnect: only call the server away if it does not answer within the grace period.
        return scope.launch { delay(GRACE); if (!online && awaySince == null) awaySince = began }
    }

    override fun onStreamError(e: Exception): Boolean? =
        if (e is HttpError && e.code == 401) { lock(); false } else null

    override fun onStreamDisconnected(wasOnline: Boolean, began: Long) {
        if (wasOnline) awaySince = System.currentTimeMillis()
        else if (awaySince == null) awaySince = began
    }

    override fun onChatEvent(ev: JSONObject) {
        if (firstId == 0L && ev.has("id")) {
            firstId = ev.getLong("id")
            hasOlder = firstId > 1
        }
        val type = ev.str("type")
        // The partner's finished turn takes the place of its live line.
        if (type == "voice" && ev.str("who") == "partner") CallService.call?.clearSaying()
        // A card answered here withdraws its notification at once, without waiting for the server's cancel.
        if (type == "approval_done") Push.settled(getApplication(), ev.str("aid"))
        if (System.currentTimeMillis() / 1000.0 - ev.optDouble("t", 0.0) < 60) spoken(ev)?.let { said = it }
        // The chat dot is for the conversation; the trajectory keeps its own count.
        if (!chatInView && !ev.inTraj() && type in setOf("assistant", "approval", "worker", "image", "file", "artifact")) unread++
    }

    // ---------- pairing and login ----------

    /** The server step: is this address seimei? Asks its public hello, which says nothing else. */
    fun checkServer(typed: String) {
        if (authBusy) return
        serverError = null
        val a = when (val a = address(typed)) {
            is Address.Bad -> return run { serverError = a.why }
            is Address.Ok -> a
        }
        authBusy = true
        viewModelScope.launch {
            val notSeimei = "${a.shown} is not a $brand server."
            try {
                val hello = Api(a.url).get("api/hello")
                if (hello.has("seimei")) {
                    if (hello.has("name")) applyBrand(hello.optString("name"))
                    setServerTheme(hello.optJSONObject("theme"))
                    applyHello(hello)
                    pairServer = a.url
                    authError = null
                } else serverError = notSeimei
            } catch (e: HttpError) {
                // 421: seimei, but its config names another address; a browser login would fail the same way.
                serverError = if (e.code == 421) "Address mismatch. Use the server's configured origin URL." else notSeimei
            } catch (e: JSONException) {
                serverError = notSeimei
            } catch (e: IOException) {
                serverError = "Can't reach ${a.shown}."
            } finally {
                authBusy = false
            }
        }
    }

    /** Back to the server step. */
    fun changeServer() {
        lastServer = pairServer.orEmpty()
        pairServer = null
        authError = null
    }

    /**
     * Pairs with a code from the web page, or with the password: then the phone logs in as the page would, asks for a code and ends that session.
     * Either way the phone keeps only its own key.
     */
    fun pair(activity: Activity, name: String, code: String = "", password: String = "") {
        val server = pairServer ?: return
        if (authBusy) return
        authBusy = true
        authError = null
        viewModelScope.launch {
            api = Api(server)
            try {
                val guard = keyGuard(activity)
                forgetConversations()
                val claimCode = if (password.isEmpty()) code else {
                    try {
                        api.postAsPage("api/auth/password", JSONObject().put("password", password))
                    } catch (e: HttpError) {
                        if (e.code != 401) throw e
                        val wait = runCatching { JSONObject(e.body).optInt("wait") }.getOrDefault(0)
                        authError = if (wait > 0) "Too many attempts. Try again in ${wait}s." else "Incorrect password."
                        return@launch
                    }
                    api.postAsPage("api/devices/pair").getString("code")
                }
                val pub = withContext(Dispatchers.Default) { DeviceKey.create(guard) }
                val r = api.post("api/devices/claim", JSONObject().put("code", claimCode).put("name", name.trim()).put("public_key", pub))
                prefs.server = server
                prefs.keyGuard = guard
                prefs.device = r.getString("device")
                api.endPageSession()
                phase = Phase.Locked
                authBusy = false
                unlock(activity)
            } catch (e: HttpError) {
                DeviceKey.delete()
                authError = when (e.code) {
                    401 -> "Invalid or expired code."
                    // The Origin check: the address typed is not the one in the server's config.
                    403 -> "Address mismatch. Use the server's configured origin URL."
                    else -> "Request failed (HTTP ${e.code})."
                }
            } catch (e: JSONException) {
                DeviceKey.delete()
                authError = "Unexpected response from server."
            } catch (e: IOException) {
                DeviceKey.delete()
                authError = "Can't reach ${server.substringAfter("://")}."
            } catch (e: GeneralSecurityException) {
                DeviceKey.delete()
                authError = "Couldn't create device key."
            } catch (e: ProviderException) {
                DeviceKey.delete()
                authError = "Couldn't create device key."
            } finally {
                withContext(NonCancellable) { api.endPageSession() }
                authBusy = false
            }
        }
    }

    fun unlock(activity: Activity) {
        if (authBusy || phase != Phase.Locked) return
        authBusy = true
        authError = null
        viewModelScope.launch {
            try {
                val device = prefs.device ?: return@launch unpaired(null)
                val nonce = try {
                    api.post("api/devices/challenge", JSONObject().put("device", device)).getString("nonce")
                } catch (e: HttpError) {
                    if (e.code == 401) return@launch unpaired("This phone was unpaired on the server. Pair it again with a new code.")
                    throw e
                }
                val guard = prefs.keyGuard
                val unlocked = try {
                    when (guard) {
                        KeyGuard.Fingerprint -> fingerprint(activity, DeviceKey.signer(), brand)
                        KeyGuard.ScreenLock -> {
                            // Before the prompt, so a removed screen lock leads to pairing again, not to a prompt that cannot work.
                            try {
                                DeviceKey.signer()
                            } catch (e: UserNotAuthenticatedException) {
                            }
                            screenLock(activity, brand)
                        }
                        KeyGuard.Open -> Unlock.Ok(DeviceKey.signer())
                    }
                } catch (e: KeyPermanentlyInvalidatedException) {
                    return@launch unpaired(guard.invalidated)
                }
                val ready = when (unlocked) {
                    is Unlock.Ok -> unlocked.signer
                    Unlock.Cancelled -> return@launch
                    is Unlock.Failed -> {
                        authError = unlocked.why
                        return@launch
                    }
                }
                val sig = DeviceKey.sign(ready, nonce)
                val r = api.post("api/devices/login", JSONObject().put("device", device).put("nonce", nonce).put("signature", sig))
                api.token = r.getString("token")
                Push.live = api
                phase = Phase.Ready
                start()
                registerPush()
                checkUpdate()
                pendingShare?.let { pendingShare = null; applyShare(it) }
            } catch (e: HttpError) {
                authError = "Sign-in failed (HTTP ${e.code})."
            } catch (e: IOException) {
                authError = "Can't reach server."
            } catch (e: GeneralSecurityException) {
                authError = "Couldn't sign in with device key."
            } finally {
                authBusy = false
            }
        }
    }

    /**
     * The lock screen's other way in: seimei's password, as the web page logs in.
     * That session stands in for the phone's key until the app locks again; the key and the pairing stay as they are.
     */
    fun passwordLogin(password: String) {
        if (authBusy || phase != Phase.Locked || password.isEmpty()) return
        authBusy = true
        authError = null
        viewModelScope.launch {
            try {
                api.postAsPage("api/auth/password", JSONObject().put("password", password))
                Push.live = api
                phase = Phase.Ready
                registerPush()
                start()
                checkUpdate()
                pendingShare?.let { pendingShare = null; applyShare(it) }
            } catch (e: HttpError) {
                val wait = runCatching { JSONObject(e.body).optInt("wait") }.getOrDefault(0)
                authError = when {
                    e.code == 401 && wait > 0 -> "Too many attempts. Try again in ${wait}s."
                    e.code == 401 -> "Incorrect password."
                    e.code == 403 -> "Address mismatch. Use the server's configured origin URL."
                    else -> "Sign-in failed (HTTP ${e.code})."
                }
            } catch (e: IOException) {
                authError = "Couldn't reach the server"
            } finally {
                authBusy = false
            }
        }
    }

    /** The test's outcome, shown in the sheet itself: a snack would sit behind it. */
    var pushTest by mutableStateOf<String?>(null)

    /** The Notifications sheet's test: the server sends one through whatever this phone registered. */
    fun testPush() {
        pushTest = "Sending…"
        viewModelScope.launch {
            pushTest = try {
                api.post("api/devices/push/test")
                "Sent"
            } catch (e: HttpError) {
                if (e.code == 409) "This phone has no notifications registered yet" else "The server said: ${e.message}"
            } catch (e: IOException) {
                "Couldn't reach the server"
            }
        }
    }

    /** Tells the server how to reach this phone (Firebase, a push app, or the background connection). */
    fun registerPush() = launchIo { Delivery.register(getApplication(), api, prefs) }

    private fun unpaired(why: String?) {
        Delivery.forget(getApplication(), prefs)
        DeviceKey.delete()
        prefs.device = null
        applyBrand(null)
        setServerTheme(null)
        api.token = null
        Push.live = null
        phase = Phase.Pair
        authError = why
        forgetConversations()
    }

    /** No copies of conversations stay on a phone that is not paired (or pairs with another server). */
    private fun forgetConversations() {
        firstId = 0
        hasOlder = false
        board = null
        resetChatState()
        viewModelScope.launch(Dispatchers.IO) { store.clear() }
    }

    /** Logged out from the menu: the lock screen waits for a tap, even for a key that nothing guards. */
    var loggedOut by mutableStateOf(false)
        private set

    /** Menu, then Log out: the app locks; the device key or the password lets the user back in. */
    fun logOut() = lock(byHand = true)

    private fun lock(byHand: Boolean = false) {
        loggedOut = byHand
        clearLive()
        stream?.cancel()
        stopPagePoll()
        api.closeStream()
        api.token = null
        viewModelScope.launch(NonCancellable) { api.endPageSession() }
        Push.live = null
        online = false
        phase = Phase.Locked
    }

    fun setTheme(name: String? = null, mode: String? = null, accent: String? = null, flavor: String? = null) {
        if (name != null) { prefs.theme = name; theme = name }
        if (mode != null) { prefs.themeMode = mode; themeMode = mode }
        if (accent != null) { prefs.accent = accent; this.accent = accent }
        if (flavor != null) { prefs.flavor = flavor; this.flavor = flavor }
    }

    /** Hands the server this phone's wallpaper seed, so the web page's Material You matches it.
     * Only when it changed: a new wallpaper restarts the app's screen, which comes back through here. */
    private fun sendSeed() {
        val seed = wallpaperSeed(getApplication()) ?: return
        if (seed == prefs.seedSent) return
        viewModelScope.launch {
            try {
                api.post("api/theme", JSONObject().put("seed", seed))
                prefs.seedSent = seed
            } catch (e: Exception) {
                Log.w("seimei", "could not send the wallpaper seed: $e")
            }
        }
    }

    // ---------- foreground and the stream ----------

    fun onStart() {
        foreground = true
        CallService.call?.trackLevels = true
        if (chatInView) unread = 0
        Push.visible = true
        Push.lockAt = Long.MAX_VALUE
        // Anything pushed while away is on screen now.
        Push.clear(getApplication<Application>())
        installAllowed = Updater.canInstall(getApplication())
        if (phase != Phase.Ready) return
        if (System.currentTimeMillis() - lastCheck > UPDATE_CHECK_INTERVAL_MS) checkUpdate()
        // Back after a while away: lock again.
        if (backgroundSince > 0 && System.currentTimeMillis() - backgroundSince > LOCK_AFTER) return lock()
        connect()
        wakePage()
        sendSeed()
    }

    fun onStop() {
        foreground = false
        CallService.call?.trackLevels = false
        Push.visible = false
        backgroundSince = System.currentTimeMillis()
        Push.lockAt = backgroundSince + LOCK_AFTER
        flushBoard()
        suspendTransport()
    }

    private fun start() {
        if (foreground) {
            connect()
            wakePage()
        }
        sendSeed()
    }

    /** Try now, on the away block: reconnect at once instead of at the next backoff step. */
    fun retryNow() = connect()

    private fun shown() {
        firstId = events.firstOrNull()?.optLong("id") ?: 0
        hasOlder = firstId > 1
        rebuild()
    }

    private val olderLock = Mutex()

    fun loadOlder() {
        if (loadingOlder || !hasOlder) return
        viewModelScope.launch {
            if (!olderLock.tryLock()) return@launch
            try {
                olderPage(200)
            } finally {
                olderLock.unlock()
            }
        }
    }

    /** Up to `limit` more of the chat, from before its first event. Caller holds `olderLock`. */
    private suspend fun olderPage(limit: Int) {
        if (!hasOlder) return
        loadingOlder = true
        try {
            val evs = api.get("api/history?before=$firstId&limit=$limit").getJSONArray("events")
            if (evs.length() > 0) {
                events.addAll(0, List(evs.length()) { evs.getJSONObject(it) })
                firstId = events[0].optLong("id")
                rebuild()
            }
            hasOlder = evs.length() > 0 && firstId > 1
        } catch (_: IOException) {
        } finally {
            loadingOlder = false
        }
    }

    // ---------- chat | trajectory ----------

    fun showLane(l: String, key: String? = null) {
        lane = l
        goto = key
        tab = when (l) {
            "t" -> "trajectory"
            "k" -> "tasks"
            else -> "chat"
        }
        if (l == "k") ensureBoard()
        if (l == "c" && page == null) unread = 0
        presence()
    }

    /** A swipe on a message of seimei's or a card, or "Reply in chat" in the trajectory: the next send answers it. */
    fun replyIn(r: ReplyTo) {
        replyTo = r
        focusComposer = true
        showLane("c")
    }

    fun cancelReply() {
        replyTo = null
    }

    // ---------- the task board ----------

    private fun takeBoard(b: JSONObject) {
        val moved = b.optInt("archived") != board?.optInt("archived")
        val snap = b.toString()
        board = b
        tasksStale = false
        if (taskArchOpen && moved) loadTaskArch()
        if (snap == lastSavedBoard) return
        boardSave?.cancel()
        boardSave = viewModelScope.launch {
            delay(1200)
            val cur = board?.toString() ?: return@launch
            if (cur == lastSavedBoard) return@launch
            lastSavedBoard = cur
            withContext(Dispatchers.IO + NonCancellable) { store.write(Store.TASKS, cur) }
        }
    }

    private fun flushBoard() {
        if (boardSave?.isActive != true) return
        boardSave?.cancel()
        boardSave = null
        val snap = board?.toString() ?: return
        if (snap == lastSavedBoard) return
        lastSavedBoard = snap
        viewModelScope.launch(Dispatchers.IO + NonCancellable) { store.write(Store.TASKS, snap) }
    }

    /** Refreshes the task board lazily when the Tasks lane opens after a reconnect. */
    private fun ensureBoard() {
        if (!tasksStale || !online) return
        tasksStale = false
        loadBoard()
    }

    private fun loadBoard() = launchIo { takeBoard(api.get("api/tasks")) }

    /** The user ticks one of their own items off, or back on; shown at once, confirmed by the board that follows. */
    fun tick(id: String, done: Boolean, offerUndo: Boolean = true) {
        val b = board ?: return
        val shown = JSONObject(b.toString())
        shown.optJSONArray("tasks").objects().firstOrNull { it.str("id") == id }?.let {
            it.put("state", if (done) "done" else "open").put("done_at", if (done) System.currentTimeMillis() / 1000.0 else JSONObject.NULL)
        }
        board = shown
        viewModelScope.launch {
            try {
                api.post("api/tasks/${id.removePrefix("#")}/tick", JSONObject().put("done", done))
                if (offerUndo) {
                    undo = { tick(id, !done, false) }
                    snack = if (done) "Task done" else "Task reopened"
                }
                if (taskArchOpen) loadTaskArch()
            } catch (e: IOException) {
                snack = errorOf(e)
                loadBoard()
            }
        }
    }

    /** The task archive: done items older than a day, newest first, as the server last sent them. */
    var taskArch by mutableStateOf<List<JSONObject>>(emptyList())
    var taskArchOpen by mutableStateOf(false)
    var taskArchQuery by mutableStateOf("")

    fun loadTaskArch() = launchIo { taskArch = api.get("api/tasks/archive").optJSONArray("tasks").objects() }

    fun toggleProject(name: String, open: Boolean) {
        boardOpen = JSONObject(boardOpen.toString()).put(name, open)
        prefs.boardOpen = boardOpen.toString()
    }

    // ---------- tabs ----------

    fun show(t: String) {
        tab = t
        when (t) {
            "chat" -> {
                lane = "c"
                if (page == null) unread = 0
            }
            "trajectory" -> lane = "t"
            "tasks" -> {
                lane = "k"
                ensureBoard()
            }
            "agents" -> refreshAll(force = true)
            "threads" -> {
                threadArchOpen = false
                loadThreads()
            }
            "watches" -> loadWatches()
            "files" -> loadGallery()
            "usage" -> refreshCost()
        }
        presence()
    }

    // ---------- shikigami and sessions ----------

    private fun refreshAll(force: Boolean = false) {
        val now = System.currentTimeMillis()
        if (!force && now - allFetched < 2000) return
        allFetched = now
        launchIo {
            val all = api.get("api/workers").getJSONArray("workers").objects()
            allWorkers = all
            val gone = all.filter { it.optBoolean("archived") }.map { Store.pageKey("worker", it.str("id")) }
            withContext(Dispatchers.IO) { gone.forEach(store::drop) }
        }
    }

    fun openWorker(id: String) = openPage("worker", id)

    fun openThread(id: String) = openPage("thread", id)

    fun openSession(pid: Long) = openPage("session", pid.toString())

    /** A shikigami's run so far, for its details: priced on the server when asked, not with every page load. */
    fun loadMetrics(pg: Page) {
        if (pg.kind == "worker") launchIo { pg.metrics = api.get("api/workers/${pg.id}/metrics").optJSONObject("metrics") }
    }

    // ---------- side threads ----------

    /** A new side thread, from the top bar or about a message of seimei's: a page with no thread yet, until the first send. */
    fun openDraft(quote: ReplyTo? = null) {
        opening++
        stopPagePoll()
        val row = JSONObject().put("name", "").put("state", "new")
        if (quote != null) row.put("quote", JSONObject().put("id", quote.id).put("text", quote.text))
        page = Page("thread", "").also { it.row = row }
        presence()
    }

    private var seenJob: Job? = null

    /** What the user saw of an open thread, told to the server a moment later: its unread count and its pushes go by it. */
    private fun seenSoon(pg: Page) {
        seenJob?.cancel()
        seenJob = viewModelScope.launch {
            delay(800)
            if (page !== pg || !foreground || pg.id.isEmpty()) return@launch
            try {
                api.post("api/threads/${pg.id}/seen", JSONObject().put("last", pg.last))
            } catch (_: IOException) {
            }
        }
    }

    /** The thread's row after an action of the user's: its page and the lists take it. */
    fun threadRow(row: JSONObject) {
        val id = row.str("id")
        fun put(list: List<JSONObject>) = list.map { if (it.str("id") == id) it.merged(row) else it }
        threads = put(threads)
        allThreads = allThreads?.let(::put)
        page?.takeIf { it.kind == "thread" && it.id == id }?.let {
            it.row = it.row.merged(row)
            markPageDirty(it)
        }
    }

    /** The send sheet's draft: the thread's summary of itself. */
    suspend fun threadSummary(id: String): Result<String> = try {
        Result.success(api.post("api/threads/$id/summary").str("text"))
    } catch (e: IOException) {
        Result.failure(IOException(errorOf(e)))
    }

    /** Send to seimei: the text goes into the chat as the user's message, tagged with the thread; null when it went. */
    suspend fun threadPost(id: String, text: String): String? = try {
        api.post("api/threads/$id/post", JSONObject().put("text", text))
        undo = { closePage(); show("chat") }
        snackAction = "Show"
        snack = "Sent to $brand"
        null
    } catch (e: IOException) {
        errorOf(e)
    }

    suspend fun threadTune(id: String, model: String): String? = try {
        threadRow(api.post("api/threads/$id/tune", JSONObject().put("model", model)))
        null
    } catch (e: IOException) {
        errorOf(e)
    }

    /** Make this a shikigami: a summon with the thread's text as context; the thread is read-only after. */
    suspend fun threadShikigami(id: String, body: JSONObject): String? = try {
        val r = api.post("api/threads/$id/shikigami", body)
        r.optJSONObject("thread")?.let(::threadRow)
        val worker = r.str("worker")
        undo = { openWorker(worker) }
        snackAction = "Open"
        snack = "Summoned ${r.str("name")}"
        null
    } catch (e: IOException) {
        errorOf(e)
    }

    // ---------- watches and search ----------

    fun panelAction(panelId: String, actionId: String, itemId: String = "") {
        viewModelScope.launch {
            try {
                api.post("api/panels/$panelId/$actionId", if (itemId.isNotEmpty()) JSONObject().put("id", itemId) else JSONObject())
                if (panelId == "watches" && actionId == "remove") {
                    watches = watches.filter { it.str("id") != itemId }
                    snack = "Removed"
                }
                loadWatches()
            } catch (e: HttpError) {
                if (e.code == 404 && panelId == "watches" && actionId == "remove" && itemId.isNotEmpty()) {
                    removeWatchLegacy(itemId)
                } else snack = errorOf(e)
            } catch (e: IOException) {
                snack = errorOf(e)
            }
        }
    }

    private suspend fun removeWatchLegacy(id: String) {
        try {
            api.post("api/watches/$id/remove")
            watches = watches.filter { it.str("id") != id }
            snack = "Removed"
        } catch (e: IOException) {
            snack = errorOf(e)
        }
    }

    fun removeWatch(id: String) = panelAction("watches", "remove", id)

    /** Retries a failed worker by sending a follow-up turn. */
    fun workerRetry(id: String) {
        viewModelScope.launch {
            try {
                api.post("api/workers/$id/send", JSONObject().put("text", "Please retry.").put("files", org.json.JSONArray()))
                snack = "Retrying"
            } catch (e: IOException) {
                snack = errorOf(e)
            }
        }
    }

    // ---------- search (api/search) ----------

    /** The Search tab's query as typed. */
    var searchQuery by mutableStateOf("")
    /** The hits so far, newest first, for the query `searched` ("" before the first answer), and whether older ones are left. */
    var searchHits by mutableStateOf<List<JSONObject>>(emptyList())
        private set
    var searched by mutableStateOf("")
        private set
    var searchMore by mutableStateOf(false)
        private set
    var searching by mutableStateOf(false)
        private set
    private var searchRun = 0

    /** Searches the history for `q` afresh, or with `more` for the matches before the last hit. */
    fun search(q: String, more: Boolean = false) {
        val run = ++searchRun
        if (q.isBlank()) {
            searched = ""
            searchHits = emptyList()
            searchMore = false
            searching = false
            return
        }
        // The exact time, so the next page starts right after the last hit.
        val before = if (more) searchHits.lastOrNull()?.let { java.math.BigDecimal.valueOf(it.optDouble("t")).toPlainString() } else null
        searching = true
        viewModelScope.launch {
            try {
                val r = api.get("api/search?q=" + java.net.URLEncoder.encode(q, "UTF-8") + (before?.let { "&before=$it" } ?: ""))
                if (run != searchRun) return@launch
                val hits = r.optJSONArray("hits").objects()
                searchHits = if (before != null) searchHits + hits else hits
                searchMore = r.optBoolean("more")
                searched = q
            } catch (e: IOException) {
                if (run == searchRun) snack = errorOf(e)
            } finally {
                if (run == searchRun) searching = false
            }
        }
    }

    /** A search hit: the chat at its message (earlier pages load until it is in), or the page of its side thread or shikigami. */
    fun openHit(h: JSONObject) {
        when (h.str("in")) {
            "thread" -> openThread(h.str("log"))
            "worker" -> openWorker(h.str("log"))
            else -> viewModelScope.launch {
                val id = h.optLong("id")
                olderLock.withLock {
                    while (hasOlder && firstId > id) {
                        val was = firstId
                        olderPage(minOf(firstId - id + 20, 1000L).toInt())
                        if (firstId == was) break
                    }
                }
                show("chat")
                showLane(if (h.str("lane") == "t") "t" else "c", "e$id")
            }
        }
    }

    private fun fileMeta(uri: Uri): Pair<String, Long> = try {
        getApplication<Application>().contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst()) (c.getString(0) ?: "file") to (if (c.isNull(1)) -1L else c.getLong(1)) else null
        }
    } catch (e: Exception) {
        null
    } ?: ("file" to -1L)

    /** Photos and files for the page: each uploads to the server at once, and the message names it by path. */
    fun pageAttach(uris: List<Uri>, mimeHint: String? = null, hold: Any? = null) {
        val pg = page ?: return
        val cr = getApplication<Application>().contentResolver
        for (uri in uris) {
            if (pg.files.size >= MAX_FILES) break
            val (rawName, size) = fileMeta(uri)
            val mime = cr.getType(uri)?.takeIf { it.isNotEmpty() } ?: mimeHint.orEmpty()
            val name = nameWithExt(rawName, mime)
            if (size > MAX_FILE) {
                pg.note = "$name is larger than 50 MB."
                continue
            }
            val isImage = mime in PICTURES || mime.startsWith("image/") || name.lowercase().endsWith(".gif")
            val isGif = mime == "image/gif" || name.lowercase().endsWith(".gif")
            // Keyboard content URIs carry short-lived read grants: copy bytes up front when a hold token is passed.
            val doc = Attachment.Doc(name, null, gif = isGif)
            pg.files = pg.files + doc
            doc.job = viewModelScope.launch {
                try {
                    val bytes = if (hold != null || isImage) {
                        val b = withContext(Dispatchers.IO) {
                            cr.openInputStream(uri)?.use { it.readBytes() } ?: throw IOException("cannot read $name")
                        }
                        if (b.size.toLong() > MAX_FILE) throw IOException("$name is larger than 50 MB.")
                        if (isImage) doc.preview = withContext(Dispatchers.Default) { decodePreview(b) }
                        if (isGifBytes(b)) {
                            doc.name = nameWithExt(rawName, "image/gif")
                            doc.gif = isGif || isAnimatedGif(b)
                        }
                        b
                    } else null
                    val id = if (bytes != null) {
                        api.upload(doc.name) { bytes.inputStream() }.str("id")
                    } else {
                        withContext(Dispatchers.IO) { cr.openInputStream(uri)?.close() ?: throw IOException("cannot read $name") }
                        api.upload(doc.name) { cr.openInputStream(uri) ?: throw IOException("cannot read $name") }.str("id")
                    }
                    doc.id = id
                } catch (e: SecurityException) {
                    pg.files = pg.files - doc
                    pg.note = "Can't read ${doc.name}."
                } catch (e: IOException) {
                    pg.files = pg.files - doc
                    pg.note = "Couldn't upload ${doc.name}: ${errorOf(e)}"
                } finally {
                    doc.uploading = false
                    // Keep the IME content token referenced until the read finishes.
                    hold?.hashCode()
                }
            }
        }
    }

    fun pageDetach(d: Attachment.Doc) {
        val pg = page ?: return
        pg.files = pg.files - d
        d.job?.cancel()
    }

    /** Attaches a recorded voice note WAV to the active chat or agent page composer (zero ASR). */
    override fun onVoiceNote(target: String, wav: ByteArray) {
        val name = "voice-note.wav"
        if (target == "chat") {
            if (attachments.count { it is Attachment.Doc } >= MAX_FILES) return
            val doc = Attachment.Doc(name)
            attachments = attachments + doc
            doc.job = viewModelScope.launch {
                try {
                    doc.id = api.upload(name) { wav.inputStream() }.str("id")
                } catch (e: IOException) {
                    attachments = attachments - doc
                    chat.local("Couldn't upload $name: ${errorOf(e)}")
                    publish()
                } finally {
                    doc.uploading = false
                }
            }
            return
        }
        val pg = page?.takeIf { it.chatKey == target } ?: return
        if (pg.files.size >= MAX_FILES) return
        val doc = Attachment.Doc(name)
        pg.files = pg.files + doc
        doc.job = viewModelScope.launch {
            try {
                doc.id = api.upload(name) { wav.inputStream() }.str("id")
            } catch (e: IOException) {
                pg.files = pg.files - doc
                pg.note = "Couldn't upload $name: ${errorOf(e)}"
            } finally {
                doc.uploading = false
            }
        }
    }

    /** Hides a finished shikigami or an idle session from the list, or brings it back; nothing is stopped. */
    fun setArchived(a: Agent, on: Boolean, offerUndo: Boolean = true) {
        val path = "api/${a.kind}s/${a.id}/archive"
        // Shown at once; the server's listing follows.
        showArchived(a, on)
        if (on && page?.let { it.kind == a.kind && it.id == a.id } != true) viewModelScope.launch(Dispatchers.IO) { store.drop(Store.pageKey(a.kind, a.id)) }
        if (offerUndo) {
            undo = { setArchived(a, !on, false) }
            snack = "${if (on) "Archived" else "Unarchived"} ${a.name}"
        }
        viewModelScope.launch {
            // Refused or unreachable: the list goes back to what the server has, as the page's does.
            val failed = try {
                api.post(path, JSONObject().put("archived", on))
                null
            } catch (e: HttpError) {
                runCatching { JSONObject(e.body).optString("error") }.getOrNull()?.ifEmpty { null } ?: "Couldn't ${if (on) "archive" else "unarchive"} ${a.name}"
            } catch (e: IOException) {
                "Couldn't reach the server"
            }
            if (failed != null) {
                showArchived(a, !on)
                undo = null
                snack = failed
            }
        }
    }

    private fun showArchived(a: Agent, on: Boolean) {
        fun flag(list: List<JSONObject>, key: String) = list.map { if (it.optString(key) == a.id) it.merged(JSONObject().put("archived", on)) else it }
        when (a.kind) {
            "worker" -> {
                workers = flag(workers, "id")
                allWorkers = allWorkers?.let { flag(it, "id") }
            }
            "thread" -> {
                threads = flag(threads, "id")
                allThreads = allThreads?.let { flag(it, "id") }
            }
            else -> sessions = flag(sessions, "pid")
        }
        page?.takeIf { it.kind == a.kind && it.id == a.id }?.let {
            it.row = it.row.merged(JSONObject().put("archived", on))
            markPageDirty(it)
        }
    }

    /** A shikigami's question that went stale: its card settles as done, and nothing reaches the shikigami. */
    fun workerSettle(id: String) = launchIo { api.post("api/workers/$id/settle") }

    /** The Change sheet: a new effort, model or permission mode for a shikigami; null when it took. */
    suspend fun workerTune(pg: Page, body: JSONObject): String? = try {
        pg.row = pg.row.merged(api.post("api/workers/${pg.id}/tune", body))
        markPageDirty(pg)
        loadMetrics(pg)
        null
    } catch (e: HttpError) {
        // The server says why as {"error": ...}; the page shows that line too.
        runCatching { JSONObject(e.body).optString("error") }.getOrNull()?.ifEmpty { null }
            ?: e.body.trim().take(200).ifEmpty { "Request failed (HTTP ${e.code})." }
    } catch (_: IOException) {
        "Can't reach server."
    }

    /** Opens the shikigami in a terminal on the server; null when it worked, else why not. */
    suspend fun workerLaptop(id: String): String? = try {
        api.post("api/workers/$id/laptop")
        null
    } catch (e: IOException) {
        errorOf(e)
    }

    /** Take over (a shikigami goes on as the user's own session) or Hand off (a session becomes a shikigami once its chat card is approved). */
    fun handoff(pg: Page) {
        val worker = pg.kind == "worker"
        viewModelScope.launch {
            try {
                api.post(if (worker) "api/workers/${pg.id}/release" else "api/sessions/${pg.id}/adopt")
                if (worker) {
                    closePage()
                    snack = "Moved ${pg.row.str("name")} to your terminal."
                } else snack = "Approve the handoff card in Chat."
            } catch (e: IOException) {
                snack = errorOf(e)
            }
        }
    }

    // ---------- usage ----------

    fun refreshCost(force: Boolean = false) = throttledCost(force = force) {
        coroutineScope {
            val uJob = async { runCatching { api.get(if (force) "api/usage?refresh=1" else "api/usage") }.getOrNull() }
            val cJob = async { runCatching { api.get("api/cost") }.getOrNull() }
            val tJob = async { runCatching { api.get("api/usage/today") }.getOrNull() }
            uJob.await()?.let { if (it.optString("type") == "usage") usage = it }
            cJob.await()?.let { if (it.has("all")) cost = it }
            tJob.await()?.let { if (it.optString("type") == "usage_today") usageToday = it }
        }
    }

    fun pickHarness(key: String) { usageHarness = key; prefs.usageHarness = key }

    // ---------- actions ----------

    /** The talk button: a hands-free call with the voice partner (docs/voice.md), which goes on in [CallService]. */
    fun startCall() = CallService.start(getApplication(), api, voiceSpeed)

    fun send() = sendChat(attachments, replyTo) {
        attachments = emptyList()
        replyTo = null
        if (lane != "c") lane = "c"
    }

    /** Moves a failed pending message back into the composer so the user can edit or resend it. */
    fun editPending(p: Pending) {
        pending.remove(p)
        if (p.text.isNotEmpty()) {
            edit(if (draft.isBlank()) p.text else "$draft\n${p.text}")
        }
        val keep = p.sending.filter { it !is Attachment.Doc || it.id != null }
        if (keep.isNotEmpty()) attachments = attachments + keep
        if (replyTo == null && p.reply != null) replyTo = p.reply
        focusComposer = true
    }

    fun interrupt(onFail: () -> Unit = {}) {
        viewModelScope.launch {
            try {
                api.post("api/interrupt")
            } catch (e: IOException) {
                snack = errorOf(e)
                onFail()
            }
        }
    }

    /** A secret card's value, in its own POST: landed gets null once saved (or answered elsewhere), else the reason it was refused. */
    fun giveSecret(aid: String, value: String, landed: (String?) -> Unit) {
        viewModelScope.launch {
            try {
                api.post("api/approvals/$aid/secret", JSONObject().put("value", value))
                landed(null)
            } catch (e: IOException) {
                // 409: answered elsewhere or expired, the event stream settles the card.
                if (e is HttpError && e.code == 409) return@launch landed(null)
                landed(errorOf(e))
            }
        }
    }

    /** Deletes a secret's file from Settings; done runs after, to list them again. */
    fun deleteSecret(name: String, done: () -> Unit) {
        viewModelScope.launch {
            try {
                api.post("api/secrets/$name/delete")
            } catch (e: IOException) {
                // 404: already gone
                if (!(e is HttpError && e.code == 404)) snack = "Couldn't delete $name: ${errorOf(e)}"
            }
            done()
        }
    }

    fun attach(uris: List<Uri>) = attachImages(uris, mimeHint = null, hold = null)

    /** GIFs, stickers and images inserted from the keyboard or pasted into the chat composer. */
    fun attachFromKeyboard(uris: List<Uri>, mimeHint: String?, hold: Any?) = attachImages(uris, mimeHint, hold)

    private fun attachImages(uris: List<Uri>, mimeHint: String?, hold: Any?) {
        val cr = getApplication<Application>().contentResolver
        viewModelScope.launch {
            try {
                for (uri in uris) {
                    val (rawName, size) = fileMeta(uri)
                    if (size > MAX_FILE) {
                        chat.local("$rawName is larger than 50 MB.")
                        publish()
                        continue
                    }
                    try {
                        val raw = withContext(Dispatchers.IO) {
                            cr.openInputStream(uri)?.use { it.readBytes() } ?: throw IOException("cannot read")
                        }
                        if (raw.size.toLong() > MAX_FILE) {
                            chat.local("$rawName is larger than 50 MB.")
                            publish()
                            continue
                        }
                        val mime = cr.getType(uri)?.takeIf { it.isNotEmpty() } ?: mimeHint.orEmpty()
                        val animatedGif = isAnimatedGif(raw)
                        if (animatedGif) {
                            val name = nameWithExt(rawName, "image/gif")
                            val preview = withContext(Dispatchers.Default) { decodePreview(raw) }
                            // Animated GIFs are never flattened to static JPEG: keep small ones inline and upload large ones.
                            if (raw.size <= MAX_MODEL_BYTES && preview != null && attachments.count { it is Attachment.Photo } < MAX_IMAGES) {
                                attachments = attachments + Attachment.Photo(Base64.getEncoder().encodeToString(raw), preview, gif = true)
                            } else if (attachments.count { it is Attachment.Doc } < MAX_FILES) {
                                uploadBytes(name, raw, preview, gif = true)
                            }
                        } else {
                            if (attachments.count { it is Attachment.Photo } >= MAX_IMAGES) break
                            attachments = attachments + withContext(Dispatchers.Default) { prepare(raw, mime) }
                        }
                    } catch (e: Exception) {
                        chat.local("Couldn't read that image")
                        publish()
                    }
                }
            } finally {
                // Keep the IME content token alive until every URI stream has been read.
                hold?.hashCode()
            }
        }
    }

    private fun uploadBytes(name: String, raw: ByteArray, preview: ImageBitmap?, gif: Boolean) {
        val doc = Attachment.Doc(name, preview, gif = gif)
        attachments = attachments + doc
        doc.job = viewModelScope.launch {
            try {
                doc.id = api.upload(name) { raw.inputStream() }.str("id")
            } catch (e: IOException) {
                attachments = attachments - doc
                val why = (e as? HttpError)?.let { try { JSONObject(it.body).str("error") } catch (x: JSONException) { "" } }
                chat.local("Couldn't upload $name" + if (why.isNullOrEmpty()) "" else ": $why")
                publish()
            } finally {
                doc.uploading = false
            }
        }
    }

    fun detach(a: Attachment) {
        attachments = attachments - a
        if (a is Attachment.Doc) a.job?.cancel()
    }

    /** Files from the system picker: real pictures go the photo way, anything else uploads as it is. */
    fun attachFiles(uris: List<Uri>) {
        val cr = getApplication<Application>().contentResolver
        val pictures = mutableListOf<Uri>()
        for (uri in uris) {
            val (name, size) = fileMeta(uri)
            val mime = cr.getType(uri).orEmpty()
            val isPicture = mime in PICTURES || name.lowercase().endsWith(".gif")
            if (isPicture && attachments.count { it is Attachment.Photo } + pictures.size < MAX_IMAGES) {
                pictures += uri
                continue
            }
            if (attachments.count { it is Attachment.Doc } >= MAX_FILES) break
            if (size > MAX_FILE) {
                chat.local("$name is larger than 50 MB.")
                publish()
                continue
            }
            val isGif = mime == "image/gif" || name.lowercase().endsWith(".gif")
            val doc = Attachment.Doc(name, null, gif = isGif)
            attachments = attachments + doc
            doc.job = viewModelScope.launch {
                try {
                    // Open it here first: a share whose read grant is gone fails with a message, not mid-upload.
                    withContext(Dispatchers.IO) { cr.openInputStream(uri)?.close() ?: throw IOException("cannot read $name") }
                    doc.id = api.upload(name) { cr.openInputStream(uri) ?: throw IOException("cannot read $name") }.str("id")
                } catch (e: SecurityException) {
                    attachments = attachments - doc
                    chat.local("Can't read $name. Share it again from the source app.")
                    publish()
                } catch (e: IOException) {
                    attachments = attachments - doc
                    val why = (e as? HttpError)?.let { try { JSONObject(it.body).str("error") } catch (x: JSONException) { "" } }
                    chat.local("Couldn't upload $name" + if (why.isNullOrEmpty()) "" else ": $why")
                    publish()
                } finally {
                    doc.uploading = false
                }
            }
        }
        if (pictures.isNotEmpty()) attach(pictures)
    }

    // ---------- sharing from other apps ----------

    /** What another app shared, held until the unlock when the app was locked. */
    private var pendingShare: Shared? = null

    /** Shared text joins the draft and shared files the attachments; nothing goes out until the user taps Send. */
    fun share(s: Shared) {
        show("chat")
        if (phase == Phase.Ready && (api.token != null || api.pageSession)) applyShare(s) else pendingShare = s
    }

    private fun applyShare(s: Shared) {
        if (s.text.isNotBlank()) edit(listOf(draft.trimEnd(), s.text.trim()).filter { it.isNotEmpty() }.joinToString("\n"))
        if (s.uris.isNotEmpty()) attachFiles(s.uris)
    }

    // ---------- app updates ----------

    /** A newer release on the server, or null. */
    var release by mutableStateOf<Release?>(null)
        private set
    var checking by mutableStateOf(false)
        private set
    var installAllowed by mutableStateOf(false)
        private set
    var about by mutableStateOf(false)
    private var lastCheck = 0L

    fun checkUpdate() {
        if (!Updater.enabled || checking) return
        checking = true
        lastCheck = System.currentTimeMillis()
        viewModelScope.launch {
            try {
                val a = api.get("api/app")
                val code = a.optInt("code")
                release = if (a.optBoolean("available") && code > BuildConfig.VERSION_CODE)
                    Release(a.str("version"), code, a.optLong("size")) else null
            } catch (e: IOException) {
            } catch (e: JSONException) {
            } finally {
                checking = false
            }
        }
    }

    fun installUpdate() {
        val r = release ?: return
        if (Updater.state is Updating.Downloading) return
        viewModelScope.launch { Updater.install(getApplication(), api, r) }
    }

    // ---------- files from the server ----------

    /** server file id -> its copy in Downloads. */
    private val saved = try { JSONObject(prefs.saved) } catch (e: JSONException) { JSONObject() }
    var saving by mutableStateOf(setOf<String>())
        private set
    var savedIds by mutableStateOf(saved.keys().asSequence().toSet())
        private set

    /** Downloads [apiPath] into Downloads/seimei via MediaStore, falling back to app Downloads + FileProvider on ROMs where MediaStore.Downloads fails. */
    private suspend fun saveDownload(name: String, apiPath: String): Uri {
        val app = getApplication<Application>()
        val cr = app.contentResolver
        val safeName = name.replace('/', '_').ifBlank { "download" }
        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, safeName)
            put(MediaStore.Downloads.MIME_TYPE, mimeOf(safeName))
            put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/seimei")
            put(MediaStore.Downloads.IS_PENDING, 1)
        }
        val msUri = try {
            withContext(Dispatchers.IO) { cr.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) }
        } catch (_: Exception) {
            null
        }
        if (msUri != null) {
            val out = try {
                withContext(Dispatchers.IO) { cr.openOutputStream(msUri) }
            } catch (_: Exception) {
                null
            }
            if (out != null) {
                try {
                    out.use { api.download(apiPath, it) }
                    withContext(Dispatchers.IO) {
                        cr.update(msUri, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
                    }
                    return msUri
                } catch (e: Exception) {
                    withContext(Dispatchers.IO + NonCancellable) {
                        try { cr.delete(msUri, null, null) } catch (_: Exception) {}
                    }
                    throw e
                }
            } else {
                withContext(Dispatchers.IO + NonCancellable) {
                    try { cr.delete(msUri, null, null) } catch (_: Exception) {}
                }
            }
        }
        val dir = withContext(Dispatchers.IO) {
            (app.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: File(app.filesDir, "downloads")).apply { mkdirs() }
        }
        var dest = File(dir, safeName)
        if (dest.exists()) {
            val base = safeName.substringBeforeLast('.', safeName)
            val ext = safeName.substringAfterLast('.', "").let { if (it.isEmpty() || base == safeName) "" else ".$it" }
            dest = File(dir, "${base}_${System.currentTimeMillis()}$ext")
        }
        try {
            withContext(Dispatchers.IO) { dest.outputStream() }.use { api.download(apiPath, it) }
            return FileProvider.getUriForFile(app, "${app.packageName}.files", dest)
        } catch (e: Exception) {
            withContext(Dispatchers.IO + NonCancellable) { dest.delete() }
            throw e
        }
    }

    /** First tap saves the file into Downloads/seimei; once there, a tap opens it in another app. Never opens on its own. */
    fun fileTap(f: FileRef) {
        if (f.id in saving) return
        val have = saved.optString(f.id).takeIf { it.isNotEmpty() }?.let(Uri::parse)
        if (have != null && exists(have)) {
            openFile(have, f)
            return
        }
        forget(f.id)
        saving = saving + f.id
        viewModelScope.launch {
            try {
                val uri = saveDownload(f.name, "api/uploads/${f.id}")
                saved.put(f.id, uri.toString())
                prefs.saved = saved.toString()
                savedIds = savedIds + f.id
            } catch (e: Exception) {
                if (e !is kotlinx.coroutines.CancellationException) {
                    val reason = (e.message ?: e.javaClass.simpleName).take(120)
                    chat.local(if ((e as? HttpError)?.code == 404) "${f.name} has expired on the server" else "Couldn't download ${f.name} ($reason)")
                    publish()
                }
            } finally {
                saving = saving - f.id
            }
        }
    }

    private fun forget(id: String) {
        if (saved.remove(id) != null) {
            prefs.saved = saved.toString()
            savedIds = savedIds - id
        }
    }

    private fun exists(uri: Uri) = try {
        getApplication<Application>().contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { it.count > 0 } == true
    } catch (e: Exception) {
        false
    }

    private fun openFile(uri: Uri, f: FileRef) {
        val view = Intent(Intent.ACTION_VIEW).setDataAndType(uri, mimeOf(f.name))
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        try {
            getApplication<Application>().startActivity(view)
        } catch (e: ActivityNotFoundException) {
            chat.local("No app on this phone opens ${f.name}. It's in Downloads/seimei.")
            publish()
        }
    }

    /** Decodes a small first-frame thumbnail for composer previews. */
    private fun decodePreview(raw: ByteArray, maxSide: Int = 256): ImageBitmap? = try {
        ImageDecoder.decodeBitmap(ImageDecoder.createSource(raw)) { dec, info, _ ->
            val k = maxOf(1, maxOf(info.size.width, info.size.height) / maxSide)
            dec.setTargetSize(maxOf(1, info.size.width / k), maxOf(1, info.size.height / k))
            dec.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        }.asImageBitmap()
    } catch (_: Exception) {
        null
    }

    /** The model reads static images up to 1568 px on the long side; animated GIFs bypass this and stay untouched. */
    private fun prepare(raw: ByteArray, mime: String): Attachment {
        val gif = isGifBytes(raw)
        if (gif && isAnimatedGif(raw) && raw.size <= MAX_MODEL_BYTES) {
            val preview = decodePreview(raw, 256)
                ?: ImageDecoder.decodeBitmap(ImageDecoder.createSource(raw)).asImageBitmap()
            return Attachment.Photo(Base64.getEncoder().encodeToString(raw), preview, gif = true)
        }
        var scaled = false
        val bmp = ImageDecoder.decodeBitmap(ImageDecoder.createSource(raw)) { dec, info, _ ->
            val side = maxOf(info.size.width, info.size.height)
            if (side > MAX_SIDE) {
                scaled = true
                val f = MAX_SIDE.toFloat() / side
                dec.setTargetSize((info.size.width * f).toInt(), (info.size.height * f).toInt())
            }
            dec.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        }
        val lossless = mime in setOf("image/png", "image/gif", "image/webp")
        val bytes = if (!scaled && lossless && raw.size <= 3_500_000) raw else ByteArrayOutputStream().also {
            val flat = Bitmap.createBitmap(bmp.width, bmp.height, Bitmap.Config.ARGB_8888)
            try {
                android.graphics.Canvas(flat).apply { drawColor(android.graphics.Color.WHITE); drawBitmap(bmp, 0f, 0f, null) }
                flat.compress(Bitmap.CompressFormat.JPEG, 85, it)
            } finally {
                flat.recycle()
            }
        }.toByteArray()
        val small = decodePreview(raw, 256)
        val preview = if (small != null) {
            bmp.recycle()
            small
        } else {
            bmp.asImageBitmap()
        }
        return Attachment.Photo(Base64.getEncoder().encodeToString(bytes), preview, gif = gif)
    }

    private suspend fun loadImage(key: String, apiPath: String, full: Boolean, cap: Int): ImageBitmap? {
        if (!full) images.get(key)?.let { return it }
        return try {
            val bytes = api.bytes(apiPath)
            val bmp = withContext(Dispatchers.Default) {
                ImageDecoder.decodeBitmap(ImageDecoder.createSource(bytes)) { dec, info, _ ->
                    val side = maxOf(info.size.width, info.size.height)
                    if (side > cap) {
                        val f = cap.toFloat() / side
                        dec.setTargetSize((info.size.width * f).toInt(), (info.size.height * f).toInt())
                    }
                }.asImageBitmap()
            }
            if (!full) images.put(key, bmp)
            bmp
        } catch (_: Exception) {
            null
        }
    }

    /** A picture from the server, fetched with the login token: the chat-sized thumbnail, kept in a small cache.
     * Or the original for the full-screen view, not cached since it can be big. */
    suspend fun image(name: String, full: Boolean = false): ImageBitmap? =
        loadImage(name, if (full) "api/files/$name" else "api/files/$name?w=thumb", full, if (full) 4096 else 2048)

    /** Pictures saved from the full-screen view this run, and the ones on their way. */
    var picturesSaved by mutableStateOf(setOf<String>())
        private set
    var picturesSaving by mutableStateOf(setOf<String>())
        private set

    /** Preview sheet for a tapped `file://` text link, and fullscreen lightbox for a local image path. */
    data class LocalPreview(
        val name: String,
        val path: String,
        val lines: List<String>,
        val start: Int = 0,
        val end: Int = 0,
        val truncated: Boolean = false,
        val error: String? = null,
    )

    var localPreview by mutableStateOf<LocalPreview?>(null)
    var localImageViewer by mutableStateOf<String?>(null)
    var openArtifact by mutableStateOf<ArtifactRef?>(null)

    suspend fun fetchArtifact(a: ArtifactRef): String =
        api.text(a.url.ifEmpty { "api/artifacts/${a.id}" })

    fun downloadArtifact(a: ArtifactRef) {
        val ext = if (a.kind == "svg") ".svg" else ".html"
        val clean = a.title.trim().replace(Regex("[^a-zA-Z0-9._ -]+"), "_").trimStart('.').ifEmpty { "artifact" }
        val fileName = if (clean.lowercase().endsWith(ext)) clean else "$clean$ext"
        val path = a.url.trimStart('/').ifEmpty { "api/artifacts/${a.id}" } + "?download=1"
        viewModelScope.launch {
            try {
                saveDownload(fileName, path)
                tell("Saved $fileName to Downloads", null)
            } catch (e: Exception) {
                if (e !is kotlinx.coroutines.CancellationException) {
                    val reason = (e.message ?: e.javaClass.simpleName).take(120)
                    tell("Couldn't download $fileName ($reason)", null)
                }
            }
        }
    }

    private fun localPathParam(path: String): String =
        java.net.URLEncoder.encode(path, "UTF-8").replace("+", "%20")

    fun openLocalFile(rawUri: String) {
        val target = parseFileUri(rawUri)
        if (target.path.isBlank()) return
        val fallbackName = target.path.substringAfterLast('/').ifEmpty { "file" }
        viewModelScope.launch {
            try {
                val r = api.get("api/local?path=${localPathParam(target.path)}")
                when (r.optString("kind")) {
                    "image" -> localImageViewer = r.optString("path", target.path)
                    "text" -> {
                        val arr = r.optJSONArray("lines")
                        val lines = if (arr != null) List(arr.length()) { arr.optString(it) } else emptyList()
                        localPreview = LocalPreview(
                            name = r.optString("name", fallbackName),
                            path = r.optString("path", target.path),
                            lines = lines,
                            start = target.start,
                            end = target.end,
                            truncated = r.optBoolean("truncated", false),
                        )
                    }
                    else -> downloadLocalFile(r.optString("path", target.path), r.optString("name", fallbackName), openAfter = true)
                }
            } catch (e: Exception) {
                if (e is kotlinx.coroutines.CancellationException) throw e
                val msg = when ((e as? HttpError)?.code) {
                    403 -> "Path is denied by server policy"
                    404 -> "File not found on host"
                    400 -> "Not a regular file"
                    else -> "Could not load file"
                }
                localPreview = LocalPreview(fallbackName, target.path, emptyList(), error = msg)
            }
        }
    }

    suspend fun localImage(path: String, full: Boolean = false): ImageBitmap? =
        loadImage(
            "local:$path",
            "api/local?raw=1${if (full) "" else "&w=thumb"}&path=${localPathParam(path)}",
            full,
            if (full) 4096 else 1600,
        )

    private fun saveToPictures(key: String, displayName: String, mimeName: String, apiPath: String, onError: () -> Unit) {
        if (key in picturesSaving || key in picturesSaved) return
        picturesSaving = picturesSaving + key
        val cr = getApplication<Application>().contentResolver
        viewModelScope.launch {
            val values = ContentValues().apply {
                put(MediaStore.Images.Media.DISPLAY_NAME, displayName)
                put(MediaStore.Images.Media.MIME_TYPE, mimeOf(mimeName))
                put(MediaStore.Images.Media.RELATIVE_PATH, Environment.DIRECTORY_PICTURES + "/seimei")
                put(MediaStore.Images.Media.IS_PENDING, 1)
            }
            var uri: Uri? = null
            try {
                uri = withContext(Dispatchers.IO) { cr.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values) } ?: throw IOException("no Pictures")
                val out = withContext(Dispatchers.IO) { cr.openOutputStream(uri) } ?: throw IOException("cannot write")
                out.use { api.download(apiPath, it) }
                withContext(Dispatchers.IO) { cr.update(uri, ContentValues().apply { put(MediaStore.Images.Media.IS_PENDING, 0) }, null, null) }
                picturesSaved = picturesSaved + key
            } catch (e: Exception) {
                uri?.let { withContext(Dispatchers.IO + NonCancellable) { cr.delete(it, null, null) } }
                if (e !is kotlinx.coroutines.CancellationException) onError()
            } finally {
                picturesSaving = picturesSaving - key
            }
        }
    }

    fun saveLocalPicture(path: String) {
        val fileName = path.substringAfterLast('/').ifEmpty { "image.png" }
        saveToPictures("local:$path", fileName, fileName, "api/local?raw=1&download=1&path=${localPathParam(path)}") {
            tell("Couldn't save $fileName", null)
        }
    }

    fun downloadLocalFile(path: String, name: String, openAfter: Boolean = false) {
        viewModelScope.launch {
            try {
                val uri = saveDownload(name, "api/local?raw=1&download=1&path=${localPathParam(path)}")
                if (openAfter) {
                    val view = Intent(Intent.ACTION_VIEW).setDataAndType(uri, mimeOf(name))
                        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
                    try {
                        getApplication<Application>().startActivity(view)
                    } catch (_: ActivityNotFoundException) {
                        tell("Saved $name to Downloads", null)
                    }
                } else {
                    tell("Saved $name to Downloads", null)
                }
            } catch (e: Exception) {
                if (e !is kotlinx.coroutines.CancellationException) {
                    val reason = (e.message ?: e.javaClass.simpleName).take(120)
                    tell("Couldn't download $name ($reason)", null)
                }
            }
        }
    }

    /** Saves the original into Pictures/seimei. */
    fun savePicture(name: String) {
        saveToPictures(name, "seimei-${name.take(8)}.${name.substringAfterLast('.')}", name, "api/files/$name") {
            chat.local("Couldn't save the picture")
            publish()
        }
    }

    companion object {
        const val GRACE = 8000L
        const val LOCK_AFTER = 5 * 60_000L
        const val MAX_SIDE = 1568
        const val MAX_IMAGES = 6
        const val MAX_FILES = 10
        const val MAX_MODEL_BYTES = 5 shl 20
        const val MAX_FILE = 50L shl 20
        val PICTURES = setOf("image/jpeg", "image/png", "image/webp", "image/gif")

        fun isGifBytes(raw: ByteArray): Boolean = raw.size >= 6 &&
            raw[0] == 'G'.code.toByte() && raw[1] == 'I'.code.toByte() && raw[2] == 'F'.code.toByte() &&
            raw[3] == '8'.code.toByte() && (raw[4] == '7'.code.toByte() || raw[4] == '9'.code.toByte()) &&
            raw[5] == 'a'.code.toByte()

        /** Returns true when [raw] is an animated GIF via Android's native ImageDecoder (minSdk 30). */
        fun isAnimatedGif(raw: ByteArray): Boolean = isGifBytes(raw) && runCatching {
            ImageDecoder.decodeDrawable(ImageDecoder.createSource(raw)) is AnimatedImageDrawable
        }.getOrDefault(false)

        /** Adds a matching image extension when a keyboard/content URI reports a bare display name like "file". */
        fun nameWithExt(name: String, mime: String): String {
            if ('.' in name) return name
            val ext = when (mime) {
                "image/gif" -> "gif"
                "image/webp" -> "webp"
                "image/png" -> "png"
                "image/jpeg" -> "jpg"
                else -> return name
            }
            return "${name.ifEmpty { "image" }}.$ext"
        }

        fun mimeOf(name: String) = MimeTypeMap.getSingleton()
            .getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "application/octet-stream"

        private const val UPDATE_CHECK_INTERVAL_MS = 12 * 3_600_000L
    }
}
