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
import androidx.compose.runtime.*
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.core.content.FileProvider
import androidx.lifecycle.viewModelScope
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.util.Base64
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

enum class Phase {
    Pair,
    Locked,
    Ready,
}

data class Shared(val text: String, val uris: List<Uri>)

class Seimei(app: Application) : BaseSeimeiModel<Prefs>(app, Prefs(app)) {
    private val storedBoard =
        viewModelScope.async(Dispatchers.IO) {
            if (prefs.device != null) store.read(Store.TASKS) else null
        }
    private var boardSave: Job? = null
    private val saved =
        try {
            JSONObject(prefs.saved)
        } catch (e: JSONException) {
            JSONObject()
        }
    private val auth =
        AuthState(if (prefs.device != null && DeviceKey.exists()) Phase.Locked else Phase.Pair)
            .apply {
                pairServer.value = prefs.server.ifEmpty { null }
                lastServer.value = prefs.server
            }
    var phase by auth.phase
    var authBusy by auth.authBusy
    var authError by auth.authError
    var pairServer by auth.pairServer
    var serverError by auth.serverError
    var lastServer by auth.lastServer
    var loggedOut by auth.loggedOut
    private val boardState =
        BoardState().apply {
            boardOpen.value =
                try {
                    JSONObject(prefs.boardOpen)
                } catch (e: JSONException) {
                    JSONObject()
                }
        }
    var board by boardState.board
    var boardOpen by boardState.boardOpen
    var taskArch by boardState.taskArch
    var taskArchOpen by boardState.taskArchOpen
    var taskArchQuery by boardState.taskArchQuery
    private val searchState = SearchState()
    var searchQuery by searchState.query
    var searchHits by searchState.hits
    var searched by searchState.searched
    var searchMore by searchState.more
    var searching by searchState.searching
    private var searchRun = 0
    private val updateState = UpdateState<Release>()
    var release by updateState.release
    var checking by updateState.checking
    var installAllowed by updateState.installAllowed
    var about by updateState.about
    private var lastCheck = 0L
    private val fileState =
        FileState<LocalPreview, ArtifactRef>().apply {
            savedIds.value = saved.keys().asSequence().toSet()
        }
    var saving by fileState.saving
    var savedIds by fileState.savedIds
    var picturesSaved by fileState.picturesSaved
    var picturesSaving by fileState.picturesSaving
    var localPreview by fileState.localPreview
    var localImageViewer by fileState.localImageViewer
    var openArtifact by fileState.openArtifact
    var harnesses by mutableStateOf<Map<String, HarnessCaps>>(emptyMap())
        private set

    var defaultHarness by mutableStateOf("")
        private set

    var threadHarness by mutableStateOf("")
        private set

    var focusComposer by mutableStateOf(false)
    var goto by mutableStateOf<String?>(null)
    var hasOlder by mutableStateOf(false)
        private set

    var loadingOlder by mutableStateOf(false)
        private set

    var tab by mutableStateOf("chat")
        private set

    var said by mutableStateOf("")
    var undo: (() -> Unit)? = null
    var snackAction = "Undo"
    var barPx by mutableStateOf(0)
    var pageBarPx by mutableStateOf(0)
    var archOpen by mutableStateOf(false)
    var archQuery by mutableStateOf("")
    var threadArchOpen by mutableStateOf(false)
    var threadArchQuery by mutableStateOf("")
    var attachments by mutableStateOf<List<Attachment>>(emptyList())
        private set

    var pushTest by mutableStateOf<String?>(null)
    val laneSpot = HashMap<String, Triple<Int, Int, Boolean>>()
    val chatInView
        get() = tab == "chat" && page == null && foreground

    private var firstId = 0L
    private var backgroundSince = 0L
    private val imageCacheKb =
        (Runtime.getRuntime().maxMemory() / 1024L / 8L).toInt().coerceIn(16_384, 49_152)
    private val images =
        object : LruCache<String, ImageBitmap>(imageCacheKb) {
            override fun sizeOf(key: String, value: ImageBitmap): Int =
                maxOf(1, value.asAndroidBitmap().allocationByteCount / 1024)
        }
    private var allFetched = 0L
    private var tasksStale = true
    private var lastSavedBoard: String? = null
    private var pendingShare: Shared? = null
    private var seenJob: Job? = null
    private val olderLock = Mutex()

    private fun bodyError(e: HttpError): String? = runCatching {
        JSONObject(e.body).str("error")
    }
        .getOrNull()
        ?.ifEmpty { null }

    private fun waitOf(e: HttpError): Int = runCatching {
        JSONObject(e.body).optInt("wait")
    }
        .getOrDefault(0)

    private fun passwordError(e: HttpError): String {
        val wait = waitOf(e)
        return when {
            e.code == 401 && wait > 0 -> "Too many attempts. Try again in ${wait}s."
            e.code == 401 -> "Incorrect password."
            e.code == 403 -> "Address mismatch. Use the server's configured origin URL."
            else -> "Sign-in failed (HTTP ${e.code})."
        }
    }

    private fun reasonOf(e: Exception): String = (e.message ?: e.javaClass.simpleName).take(120)

    private fun uploadError(e: Exception): String =
        if (e is IOException) errorOf(e) else (e.message ?: e.javaClass.simpleName)

    private suspend fun postError(
        path: String,
        body: JSONObject = JSONObject(),
        ignore: Set<Int> = emptySet(),
    ): String? =
        try {
            api.post(path, body)
            null
        } catch (e: IOException) {
            if (e is HttpError && e.code in ignore) null else errorOf(e)
        }

    private suspend fun postResult(
        path: String,
        body: JSONObject = JSONObject(),
        ignore: Set<Int> = emptySet(),
    ): Pair<JSONObject?, String?> =
        try {
            api.post(path, body) to null
        } catch (e: IOException) {
            if (e is HttpError && e.code in ignore) null to null else null to errorOf(e)
        }

    private fun launchPost(
        path: String,
        body: JSONObject = JSONObject(),
        onOk: (JSONObject) -> Unit = {},
        onFail: (String) -> Unit = { snack = it },
    ) {
        viewModelScope.launch {
            try {
                onOk(api.post(path, body))
            } catch (e: IOException) {
                onFail(errorOf(e))
            }
        }
    }

