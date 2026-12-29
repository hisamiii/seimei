package com.hisamiowo.seimei

import android.app.Application
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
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
import java.io.IOException
import java.util.UUID

const val DEFAULT_BRAND = "seimei"

fun normalizeBrand(raw: String?): String =
    (raw ?: "").filter { !it.isISOControl() }.trim().take(60).ifEmpty { DEFAULT_BRAND }

/** Shared preferences kept between launches; the login token is never stored. */
open class BasePrefs(ctx: Context, private val defaultServer: String) {
    protected val p = ctx.getSharedPreferences("seimei", Context.MODE_PRIVATE)
    protected open val allowMaterialYou: Boolean get() = true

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
    /** Raw JSON of the server's `[theme]` config; null when the server sets no theme. */
    var serverThemeJson: String?
        get() = str("serverTheme")
        set(v) = put("serverTheme", v)
    val serverTheme: JSONObject? get() = parseServerTheme(serverThemeJson)
    val customTheme: JSONObject? get() = serverTheme?.optJSONObject("custom")
    /** The theme preset; falls back to the server's default preset before Catppuccin. */
    var theme: String
        get() {
            val preset = serverTheme?.optString("preset")?.takeIf { it.isNotEmpty() && (allowMaterialYou || it != "material-you") }
            val raw = str("theme") ?: preset ?: "catppuccin"
            return if (raw == CUSTOM_THEME && customTheme == null) "catppuccin" else raw
        }
        set(v) = put("theme", v)
    var draft: String
        get() = str("draft", "")
        set(v) = put("draft", v)
    var pushToken: String?
        get() = str("pushToken")
        set(v) = put("pushToken", v)
    /** How fast the voice partner talks (Voice.SPEEDS); null for the server's default. */
    var voiceSpeed: Double?
        get() = str("voiceSpeed")?.toDoubleOrNull()?.takeIf { it in Voice.SPEEDS }
        set(v) = put("voiceSpeed", v?.toString())
    /** The echo the last voice call learned on this device, in dB (Barge). */
    var voiceEcho: Double?
        get() = str("voiceEcho")?.toDoubleOrNull()
        set(v) = put("voiceEcho", v?.toString())
    /** session id -> the last activity time the user has looked at, for "new reply" marks. */
    var seen: String
        get() = str("seen", "{}")
        set(v) = put("seen", v)
}

fun JSONObject.merged(o: JSONObject): JSONObject = JSONObject().apply {
    this@merged.keys().forEach { put(it, this@merged.get(it)) }
    o.keys().forEach { put(it, o.get(it)) }
}

fun errorOf(e: IOException): String = (e as? HttpError)?.let {
    try { JSONObject(it.body).str("error") } catch (_: JSONException) { "" }
}.orEmpty().ifEmpty { if (e is HttpError) "Request failed (HTTP ${e.code})." else "Can't reach server." }

sealed interface Attachment {
    class Photo(val data: String, val preview: ImageBitmap, val gif: Boolean = false) : Attachment

    /** Any other file: it goes up to the server as soon as it is picked, and the message names it by id. */
    class Doc(name: String, preview: ImageBitmap? = null, gif: Boolean = false) : Attachment {
        var name by mutableStateOf(name)
        var preview by mutableStateOf(preview)
        var gif by mutableStateOf(gif)
        var id by mutableStateOf<String?>(null)
        var uploading by mutableStateOf(true)
        var job: Job? = null
    }
}

/** A message shown before the server echoes it back; queued or failed ones auto-retry on reconnect reusing cid. */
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

/** Declarative plugin UI panel DTOs matching GET /api/panels and SSE "panels" events. */
data class PanelAction(val id: String, val label: String, val confirm: String = "", val style: String = "")
data class PanelItem(
    val id: String, val title: String, val subtitle: String = "", val badge: String = "",
    val active: Boolean = false, val meta: JSONObject = JSONObject(), val actions: List<PanelAction> = emptyList(),
)
data class PanelSection(val id: String, val title: String, val items: List<PanelItem> = emptyList())
data class Panel(
    val id: String, val title: String, val icon: String = "", val badge: String = "", val empty: String = "",
    val sections: List<PanelSection> = emptyList(), val items: List<PanelItem> = emptyList(), val actions: List<PanelAction> = emptyList(),
) {
    val itemCount: Int get() = items.size + sections.sumOf { it.items.size }
}

private fun parsePanelAction(o: JSONObject) =
    PanelAction(o.str("id"), o.str("label"), o.str("confirm"), o.str("style"))

private fun parsePanelItem(o: JSONObject) = PanelItem(
    id = o.str("id"), title = o.str("title"), subtitle = o.str("subtitle"), badge = o.str("badge"),
    active = o.optBoolean("active"), meta = o.optJSONObject("meta") ?: JSONObject(),
    actions = o.optJSONArray("actions").objects().map(::parsePanelAction),
)

fun parsePanels(arr: JSONArray?): List<Panel> = arr.objects().map { p ->
    Panel(
        id = p.str("id"), title = p.str("title"), icon = p.str("icon"), badge = p.str("badge"), empty = p.str("empty"),
        sections = p.optJSONArray("sections").objects().map { s ->
            PanelSection(s.str("id"), s.str("title"), s.optJSONArray("items").objects().map(::parsePanelItem))
        },
        items = p.optJSONArray("items").objects().map(::parsePanelItem),
        actions = p.optJSONArray("actions").objects().map(::parsePanelAction),
    )
}

