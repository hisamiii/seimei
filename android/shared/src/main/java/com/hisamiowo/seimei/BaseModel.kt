package com.hisamiowo.seimei

import android.app.Application
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import java.io.IOException
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

const val DEFAULT_BRAND = "seimei"

fun normalizeBrand(raw: String?): String =
    (raw ?: "").filter { !it.isISOControl() }.trim().take(60).ifEmpty { DEFAULT_BRAND }

open class BasePrefs(ctx: Context, private val defaultServer: String) {
    protected val p = ctx.getSharedPreferences("seimei", Context.MODE_PRIVATE)
    open val allowMaterialYou: Boolean
        get() = true

    protected fun str(k: String): String? = p.getString(k, null)

    protected fun str(k: String, def: String): String = p.getString(k, null) ?: def

    protected fun put(k: String, v: String?) = p.edit().putString(k, v).apply()

    var brand: String
        get() = normalizeBrand(str("brand"))
        set(v) = put("brand", normalizeBrand(v))

    var server: String
        get() = str("server", defaultServer)
        set(v) = put("server", v)

    var device: String?
        get() = str("device")
        set(v) = put("device", v)

    var serverThemeJson: String?
        get() = str("serverTheme")
        set(v) = put("serverTheme", v)

    val serverTheme: JSONObject?
        get() = parseServerTheme(serverThemeJson)

    val customTheme: JSONObject?
        get() = serverTheme?.optJSONObject("custom")

    var theme: String
        get() =
            (str("theme")
                    ?: serverTheme?.optString("preset")?.takeIf {
                        it.isNotEmpty() && (allowMaterialYou || it != "material-you")
                    }
                    ?: "catppuccin")
                .let { if (it == CUSTOM_THEME && customTheme == null) "catppuccin" else it }
        set(v) = put("theme", v)

    var themeMode: String
        get() = str("themeMode") ?: serverTheme?.optString("mode")?.ifEmpty { null } ?: "system"
        set(v) = put("themeMode", v)

    var accent: String?
        get() = str("accent") ?: serverTheme?.optString("accent")?.ifEmpty { null }
        set(v) = put("accent", v)

    var flavor: String
        get() = str("flavor", "mocha")
        set(v) = put("flavor", v)

    var usageHarness: String
        get() = str("usageHarness", "all")
        set(v) = put("usageHarness", v)

    var draft: String
        get() = str("draft", "")
        set(v) = put("draft", v)

    var pushToken: String?
        get() = str("pushToken")
        set(v) = put("pushToken", v)

    var voiceSpeed: Double?
        get() = str("voiceSpeed")?.toDoubleOrNull()?.takeIf { it in Voice.SPEEDS }
        set(v) = put("voiceSpeed", v?.toString())

    var voiceEcho: Double?
        get() = str("voiceEcho")?.toDoubleOrNull()
        set(v) = put("voiceEcho", v?.toString())

    var seen: String
        get() = str("seen", "{}")
        set(v) = put("seen", v)
}

sealed interface Attachment {
    class Photo(val data: String, val preview: ImageBitmap, val gif: Boolean = false) : Attachment

    class Doc(name: String, preview: ImageBitmap? = null, gif: Boolean = false) : Attachment {
        var name by mutableStateOf(name)
        var preview by mutableStateOf(preview)
        var gif by mutableStateOf(gif)
        var id by mutableStateOf<String?>(null)
        var uploading by mutableStateOf(true)
        var job: Job? = null
    }
}

class Pending(
    val cid: String,
    val text: String,
    val sending: List<Attachment> = emptyList(),
    val reply: ReplyTo? = null,
    queued: Boolean = false,
) {
    var queued by mutableStateOf(queued)
    var failed by mutableStateOf(false)
    @Volatile internal var inflight = false
}

data class StreamPolicy(
    val deltaCoalesceMs: Long = 40L,
    val chatSaveDelayMs: Long = 1500L,
    val pageSaveDelayMs: Long = 1000L,
    val capsRefreshMs: Long = 10 * 60_000L,
    val maxBackoffMs: Long = 60_000L,
    val jitterBackoff: Boolean = true,
    val maxChatEvents: Int = Int.MAX_VALUE,
    val showPageBeforeFetch: Boolean = false,
)

private const val PAGE_DRAWN_MAX = Store.PAGE_KEEP * 3 / 2
private const val SEEN_CAP = 200

class Page(val kind: String, id: String) {
    var id by mutableStateOf(id)
    val key = "$kind:$id"
    val state = PageState()
    var row by state.row
    var items by state.items
    var ask by state.ask
    var live by state.live
    var reach by state.reach
    var via by state.via
    var note by state.note
    var draft by state.draft
    var files by state.files
    var details by state.details
    var stopping by state.stopping
    var metrics by state.metrics
    val sent
        get() = state.sent

    val chatKey
        get() =
            (when (kind) {
                "worker" -> "w:"
                "thread" -> "t:"
                else -> "s:"
            }) + id

    var chat = Chat()
        internal set

    var raw: List<JSONObject> = emptyList()
        internal set

    var last = 0L
        internal set

    internal var next: Long? = null
    internal var gapAt = 0L
    internal var poll: Job? = null
    internal var save: Job? = null
    internal var dirty = false
    internal val poke = Channel<Unit>(Channel.CONFLATED)
    private var drawn = 0
    private val byId = HashMap<String, Int>()

    fun reset() {
        state.reset()
        raw = emptyList()
        last = 0L
        next = null
        gapAt = 0L
        drawn = 0
        byId.clear()
        chat = Chat()
    }

    private fun reindex(list: List<JSONObject>) {
        byId.clear()
        list.forEachIndexed { i, e -> e.opt("id")?.toString()?.let { byId[it] = i } }
    }

    private fun redraw(list: List<JSONObject>) {
        raw = list.takeLast(Store.PAGE_KEEP)
        reindex(raw)
        chat = Chat()
        raw.forEach(chat::add)
        drawn = raw.size
    }

    private fun finish(added: List<JSONObject>, reset: Boolean = false): Boolean {
        for (e in if (reset) raw else added) if (
            e.str("type") == "user" && e.str("from_worker").isEmpty() && sent.isNotEmpty()
        ) {
            val cid = e.str("cid")
            val txt = e.str("text")
            val hit =
                (if (cid.isNotEmpty()) sent.firstOrNull { it.cid == cid } else null)
                    ?: if (txt.isNotEmpty()) sent.firstOrNull { it.text == txt }
                    else if ((e.optJSONArray("files")?.length() ?: 0) > 0)
                        sent.firstOrNull { it.sending.isNotEmpty() }
                    else null
            if (hit != null) sent.remove(hit)
        }
        for (e in added) if (e.opt("id") is Number) last = maxOf(last, e.getLong("id"))
        items = chat.items.toList()
        return true
    }

