package com.hisamiowo.seimei

import android.app.Application
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.provider.Settings
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONException
import org.json.JSONObject
import java.io.IOException

/** The watch's one login, shared by the app and the notification actions: the key signs a fresh challenge whenever the token is gone. */
object Session {
    @Volatile
    var api: Api? = null
    private val lock = Mutex()

    /** Thrown when the server no longer knows this watch. */
    class Unpaired : IOException("unpaired")

    suspend fun login(ctx: Context, fresh: Boolean = false): Api = lock.withLock {
        val prefs = Prefs(ctx)
        api?.takeIf { !fresh && it.token != null && it.base == prefs.server.trimEnd('/') + "/" }?.let { return it }
        val device = prefs.device ?: throw Unpaired()
        val a = Api(prefs.server)
        val nonce = try {
            a.post("api/devices/challenge", JSONObject().put("device", device)).getString("nonce")
        } catch (e: HttpError) {
            if (e.code == 401) throw Unpaired()
            throw e
        }
        val sig = withContext(Dispatchers.Default) { WatchKey.sign(nonce) }
        a.token = a.post("api/devices/login", JSONObject().put("device", device).put("nonce", nonce).put("signature", sig)).getString("token")
        api = a
        a
    }
}

/** Where the watch is: the chat pages, or one of the screens laid over them (each swipes back to the one under it). */
sealed interface Screen {
    data object Home : Screen
    data object Drawer : Screen
    data object Agents : Screen
    data object Threads : Screen
    data object Watches : Screen
    data object Files : Screen
    data object Usage : Screen
    data object Settings : Screen
    data class Agent(val kind: String, val id: String) : Screen
}

enum class Phase { Pair, Ready }

class Model(app: Application) : BaseSeimeiModel<Prefs>(app, Prefs(app)) {
    var phase by mutableStateOf(if (prefs.device != null && WatchKey.exists()) Phase.Ready else Phase.Pair); private set
    var pairBusy by mutableStateOf(false); private set
    var pairError by mutableStateOf<String?>(null)
    var stack by mutableStateOf(listOf<Screen>(Screen.Home)); private set
    /** Which page of the home pager shows: 0 the chat, 1 the trajectory. */
    var homePage by mutableStateOf(0)
    var retry: (() -> Unit)? = null
    /** The assist gesture opened the app: the chat's mic starts as soon as the chat shows. */
    var dictateNow by mutableStateOf(false)
    /** The "seimei call" entry opened the app: the chat starts a call. */
    var callNow by mutableStateOf(false)

    private var inAmbient = false
    private var pushCheckedAt = 0L

    override val isReady get() = phase == Phase.Ready
    override val clientName = "watch"
    override val activeTransport get() = foreground && !inAmbient
    override val hasNetwork get() = !routed || network != null
    override val policy = StreamPolicy(
        deltaCoalesceMs = 66L, chatSaveDelayMs = 2500L, pageSaveDelayMs = 1500L,
        capsRefreshMs = 15 * 60_000L, maxBackoffMs = 60_000L, jitterBackoff = true,
        maxChatEvents = Store.CHAT_KEEP * 2, showPageBeforeFetch = true,
    )

    override fun tell(text: String, retry: (() -> Unit)?) { this.retry = retry; snack = text }
    override fun onPresenceView(view: String) { Notify.onChat = view == "chat" }
    override fun onSpeedChanged(speed: Double) { CallService.call?.changeSpeed(speed) }
    override suspend fun prepareStream(freshAuth: Boolean) { api = Session.login(getApplication(), freshAuth) }
    override fun onStreamOpen() { if (System.currentTimeMillis() - pushCheckedAt > policy.capsRefreshMs) registerPush() }
    override fun onChatEvent(ev: JSONObject) { if (ev.str("type") == "approval_done") Notify.settled(getApplication(), ev.str("aid")) }

    override fun currentView(): String = when (val top = stack.last()) {
        Screen.Home -> if (homePage == 0) "chat" else "trajectory"
        is Screen.Agent -> "page"
        else -> top.toString().lowercase()
    }

    override fun onStreamError(e: Exception): Boolean? = when (e) {
        is Session.Unpaired -> { snack = "This watch was unpaired on the server"; unpair(); false }
        is HttpError -> if (e.code == 401) true else null
        else -> null
    }

    // ---------- pairing ----------

    /** Pairs with a code from `seimei pair` (or the web page's Settings): the watch keeps only its own key. */
    fun pair(typedServer: String, code: String) {
        if (pairBusy) return
        val server = when (val a = address(typedServer.ifEmpty { prefs.server })) {
            is Address.Bad -> return run { pairError = a.why }
            is Address.Ok -> a.url
        }
        pairBusy = true
        pairError = null
        viewModelScope.launch {
            val a = Api(server)
            try {
                val pub = withContext(Dispatchers.Default) { WatchKey.create() }
                val ctx = getApplication<Application>()
                val name = Settings.Global.getString(ctx.contentResolver, Settings.Global.DEVICE_NAME) ?: android.os.Build.MODEL
                val r = a.post("api/devices/claim", JSONObject().put("code", code.trim().uppercase()).put("name", name).put("public_key", pub))
                prefs.server = server
                prefs.device = r.getString("device")
                withContext(Dispatchers.IO) { store.clear() }
                Session.api = null
                phase = Phase.Ready
                if (activeTransport) connect()
            } catch (e: HttpError) {
                WatchKey.delete()
                pairError = if (e.code == 401) "Wrong or expired code" else "The server said: ${e.message}"
            } catch (_: JSONException) {
                WatchKey.delete()
                pairError = "The server's answer made no sense"
            } catch (_: IOException) {
                WatchKey.delete()
                pairError = "Couldn't reach ${server.substringAfter("://").trimEnd('/')}"
            } finally {
                pairBusy = false
            }
        }
    }