/** Converts a server watches panel back to legacy watch rows for shared views. */
fun watchesFromPanel(panel: Panel): List<JSONObject> {
    val rows = ArrayList<JSONObject>()
    fun addItem(it: PanelItem, fallbackGroup: String) {
        val m = it.meta
        val o = JSONObject()
            .put("id", it.id)
            .put("title", it.title)
            .put("sub", it.subtitle)
            .put("group", m.str("group").ifEmpty { fallbackGroup })
            .put("running", m.optBoolean("running", it.active))
        if (m.has("at")) o.put("at", m.optDouble("at", 0.0))
        if (m.str("every").isNotEmpty()) o.put("every", m.str("every"))
        rows.add(o)
    }
    for (sec in panel.sections) for (it in sec.items) addItem(it, sec.id)
    for (it in panel.items) addItem(it, "ping")
    return rows
}

/** Per-client transport, caching, and memory bounds (phone defaults). */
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

/**
 * The page of one agent: a shikigami ("worker", by id), one of the user's sessions ("session", by pid), or a side thread ("thread", by id).
 * A draft thread has no id until its first message starts it.
 */
class Page(val kind: String, id: String) {
    var id by mutableStateOf(id)
    /** Set once: a draft that becomes a thread stays the same screen. */
    val key = "$kind:$id"
    var row by mutableStateOf(JSONObject())
    var items by mutableStateOf<List<Item>>(emptyList())
    /** The open question (an AskUserQuestion input, plus tool_id and answerable). */
    var ask by mutableStateOf<JSONObject?>(null)
    /** The call that runs now: tool_id, tool, what, since, and its last output lines. */
    var live by mutableStateOf<JSONObject?>(null)
    /** Why the app cannot type into this session, or null. */
    var reach by mutableStateOf<String?>(null)
    /** How a message reaches it: typed into its terminal window, "job" (its background job's reply), "seimei" (relayed by the dispatcher), or null. */
    var via by mutableStateOf<String?>(null)
    var note by mutableStateOf<String?>(null)
    var draft by mutableStateOf("")
    var files by mutableStateOf<List<Attachment.Doc>>(emptyList())
    /** The hint's name for this chat (docs/asr.md): "w:<id>", "t:<id>" or "s:<pid>". */
    val chatKey get() = (when (kind) { "worker" -> "w:"; "thread" -> "t:"; else -> "s:" }) + id
    var details by mutableStateOf(false)
    var stopping by mutableStateOf(false)
    /** A shikigami's run so far (metrics.rs), fetched when its details open. */
    var metrics by mutableStateOf<JSONObject?>(null)
    /** Messages sent to an agent, shown dimmed until its log has them. */
    val sent = mutableStateListOf<Pending>()

    var chat = Chat()
        internal set
    /** The events as they came (the last Store.PAGE_KEEP), for the copy kept on disk. */
    var raw: List<JSONObject> = emptyList()
        internal set
    var last = 0L
        internal set
    internal var next: Long? = null
    internal var gapAt = 0L
    internal var poll: Job? = null
    internal var save: Job? = null
    internal var dirty = false
    /** The stream says a session's transcript grew: its poll reads at once. */
    internal val poke = Channel<Unit>(Channel.CONFLATED)
    // Events drawn into chat since it was last drawn anew from raw.
    private var drawn = 0
    // Incremental index of raw event ids -> index in raw so per-tick updates do not rescan all 400 events.
    private val byId = HashMap<String, Int>()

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
        // Remove a pending bubble when a matching user echo arrives (by cid or exact non-peer text/files), including after a reset catch-up.
        val source = if (reset) raw else added
        for (e in source) {
            if (e.str("type") == "user" && e.str("from_worker").isEmpty() && sent.isNotEmpty()) {
                val cid = e.str("cid")
                val txt = e.str("text")
                val hit = (if (cid.isNotEmpty()) sent.firstOrNull { it.cid == cid } else null)
                    ?: if (txt.isNotEmpty()) sent.firstOrNull { it.text == txt }
                    else if ((e.optJSONArray("files")?.length() ?: 0) > 0) sent.firstOrNull { it.sending.isNotEmpty() }
                    else null
                if (hit != null) sent.remove(hit)
            }
        }
        for (e in added) if (e.opt("id") is Number) last = maxOf(last, e.getLong("id"))
        items = chat.items.toList()
        return true
    }

    /** Adds what is new in [evs], updates streaming events with an existing id in place, or starts over on [reset]. */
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
                if (e.str("text") != prev.str("text") || e.str("summary") != prev.str("summary") || e.str("command") != prev.str("command")) {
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
        val outOfOrder = kind != "session" && fresh.any { it.opt("id") is Number && it.getLong("id") < last }
        if (outOfOrder) {
            redraw(merged.sortedBy { if (it.opt("id") is Number) it.getLong("id") else Long.MAX_VALUE })
        } else if (replaced || drawn + fresh.size > PAGE_DRAWN_MAX) {
            // Rows stay bounded on a long session: past the cap they are drawn anew from the events raw keeps.
            redraw(merged)
        } else {
            val trimmed = merged.size > Store.PAGE_KEEP
            raw = if (trimmed) merged.takeLast(Store.PAGE_KEEP) else merged
            if (trimmed) reindex(raw)
            fresh.forEach(chat::add)
            drawn += fresh.size
        }
        return finish(fresh)
    }
}