    fun take(evs: List<JSONObject>, reset: Boolean): Boolean {
        if (reset) {
            last = 0L
            gapAt = 0L
            redraw(evs)
            return finish(evs, reset = true)
        }
        if (evs.isEmpty()) return false
        if (byId.isEmpty() && raw.isNotEmpty()) reindex(raw)
        val merged = raw.toMutableList()
        val fresh = ArrayList<JSONObject>()
        var replaced = false
        for (e in evs) {
            val id = e.opt("id")?.toString()
            val pos = id?.let(byId::get)
            if (pos != null && pos < merged.size) {
                val prev = merged[pos]
                if (
                    e.str("text") != prev.str("text") ||
                        e.str("summary") != prev.str("summary") ||
                        e.str("command") != prev.str("command")
                ) {
                    merged[pos] = e
                    replaced = true
                }
            } else {
                if (id != null) byId[id] = merged.size
                merged.add(e)
                fresh.add(e)
            }
        }
        if (fresh.isEmpty() && !replaced) return false
        val outOfOrder =
            kind != "session" && fresh.any { it.opt("id") is Number && it.getLong("id") < last }
        if (outOfOrder)
            redraw(
                merged.sortedBy { if (it.opt("id") is Number) it.getLong("id") else Long.MAX_VALUE }
            )
        else if (replaced || drawn + fresh.size > PAGE_DRAWN_MAX) redraw(merged)
        else {
            val trimmed = merged.size > Store.PAGE_KEEP
            raw = if (trimmed) merged.takeLast(Store.PAGE_KEEP).also(::reindex) else merged
            fresh.forEach(chat::add)
            drawn += fresh.size
        }
        return finish(fresh)
    }
}