    private fun uploadAttachment(
        doc: Attachment.Doc,
        prepare: suspend () -> () -> InputStream,
        remove: () -> Unit,
        fail: (Exception) -> Unit,
        cleanup: () -> Unit = {},
    ) {
        doc.job = viewModelScope.launch {
            try {
                val open = prepare()
                doc.id = api.upload(doc.name, open).str("id")
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                remove()
                fail(e)
            } finally {
                doc.uploading = false
                cleanup()
            }
        }
    }

    private suspend fun readBytes(
        cr: android.content.ContentResolver,
        uri: Uri,
        name: String,
    ): ByteArray =
        withContext(Dispatchers.IO) {
            cr.openInputStream(uri)?.use { it.readBytes() }
                ?: throw IOException("cannot read $name")
        }

    private suspend fun saveToMediaStore(
        collection: Uri,
        values: ContentValues,
        pendingKey: String,
        apiPath: String,
    ): Uri? {
        val cr = getApplication<Application>().contentResolver
        val uri =
            runCatching { withContext(Dispatchers.IO) { cr.insert(collection, values) } }
                .getOrNull() ?: return null
        val out = runCatching {
            withContext(Dispatchers.IO) { cr.openOutputStream(uri) }
        }
            .getOrNull()
        if (out == null) {
            withContext(Dispatchers.IO + NonCancellable) {
                runCatching { cr.delete(uri, null, null) }
            }
            return null
        }
        try {
            out.use { api.download(apiPath, it) }
            withContext(Dispatchers.IO) {
                cr.update(uri, ContentValues().apply { put(pendingKey, 0) }, null, null)
            }
            return uri
        } catch (e: Exception) {
            withContext(Dispatchers.IO + NonCancellable) {
                runCatching { cr.delete(uri, null, null) }
            }
            throw e
        }
    }

    private fun decode(
        raw: ByteArray,
        configure: (ImageDecoder, ImageDecoder.ImageInfo) -> Unit,
    ): Bitmap =
        ImageDecoder.decodeBitmap(ImageDecoder.createSource(raw)) { dec, info, _ ->
            dec.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            configure(dec, info)
        }

    private fun launchView(uri: Uri, name: String): Boolean =
        try {
            getApplication<Application>()
                .startActivity(
                    Intent(Intent.ACTION_VIEW)
                        .setDataAndType(uri, mimeOf(name))
                        .addFlags(
                            Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK
                        )
                )
            true
        } catch (_: ActivityNotFoundException) {
            false
        }

    private fun finishLogin() {
        Push.live = api
        phase = Phase.Ready
        start()
        registerPush()
        checkUpdate()
        pendingShare?.let {
            pendingShare = null
            applyShare(it)
        }
    }

    private suspend fun unlockKey(activity: Activity, guard: KeyGuard): Unlock =
        when (guard) {
            KeyGuard.Fingerprint -> fingerprint(activity, DeviceKey.signer(), brand)
            KeyGuard.ScreenLock -> {
                try {
                    DeviceKey.signer()
                } catch (e: UserNotAuthenticatedException) {}
                screenLock(activity, brand)
            }
            KeyGuard.Open -> Unlock.Ok(DeviceKey.signer())
        }

    override val policy = StreamPolicy(maxChatEvents = 800)
    override val isReady
        get() = phase == Phase.Ready

    override val clientName = "phone"

    override fun currentView() =
        when {
            page?.kind == "session" -> "session"
            page != null -> "page"
            else -> tab
        }

    override fun asrScreen() = if (page != null) "agents" else tab

    override fun onPresenceView(view: String) {
        Push.onChat = view == "chat"
        if (view == "chat") Push.cancel(getApplication(), "reply")
    }

    override fun onBrandChanged(brand: String) = Push.syncChannels(getApplication())

    override fun onServerThemeChanged() {
        themeMode = prefs.themeMode
        accent = prefs.accent
    }

    override fun onSpeedChanged(speed: Double) {
        CallService.call?.changeSpeed(speed)
    }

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

    override fun onHistoryMeta(r: JSONObject) {
        if (r.has("harnesses")) applyHello(r)
    }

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

    override fun onExtraStreamEvent(type: String, ev: JSONObject) {
        if (type == "tasks") takeBoard(ev)
    }

    override fun onWorkersTaken() {
        if (tab == "agents") refreshAll()
    }

    override fun onThreadsTaken(moved: Boolean) {
        if (tab == "threads" && (threadArchOpen || moved)) loadThreads()
    }

    override fun onThreadViewed(pg: Page) = seenSoon(pg)

    override fun onPageClosed() {
        if (tab == "chat") unread = 0
        presence()
    }

    override fun onConnectStart(scope: CoroutineScope, began: Long): Job {
        awaySince = null
        return scope.launch {
            delay(GRACE)
            if (!online && awaySince == null) awaySince = began
        }
    }