/** Shared state, SSE stream, disk cache, and agent page controller for the phone and watch apps. */
abstract class BaseSeimeiModel<P : BasePrefs>(app: Application, val prefs: P) : AndroidViewModel(app), Dictation.Host {
    protected val store = Store(app.noBackupFilesDir)
    private val storedChat = viewModelScope.async(Dispatchers.IO) { if (prefs.device != null) store.read(Store.CHAT) else null }

    override var api = Api(prefs.server); protected set
    override val scope get() = viewModelScope

    var theme by mutableStateOf(prefs.theme); protected set
    var customTheme by mutableStateOf(prefs.customTheme); protected set
    var brand by mutableStateOf(prefs.brand); protected set
    var online by mutableStateOf(false); protected set
    var connected by mutableStateOf(false); protected set
    var busy by mutableStateOf(false); protected set
    /** What the dispatcher runs on: the default harness or a configured agent id. */
    var harness by mutableStateOf(""); protected set
    var live by mutableStateOf(""); protected set
    var liveLane by mutableStateOf("c"); protected set
    var liveRe by mutableStateOf(0L); protected set
    var items by mutableStateOf<List<Item>>(emptyList()); protected set
    var trail by mutableStateOf<List<Item>>(emptyList()); protected set
    var waiting by mutableStateOf(0); protected set
    var workers by mutableStateOf<List<JSONObject>>(emptyList()); protected set
    var sessions by mutableStateOf<List<JSONObject>>(emptyList()); protected set
    var threads by mutableStateOf<List<JSONObject>>(emptyList()); protected set
    var threadsArchived by mutableStateOf(0); protected set
    var allThreads by mutableStateOf<List<JSONObject>?>(null); protected set
    var lastCwd by mutableStateOf(""); protected set
    var usage by mutableStateOf<JSONObject?>(null); protected set
    var cost by mutableStateOf<JSONObject?>(null); protected set
    var costRefreshing by mutableStateOf(false); protected set
    var watches by mutableStateOf<List<JSONObject>>(emptyList()); protected set
    var panels by mutableStateOf<List<Panel>>(emptyList()); protected set
    var gallery by mutableStateOf<List<JSONObject>?>(null); protected set
    var page by mutableStateOf<Page?>(null); protected set
    var seen by mutableStateOf(try { JSONObject(prefs.seen) } catch (_: JSONException) { JSONObject() }); protected set
    var draft by mutableStateOf(prefs.draft); protected set
    val pending = mutableStateListOf<Pending>()
    var sent by mutableStateOf(0); protected set
    var snack by mutableStateOf<String?>(null)
    val dictation = Dictation(this)
    var asrOn by mutableStateOf(false); protected set
    var asrMode by mutableStateOf("transcribe"); protected set
    override val voiceNoteMode get() = asrMode == "voice_note"
    var voiceOn by mutableStateOf(false); protected set
    var voiceSpeed by mutableStateOf(prefs.voiceSpeed); protected set