    /** The server no longer knows this watch: back to pairing, with nothing of the old pairing kept. */
    private fun unpair() {
        stream?.cancel()
        api.closeStream()
        Session.api = null
        prefs.device = null
        applyBrand(null)
        setServerTheme(null)
        WatchKey.delete()
        resetChatState()
        viewModelScope.launch(Dispatchers.IO) { store.clear() }
        stack = listOf(Screen.Home)
        phase = Phase.Pair
    }

    fun pickTheme(name: String) { theme = name; prefs.theme = name }

    // ---------- foreground, ambient and network routing ----------

    // The route to the server: the phone's Bluetooth proxy, Wi-Fi or the watch's own LTE, as Wear OS picks the default network.
    private val cm = app.getSystemService(ConnectivityManager::class.java)
    private var network: Network? = null
    private var routed = false
    private val routes = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(n: Network) { viewModelScope.launch { reroute(n) } }
        override fun onLost(n: Network) { viewModelScope.launch { if (n == network) reroute(null) } }
    }

    init { cm.registerDefaultNetworkCallback(routes) }

    override fun onCleared() { cm.unregisterNetworkCallback(routes) }

    /**
     * A new route, or none: the stream over the old one would hang until its read timeout, so it goes now.
     * On a new route the stream opens again at once, without the backoff's wait.
     */
    private fun reroute(n: Network?) {
        val first = !routed
        routed = true
        if (n == network) return
        network = n
        Log.i("seimei", "route " + (n?.let { transport(cm.getNetworkCapabilities(it)) } ?: "none"))
        if (first) return
        api.dropConnections()
        if (n != null && activeTransport && isReady) connect()
    }

    fun onStart() {
        foreground = true
        Notify.visible = !inAmbient
        Notify.clear(getApplication())
        if (activeTransport && isReady) { connect(); wakePage() }
    }

    fun onStop() {
        foreground = false
        Notify.visible = false
        suspendTransport()
    }

    /** Entering Ambient/AOD suspends SSE and session polling so the watch radio can sleep while FCM handles urgent pushes. */
    fun onAmbient(ambient: Boolean) {
        if (inAmbient == ambient) return
        inAmbient = ambient
        if (ambient) {
            Notify.visible = false
            suspendTransport()
        } else if (foreground) {
            Notify.visible = true
            Notify.clear(getApplication())
            if (isReady) { connect(); wakePage() }
        }
    }

    // ---------- agent lists and navigation ----------

    /** The agents, as the phone's lists show them: shikigami that run or ask, and the user's sessions. */
    fun agents(): List<Agent> =
        (workers.filter { it.str("state") in ACTIVE }.map(::fromWorker) + sessions.map { fromSession(it, seen) }).filter { !it.archived }

    /** The agents the drawer names: what asks and works first, then the newest, finished shikigami too. */
    fun recentAgents(n: Int): List<Agent> {
        val all = (workers.filter { it.str("state") != "released" }.map(::fromWorker) + sessions.map { fromSession(it, seen) }).filter { !it.archived }
        val rank = mapOf("ask" to 0, "work" to 1)
        return all.sortedWith(compareBy<Agent> { rank[it.state] ?: 2 }.thenByDescending { it.since }).take(n)
    }

    fun push(s: Screen) {
        stack = stack + s
        when (s) {
            Screen.Threads -> loadThreads()
            Screen.Watches, Screen.Drawer -> loadWatches()
            Screen.Files -> loadGallery()
            Screen.Usage -> throttledCost { val r = api.get("api/cost"); if (r.has("all")) cost = r }
            is Screen.Agent -> openPage(s.kind, s.id)
            else -> {}
        }
        presence()
    }

    /** Opens [s] from the drawer: the drawer goes, so back leads to the chat. */
    fun go(s: Screen) {
        val pg = page
        if (pg != null && (s !is Screen.Agent || s.kind != pg.kind || s.id != pg.id)) closePage()
        stack = stack.filter { it == Screen.Home }
        if (s != Screen.Home) push(s) else presence()
    }

    fun back() {
        if (stack.size <= 1) return
        val top = stack.last()
        stack = stack.dropLast(1)
        if (top is Screen.Agent) closePage()
        presence()
    }

    fun open(a: Agent) = push(Screen.Agent(a.kind, a.id))

    fun pageShown(n: Int) { if (homePage != n) { homePage = n; presence() } }

    // ---------- voice, chat send and push ----------

    /** Starts a voice call (docs/voice.md), which goes on in the chat; at a cold start it logs in first. The caller has the microphone's permission. */
    fun startCall() {
        go(Screen.Home)
        homePage = 0
        if (CallService.call != null) return
        viewModelScope.launch {
            val a = try {
                Session.login(getApplication())
            } catch (_: IOException) {
                return@launch tell("Couldn't reach the server", ::startCall)
            } catch (_: JSONException) {
                return@launch tell("Couldn't reach the server", ::startCall)
            }
            CallService.start(getApplication(), a, voiceSpeed)
        }
    }

    fun send() = sendChat()

    fun retrySend(p: Pending) = retry(p)

    private fun registerPush() = launchIo {
        Notify.register(getApplication(), api, prefs)
        AdbRelay.ready(api)
        pushCheckedAt = System.currentTimeMillis()
    }
}