    override fun onStreamError(e: Exception): Boolean? =
        if (e is HttpError && e.code == 401) {
            lock()
            false
        } else null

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
        if (type == "voice" && ev.str("who") == "partner") CallService.call?.clearSaying()
        if (type == "approval_done") Push.settled(getApplication(), ev.str("aid"))
        if (System.currentTimeMillis() / 1000.0 - ev.optDouble("t", 0.0) < 60)
            spoken(ev)?.let { said = it }
        if (
            !chatInView &&
                !ev.inTraj() &&
                type in setOf("assistant", "approval", "worker", "image", "file", "artifact")
        )
            unread++
    }

    private fun applyHello(hello: JSONObject?) {
        val parsed = parseHarnesses(hello)
        if (parsed.map.isNotEmpty()) harnesses = parsed.map
        if (parsed.default.isNotEmpty()) defaultHarness = parsed.default
        if (parsed.thread.isNotEmpty()) threadHarness = parsed.thread
    }

    fun refreshServerMeta() {
        viewModelScope.launch {
            runCatching { api.get("api/auth/me") }
                .getOrNull()
                ?.let { setServerTheme(it.optJSONObject("theme")) }
            runCatching { api.get("api/hello") }.getOrNull()?.let(::applyHello)
        }
    }

    private fun harnessFor(thread: Boolean) =
        (if (thread) threadHarness else "").ifEmpty { defaultHarness }.ifEmpty { harness }

    fun modelsFor(row: JSONObject, thread: Boolean = false): List<String> =
        harnessModels(row, harnesses, harnessFor(thread))

    fun effortsFor(row: JSONObject, thread: Boolean = false): List<String> =
        harnessEfforts(row, harnesses, harnessFor(thread))

    private fun spoken(ev: JSONObject): String? =
        when (ev.str("type")) {
            "assistant" -> "$brand replied"
            "approval" -> {
                val who = ev.str("who").let { if (it.isEmpty() || it == "seimei") brand else it }
                when (ev.str("action")) {
                    "question" -> "$who asked a question"
                    "secret" -> "$who requested a secret"
                    else -> "$who wants to ${ev.str("target").ifEmpty { ev.str("action") }}"
                }
            }
            "approval_done" ->
                when (ev.str("outcome")) {
                    "approved" -> "Allowed"
                    "denied" -> "Denied"
                    else -> "Canceled"
                }
            "worker" ->
                when (ev.str("event")) {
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

    fun checkServer(typed: String) {
        if (authBusy) return
        serverError = null
        val a =
            when (val a = address(typed)) {
                is Address.Bad -> return run { serverError = a.why }
                is Address.Ok -> a
            }
        authBusy = true
        viewModelScope.launch {
            val notSeimei = "${a.shown} is not a $brand server."
            try {
                val hello = Api(a.url).get("api/hello")
                if (hello.has("seimei")) {
                    if (hello.has("name")) applyBrand(hello.str("name"))
                    setServerTheme(hello.optJSONObject("theme"))
                    applyHello(hello)
                    pairServer = a.url
                    authError = null
                } else serverError = notSeimei
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                serverError =
                    when {
                        e is HttpError ->
                            if (e.code == 421)
                                "Address mismatch. Use the server's configured origin URL."
                            else notSeimei
                        e is IOException -> "Can't reach ${a.shown}."
                        else -> notSeimei
                    }
            } finally {
                authBusy = false
            }
        }
    }

    fun changeServer() {
        lastServer = pairServer.orEmpty()
        pairServer = null
        authError = null
    }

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
                val claimCode =
                    if (password.isEmpty()) code
                    else {
                        try {
                            api.postAsPage(
                                "api/auth/password",
                                JSONObject().put("password", password),
                            )
                        } catch (e: HttpError) {
                            if (e.code != 401) throw e
                            authError = passwordError(e)
                            return@launch
                        }
                        api.postAsPage("api/devices/pair").getString("code")
                    }
                val pub = withContext(Dispatchers.Default) { DeviceKey.create(guard) }
                val r =
                    api.post(
                        "api/devices/claim",
                        JSONObject()
                            .put("code", claimCode)
                            .put("name", name.trim())
                            .put("public_key", pub),
                    )
                prefs.server = server
                prefs.keyGuard = guard
                prefs.device = r.getString("device")
                api.endPageSession()
                phase = Phase.Locked
                authBusy = false
                unlock(activity)
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                DeviceKey.delete()
                authError =
                    when (e) {
                        is HttpError ->
                            when (e.code) {
                                401 -> "Invalid or expired code."
                                403 -> "Address mismatch. Use the server's configured origin URL."
                                else -> "Request failed (HTTP ${e.code})."
                            }
                        is JSONException -> "Unexpected response from server."
                        is IOException -> "Can't reach ${server.substringAfter("://")}."
                        else -> "Couldn't create device key."
                    }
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
                val nonce =
                    try {
                        api.post("api/devices/challenge", JSONObject().put("device", device))
                            .getString("nonce")
                    } catch (e: HttpError) {
                        if (e.code == 401)
                            return@launch unpaired(
                                "This phone was unpaired on the server. Pair it again with a new code."
                            )
                        throw e
                    }
                val guard = prefs.keyGuard
                val unlocked =
                    try {
                        unlockKey(activity, guard)
                    } catch (e: KeyPermanentlyInvalidatedException) {
                        return@launch unpaired(guard.invalidated)
                    }
                val ready =
                    when (unlocked) {
                        is Unlock.Ok -> unlocked.signer
                        Unlock.Cancelled -> return@launch
                        is Unlock.Failed -> {
                            authError = unlocked.why
                            return@launch
                        }
                    }
                val sig = DeviceKey.sign(ready, nonce)
                val r =
                    api.post(
                        "api/devices/login",
                        JSONObject()
                            .put("device", device)
                            .put("nonce", nonce)
                            .put("signature", sig),
                    )
                api.token = r.getString("token")
                finishLogin()
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                authError =
                    when (e) {
                        is HttpError -> "Sign-in failed (HTTP ${e.code})."
                        is IOException -> "Can't reach server."
                        else -> "Couldn't sign in with device key."
                    }
            } finally {
                authBusy = false
            }
        }
    }

    fun passwordLogin(password: String) {
        if (authBusy || phase != Phase.Locked || password.isEmpty()) return
        authBusy = true
        authError = null
        viewModelScope.launch {
            try {
                api.postAsPage("api/auth/password", JSONObject().put("password", password))
                finishLogin()
            } catch (e: HttpError) {
                authError = passwordError(e)
            } catch (e: IOException) {
                authError = "Couldn't reach the server"
            } finally {
                authBusy = false
            }
        }
    }

    fun testPush() {
        pushTest = "Sending…"
        viewModelScope.launch {
            pushTest =
                try {
                    api.post("api/devices/push/test")
                    "Sent"
                } catch (e: HttpError) {
                    if (e.code == 409) "This phone has no notifications registered yet"
                    else "The server said: ${e.message}"
                } catch (e: IOException) {
                    "Couldn't reach the server"
                }
        }
    }

    fun registerPush() = launchIo { Delivery.register(getApplication(), api, prefs) }

    private fun unpaired(why: String?) {
        Delivery.forget(getApplication(), prefs)
        DeviceKey.delete()
        prefs.device = null
        applyBrand(null)
        setServerTheme(null)
        api.token = null
        Push.live = null
        auth.reset()
        phase = Phase.Pair
        authError = why
        forgetConversations()
    }

    private fun forgetConversations() {
        firstId = 0
        hasOlder = false
        boardState.reset()
        resetChatState()
        viewModelScope.launch(Dispatchers.IO) { store.clear() }
    }

    fun logOut() = lock(byHand = true)

    private fun lock(byHand: Boolean = false) {
        auth.reset()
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

    fun setTheme(
        name: String? = null,
        mode: String? = null,
        accent: String? = null,
        flavor: String? = null,
    ) {
        if (name != null) {
            prefs.theme = name
            theme = name
        }
        if (mode != null) {
            prefs.themeMode = mode
            themeMode = mode
        }
        if (accent != null) {
            prefs.accent = accent
            this.accent = accent
        }
        if (flavor != null) {
            prefs.flavor = flavor
            this.flavor = flavor
        }
    }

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

    fun onStart() {
        foreground = true
        CallService.call?.trackLevels = true
        if (chatInView) unread = 0
        Push.visible = true
        Push.lockAt = Long.MAX_VALUE
        Push.clear(getApplication<Application>())
        installAllowed = Updater.canInstall(getApplication())
        if (phase != Phase.Ready) return
        if (System.currentTimeMillis() - lastCheck > UPDATE_CHECK_INTERVAL_MS) checkUpdate()
        if (backgroundSince > 0 && System.currentTimeMillis() - backgroundSince > LOCK_AFTER)
            return lock()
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

    fun retryNow() = connect()

    private fun shown() {
        firstId = events.firstOrNull()?.optLong("id") ?: 0
        hasOlder = firstId > 1
        rebuild()
    }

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
        } catch (_: IOException) {} finally {
            loadingOlder = false
        }
    }

    fun showLane(l: String, key: String? = null) {
        lane = l
        goto = key
        tab =
            when (l) {
                "t" -> "trajectory"
                "k" -> "tasks"
                else -> "chat"
            }
        if (l == "k") ensureBoard()
        if (l == "c" && page == null) unread = 0
        presence()
    }

    fun replyIn(r: ReplyTo) {
        replyTo = r
        focusComposer = true
        showLane("c")
    }

    fun cancelReply() {
        replyTo = null
    }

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

    private fun ensureBoard() {
        if (!tasksStale || !online) return
        tasksStale = false
        loadBoard()
    }

    private fun loadBoard() = launchIo { takeBoard(api.get("api/tasks")) }

    fun tick(id: String, done: Boolean, offerUndo: Boolean = true) {
        val b = board ?: return
        val shown = b.copyWith()
        shown
            .optJSONArray("tasks")
            .objects()
            .firstOrNull { it.str("id") == id }
            ?.let {
                it.put("state", if (done) "done" else "open")
                    .put(
                        "done_at",
                        if (done) System.currentTimeMillis() / 1000.0 else JSONObject.NULL,
                    )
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

    fun loadTaskArch() = launchIo {
        taskArch = api.get("api/tasks/archive").optJSONArray("tasks").objects()
    }

    fun toggleProject(name: String, open: Boolean) {
        boardOpen = boardOpen.copyWith(name to open)
        prefs.boardOpen = boardOpen.toString()
    }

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

    private fun refreshAll(force: Boolean = false) {
        val now = System.currentTimeMillis()
        if (!force && now - allFetched < 2000) return
        allFetched = now
        launchIo {
            val all = api.get("api/workers").getJSONArray("workers").objects()
            allWorkers = all
            val gone =
                all.filter { it.optBoolean("archived") }
                    .map { Store.pageKey("worker", it.str("id")) }
            withContext(Dispatchers.IO) { gone.forEach(store::drop) }
        }
    }

    fun openWorker(id: String) = openPage("worker", id)

    fun openThread(id: String) = openPage("thread", id)

    fun openSession(pid: Long) = openPage("session", pid.toString())

    fun loadMetrics(pg: Page) {
        if (pg.kind == "worker")
            launchIo {
                pg.metrics = api.get("api/workers/${pg.id}/metrics").optJSONObject("metrics")
            }
    }

    fun openDraft(quote: ReplyTo? = null) {
        opening++
        stopPagePoll()
        val row = JSONObject().put("name", "").put("state", "new")
        if (quote != null)
            row.put("quote", JSONObject().put("id", quote.id).put("text", quote.text))
        page = Page("thread", "").also { it.row = row }
        presence()
    }

    private fun seenSoon(pg: Page) {
        seenJob?.cancel()
        seenJob = viewModelScope.launch {
            delay(800)
            if (page !== pg || !foreground || pg.id.isEmpty()) return@launch
            try {
                api.post("api/threads/${pg.id}/seen", JSONObject().put("last", pg.last))
            } catch (_: IOException) {}
        }
    }

    fun threadRow(row: JSONObject) {
        val id = row.str("id")
        fun put(list: List<JSONObject>) = list.map {
            if (it.str("id") == id) it.merged(row) else it
        }
        threads = put(threads)
        allThreads = allThreads?.let(::put)
        page
            ?.takeIf { it.kind == "thread" && it.id == id }
            ?.let {
                it.row = it.row.merged(row)
                markPageDirty(it)
            }
    }

    suspend fun threadSummary(id: String): Result<String> {
        val (r, err) = postResult("api/threads/$id/summary")
        return if (r != null) Result.success(r.str("text"))
        else Result.failure(IOException(err ?: "Request failed."))
    }

    suspend fun threadPost(id: String, text: String): String? {
        val err = postError("api/threads/$id/post", JSONObject().put("text", text))
        if (err == null) {
            undo = {
                closePage()
                show("chat")
            }
            snackAction = "Show"
            snack = "Sent to $brand"
        }
        return err
    }

    suspend fun threadTune(id: String, model: String): String? {
        val (r, err) = postResult("api/threads/$id/tune", JSONObject().put("model", model))
        if (r != null) threadRow(r)
        return err
    }

    suspend fun threadShikigami(id: String, body: JSONObject): String? {
        val (r, err) = postResult("api/threads/$id/shikigami", body)
        if (r != null) {
            r.optJSONObject("thread")?.let(::threadRow)
            val worker = r.str("worker")
            undo = { openWorker(worker) }
            snackAction = "Open"
            snack = "Summoned ${r.str("name")}"
        }
        return err
    }

    fun panelAction(panelId: String, actionId: String, itemId: String = "") {
        viewModelScope.launch {
            val err =
                try {
                    api.post(
                        "api/panels/$panelId/$actionId",
                        if (itemId.isNotEmpty()) JSONObject().put("id", itemId) else JSONObject(),
                    )
                    null
                } catch (e: HttpError) {
                    if (
                        e.code == 404 &&
                            panelId == "watches" &&
                            actionId == "remove" &&
                            itemId.isNotEmpty()
                    ) {
                        removeWatchLegacy(itemId)
                        null
                    } else errorOf(e)
                } catch (e: IOException) {
                    errorOf(e)
                }
            if (err != null) snack = err
            else if (panelId == "watches" && actionId == "remove") {
                watches = watches.filter { it.str("id") != itemId }
                snack = "Removed"
            }
            loadWatches()
        }
    }

    private suspend fun removeWatchLegacy(id: String) {
        val err = postError("api/watches/$id/remove")
        if (err == null) {
            watches = watches.filter { it.str("id") != id }
            snack = "Removed"
        } else snack = err
    }

    fun removeWatch(id: String) = panelAction("watches", "remove", id)

    fun workerRetry(id: String) {
        launchPost(
            "api/workers/$id/send",
            JSONObject().put("text", "Please retry.").put("files", JSONArray()),
            onOk = { snack = "Retrying" },
        )
    }

    fun search(q: String, more: Boolean = false) {
        val run = ++searchRun
        if (q.isBlank()) {
            searched = ""
            searchHits = emptyList()
            searchMore = false
            searching = false
            return
        }
        val before =
            if (more)
                searchHits.lastOrNull()?.let {
                    java.math.BigDecimal.valueOf(it.optDouble("t")).toPlainString()
                }
            else null
        searching = true
        viewModelScope.launch {
            try {
                val r =
                    api.get(
                        "api/search?q=" +
                            java.net.URLEncoder.encode(q, "UTF-8") +
                            (before?.let { "&before=$it" } ?: "")
                    )
                if (run != searchRun) return@launch
                val hits = r.arr("hits").objects()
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

    fun openHit(h: JSONObject) {
        when (h.str("in")) {
            "thread" -> openThread(h.str("log"))
            "worker" -> openWorker(h.str("log"))
            else ->
                viewModelScope.launch {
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

    private fun fileMeta(uri: Uri): Pair<String, Long> =
        try {
            getApplication<Application>()
                .contentResolver
                .query(
                    uri,
                    arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                    null,
                    null,
                    null,
                )
                ?.use { c ->
                    if (c.moveToFirst())
                        (c.getString(0) ?: "file") to (if (c.isNull(1)) -1L else c.getLong(1))
                    else null
                }
        } catch (e: Exception) {
            null
        } ?: ("file" to -1L)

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
            val isImage =
                mime in PICTURES || mime.startsWith("image/") || name.lowercase().endsWith(".gif")
            val isGif = mime == "image/gif" || name.lowercase().endsWith(".gif")
            val doc = Attachment.Doc(name, null, gif = isGif)
            pg.files = pg.files + doc
            uploadAttachment(
                doc,
                prepare = {
                    val bytes =
                        if (hold != null || isImage) {
                            val b = readBytes(cr, uri, name)
                            if (b.size.toLong() > MAX_FILE)
                                throw IOException("$name is larger than 50 MB.")
                            if (isImage)
                                doc.preview = withContext(Dispatchers.Default) { decodePreview(b) }
                            if (isGifBytes(b)) {
                                doc.name = nameWithExt(rawName, "image/gif")
                                doc.gif = isGif || isAnimatedGif(b)
                            }
                            b
                        } else null
                    if (bytes != null) ({ bytes.inputStream() })
                    else {
                        withContext(Dispatchers.IO) {
                            cr.openInputStream(uri)?.close()
                                ?: throw IOException("cannot read $name")
                        }
                        ({ cr.openInputStream(uri) ?: throw IOException("cannot read $name") })
                    }
                },
                remove = { pg.files = pg.files - doc },
                fail = { e ->
                    pg.note =
                        when (e) {
                            is SecurityException -> "Can't read ${doc.name}."
                            is IOException -> "Couldn't upload ${doc.name}: ${errorOf(e)}"
                            else -> "Couldn't upload ${doc.name}."
                        }
                },
                cleanup = { hold?.hashCode() },
            )
        }
    }

    fun pageDetach(d: Attachment.Doc) {
        val pg = page ?: return
        pg.files = pg.files - d
        d.job?.cancel()
    }

    override fun onVoiceNote(target: String, wav: ByteArray) {
        val name = "voice-note.wav"
        if (target == "chat") {
            if (attachments.count { it is Attachment.Doc } >= MAX_FILES) return
            val doc = Attachment.Doc(name)
            attachments = attachments + doc
            uploadAttachment(
                doc,
                prepare = { { wav.inputStream() } },
                remove = { attachments = attachments - doc },
                fail = {
                    chat.local("Couldn't upload $name: ${uploadError(it)}")
                    publish()
                },
            )
            return
        }
        val pg = page?.takeIf { it.chatKey == target } ?: return
        if (pg.files.size >= MAX_FILES) return
        val doc = Attachment.Doc(name)
        pg.files = pg.files + doc
        uploadAttachment(
            doc,
            prepare = { { wav.inputStream() } },
            remove = { pg.files = pg.files - doc },
            fail = { pg.note = "Couldn't upload $name: ${uploadError(it)}" },
        )
    }

    fun setArchived(a: Agent, on: Boolean, offerUndo: Boolean = true) {
        val path = "api/${a.kind}s/${a.id}/archive"
        showArchived(a, on)
        if (on && page?.let { it.kind == a.kind && it.id == a.id } != true)
            viewModelScope.launch(Dispatchers.IO) { store.drop(Store.pageKey(a.kind, a.id)) }
        if (offerUndo) {
            undo = { setArchived(a, !on, false) }
            snack = "${if (on) "Archived" else "Unarchived"} ${a.name}"
        }
        viewModelScope.launch {
            val failed =
                try {
                    api.post(path, JSONObject().put("archived", on))
                    null
                } catch (e: HttpError) {
                    bodyError(e) ?: "Couldn't ${if (on) "archive" else "unarchive"} ${a.name}"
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
        fun flag(list: List<JSONObject>, key: String) = list.map {
            if (it.str(key) == a.id) it.copyWith("archived" to on) else it
        }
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
        page
            ?.takeIf { it.kind == a.kind && it.id == a.id }
            ?.let {
                it.row = it.row.copyWith("archived" to on)
                markPageDirty(it)
            }
    }

    fun workerSettle(id: String) = launchIo { api.post("api/workers/$id/settle") }

    suspend fun workerTune(pg: Page, body: JSONObject): String? =
        try {
            pg.row = pg.row.merged(api.post("api/workers/${pg.id}/tune", body))
            markPageDirty(pg)
            loadMetrics(pg)
            null
        } catch (e: HttpError) {
            bodyError(e) ?: e.body.trim().take(200).ifEmpty { "Request failed (HTTP ${e.code})." }
        } catch (_: IOException) {
            "Can't reach server."
        }

    suspend fun workerLaptop(id: String): String? = postError("api/workers/$id/laptop")

    fun handoff(pg: Page) {
        val worker = pg.kind == "worker"
        launchPost(
            if (worker) "api/workers/${pg.id}/release" else "api/sessions/${pg.id}/adopt",
            onOk = {
                if (worker) {
                    closePage()
                    snack = "Moved ${pg.row.str("name")} to your terminal."
                } else snack = "Approve the handoff card in Chat."
            },
        )
    }

    fun refreshCost(force: Boolean = false) =
        throttledCost(force = force) {
            coroutineScope {
                val uJob = async {
                    runCatching { api.get(if (force) "api/usage?refresh=1" else "api/usage") }
                        .getOrNull()
                }
                val cJob = async { runCatching { api.get("api/cost") }.getOrNull() }
                val tJob = async { runCatching { api.get("api/usage/today") }.getOrNull() }
                uJob.await()?.let { if (it.str("type") == "usage") usage = it }
                cJob.await()?.let { if (it.has("all")) cost = it }
                tJob.await()?.let { if (it.str("type") == "usage_today") usageToday = it }
            }
        }

    fun pickHarness(key: String) {
        usageHarness = key
        prefs.usageHarness = key
    }

    fun startCall() = CallService.start(getApplication(), api, voiceSpeed)

    fun send() =
        sendChat(attachments, replyTo) {
            attachments = emptyList()
            replyTo = null
            if (lane != "c") lane = "c"
        }

    fun editPending(p: Pending) {
        pending.remove(p)
        if (p.text.isNotEmpty()) edit(if (draft.isBlank()) p.text else "$draft\n${p.text}")
        val keep = p.sending.filter { it !is Attachment.Doc || it.id != null }
        if (keep.isNotEmpty()) attachments = attachments + keep
        if (replyTo == null && p.reply != null) replyTo = p.reply
        focusComposer = true
    }

    fun interrupt(onFail: () -> Unit = {}) {
        launchPost(
            "api/interrupt",
            onFail = {
                snack = it
                onFail()
            },
        )
    }

    fun giveSecret(aid: String, value: String, landed: (String?) -> Unit) {
        viewModelScope.launch {
            landed(
                postError(
                    "api/approvals/$aid/secret",
                    JSONObject().put("value", value),
                    setOf(409),
                )
            )
        }
    }

    fun deleteSecret(name: String, done: () -> Unit) {
        viewModelScope.launch {
            postError("api/secrets/$name/delete", ignore = setOf(404))?.let {
                snack = "Couldn't delete $name: $it"
            }
            done()
        }
    }

    fun attach(uris: List<Uri>) = attachImages(uris, mimeHint = null, hold = null)

    fun attachFromKeyboard(uris: List<Uri>, mimeHint: String?, hold: Any?) =
        attachImages(uris, mimeHint, hold)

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
                        val raw = readBytes(cr, uri, rawName)
                        if (raw.size.toLong() > MAX_FILE) {
                            chat.local("$rawName is larger than 50 MB.")
                            publish()
                            continue
                        }
                        val mime = cr.getType(uri)?.takeIf { it.isNotEmpty() } ?: mimeHint.orEmpty()
                        if (isAnimatedGif(raw)) {
                            val name = nameWithExt(rawName, "image/gif")
                            val preview = withContext(Dispatchers.Default) { decodePreview(raw) }
                            if (
                                raw.size <= MAX_MODEL_BYTES &&
                                    preview != null &&
                                    attachments.count { it is Attachment.Photo } < MAX_IMAGES
                            )
                                attachments =
                                    attachments +
                                        Attachment.Photo(
                                            Base64.getEncoder().encodeToString(raw),
                                            preview,
                                            gif = true,
                                        )
                            else if (attachments.count { it is Attachment.Doc } < MAX_FILES)
                                uploadBytes(name, raw, preview, gif = true)
                        } else {
                            if (attachments.count { it is Attachment.Photo } >= MAX_IMAGES) break
                            attachments =
                                attachments +
                                    withContext(Dispatchers.Default) { prepare(raw, mime) }
                        }
                    } catch (e: Exception) {
                        chat.local("Couldn't read that image")
                        publish()
                    }
                }
            } finally {
                hold?.hashCode()
            }
        }
    }

    private fun uploadBytes(name: String, raw: ByteArray, preview: ImageBitmap?, gif: Boolean) {
        val doc = Attachment.Doc(name, preview, gif = gif)
        attachments = attachments + doc
        uploadAttachment(
            doc,
            prepare = { { raw.inputStream() } },
            remove = { attachments = attachments - doc },
            fail = {
                chat.local("Couldn't upload $name: ${uploadError(it)}")
                publish()
            },
        )
    }

    fun detach(a: Attachment) {
        attachments = attachments - a
        if (a is Attachment.Doc) a.job?.cancel()
    }

    fun attachFiles(uris: List<Uri>) {
        val cr = getApplication<Application>().contentResolver
        val pictures = mutableListOf<Uri>()
        for (uri in uris) {
            val (name, size) = fileMeta(uri)
            val mime = cr.getType(uri).orEmpty()
            val isPicture = mime in PICTURES || name.lowercase().endsWith(".gif")
            if (
                isPicture &&
                    attachments.count { it is Attachment.Photo } + pictures.size < MAX_IMAGES
            ) {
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
            uploadAttachment(
                doc,
                prepare = {
                    withContext(Dispatchers.IO) {
                        cr.openInputStream(uri)?.close() ?: throw IOException("cannot read $name")
                    }
                    ({ cr.openInputStream(uri) ?: throw IOException("cannot read $name") })
                },
                remove = { attachments = attachments - doc },
                fail = { e ->
                    chat.local(
                        if (e is SecurityException)
                            "Can't read $name. Share it again from the source app."
                        else "Couldn't upload $name: ${uploadError(e)}"
                    )
                    publish()
                },
            )
        }
        if (pictures.isNotEmpty()) attach(pictures)
    }

    fun share(s: Shared) {
        show("chat")
        if (phase == Phase.Ready && (api.token != null || api.pageSession)) applyShare(s)
        else pendingShare = s
    }

    private fun applyShare(s: Shared) {
        if (s.text.isNotBlank())
            edit(
                listOf(draft.trimEnd(), s.text.trim()).filter { it.isNotEmpty() }.joinToString("\n")
            )
        if (s.uris.isNotEmpty()) attachFiles(s.uris)
    }

    fun checkUpdate() {
        if (!Updater.enabled || checking) return
        checking = true
        lastCheck = System.currentTimeMillis()
        viewModelScope.launch {
            try {
                val a = api.get("api/app")
                val code = a.optInt("code")
                release =
                    if (a.optBoolean("available") && code > BuildConfig.VERSION_CODE)
                        Release(a.str("version"), code, a.optLong("size"))
                    else null
            } catch (e: IOException) {} catch (e: JSONException) {} finally {
                checking = false
            }
        }
    }

    fun installUpdate() {
        val r = release ?: return
        if (Updater.state is Updating.Downloading) return
        viewModelScope.launch { Updater.install(getApplication(), api, r) }
    }

    private suspend fun saveDownload(name: String, apiPath: String): Uri {
        val app = getApplication<Application>()
        val safeName = name.replace('/', '_').ifBlank { "download" }
        val values =
            ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, safeName)
                put(MediaStore.Downloads.MIME_TYPE, mimeOf(safeName))
                put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/seimei")
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
        saveToMediaStore(
                MediaStore.Downloads.EXTERNAL_CONTENT_URI,
                values,
                MediaStore.Downloads.IS_PENDING,
                apiPath,
            )
            ?.let {
                return it
            }
        val dir =
            withContext(Dispatchers.IO) {
                (app.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)
                        ?: File(app.filesDir, "downloads"))
                    .apply { mkdirs() }
            }
        var dest = File(dir, safeName)
        if (dest.exists()) {
            val base = safeName.substringBeforeLast('.', safeName)
            val ext =
                safeName.substringAfterLast('.', "").let {
                    if (it.isEmpty() || base == safeName) "" else ".$it"
                }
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

    fun fileTap(f: FileRef) {
        if (f.id in saving) return
        val have = saved.str(f.id).takeIf { it.isNotEmpty() }?.let(Uri::parse)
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
                if (e !is CancellationException) {
                    val reason = reasonOf(e)
                    chat.local(
                        if ((e as? HttpError)?.code == 404) "${f.name} has expired on the server"
                        else "Couldn't download ${f.name} ($reason)"
                    )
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

    private fun exists(uri: Uri) =
        try {
            getApplication<Application>()
                .contentResolver
                .query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { it.count > 0 } == true
        } catch (e: Exception) {
            false
        }

    private fun openFile(uri: Uri, f: FileRef) {
        if (!launchView(uri, f.name)) {
            chat.local("No app on this phone opens ${f.name}. It's in Downloads/seimei.")
            publish()
        }
    }

    private fun decodePreview(raw: ByteArray, maxSide: Int = 256): ImageBitmap? =
        try {
            decode(raw) { dec, info ->
                    val k = maxOf(1, maxOf(info.size.width, info.size.height) / maxSide)
                    dec.setTargetSize(maxOf(1, info.size.width / k), maxOf(1, info.size.height / k))
                }
                .asImageBitmap()
        } catch (_: Exception) {
            null
        }

    private fun prepare(raw: ByteArray, mime: String): Attachment {
        val gif = isGifBytes(raw)
        if (gif && isAnimatedGif(raw) && raw.size <= MAX_MODEL_BYTES) {
            val preview =
                decodePreview(raw, 256)
                    ?: ImageDecoder.decodeBitmap(ImageDecoder.createSource(raw)).asImageBitmap()
            return Attachment.Photo(Base64.getEncoder().encodeToString(raw), preview, gif = true)
        }
        var scaled = false
        val bmp =
            decode(raw) { dec, info ->
                val side = maxOf(info.size.width, info.size.height)
                if (side > MAX_SIDE) {
                    scaled = true
                    val f = MAX_SIDE.toFloat() / side
                    dec.setTargetSize((info.size.width * f).toInt(), (info.size.height * f).toInt())
                }
            }
        val lossless = mime in setOf("image/png", "image/gif", "image/webp")
        val bytes =
            if (!scaled && lossless && raw.size <= 3_500_000) raw
            else {
                val flat = Bitmap.createBitmap(bmp.width, bmp.height, Bitmap.Config.ARGB_8888)
                try {
                    android.graphics.Canvas(flat).apply {
                        drawColor(android.graphics.Color.WHITE)
                        drawBitmap(bmp, 0f, 0f, null)
                    }
                    ByteArrayOutputStream()
                        .also { flat.compress(Bitmap.CompressFormat.JPEG, 85, it) }
                        .toByteArray()
                } finally {
                    flat.recycle()
                }
            }
        val preview = decodePreview(raw, 256)?.also { bmp.recycle() } ?: bmp.asImageBitmap()
        return Attachment.Photo(Base64.getEncoder().encodeToString(bytes), preview, gif = gif)
    }

    private suspend fun loadImage(
        key: String,
        apiPath: String,
        full: Boolean,
        cap: Int,
    ): ImageBitmap? {
        if (!full)
            images.get(key)?.let {
                return it
            }
        return try {
            val bytes = api.bytes(apiPath)
            val bmp =
                withContext(Dispatchers.Default) {
                    decode(bytes) { dec, info ->
                            val side = maxOf(info.size.width, info.size.height)
                            if (side > cap) {
                                val f = cap.toFloat() / side
                                dec.setTargetSize(
                                    (info.size.width * f).toInt(),
                                    (info.size.height * f).toInt(),
                                )
                            }
                        }
                        .asImageBitmap()
                }
            if (!full) images.put(key, bmp)
            bmp
        } catch (_: Exception) {
            null
        }
    }

    suspend fun image(name: String, full: Boolean = false): ImageBitmap? =
        loadImage(
            name,
            if (full) "api/files/$name" else "api/files/$name?w=thumb",
            full,
            if (full) 4096 else 2048,
        )

    data class LocalPreview(
        val name: String,
        val path: String,
        val lines: List<String>,
        val start: Int = 0,
        val end: Int = 0,
        val truncated: Boolean = false,
        val error: String? = null,
    )

    suspend fun fetchArtifact(a: ArtifactRef): String =
        api.text(a.url.ifEmpty { "api/artifacts/${a.id}" })

    fun downloadArtifact(a: ArtifactRef) {
        val ext = if (a.kind == "svg") ".svg" else ".html"
        val clean =
            a.title.trim().replace(Regex("[^a-zA-Z0-9._ -]+"), "_").trimStart('.').ifEmpty {
                "artifact"
            }
        val fileName = if (clean.lowercase().endsWith(ext)) clean else "$clean$ext"
        val path = a.url.trimStart('/').ifEmpty { "api/artifacts/${a.id}" } + "?download=1"
        viewModelScope.launch {
            try {
                saveDownload(fileName, path)
                tell("Saved $fileName to Downloads", null)
            } catch (e: Exception) {
                if (e !is CancellationException) {
                    tell("Couldn't download $fileName (${reasonOf(e)})", null)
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
                val r = JsonReader(api.get("api/local?path=${localPathParam(target.path)}"))
                when (r.str("kind")) {
                    "image" -> localImageViewer = r.str("path", target.path)
                    "text" -> {
                        val arr = r.arr("lines")
                        val lines = List(arr.length()) { arr.optString(it) }
                        localPreview =
                            LocalPreview(
                                r.str("name", fallbackName),
                                r.str("path", target.path),
                                lines,
                                target.start,
                                target.end,
                                r.bool("truncated"),
                            )
                    }
                    else ->
                        downloadLocalFile(
                            r.str("path", target.path),
                            r.str("name", fallbackName),
                            openAfter = true,
                        )
                }
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                val msg =
                    when ((e as? HttpError)?.code) {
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

    private fun saveToPictures(
        key: String,
        displayName: String,
        mimeName: String,
        apiPath: String,
        onError: () -> Unit,
    ) {
        if (key in picturesSaving || key in picturesSaved) return
        picturesSaving = picturesSaving + key
        viewModelScope.launch {
            try {
                val values =
                    ContentValues().apply {
                        put(MediaStore.Images.Media.DISPLAY_NAME, displayName)
                        put(MediaStore.Images.Media.MIME_TYPE, mimeOf(mimeName))
                        put(
                            MediaStore.Images.Media.RELATIVE_PATH,
                            Environment.DIRECTORY_PICTURES + "/seimei",
                        )
                        put(MediaStore.Images.Media.IS_PENDING, 1)
                    }
                saveToMediaStore(
                    MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
                    values,
                    MediaStore.Images.Media.IS_PENDING,
                    apiPath,
                ) ?: throw IOException("no Pictures")
                picturesSaved = picturesSaved + key
            } catch (e: Exception) {
                if (e !is CancellationException) onError()
            } finally {
                picturesSaving = picturesSaving - key
            }
        }
    }

    fun saveLocalPicture(path: String) {
        val fileName = path.substringAfterLast('/').ifEmpty { "image.png" }
        saveToPictures(
            "local:$path",
            fileName,
            fileName,
            "api/local?raw=1&download=1&path=${localPathParam(path)}",
        ) {
            tell("Couldn't save $fileName", null)
        }
    }

    fun downloadLocalFile(path: String, name: String, openAfter: Boolean = false) {
        viewModelScope.launch {
            try {
                val uri =
                    saveDownload(name, "api/local?raw=1&download=1&path=${localPathParam(path)}")
                if (openAfter && launchView(uri, name)) return@launch
                tell("Saved $name to Downloads", null)
            } catch (e: Exception) {
                if (e !is CancellationException) {
                    tell("Couldn't download $name (${reasonOf(e)})", null)
                }
            }
        }
    }

    fun savePicture(name: String) {
        saveToPictures(
            name,
            "seimei-${name.take(8)}.${name.substringAfterLast('.')}",
            name,
            "api/files/$name",
        ) {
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

        fun isGifBytes(raw: ByteArray): Boolean =
            raw.size >= 6 && String(raw, 0, 6).let { it == "GIF87a" || it == "GIF89a" }

        fun isAnimatedGif(raw: ByteArray): Boolean =
            isGifBytes(raw) &&
                runCatching {
                        ImageDecoder.decodeDrawable(ImageDecoder.createSource(raw)) is
                            AnimatedImageDrawable
                    }
                    .getOrDefault(false)

        fun nameWithExt(name: String, mime: String): String {
            if ('.' in name) return name
            val ext =
                when (mime) {
                    "image/gif" -> "gif"
                    "image/webp" -> "webp"
                    "image/png" -> "png"
                    "image/jpeg" -> "jpg"
                    else -> return name
                }
            return "${name.ifEmpty { "image" }}.$ext"
        }

        fun mimeOf(name: String) =
            MimeTypeMap.getSingleton()
                .getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())
                ?: "application/octet-stream"

        private const val UPDATE_CHECK_INTERVAL_MS = 12 * 3_600_000L
    }
}