    protected var events = ArrayList<JSONObject>()
    protected var chat = Chat()
    protected var trailChat = Chat(lane = "t")
    protected var lastId = 0L
    protected var stream: Job? = null
    protected var foreground = false
    protected var restored = false
    private var metaLoaded = false
    private val storedOutbox = viewModelScope.async(Dispatchers.IO) { if (prefs.device != null) store.read(Store.OUTBOX) else null }
    private var flushingPending = false
    // Shared network routing callback: pauses retries with no link and drops stale half-open sockets on wifi <-> cell handoff.
    private val cm: ConnectivityManager? = runCatching { app.getSystemService(ConnectivityManager::class.java) }.getOrNull()
    @Volatile protected var network: Network? = null
    @Volatile protected var routed = false
    private var routeRegistered = false
    private val routes = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(n: Network) { viewModelScope.launch { reroute(n) } }
        override fun onLost(n: Network) { viewModelScope.launch { if (n == network) reroute(null) } }
    }

    init {
        routeRegistered = runCatching { cm?.registerDefaultNetworkCallback(routes); cm != null }.getOrDefault(false)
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
        runCatching { Log.i("seimei", "route " + (n?.let { transport(cm?.getNetworkCapabilities(it)) } ?: "none")) }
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
    /** Counts page opens, so a slow answer for a page no longer wanted is dropped. */
    protected var opening = 0
    /** Live worker/thread events buffered while an uncached page fetch is in flight. */
    private var openingTargetId: String? = null
    private val openingBuffer = ArrayList<JSONObject>()

    private val deltaBuf = StringBuilder()
    private var deltaLane = "c"
    private var deltaRe = 0L
    private var deltaFlush: Job? = null
    private var lastDeltaFlush = 0L
    private var asrCheckedAt = 0L
    private var voiceCheckedAt = 0L

    // ---------- client policy hooks ----------

    protected abstract val isReady: Boolean
    protected abstract val clientName: String
    protected open val policy = StreamPolicy()
    protected open val activeTransport: Boolean get() = foreground
    protected open val hasNetwork: Boolean get() = !routed || network != null

    protected abstract fun currentView(): String
    protected open fun asrScreen(): String = if (page != null) "agents" else "chat"
    protected open fun onPresenceView(view: String) {}
    protected open fun onBrandChanged(brand: String) {}
    protected open fun onServerThemeChanged() {}
    protected open fun onSpeedChanged(speed: Double) {}
    protected open fun onConnectStart(scope: CoroutineScope, began: Long): Job? = null
    protected open suspend fun prepareStream(freshAuth: Boolean) {}
    /** Return false to stop the stream loop, true to force fresh auth on the next try, or null for normal backoff. */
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
            try { block() } catch (_: IOException) {}
        }
    }

    protected fun throttledCost(force: Boolean = false, block: suspend () -> Unit) {
        val now = System.currentTimeMillis()
        if (!force && now - costFetched < 15_000) return
        if (costRefreshing) return
        costFetched = now
        costRefreshing = true
        viewModelScope.launch {
            try { block() } catch (_: IOException) {} finally { costRefreshing = false }
        }
    }

    protected fun applyBrand(raw: String?) {
        val next = normalizeBrand(raw)
        if (next != brand) {
            brand = next
            prefs.brand = next
            onBrandChanged(next)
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

    // ---------- transport, stream and disk cache ----------

    protected fun wakePage() {
        val pg = page ?: return
        if (pg.kind == "session") {
            if (pg.poll?.isActive != true) pg.poll = viewModelScope.launch { pollSession(pg) }
            pg.poke.trySend(Unit)
        }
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
                    if (events.isEmpty()) loadHistory()
                    else if (!metaLoaded) catchUp()
                    api.stream(lastId, onOpen = { ch.trySend(OPEN) }) { ch.trySend(it) }
                } catch (e: CancellationException) {
                    ch.close()
                    throw e
                } catch (e: Exception) {
                    err = e
                }
                ch.close()
                reader.join()
                if (err != null) {
                    when (onStreamError(err)) {
                        false -> return@launch
                        true -> fresh = true
                        null -> if (err !is IOException && err !is JSONException) throw err
                    }
                }
                if (!isActive || !activeTransport || !hasNetwork) break
                val wasOnline = online
                if (wasOnline) wait = 1000L
                online = false
                grace?.cancel()
                onStreamDisconnected(wasOnline, began)
                val pause = if (policy.jitterBackoff) (wait * (0.8 + Math.random() * 0.4)).toLong() else wait
                delay(pause)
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
        // A send that got through while the connection was down is in the history now.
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
        if (c != null && events.isEmpty()) {
            val evs = c.optJSONArray("events").objects()
            if (evs.isNotEmpty()) {
                events = ArrayList(evs)
                lastId = events.last().optLong("id")
                onHistoryLoaded()
            }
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
                    val reply = o.optJSONObject("reply")?.let { ReplyTo(it.optLong("id"), it.str("text"), it.str("lane").ifEmpty { "c" }) }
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

    private fun scheduleWrite(delayMs: Long, now: Boolean, snapshot: () -> (() -> Unit)?): Job? = if (now) {
        snapshot()?.let { write -> viewModelScope.launch(Dispatchers.IO + NonCancellable) { write() } }
    } else viewModelScope.launch {
        delay(delayMs)
        val write = snapshot() ?: return@launch
        withContext(Dispatchers.IO + NonCancellable) { write() }
    }

    protected fun saveChat(now: Boolean = false) {
        if (!chatDirty || events.isEmpty() || prefs.device == null) return
        chatSave?.cancel()
        val delayMs = if (busy) maxOf(policy.chatSaveDelayMs, 5_000L) else policy.chatSaveDelayMs
        chatSave = scheduleWrite(delayMs, now) {
            if (!chatDirty || events.isEmpty() || prefs.device == null) return@scheduleWrite null
            chatDirty = false
            val snap = events.takeLast(Store.CHAT_KEEP)
            return@scheduleWrite { store.write(Store.CHAT, JSONObject().put("events", Store.tail(snap, Store.CHAT_KEEP)).toString()) }
        }
    }

    protected fun savePage(pg: Page, now: Boolean = false) {
        if (!pg.dirty || pg.id.isEmpty()) return
        pg.save?.cancel()
        pg.save = scheduleWrite(policy.pageSaveDelayMs, now) {
            if (!pg.dirty || pg.id.isEmpty()) return@scheduleWrite null
            pg.dirty = false
            val raw = ArrayList(pg.raw)
            val last = pg.last
            val row = pg.row
            val next = pg.next
            val key = Store.pageKey(pg.kind, pg.id)
            return@scheduleWrite {
                val data = JSONObject().put("events", JSONArray(raw)).put("last", last).put("row", row)
                    .put("shape", Store.SESSION_SHAPE).apply { next?.let { put("next", it) } }.toString()
                store.write(key, data)
            }
        }
    }

    protected fun resetChatState() {
        restored = true
        metaLoaded = false
        chatSave?.cancel()
        chatDirty = false
        clearLive()
        page?.let { it.poll?.cancel(); it.save?.cancel() }
        page = null
        opening++
        events = ArrayList()
        lastId = 0
        onChatReset()
        rebuild()
    }

    // ---------- chat rendering and streaming ----------

    protected fun rebuild() {
        val asks = Asks()
        chat = Chat(asks = asks)
        trailChat = Chat(lane = "t", asks = asks)
        events.forEach(::route)
        publish()
    }

    /** One event, drawn where it belongs: the trajectory gets it whole, the chat a fold line. */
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

    /** Placement of the streaming live bubble in a reversed list (`items.asReversed()`). */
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

    // Batch streaming text deltas so fast token bursts do not re-parse Markdown on every chunk.
    private fun pushDelta(ev: JSONObject) {
        val text = ev.str("text")
        if (text.isEmpty()) return
        if (live.isEmpty() && deltaBuf.isEmpty()) {
            deltaLane = if (ev.str("lane") == "t") "t" else "c"
            deltaRe = ev.optLong("re")
        }
        deltaBuf.append(text)
        val elapsed = System.currentTimeMillis() - lastDeltaFlush
        if (elapsed >= policy.deltaCoalesceMs) {
            flushDelta()
        } else if (deltaFlush?.isActive != true) {
            deltaFlush = viewModelScope.launch {
                delay(policy.deltaCoalesceMs - elapsed)
                flushDelta()
            }
        }
    }

    private fun setState(ev: JSONObject) {
        connected = ev.optBoolean("connected")
        busy = ev.optBoolean("busy")
        harness = ev.optString("harness")
        if (!busy) clearLive()
    }

    private fun handle(ev: JSONObject, deferPublish: Boolean = false): Boolean {
        if (ev === OPEN) {
            online = true
            presence()
            refreshPage()
            val now = System.currentTimeMillis()
            if (now - asrCheckedAt > policy.capsRefreshMs) checkAsr()
            if (now - voiceCheckedAt > policy.capsRefreshMs) checkFlag("api/voice", { voiceOn = it }, { voiceCheckedAt = it })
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
            if (type == "user" && ev.str("cid").isNotEmpty()) {
                if (pending.removeAll { it.cid == ev.str("cid") }) saveOutbox()
            }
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
        when (type) {
            "reset" -> {
                events = ArrayList()
                lastId = 0L
                clearLive()
                chatSave?.cancel()
                chatDirty = false
                viewModelScope.launch(Dispatchers.IO + NonCancellable) { store.drop(Store.CHAT) }
                onChatReset()
                rebuild()
            }
            "state" -> setState(ev)
            "delta" -> pushDelta(ev)
            "workers" -> takeWorkers(ev.optJSONArray("list").objects())
            "sessions" -> takeSessions(ev.optJSONArray("list").objects())
            "w" -> workerEvent(ev)
            "threads" -> takeThreads(ev)
            "s" -> pokeSession(ev.optLong("pid").toString())
            "usage" -> usage = ev
            "panels" -> takePanels(ev.optJSONArray("panels"))
            else -> onExtraStreamEvent(type, ev)
        }
        return false
    }

    // ---------- workers, sessions, threads and agent pages ----------

    private fun takeWorkers(list: List<JSONObject>) {
        workers = list
        page?.takeIf { it.kind == "worker" }?.let { pg ->
            list.firstOrNull { it.str("id") == pg.id }?.let { pg.row = pg.row.merged(it) }
        }
        onWorkersTaken()
    }

    private fun takeThreads(l: JSONObject) {
        threads = l.optJSONArray("list").objects()
        val moved = l.optInt("archived") != threadsArchived
        threadsArchived = l.optInt("archived")
        page?.takeIf { it.kind == "thread" && it.id.isNotEmpty() }?.let { pg ->
            threads.firstOrNull { it.str("id") == pg.id }?.let { pg.row = pg.row.merged(it) }
        }
        onThreadsTaken(moved)
    }

    private fun takeSessions(list: List<JSONObject>) {
        // A session seen for the first time starts read; only copy/persist seen when an unseen session arrives.
        if (list.any { val id = it.str("session_id"); id.isNotEmpty() && !seen.has(id) }) {
            val s = JSONObject().apply { seen.keys().forEach { put(it, seen.get(it)) } }
            for (x in list) {
                val id = x.str("session_id")
                if (id.isNotEmpty() && !s.has(id)) {
                    s.put(id, if (x.str("status") == "busy") 0.0 else x.optDouble("active", 0.0))
                }
            }
            if (s.length() > SEEN_CAP) {
                val keep = s.keys().asSequence().map { it to s.optDouble(it, 0.0) }
                    .sortedByDescending { it.second }.take(SEEN_CAP)
                val capped = JSONObject()
                for ((k, v) in keep) capped.put(k, v)
                saveSeen(capped)
            } else {
                saveSeen(s)
            }
        }
        sessions = list
        page?.takeIf { it.kind == "session" }?.let { pg ->
            list.firstOrNull { it.optLong("pid").toString() == pg.id }?.let { pg.row = pg.row.merged(it) }
        }
    }

    private fun saveSeen(s: JSONObject) {
        seen = s
        prefs.seen = s.toString()
    }

    protected fun markPageDirty(pg: Page) { pg.dirty = true }
    protected fun stopPagePoll() { page?.let { it.poll?.cancel(); it.poll = null } }
    protected fun pokeSession(id: String) { page?.takeIf { it.kind == "session" && it.id == id }?.poke?.trySend(Unit) }

    private suspend fun fetchSession(id: String, from: Long?, prevSid: String, dropOnReset: Boolean): JSONObject {
        var r = api.get(if (from != null) "api/sessions/$id?from=$from" else "api/sessions/$id")
        // A pid reused by another session, or a transcript that shrank: load it fresh.
        val nextSid = r.getJSONObject("session").str("session_id")
        val sidChanged = from != null && prevSid.isNotEmpty() && nextSid.isNotEmpty() && nextSid != prevSid
        val shrunk = from != null && r.opt("next") is Number && r.getLong("next") < from
        if ((sidChanged || shrunk) && !r.optBoolean("reset")) {
            if (dropOnReset) withContext(Dispatchers.IO) { store.drop(Store.pageKey("session", id)) }
            r = api.get("api/sessions/$id").put("reset", true)
        }
        return r
    }

    protected fun openPage(kind: String, id: String) {
        val token = ++opening
        openingTargetId = null
        openingBuffer.clear()
        page?.poll?.cancel()
        fun listedNow() = when (kind) {
            "worker" -> workers.firstOrNull { it.str("id") == id }
            "thread" -> threads.firstOrNull { it.str("id") == id } ?: allThreads?.firstOrNull { it.str("id") == id }
            else -> sessions.firstOrNull { it.optLong("pid").toString() == id }
        } ?: JSONObject()
        val prevList = when (kind) { "worker" -> workers; "thread" -> threads; else -> null }
        val immediate = if (policy.showPageBeforeFetch) Page(kind, id).also { it.row = listedNow(); page = it } else null
        // Buffer live worker/thread flashes before the async disk read starts so nothing emitted during store.read is dropped.
        if (immediate == null && (kind == "worker" || kind == "thread")) {
            openingTargetId = id
        }
        viewModelScope.launch {
            val kept = withContext(Dispatchers.IO) { store.read(Store.pageKey(kind, id)) }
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
                val r = if (kind == "session") fetchSession(id, cached?.next, cached?.row?.str("session_id").orEmpty(), dropOnReset = false)
                else api.get("api/${kind}s/$id" + if (cached != null && cached.last > 0) "?after=${cached.last}" else "")
                if (token != opening) return@launch
                val buffered = if (openingTargetId == id) ArrayList(openingBuffer) else emptyList()
                openingTargetId = null
                openingBuffer.clear()
                val pg = activePg ?: Page(kind, id)
                activePg = pg
                val curList = when (kind) { "worker" -> workers; "thread" -> threads; else -> null }
                val freshListed = listedNow()
                val prevNext = pg.next
                val prevRow = pg.row.toString()
                // On Wear (showPageBeforeFetch), preserve live flashes newer than the initial HTTP snapshot instead of wiping them on reset.
                val liveBeforeFetch = if (immediate != null && cached == null && !r.optBoolean("reset") && (kind == "worker" || kind == "thread")) pg.raw else emptyList()
                var changed = pg.take(r.getJSONArray("events").objects(), reset = cached == null || r.optBoolean("reset"))
                if (liveBeforeFetch.isNotEmpty()) {
                    val newer = liveBeforeFetch.filter { it.opt("id") is Number && it.getLong("id") > pg.last }
                    if (newer.isNotEmpty() && pg.take(newer, reset = false)) changed = true
                }
                if (buffered.isNotEmpty() && pg.take(buffered, reset = false)) changed = true
                when (kind) {
                    "worker", "thread" -> {
                        val fetched = r.getJSONObject(kind)
                        pg.row = if (prevList != null && curList !== prevList && freshListed.length() > 0) {
                            pg.row.merged(fetched).merged(freshListed)
                        } else {
                            pg.row.merged(freshListed).merged(fetched)
                        }
                    }
                    else -> { pg.row = pg.row.merged(freshListed); takeSession(pg, r) }
                }
                if (page !== pg) { page = pg; presence() }
                if (cached == null || changed || pg.next != prevNext || pg.row.toString() != prevRow) {
                    pg.dirty = true
                    savePage(pg)
                }
                if (kind == "thread") onThreadViewed(pg)
            } catch (e: HttpError) {
                if (immediate != null) immediate.note = if (e.code == 404) "Removed from server." else "Request failed (HTTP ${e.code})."
                else if (cached == null) snack = "Can't reach server."
                else if (e.code == 404) cached.note = "Removed from server. Showing cached copy."
            } catch (_: IOException) {
                if (immediate != null) immediate.note = "Can't reach server."
                else snack = if (cached == null) "Can't reach server." else "Offline. Showing cached copy."
            } finally {
                if (token == opening && openingTargetId == id) {
                    openingTargetId = null
                    openingBuffer.clear()
                }
                // Start session polling only after the initial fetch settles, so the two cannot race.
                if (activeTransport && kind == "session" && token == opening && activePg != null && page === activePg && activePg.poll?.isActive != true) {
                    activePg.poll = viewModelScope.launch { pollSession(activePg) }
                }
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
        val liveObj = r.optJSONObject("doing")?.let { d -> JSONObject(d.toString()).put("output", r.optJSONObject("live")?.optJSONArray("output") ?: JSONArray()) }
        if (liveObj?.toString() != pg.live?.toString()) pg.live = liveObj
        val id = pg.row.str("session_id")
        val active = pg.row.optDouble("active", 0.0)
        if (id.isNotEmpty() && seen.optDouble(id, -1.0) != active) saveSeen(JSONObject(seen.toString()).put(id, active))
    }

    private suspend fun pollSession(pg: Page) {
        while (activeTransport) {
            if (!hasNetwork) {
                pg.poke.receive()
                continue
            }
            // SSE "s" pokes pg.poke immediately on growth; this timer is only a low-frequency fallback.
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
                if (e.code == 404) { pg.reach = "The session has ended"; return }
            } catch (_: IOException) {
            }
        }
    }

    /** Back online: the open page fetches what came while the stream was down. */
    protected fun refreshPage(after: Long? = null) {
        if (page?.kind == "session") return wakePage()
        val pg = page?.takeIf { (it.kind == "worker" || it.kind == "thread") && it.id.isNotEmpty() } ?: return
        val prevList = if (pg.kind == "worker") workers else threads
        launchIo {
            val r = api.get("api/${pg.kind}s/${pg.id}?after=${after ?: pg.last}")
            if (page !== pg) return@launchIo
            val prevRow = pg.row.toString()
            val changed = pg.take(r.getJSONArray("events").objects(), reset = r.optBoolean("reset"))
            val curList = if (pg.kind == "worker") workers else threads
            val liveRow = curList.firstOrNull { it.str("id") == pg.id }
            val fetched = r.getJSONObject(pg.kind)
            pg.row = if (curList !== prevList && liveRow != null) {
                pg.row.merged(fetched).merged(liveRow)
            } else {
                val base = liveRow?.let { pg.row.merged(it) } ?: pg.row
                base.merged(fetched)
            }
            if (changed || pg.row.toString() != prevRow) { pg.dirty = true; savePage(pg) }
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
        val pg = page?.takeIf { (it.kind == "worker" || it.kind == "thread") && it.id == wid } ?: return
        val prev = pg.last
        val id = if (e.opt("id") is Number) e.getLong("id") else null
        val gapped = id != null && prev > 0 && id > prev + 1 && pg.gapAt != id
        if (pg.take(listOf(e), reset = false)) { pg.dirty = true; savePage(pg) }
        if (pg.kind == "thread") onThreadViewed(pg)
        if (gapped) { pg.gapAt = id; refreshPage(prev) }
    }

    fun closePage() {
        opening++
        openingTargetId = null
        openingBuffer.clear()
        page?.poll?.cancel()
        page = null
        onPageClosed()
    }

    /** Sends the page's draft and files: to a shikigami, a side thread, as the answer to an open question, or typed into a session. */
    fun pageSend() {
        val pg = page ?: return
        val text = pg.draft.trim()
        val files = pg.files
        if (text.isEmpty() && files.isEmpty()) return
        dictation.sent(pg.chatKey, text)
        pg.draft = ""
        pg.files = emptyList()
        val ask = pg.ask
        val shown = if (pg.kind != "session" || ask?.optBoolean("answerable") != true)
            Pending(UUID.randomUUID().toString().take(12), text.ifEmpty { files.joinToString(", ") { it.name } }, if (text.isEmpty()) files else emptyList()).also { pg.sent.add(it) }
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
                if (shown != null && (pg.kind == "worker" || pg.kind == "thread")) body.put("cid", shown.cid)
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
                        api.post("api/sessions/${pg.id}/answer", body.put("tool_id", ask.str("tool_id")))
                        viewModelScope.launch { delay(500); if (page === pg) pg.poke.trySend(Unit) }
                    }
                    else -> {
                        val r = api.post("api/sessions/${pg.id}/send", body)
                        if (r.optBoolean("held")) snack = r.str("note").ifEmpty { "Waiting for confirmation in session." }
                        else if (r.str("via") == "seimei") snack = "Relayed via $brand."
                        viewModelScope.launch { delay(500); if (page === pg) pg.poke.trySend(Unit) }
                    }
                }
                pg.note = null
                // If the stream missed the echo for a worker or thread send, pull its log.
                if (shown != null && pg.kind != "session") {
                    viewModelScope.launch { delay(800); if (page === pg && shown in pg.sent) refreshPage() }
                }
            } catch (e: IOException) {
                shown?.let { pg.sent.remove(it) }
                if (pg.draft.isEmpty()) pg.draft = text
                pg.files = files.filter { it.id != null } + pg.files
                pg.note = errorOf(e)
            }
        }
    }

    /** Presses option n (from 1) of the session's open question. */
    fun pageAnswer(n: Int, onDone: (Boolean) -> Unit) {
        val pg = page ?: return
        val ask = pg.ask ?: return
        viewModelScope.launch {
            try {
                api.post("api/sessions/${pg.id}/answer", JSONObject().put("tool_id", ask.str("tool_id")).put("option", n))
                pg.note = null
                viewModelScope.launch { delay(500); if (page === pg) pg.poke.trySend(Unit) }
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

    // ---------- lists and shared actions ----------

    fun loadThreads() = launchIo {
        val r = api.get("api/threads")
        allThreads = r.optJSONArray("threads").objects()
        lastCwd = r.str("cwd").ifEmpty { lastCwd }
    }

    private fun takePanels(arr: JSONArray?) {
        val parsed = parsePanels(arr)
        panels = parsed
        parsed.firstOrNull { it.id == "watches" }?.let { watches = watchesFromPanel(it) }
    }

    fun loadWatches() = launchIo {
        try {
            val r = api.get("api/panels")
            val arr = r.optJSONArray("panels")
            if (arr != null) {
                takePanels(arr)
                return@launchIo
            }
        } catch (_: HttpError) {
            // Fall back to legacy /api/watches on older servers.
        }
        watches = api.get("api/watches").optJSONArray("watches").objects()
    }

    fun loadGallery() = launchIo { gallery = api.get("api/gallery").optJSONArray("items").objects() }

    /** Tells the server which view is on screen: a finished turn notifies everywhere but on the chat. */
    protected fun presence() {
        val view = currentView()
        onPresenceView(view)
        if (!foreground || !online) return
        viewModelScope.launch {
            try { api.post("api/presence", JSONObject().put("view", view)) } catch (_: IOException) {} catch (_: JSONException) {}
        }
    }

    fun edit(text: String) {
        draft = text
        draftSave?.cancel()
        if (text.isEmpty()) { draftSave = null; prefs.draft = ""; return }
        draftSave = viewModelScope.launch { delay(500); prefs.draft = draft }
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
            } catch (_: IOException) {
            } catch (_: JSONException) {
                asrOn = false
            }
        }
    }

    private fun checkFlag(path: String, set: (Boolean) -> Unit, stamp: (Long) -> Unit) {
        viewModelScope.launch {
            try {
                set(api.get(path).optBoolean("enabled"))
                stamp(System.currentTimeMillis())
            } catch (_: IOException) {
            } catch (_: JSONException) {
                set(false)
            }
        }
    }

    /** The call bar's speed button: the next speed, for the partner's next words and the calls after. */
    fun nextSpeed() {
        val v = Voice.nextSpeed(voiceSpeed)
        prefs.voiceSpeed = v
        voiceSpeed = v
        onSpeedChanged(v)
    }

    /** What the server needs besides the audio (docs/asr.md). */
    fun asrHint(chat: String, text: String): JSONObject =
        JSONObject().put("client", clientName).put("chat", chat).put("screen", asrScreen()).put("draft", text.takeLast(2000))

    private fun saveOutbox() {
        if (prefs.device == null) return
        val arr = JSONArray()
        for (p in pending) {
            if ((p.queued || p.failed) && p.sending.isEmpty() && p.text.isNotEmpty()) {
                val o = JSONObject().put("cid", p.cid).put("text", p.text)
                p.reply?.let { r -> o.put("reply", JSONObject().put("id", r.id).put("text", r.text).put("lane", r.lane)) }
                arr.put(o)
            }
        }
        viewModelScope.launch(Dispatchers.IO + NonCancellable) {
            if (arr.length() > 0) store.write(Store.OUTBOX, JSONObject().put("items", arr).toString())
            else store.drop(Store.OUTBOX)
        }
    }

    protected fun sendChat(sending: List<Attachment> = emptyList(), reply: ReplyTo? = null, beforeSend: () -> Unit = {}) {
        val text = draft.trim()
        if (text.isEmpty() && sending.isEmpty()) return
        if (!online && sending.isNotEmpty()) { snack = "You're offline. Draft saved."; return }
        dictation.sent("chat", text)
        edit("")
        beforeSend()
        val p = Pending(UUID.randomUUID().toString().take(12), text, sending, reply, queued = !online)
        if (!online) {
            pending.add(p)
            sent++
            saveOutbox()
        } else {
            deliver(p)
        }
    }

    fun dropPending(p: Pending) {
        if (pending.remove(p)) saveOutbox()
    }

    fun retry(p: Pending) {
        pending.remove(p)
        saveOutbox()
        // Reuse the original cid so server-side idempotency prevents double-posting after a lost response.
        deliver(Pending(p.cid, p.text, p.sending.filter { it !is Attachment.Doc || it.id != null }, p.reply))
    }

    private fun flushPending() {
        if (flushingPending || !online) return
        val todo = pending.filter { !it.inflight && (it.queued || it.failed) && it.sending.none { a -> a is Attachment.Doc && a.id == null } }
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
            val imgs = JSONArray()
            p.sending.filterIsInstance<Attachment.Photo>().forEach { imgs.put(JSONObject().put("data", it.data)) }
            api.post("api/send", JSONObject().put("text", p.text).put("cid", p.cid).put("images", imgs)
                .put("files", JSONArray(docs.map { it.id })).apply { p.reply?.let { put("reply", it.id) } })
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

    /** Answers a card; a permission card also names its option, and a deny can carry a note for the agent. */
    fun decide(
        aid: String, approve: Boolean, option: String? = null, note: String? = null,
        landed: (Boolean) -> Unit = {}, retryOnFail: Boolean = true, onFail: () -> Unit,
    ) {
        viewModelScope.launch {
            try {
                api.post("api/approvals/$aid", JSONObject().put("decision", if (approve) "approve" else "deny")
                    .apply { option?.let { put("option", it) }; if (!note.isNullOrEmpty()) put("note", note) })
                landed(true)
            } catch (e: IOException) {
                // 409: answered elsewhere, the event stream settles the card.
                if (e is HttpError && e.code == 409) return@launch
                landed(false)
                onFail()
                if (retryOnFail) tell("Couldn't send your answer") { decide(aid, approve, option, note, landed, true, onFail) }
                else snack = "Couldn't send your answer"
            }
        }
    }

    /** Answers a card with a simple approve/deny choice; a permission card names "once" or "deny". */
    fun decide(a: Item.Approval, approve: Boolean, onFail: () -> Unit) =
        decide(a.aid, approve, if (a.options.isEmpty()) null else if (approve) "once" else "deny", retryOnFail = false, onFail = onFail)

    companion object {
        val OPEN = JSONObject()
    }
}