abstract class BaseSeimeiModel<P : BasePrefs>(app: Application, val prefs: P) :
    AndroidViewModel(app), Dictation.Host {
    protected val store = Store(app.noBackupFilesDir)
    private val storedChat =
        viewModelScope.async(Dispatchers.IO) {
            if (prefs.device != null) store.read(Store.CHAT) else null
        }
    override var api = Api(prefs.server)
        protected set

    override val scope
        get() = viewModelScope

    val conn = ConnectionState()
    val chatState = ChatState().apply { draft.value = prefs.draft }
    val agents =
        AgentState().apply {
            seen.value =
                try {
                    JSONObject(prefs.seen)
                } catch (_: JSONException) {
                    JSONObject()
                }
        }
    val usageState = UsageState().apply { usageHarness.value = prefs.usageHarness }
    val themeState =
        ThemeState().apply {
            theme.value = prefs.theme
            customTheme.value = prefs.customTheme
            brand.value = prefs.brand
            themeMode.value = prefs.themeMode
            accent.value = prefs.accent
            flavor.value = prefs.flavor
        }
    var theme by themeState.theme
    var customTheme by themeState.customTheme
    var brand by themeState.brand
    var themeMode by themeState.themeMode
    var accent by themeState.accent
    var flavor by themeState.flavor
    var online by conn.online
    var connected by conn.connected
    var busy by conn.busy
    var harness by conn.harness
    var live by conn.live
    var liveLane by conn.liveLane
    var liveRe by conn.liveRe
    var awaySince by conn.awaySince
    var items by chatState.items
    var trail by chatState.trail
    var waiting by chatState.waiting
    val pending = chatState.pending
    var sent by chatState.sent
    var draft by chatState.draft
    var unread by chatState.unread
    var focus by chatState.focus
    var replyTo by chatState.replyTo
    var lane by chatState.lane
    var lifted by chatState.lifted
    var workers by agents.workers
    var sessions by agents.sessions
    var threads by agents.threads
    var threadsArchived by agents.threadsArchived
    var allThreads by agents.allThreads
    var seen by agents.seen
    var allWorkers by agents.allWorkers
    var usage by usageState.usage
    var cost by usageState.cost
    var costRefreshing by usageState.costRefreshing
    var usageToday by usageState.usageToday
    var usageHarness by usageState.usageHarness
    var lastCwd by mutableStateOf("")
    var watches by mutableStateOf<List<JSONObject>>(emptyList())
    var panels by mutableStateOf<List<Panel>>(emptyList())
    var gallery by mutableStateOf<List<JSONObject>?>(null)
    var page by mutableStateOf<Page?>(null)
    var snack by mutableStateOf<String?>(null)
    val dictation = Dictation(this)
    var asrOn by mutableStateOf(false)
    var asrMode by mutableStateOf("transcribe")
    override val voiceNoteMode
        get() = asrMode == "voice_note"

    var voiceOn by mutableStateOf(false)
    var voiceSpeed by mutableStateOf(prefs.voiceSpeed)
    protected var events = ArrayList<JSONObject>()
    protected var chat = Chat()
    protected var trailChat = Chat(lane = "t")
    protected var lastId = 0L
    protected var stream: Job? = null
    protected var foreground = false
    protected var restored = false
    private var metaLoaded = false
    private var flushingPending = false
    private var routeRegistered = false
    private val storedOutbox =
        viewModelScope.async(Dispatchers.IO) {
            if (prefs.device != null) store.read(Store.OUTBOX) else null
        }
    private val cm: ConnectivityManager? = runCatching {
        app.getSystemService(ConnectivityManager::class.java)
    }
        .getOrNull()
    @Volatile protected var network: Network? = null
    @Volatile protected var routed = false
    private val routes =
        object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(n: Network) {
                viewModelScope.launch { reroute(n) }
            }

            override fun onLost(n: Network) {
                viewModelScope.launch { if (n == network) reroute(null) }
            }
        }

    init {
        routeRegistered =
            runCatching {
                    cm?.registerDefaultNetworkCallback(routes)
                    cm != null
                }
                .getOrDefault(false)
    }

    override fun onCleared() {
        if (routeRegistered) runCatching { cm?.unregisterNetworkCallback(routes) }
        super.onCleared()
    }

    private fun reroute(n: Network?) {
        val first = !routed
        routed = true
        if (n == network) return
        network = n
        runCatching {
            Log.i(
                "seimei",
                "route " + (n?.let { transport(cm?.getNetworkCapabilities(it)) } ?: "none"),
            )
        }
        if (first) return
        api.dropConnections()
        if (n != null && activeTransport && isReady) {
            connect()
            wakePage()
        }
    }

    protected var chatSave: Job? = null
    protected var chatDirty = false
    protected var draftSave: Job? = null
    protected var costFetched = 0L
    protected var opening = 0
    private var openingTargetId: String? = null
    private val openingBuffer = ArrayList<JSONObject>()
    private val deltaBuf = StringBuilder()
    private var deltaLane = "c"
    private var deltaRe = 0L
    private var deltaFlush: Job? = null
    private var lastDeltaFlush = 0L
    private var asrCheckedAt = 0L
    private var voiceCheckedAt = 0L
    protected abstract val isReady: Boolean
    protected abstract val clientName: String
    protected open val policy = StreamPolicy()
    protected open val activeTransport: Boolean
        get() = foreground

    protected open val hasNetwork: Boolean
        get() = !routed || network != null

    protected abstract fun currentView(): String

    protected open fun asrScreen(): String = if (page != null) "agents" else "chat"

    protected open fun onPresenceView(view: String) {}

    protected open fun onBrandChanged(brand: String) {}

    protected open fun onServerThemeChanged() {}

    protected open fun onSpeedChanged(speed: Double) {}

    protected open fun onConnectStart(scope: CoroutineScope, began: Long): Job? = null

    protected open suspend fun prepareStream(freshAuth: Boolean) {}

    protected open fun onStreamError(e: Exception): Boolean? = null

    protected open fun onStreamDisconnected(wasOnline: Boolean, began: Long) {}

    protected open fun onStreamOpen() {}

    protected open suspend fun onBeforeRestore() {}

    protected open fun onHistoryMeta(r: JSONObject) {}

    protected open fun onHistoryLoaded() = rebuild()

    protected open fun onChatReset() {}

    protected open fun onChatTrimmed(firstKeptId: Long) {}

    protected open fun onChatEvent(ev: JSONObject) {}

    protected open fun onExtraStreamEvent(type: String, ev: JSONObject) {}

    protected open fun onWorkersTaken() {}

    protected open fun onThreadsTaken(moved: Boolean) {}

    protected open fun onThreadViewed(pg: Page) {}

    protected open fun onPageClosed() {}

    protected fun launchIo(block: suspend () -> Unit) {
        viewModelScope.launch {
            try {
                block()
            } catch (_: IOException) {}
        }
    }

    protected fun throttledCost(force: Boolean = false, block: suspend () -> Unit) {
        val now = System.currentTimeMillis()
        if ((!force && now - costFetched < 15_000) || costRefreshing) return
        costFetched = now
        costRefreshing = true
        viewModelScope.launch {
            try {
                block()
            } catch (_: IOException) {} finally {
                costRefreshing = false
            }
        }
    }

    protected fun applyBrand(raw: String?) {
        normalizeBrand(raw)
            .takeIf { it != brand }
            ?.let {
                brand = it
                prefs.brand = it
                onBrandChanged(it)
            }
    }

    protected fun setServerTheme(raw: JSONObject?) {
        val encoded = raw?.toString()
        if (encoded != prefs.serverThemeJson) {
            prefs.serverThemeJson = encoded
            customTheme = prefs.customTheme
            theme = prefs.theme
            onServerThemeChanged()
        }
    }

    protected fun wakePage() {
        val pg = page?.takeIf { it.kind == "session" } ?: return
        if (pg.poll?.isActive != true) pg.poll = viewModelScope.launch { pollSession(pg) }
        pg.poke.trySend(Unit)
    }

    protected fun suspendTransport() {
        flushDraft()
        flushDelta()
        saveChat(now = true)
        page?.let {
            it.poll?.cancel()
            it.poll = null
            savePage(it, now = true)
        }
        stream?.cancel()
        stream = null
        api.closeStream()
        online = false
    }

    protected fun connect() {
        if (!activeTransport) return
        stream?.cancel()
        val began = System.currentTimeMillis()
        online = false
        stream = viewModelScope.launch {
            val grace = onConnectStart(this, began)
            var wait = 1000L
            var fresh = false
            while (isActive && activeTransport) {
                if (!hasNetwork) return@launch
                val ch = Channel<JSONObject>(Channel.UNLIMITED)
                val reader = launch {
                    for (first in ch) {
                        var dirty = handle(first, deferPublish = true)
                        while (true) {
                            val next = ch.tryReceive().getOrNull() ?: break
                            if (handle(next, deferPublish = true)) dirty = true
                        }
                        if (dirty) publish()
                    }
                }
                var err: Exception? = null
                try {
                    prepareStream(fresh)
                    fresh = false
                    restore()
                    if (events.isEmpty()) loadHistory() else if (!metaLoaded) catchUp()
                    api.stream(lastId, onOpen = { ch.trySend(OPEN) }) { ch.trySend(it) }
                } catch (e: CancellationException) {
                    ch.close()
                    throw e
                } catch (e: Exception) {
                    err = e
                }
                ch.close()
                reader.join()
                if (err != null)
                    when (onStreamError(err)) {
                        false -> return@launch
                        true -> fresh = true
                        null -> if (err !is IOException && err !is JSONException) throw err
                    }
                if (!isActive || !activeTransport || !hasNetwork) break
                val wasOnline = online
                if (wasOnline) wait = 1000L
                online = false
                grace?.cancel()
                onStreamDisconnected(wasOnline, began)
                delay(
                    if (policy.jitterBackoff) (wait * (0.8 + Math.random() * 0.4)).toLong()
                    else wait
                )
                wait = (wait * 2).coerceAtMost(policy.maxBackoffMs)
            }
        }
    }

    private fun applyHistoryMeta(r: JSONObject) {
        metaLoaded = true
        if (r.has("name")) applyBrand(r.optString("name"))
        setServerTheme(r.optJSONObject("theme"))
        onHistoryMeta(r)
    }

    private fun applyHistoryState(r: JSONObject) {
        r.optJSONObject("state")?.let(::setState)
        takeWorkers(r.optJSONArray("workers").objects())
        r.optJSONObject("threads")?.let(::takeThreads)
        r.optJSONArray("panels")?.let(::takePanels)
    }

    private suspend fun loadHistory() {
        val r = api.get("api/history?limit=200")
        applyHistoryMeta(r)
        val evs = r.getJSONArray("events")
        events = ArrayList(List(evs.length()) { evs.getJSONObject(it) })
        lastId = r.getLong("last")
        applyHistoryState(r)
        val echoed = events.map { it.str("cid") }.toSet()
        if (pending.removeAll { it.cid in echoed }) saveOutbox()
        onHistoryLoaded()
        chatDirty = true
        saveChat()
    }

    private suspend fun restore() {
        if (restored) return
        restored = true
        onBeforeRestore()
        val c = storedChat.await()
        if (c != null && events.isEmpty())
            c.optJSONArray("events")
                .objects()
                .takeIf { it.isNotEmpty() }
                ?.let {
                    events = ArrayList(it)
                    lastId = events.last().optLong("id")
                    onHistoryLoaded()
                }
        val box = storedOutbox.await()?.optJSONArray("items")?.objects().orEmpty()
        if (box.isNotEmpty()) {
            val echoed = events.mapTo(HashSet()) { it.str("cid") }
            val have = pending.mapTo(HashSet()) { it.cid }
            var dropped = false
            for (o in box) {
                val cid = o.str("cid")
                val text = o.str("text")
                if (cid.isEmpty() || text.isEmpty() || cid in echoed) {
                    dropped = true
                    continue
                }
                if (cid !in have) {
                    val reply =
                        o.optJSONObject("reply")?.let {
                            ReplyTo(
                                it.optLong("id"),
                                it.str("text"),
                                it.str("lane").ifEmpty { "c" },
                            )
                        }
                    pending.add(Pending(cid, text, emptyList(), reply, queued = true))
                }
            }
            if (dropped) saveOutbox()
        }
    }

    private suspend fun catchUp() {
        val r = api.get("api/history?limit=0")
        applyHistoryMeta(r)
        val last = r.getLong("last")
        if (last < lastId || last - lastId > Store.CHAT_KEEP) return loadHistory()
        applyHistoryState(r)
    }

    private fun scheduleWrite(delayMs: Long, now: Boolean, snapshot: () -> (() -> Unit)?): Job? =
        if (now) {
            snapshot()?.let { write ->
                viewModelScope.launch(Dispatchers.IO + NonCancellable) { write() }
            }
        } else
            viewModelScope.launch {
                delay(delayMs)
                val write = snapshot() ?: return@launch
                withContext(Dispatchers.IO + NonCancellable) { write() }
            }

    protected fun saveChat(now: Boolean = false) {
        if (!chatDirty || events.isEmpty() || prefs.device == null) return
        chatSave?.cancel()
        val delayMs = if (busy) maxOf(policy.chatSaveDelayMs, 5_000L) else policy.chatSaveDelayMs
        chatSave =
            scheduleWrite(delayMs, now) {
                if (!chatDirty || events.isEmpty() || prefs.device == null)
                    return@scheduleWrite null
                chatDirty = false
                val snap = events.takeLast(Store.CHAT_KEEP)
                return@scheduleWrite {
                    store.write(
                        Store.CHAT,
                        JSONObject().put("events", Store.tail(snap, Store.CHAT_KEEP)).toString(),
                    )
                }
            }
    }

    protected fun savePage(pg: Page, now: Boolean = false) {
        if (!pg.dirty || pg.id.isEmpty()) return
        pg.save?.cancel()
        pg.save =
            scheduleWrite(policy.pageSaveDelayMs, now) {
                if (!pg.dirty || pg.id.isEmpty()) return@scheduleWrite null
                pg.dirty = false
                val raw = ArrayList(pg.raw)
                val last = pg.last
                val row = pg.row
                val next = pg.next
                val key = Store.pageKey(pg.kind, pg.id)
                return@scheduleWrite {
                    store.write(
                        key,
                        JSONObject()
                            .put("events", JSONArray(raw))
                            .put("last", last)
                            .put("row", row)
                            .put("shape", Store.SESSION_SHAPE)
                            .apply { next?.let { put("next", it) } }
                            .toString(),
                    )
                }
            }
    }

    protected fun resetChatState() {
        restored = true
        metaLoaded = false
        chatSave?.cancel()
        chatDirty = false
        clearLive()
        page?.let {
            it.poll?.cancel()
            it.save?.cancel()
        }
        page = null
        opening++
        events = ArrayList()
        lastId = 0
        chatState.reset()
        onChatReset()
        rebuild()
    }

    protected fun rebuild() {
        val asks = Asks()
        chat = Chat(asks = asks)
        trailChat = Chat(lane = "t", asks = asks)
        events.forEach(::route)
        publish()
    }

    protected fun route(ev: JSONObject) {
        if (ev.inTraj()) {
            trailChat.add(ev)
            chat.fold(ev)
        } else chat.add(ev)
    }

    protected fun publish() {
        items = chat.items.toList()
        trail = trailChat.items.toList()
        waiting = chat.waiting
    }

    protected fun clearLive() {
        deltaFlush?.cancel()
        deltaFlush = null
        deltaBuf.setLength(0)
        deltaRe = 0L
        liveRe = 0L
        if (live.isNotEmpty()) live = ""
    }

    fun liveInsertIndex(lane: String): Int =
        if (lane == "c") chat.liveInsertIndex(liveRe, pending.isNotEmpty()) else -1

    protected fun flushDelta() {
        deltaFlush?.cancel()
        deltaFlush = null
        if (deltaBuf.isEmpty()) return
        if (live.isEmpty()) {
            liveLane = deltaLane
            liveRe = deltaRe
        }
        live += deltaBuf.toString()
        deltaBuf.setLength(0)
        lastDeltaFlush = System.currentTimeMillis()
    }

    private fun pushDelta(ev: JSONObject) {
        val text = ev.str("text")
        if (text.isEmpty()) return
        if (live.isEmpty() && deltaBuf.isEmpty()) {
            deltaLane = if (ev.str("lane") == "t") "t" else "c"
            deltaRe = ev.optLong("re")
        }
        deltaBuf.append(text)
        val elapsed = System.currentTimeMillis() - lastDeltaFlush
        if (elapsed >= policy.deltaCoalesceMs) flushDelta()
        else if (deltaFlush?.isActive != true)
            deltaFlush = viewModelScope.launch {
                delay(policy.deltaCoalesceMs - elapsed)
                flushDelta()
            }
    }

    private fun setState(ev: JSONObject) {
        connected = ev.optBoolean("connected")
        busy = ev.optBoolean("busy")
        harness = ev.optString("harness")
        if (!busy) clearLive()
    }

    private val dispatch: Map<String, (JSONObject) -> Unit> =
        mapOf(
            "reset" to
                {
                    events = ArrayList()
                    lastId = 0L
                    clearLive()
                    chatSave?.cancel()
                    chatDirty = false
                    viewModelScope.launch(Dispatchers.IO + NonCancellable) {
                        store.drop(Store.CHAT)
                    }
                    onChatReset()
                    rebuild()
                },
            "state" to ::setState,
            "delta" to ::pushDelta,
            "w" to ::workerEvent,
            "threads" to ::takeThreads,
            "workers" to { takeWorkers(it.optJSONArray("list").objects()) },
            "sessions" to { takeSessions(it.optJSONArray("list").objects()) },
            "s" to { pokeSession(it.optLong("pid").toString()) },
            "usage" to { usage = it },
            "panels" to { takePanels(it.optJSONArray("panels")) },
        )

    private fun handle(ev: JSONObject, deferPublish: Boolean = false): Boolean {
        if (ev === OPEN) {
            online = true
            presence()
            refreshPage()
            val now = System.currentTimeMillis()
            if (now - asrCheckedAt > policy.capsRefreshMs) checkAsr()
            if (now - voiceCheckedAt > policy.capsRefreshMs)
                checkFlag("api/voice", { voiceOn = it }, { voiceCheckedAt = it })
            flushPending()
            onStreamOpen()
            return false
        }
        val type = ev.str("type")
        if (ev.has("id")) {
            val id = ev.getLong("id")
            if (id <= lastId) return false
            lastId = id
            if (type == "assistant") clearLive()
            if (
                type == "user" &&
                    ev.str("cid").isNotEmpty() &&
                    pending.removeAll { it.cid == ev.str("cid") }
            )
                saveOutbox()
            events.add(ev)
            chatDirty = true
            val trimmed = events.size > policy.maxChatEvents
            if (trimmed) {
                events = ArrayList(events.takeLast(Store.CHAT_KEEP))
                onChatTrimmed(events.firstOrNull()?.optLong("id", 0L) ?: 0L)
                rebuild()
            } else {
                route(ev)
                if (!deferPublish) publish()
            }
            onChatEvent(ev)
            saveChat()
            return !trimmed
        }
        dispatch[type]?.invoke(ev) ?: onExtraStreamEvent(type, ev)
        return false
    }

    private fun takeWorkers(list: List<JSONObject>) {
        workers = list
        page
            ?.takeIf { it.kind == "worker" }
            ?.let { pg ->
                list.firstOrNull { it.str("id") == pg.id }?.let { pg.row = pg.row.merged(it) }
            }
        onWorkersTaken()
    }

    private fun takeThreads(l: JSONObject) {
        threads = l.optJSONArray("list").objects()
        val moved = l.optInt("archived") != threadsArchived
        threadsArchived = l.optInt("archived")
        page
            ?.takeIf { it.kind == "thread" && it.id.isNotEmpty() }
            ?.let { pg ->
                threads.firstOrNull { it.str("id") == pg.id }?.let { pg.row = pg.row.merged(it) }
            }
        onThreadsTaken(moved)
    }

    private fun takeSessions(list: List<JSONObject>) {
        if (
            list.any {
                val id = it.str("session_id")
                id.isNotEmpty() && !seen.has(id)
            }
        ) {
            val s = JSONObject().apply { seen.keys().forEach { put(it, seen.get(it)) } }
            for (x in list) {
                val id = x.str("session_id")
                if (id.isNotEmpty() && !s.has(id))
                    s.put(id, if (x.str("status") == "busy") 0.0 else x.optDouble("active", 0.0))
            }
            if (s.length() > SEEN_CAP) {
                val capped = JSONObject()
                for ((k, v) in
                    s.keys()
                        .asSequence()
                        .map { it to s.optDouble(it, 0.0) }
                        .sortedByDescending { it.second }
                        .take(SEEN_CAP)) capped.put(k, v)
                saveSeen(capped)
            } else saveSeen(s)
        }
        sessions = list
        page
            ?.takeIf { it.kind == "session" }
            ?.let { pg ->
                list
                    .firstOrNull { it.optLong("pid").toString() == pg.id }
                    ?.let { pg.row = pg.row.merged(it) }
            }
    }

    private fun saveSeen(s: JSONObject) {
        seen = s
        prefs.seen = s.toString()
    }

    protected fun markPageDirty(pg: Page) {
        pg.dirty = true
    }

    protected fun stopPagePoll() {
        page?.let {
            it.poll?.cancel()
            it.poll = null
        }
    }

    protected fun pokeSession(id: String) {
        page?.takeIf { it.kind == "session" && it.id == id }?.poke?.trySend(Unit)
    }

    private suspend fun fetchSession(
        id: String,
        from: Long?,
        prevSid: String,
        dropOnReset: Boolean,
    ): JSONObject {
        var r = api.get(if (from != null) "api/sessions/$id?from=$from" else "api/sessions/$id")
        val nextSid = r.getJSONObject("session").str("session_id")
        val sidChanged =
            from != null && prevSid.isNotEmpty() && nextSid.isNotEmpty() && nextSid != prevSid
        val shrunk = from != null && r.opt("next") is Number && r.getLong("next") < from
        if ((sidChanged || shrunk) && !r.optBoolean("reset")) {
            if (dropOnReset)
                withContext(Dispatchers.IO) { store.drop(Store.pageKey("session", id)) }
            r = api.get("api/sessions/$id").put("reset", true)
        }
        return r
    }

    protected fun openPage(kind: String, id: String) {
        val token = ++opening
        openingTargetId = null
        openingBuffer.clear()
        page?.poll?.cancel()
        fun listedNow() =
            when (kind) {
                "worker" -> workers.firstOrNull { it.str("id") == id }
                "thread" ->
                    threads.firstOrNull { it.str("id") == id }
                        ?: allThreads?.firstOrNull { it.str("id") == id }
                else -> sessions.firstOrNull { it.optLong("pid").toString() == id }
            } ?: JSONObject()
        val prevList =
            when (kind) {
                "worker" -> workers
                "thread" -> threads
                else -> null
            }
        val immediate =
            if (policy.showPageBeforeFetch)
                Page(kind, id).also {
                    it.row = listedNow()
                    page = it
                }
            else null
        if (immediate == null && (kind == "worker" || kind == "thread")) openingTargetId = id
        viewModelScope.launch {
            val kept =
                withContext(Dispatchers.IO) { store.read(Store.pageKey(kind, id)) }
                    ?.takeIf { kind != "session" || it.optInt("shape") == Store.SESSION_SHAPE }
            if (token != opening) return@launch
            var cached: Page? = null
            if (kept != null) {
                val pg = immediate ?: Page(kind, id)
                if (pg.raw.isEmpty()) {
                    pg.take(kept.optJSONArray("events").objects(), reset = true)
                    pg.last = kept.optLong("last")
                    if (kept.has("next") && !kept.isNull("next")) pg.next = kept.getLong("next")
                    pg.row = (kept.optJSONObject("row") ?: JSONObject()).merged(listedNow())
                    cached = pg
                }
                if (immediate == null) {
                    val early = if (openingTargetId == id) ArrayList(openingBuffer) else emptyList()
                    openingTargetId = null
                    openingBuffer.clear()
                    if (early.isNotEmpty()) pg.take(early, reset = false)
                    page = pg
                    presence()
                }
            }
            var activePg = cached ?: immediate
            try {
                val r =
                    if (kind == "session")
                        fetchSession(
                            id,
                            cached?.next,
                            cached?.row?.str("session_id").orEmpty(),
                            dropOnReset = false,
                        )
                    else
                        api.get(
                            "api/${kind}s/$id" +
                                if (cached != null && cached.last > 0) "?after=${cached.last}"
                                else ""
                        )
                if (token != opening) return@launch
                val buffered = if (openingTargetId == id) ArrayList(openingBuffer) else emptyList()
                openingTargetId = null
                openingBuffer.clear()
                val pg = activePg ?: Page(kind, id)
                activePg = pg
                val curList =
                    when (kind) {
                        "worker" -> workers
                        "thread" -> threads
                        else -> null
                    }
                val freshListed = listedNow()
                val prevNext = pg.next
                val prevRow = pg.row.toString()
                val liveBeforeFetch =
                    if (
                        immediate != null &&
                            cached == null &&
                            !r.optBoolean("reset") &&
                            (kind == "worker" || kind == "thread")
                    )
                        pg.raw
                    else emptyList()
                var changed =
                    pg.take(
                        r.getJSONArray("events").objects(),
                        reset = cached == null || r.optBoolean("reset"),
                    )
                if (liveBeforeFetch.isNotEmpty()) {
                    val newer = liveBeforeFetch.filter {
                        it.opt("id") is Number && it.getLong("id") > pg.last
                    }
                    if (newer.isNotEmpty() && pg.take(newer, reset = false)) changed = true
                }
                if (buffered.isNotEmpty() && pg.take(buffered, reset = false)) changed = true
                when (kind) {
                    "worker",
                    "thread" -> {
                        val fetched = r.getJSONObject(kind)
                        pg.row =
                            if (
                                prevList != null && curList !== prevList && freshListed.length() > 0
                            )
                                pg.row.merged(fetched).merged(freshListed)
                            else pg.row.merged(freshListed).merged(fetched)
                    }
                    else -> {
                        pg.row = pg.row.merged(freshListed)
                        takeSession(pg, r)
                    }
                }
                if (page !== pg) {
                    page = pg
                    presence()
                }
                if (
                    cached == null || changed || pg.next != prevNext || pg.row.toString() != prevRow
                ) {
                    pg.dirty = true
                    savePage(pg)
                }
                if (kind == "thread") onThreadViewed(pg)
            } catch (e: HttpError) {
                if (immediate != null)
                    immediate.note =
                        if (e.code == 404) "Removed from server."
                        else "Request failed (HTTP ${e.code})."
                else if (cached == null) snack = "Can't reach server."
                else if (e.code == 404) cached.note = "Removed from server. Showing cached copy."
            } catch (_: IOException) {
                if (immediate != null) immediate.note = "Can't reach server."
                else
                    snack =
                        if (cached == null) "Can't reach server."
                        else "Offline. Showing cached copy."
            } finally {
                if (token == opening && openingTargetId == id) {
                    openingTargetId = null
                    openingBuffer.clear()
                }
                if (
                    activeTransport &&
                        kind == "session" &&
                        token == opening &&
                        activePg != null &&
                        page === activePg &&
                        activePg.poll?.isActive != true
                )
                    activePg.poll = viewModelScope.launch { pollSession(activePg) }
            }
        }
    }

    private fun takeSession(pg: Page, r: JSONObject) {
        if (r.opt("next") is Number) pg.next = r.getLong("next")
        val mergedRow = pg.row.merged(r.getJSONObject("session"))
        if (mergedRow.toString() != pg.row.toString()) pg.row = mergedRow
        pg.reach = r.str("reach").ifEmpty { null }
        pg.via = r.str("via").ifEmpty { null }
        val ask = r.optJSONObject("ask")
        if (ask?.toString() != pg.ask?.toString()) pg.ask = ask
        val liveObj =
            r.optJSONObject("doing")?.let { d ->
                JSONObject(d.toString())
                    .put("output", r.optJSONObject("live")?.optJSONArray("output") ?: JSONArray())
            }
        if (liveObj?.toString() != pg.live?.toString()) pg.live = liveObj
        val id = pg.row.str("session_id")
        val active = pg.row.optDouble("active", 0.0)
        if (id.isNotEmpty() && seen.optDouble(id, -1.0) != active)
            saveSeen(JSONObject(seen.toString()).put(id, active))
    }

    private suspend fun pollSession(pg: Page) {
        while (activeTransport) {
            if (!hasNetwork) {
                pg.poke.receive()
                continue
            }
            withTimeoutOrNull(if (online) 15_000L else 30_000L) { pg.poke.receive() }
            if (!activeTransport || !isReady) break
            if (!hasNetwork) continue
            try {
                val r = fetchSession(pg.id, pg.next, pg.row.str("session_id"), dropOnReset = true)
                if (page !== pg) return
                val prevNext = pg.next
                val prevRow = pg.row.toString()
                val changed = pg.take(r.getJSONArray("events").objects(), r.optBoolean("reset"))
                takeSession(pg, r)
                if (changed || pg.next != prevNext || pg.row.toString() != prevRow) {
                    pg.dirty = true
                    savePage(pg)
                }
            } catch (e: HttpError) {
                if (e.code == 404) {
                    pg.reach = "The session has ended"
                    return
                }
            } catch (_: IOException) {}
        }
    }

    protected fun refreshPage(after: Long? = null) {
        if (page?.kind == "session") return wakePage()
        val pg =
            page?.takeIf { (it.kind == "worker" || it.kind == "thread") && it.id.isNotEmpty() }
                ?: return
        val prevList = if (pg.kind == "worker") workers else threads
        launchIo {
            val r = api.get("api/${pg.kind}s/${pg.id}?after=${after ?: pg.last}")
            if (page !== pg) return@launchIo
            val prevRow = pg.row.toString()
            val changed = pg.take(r.getJSONArray("events").objects(), reset = r.optBoolean("reset"))
            val curList = if (pg.kind == "worker") workers else threads
            val liveRow = curList.firstOrNull { it.str("id") == pg.id }
            val fetched = r.getJSONObject(pg.kind)
            pg.row =
                if (curList !== prevList && liveRow != null) pg.row.merged(fetched).merged(liveRow)
                else (liveRow?.let { pg.row.merged(it) } ?: pg.row).merged(fetched)
            if (changed || pg.row.toString() != prevRow) {
                pg.dirty = true
                savePage(pg)
            }
            if (pg.kind == "thread") onThreadViewed(pg)
        }
    }

    private fun workerEvent(ev: JSONObject) {
        val wid = ev.str("worker")
        val e = ev.optJSONObject("ev") ?: return
        if (openingTargetId == wid) {
            openingBuffer.add(e)
            return
        }
        val pg =
            page?.takeIf { (it.kind == "worker" || it.kind == "thread") && it.id == wid } ?: return
        val prev = pg.last
        val id = if (e.opt("id") is Number) e.getLong("id") else null
        val gapped = id != null && prev > 0 && id > prev + 1 && pg.gapAt != id
        if (pg.take(listOf(e), reset = false)) {
            pg.dirty = true
            savePage(pg)
        }
        if (pg.kind == "thread") onThreadViewed(pg)
        if (gapped) {
            pg.gapAt = id
            refreshPage(prev)
        }
    }

    fun closePage() {
        opening++
        openingTargetId = null
        openingBuffer.clear()
        page?.poll?.cancel()
        page = null
        onPageClosed()
    }

    fun pageSend() {
        val pg = page ?: return
        val text = pg.draft.trim()
        val files = pg.files
        if (text.isEmpty() && files.isEmpty()) return
        dictation.sent(pg.chatKey, text)
        pg.draft = ""
        pg.files = emptyList()
        val ask = pg.ask
        val shown =
            if (pg.kind != "session" || ask?.optBoolean("answerable") != true)
                Pending(
                        UUID.randomUUID().toString().take(12),
                        text.ifEmpty { files.joinToString(", ") { it.name } },
                        if (text.isEmpty()) files else emptyList(),
                    )
                    .also { pg.sent.add(it) }
            else null
        viewModelScope.launch {
            try {
                files.forEach { it.job?.join() }
                val ready = files.mapNotNull { it.id }
                if (files.any { it.id == null } || (text.isEmpty() && ready.isEmpty())) {
                    shown?.let { pg.sent.remove(it) }
                    if (pg.draft.isEmpty() && text.isNotEmpty()) pg.draft = text
                    pg.files = files.filter { it.id != null } + pg.files
                    pg.note = "Couldn't upload the attachment"
                    return@launch
                }
                val body = JSONObject().put("text", text).put("files", JSONArray(ready))
                if (shown != null && (pg.kind == "worker" || pg.kind == "thread"))
                    body.put("cid", shown.cid)
                when {
                    pg.kind == "worker" -> {
                        api.post("api/workers/${pg.id}/send", body)
                        if (!online) refreshPage()
                    }
                    pg.kind == "thread" && pg.id.isEmpty() -> {
                        pg.row.optJSONObject("quote")?.let { body.put("quote", it.optLong("id")) }
                        val row = api.post("api/threads", body).getJSONObject("thread")
                        pg.id = row.str("id")
                        pg.row = pg.row.merged(row)
                        refreshPage()
                    }
                    pg.kind == "thread" -> {
                        api.post("api/threads/${pg.id}/send", body)
                        if (!online) refreshPage()
                    }
                    ask != null && ask.optBoolean("answerable") -> {
                        api.post(
                            "api/sessions/${pg.id}/answer",
                            body.put("tool_id", ask.str("tool_id")),
                        )
                        viewModelScope.launch {
                            delay(500)
                            if (page === pg) pg.poke.trySend(Unit)
                        }
                    }
                    else -> {
                        val r = api.post("api/sessions/${pg.id}/send", body)
                        if (r.optBoolean("held"))
                            snack = r.str("note").ifEmpty { "Waiting for confirmation in session." }
                        else if (r.str("via") == "seimei") snack = "Relayed via $brand."
                        viewModelScope.launch {
                            delay(500)
                            if (page === pg) pg.poke.trySend(Unit)
                        }
                    }
                }
                pg.note = null
                if (shown != null && pg.kind != "session")
                    viewModelScope.launch {
                        delay(800)
                        if (page === pg && shown in pg.sent) refreshPage()
                    }
            } catch (e: IOException) {
                shown?.let { pg.sent.remove(it) }
                if (pg.draft.isEmpty()) pg.draft = text
                pg.files = files.filter { it.id != null } + pg.files
                pg.note = errorOf(e)
            }
        }
    }

    fun pageAnswer(n: Int, onDone: (Boolean) -> Unit) {
        val pg = page ?: return
        val ask = pg.ask ?: return
        viewModelScope.launch {
            try {
                api.post(
                    "api/sessions/${pg.id}/answer",
                    JSONObject().put("tool_id", ask.str("tool_id")).put("option", n),
                )
                pg.note = null
                viewModelScope.launch {
                    delay(500)
                    if (page === pg) pg.poke.trySend(Unit)
                }
                onDone(true)
            } catch (e: IOException) {
                pg.note = errorOf(e)
                onDone(false)
            }
        }
    }

    fun workerStop(id: String, kind: String = "worker", onFail: () -> Unit = {}) {
        viewModelScope.launch {
            try {
                api.post("api/${kind}s/$id/stop")
                if (kind == "session") pokeSession(id)
            } catch (e: IOException) {
                snack = errorOf(e)
                onFail()
            }
        }
    }

    fun workerStop(pg: Page) = workerStop(pg.id, pg.kind)

    fun loadThreads() = launchIo {
        val r = api.get("api/threads")
        allThreads = r.optJSONArray("threads").objects()
        lastCwd = r.str("cwd").ifEmpty { lastCwd }
    }

    private fun takePanels(arr: JSONArray?) {
        panels = parsePanels(arr)
        panels.firstOrNull { it.id == "watches" }?.let { watches = watchesFromPanel(it) }
    }

    fun loadWatches() = launchIo {
        try {
            api.get("api/panels").optJSONArray("panels")?.let {
                takePanels(it)
                return@launchIo
            }
        } catch (_: HttpError) {}
        watches = api.get("api/watches").optJSONArray("watches").objects()
    }

    fun loadGallery() = launchIo {
        gallery = api.get("api/gallery").optJSONArray("items").objects()
    }

    protected fun presence() {
        val view = currentView()
        onPresenceView(view)
        if (!foreground || !online) return
        viewModelScope.launch {
            try {
                api.post("api/presence", JSONObject().put("view", view))
            } catch (_: IOException) {} catch (_: JSONException) {}
        }
    }

    fun edit(text: String) {
        draft = text
        draftSave?.cancel()
        if (text.isEmpty()) {
            draftSave = null
            prefs.draft = ""
            return
        }
        draftSave = viewModelScope.launch {
            delay(500)
            prefs.draft = draft
        }
    }

    protected fun flushDraft() {
        draftSave?.cancel()
        draftSave = null
        prefs.draft = draft
    }

    private fun checkAsr() {
        viewModelScope.launch {
            try {
                val r = api.get("api/asr")
                asrOn = r.optBoolean("enabled")
                asrMode = r.optString("mode", "transcribe")
                asrCheckedAt = System.currentTimeMillis()
            } catch (_: IOException) {} catch (_: JSONException) {
                asrOn = false
            }
        }
    }

    private fun checkFlag(path: String, set: (Boolean) -> Unit, stamp: (Long) -> Unit) {
        viewModelScope.launch {
            try {
                set(api.get(path).optBoolean("enabled"))
                stamp(System.currentTimeMillis())
            } catch (_: IOException) {} catch (_: JSONException) {
                set(false)
            }
        }
    }

    fun nextSpeed() {
        val v = Voice.nextSpeed(voiceSpeed)
        prefs.voiceSpeed = v
        voiceSpeed = v
        onSpeedChanged(v)
    }

    fun asrHint(chat: String, text: String): JSONObject =
        JSONObject()
            .put("client", clientName)
            .put("chat", chat)
            .put("screen", asrScreen())
            .put("draft", text.takeLast(2000))

    private fun saveOutbox() {
        if (prefs.device == null) return
        val arr = JSONArray()
        for (p in pending) if (
            (p.queued || p.failed) && p.sending.isEmpty() && p.text.isNotEmpty()
        ) {
            val o = JSONObject().put("cid", p.cid).put("text", p.text)
            p.reply?.let { r ->
                o.put("reply", JSONObject().put("id", r.id).put("text", r.text).put("lane", r.lane))
            }
            arr.put(o)
        }
        viewModelScope.launch(Dispatchers.IO + NonCancellable) {
            if (arr.length() > 0)
                store.write(Store.OUTBOX, JSONObject().put("items", arr).toString())
            else store.drop(Store.OUTBOX)
        }
    }

    protected fun sendChat(
        sending: List<Attachment> = emptyList(),
        reply: ReplyTo? = null,
        beforeSend: () -> Unit = {},
    ) {
        val text = draft.trim()
        if (text.isEmpty() && sending.isEmpty()) return
        if (!online && sending.isNotEmpty()) {
            snack = "You're offline. Draft saved."
            return
        }
        dictation.sent("chat", text)
        edit("")
        beforeSend()
        val p =
            Pending(UUID.randomUUID().toString().take(12), text, sending, reply, queued = !online)
        if (!online) {
            pending.add(p)
            sent++
            saveOutbox()
        } else deliver(p)
    }

    fun dropPending(p: Pending) {
        if (pending.remove(p)) saveOutbox()
    }

    fun retry(p: Pending) {
        pending.remove(p)
        saveOutbox()
        deliver(
            Pending(
                p.cid,
                p.text,
                p.sending.filter { it !is Attachment.Doc || it.id != null },
                p.reply,
            )
        )
    }

    private fun flushPending() {
        if (flushingPending || !online) return
        val todo = pending.filter {
            !it.inflight &&
                (it.queued || it.failed) &&
                it.sending.none { a -> a is Attachment.Doc && a.id == null }
        }
        if (todo.isEmpty()) return
        flushingPending = true
        viewModelScope.launch {
            try {
                for (p in todo) {
                    if (!online) break
                    if (p !in pending || p.inflight) continue
                    p.queued = false
                    p.failed = false
                    if (!postPending(p)) break
                }
            } finally {
                flushingPending = false
            }
        }
    }

    protected fun deliver(p: Pending) {
        pending.add(p)
        sent++
        viewModelScope.launch { postPending(p) }
    }

    private suspend fun postPending(p: Pending): Boolean {
        p.inflight = true
        val docs = p.sending.filterIsInstance<Attachment.Doc>()
        return try {
            docs.forEach { it.job?.join() }
            if (docs.any { it.id == null }) throw IOException("upload failed")
            val imgs =
                JSONArray().apply {
                    p.sending.filterIsInstance<Attachment.Photo>().forEach {
                        put(JSONObject().put("data", it.data))
                    }
                }
            api.post(
                "api/send",
                JSONObject()
                    .put("text", p.text)
                    .put("cid", p.cid)
                    .put("images", imgs)
                    .put("files", JSONArray(docs.map { it.id }))
                    .apply { p.reply?.let { put("reply", it.id) } },
            )
            saveOutbox()
            true
        } catch (_: IOException) {
            if (p in pending) {
                p.failed = true
                saveOutbox()
            }
            false
        } finally {
            p.inflight = false
        }
    }

    fun decide(
        aid: String,
        approve: Boolean,
        option: String? = null,
        note: String? = null,
        landed: (Boolean) -> Unit = {},
        retryOnFail: Boolean = true,
        onFail: () -> Unit,
    ) {
        viewModelScope.launch {
            try {
                api.post(
                    "api/approvals/$aid",
                    JSONObject().put("decision", if (approve) "approve" else "deny").apply {
                        option?.let { put("option", it) }
                        if (!note.isNullOrEmpty()) put("note", note)
                    },
                )
                landed(true)
            } catch (e: IOException) {
                if (e is HttpError && e.code == 409) return@launch
                landed(false)
                onFail()
                if (retryOnFail)
                    tell("Couldn't send your answer") {
                        decide(aid, approve, option, note, landed, true, onFail)
                    }
                else snack = "Couldn't send your answer"
            }
        }
    }

    fun decide(a: Item.Approval, approve: Boolean, onFail: () -> Unit) =
        decide(
            a.aid,
            approve,
            if (a.options.isEmpty()) null else if (approve) "once" else "deny",
            retryOnFail = false,
            onFail = onFail,
        )

    companion object {
        val OPEN = JSONObject()
    }
}
