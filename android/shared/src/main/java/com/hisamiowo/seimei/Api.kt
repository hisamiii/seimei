package com.hisamiowo.seimei

import android.net.NetworkCapabilities
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.URLEncoder
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okio.BufferedSink
import okio.buffer
import okio.sink
import okio.source
import org.json.JSONObject

/** The transports a network runs on, for logs and stats, like "bluetooth" for a watch through its phone's proxy or "wifi". */
fun transport(c: NetworkCapabilities?): String {
    if (c == null) return "none"
    val names = listOf(NetworkCapabilities.TRANSPORT_BLUETOOTH to "bluetooth", NetworkCapabilities.TRANSPORT_WIFI to "wifi",
        NetworkCapabilities.TRANSPORT_CELLULAR to "cellular", NetworkCapabilities.TRANSPORT_ETHERNET to "ethernet", NetworkCapabilities.TRANSPORT_VPN to "vpn")
    return names.filter { c.hasTransport(it.first) }.joinToString("+") { it.second }.ifEmpty { "other" }
}

class HttpError(val code: Int, val body: String) : IOException("HTTP $code: ${body.take(200)}")

/** The server's HTTP API. After login every call carries the bearer token. */
class Api(server: String) {
    val base = server.trimEnd('/') + "/"

    @Volatile
    var token: String? = null
        set(value) {
            if (field != value) {
                field = value
                clearEtagCache()
            }
        }

    /** The password sign-in's browser session (name=value), held until the phone is paired.
     * When the lock screen's Log in opened it, it is held until the app locks again. */
    @Volatile
    private var cookie: String? = null

    // Bounded weak-ETag cache for GET JSON responses so unchanged polls return 304 Not Modified with zero body bytes.
    private val etagLock = Any()
    private val etags = object : LinkedHashMap<String, Pair<String, ByteArray>>(32, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Pair<String, ByteArray>>?) = size > 64
    }

    private fun clearEtagCache() = synchronized(etagLock) { etags.clear() }

    // The server pings the stream every 45 s (requested via ?ping=45), so 75 s of silence means the link is dead.
    private val client = OkHttpClient.Builder()
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(75, TimeUnit.SECONDS)
        .build()

    private fun request(path: String) = Request.Builder().url(base + path).apply {
        token?.let { header("Authorization", "Bearer $it") }
        // A page session goes with the page's Origin, as the browser sends it
        cookie?.let { header("Cookie", it).header("Origin", base.trimEnd('/')) }
    }

    private suspend fun call(req: Request): ByteArray = withContext(Dispatchers.IO) {
        client.newCall(req).execute().use { r ->
            val body = r.body.bytes()
            if (!r.isSuccessful) throw HttpError(r.code, String(body).take(2000))
            body
        }
    }

    suspend fun get(path: String): JSONObject = withContext(Dispatchers.IO) {
        val key = base + path
        val cached = synchronized(etagLock) { etags[key] }
        val req = request(path).apply {
            cached?.let { header("If-None-Match", it.first) }
        }.build()
        client.newCall(req).execute().use { r ->
            if (r.code == 304 && cached != null) {
                return@use JSONObject(String(cached.second, Charsets.UTF_8))
            }
            val body = r.body.bytes()
            if (!r.isSuccessful) throw HttpError(r.code, String(body).take(2000))
            val tag = r.header("ETag")
            if (!tag.isNullOrEmpty() && body.size <= 512 * 1024) {
                synchronized(etagLock) { etags[key] = tag to body }
            }
            JSONObject(String(body, Charsets.UTF_8))
        }
    }

    suspend fun bytes(path: String) = call(request(path).build())

    suspend fun text(path: String) = String(bytes(path.trimStart('/')), Charsets.UTF_8)

    suspend fun post(path: String, body: JSONObject = JSONObject()): JSONObject {
        val req = request(path).post(body.toString().toRequestBody(JSON)).build()
        return JSONObject(String(call(req)))
    }

    suspend fun put(path: String, body: JSONObject = JSONObject()): JSONObject {
        val req = request(path).put(body.toString().toRequestBody(JSON)).build()
        return JSONObject(String(call(req)))
    }

    /**
     * A call as the web page makes it (the password sign-in): with the server's own Origin, keeping the session cookie it sets.
     * The server checks the Origin against its configured one, so [base] must be that address.
     */
    suspend fun postAsPage(path: String, body: JSONObject = JSONObject()): JSONObject = withContext(Dispatchers.IO) {
        val req = request(path).header("Origin", base.trimEnd('/')).post(body.toString().toRequestBody(JSON)).build()
        client.newCall(req).execute().use { r ->
            val text = r.body.string()
            if (!r.isSuccessful) throw HttpError(r.code, text.take(2000))
            r.headers("Set-Cookie").firstOrNull()?.let { cookie = it.substringBefore(';') }
            JSONObject(text)
        }
    }

    val pageSession get() = cookie != null

    /** Ends the password sign-in's session; the phone logs in with its own key from now on. */
    suspend fun endPageSession() {
        if (cookie == null) return
        try {
            postAsPage("api/auth/logout")
        } catch (e: IOException) {
            // It expires on its own; nothing on the phone holds it any more.
        } finally {
            cookie = null
        }
    }

    /** Runs a call that stops at once when its coroutine is cancelled, reading the body with [read]. */
    private suspend fun <T> await(req: Request, read: (okhttp3.ResponseBody) -> T): T = suspendCancellableCoroutine { cont ->
        val call = client.newCall(req)
        cont.invokeOnCancellation { call.cancel() }
        call.enqueue(object : okhttp3.Callback {
            override fun onFailure(call: okhttp3.Call, e: IOException) = cont.resumeWithException(e)
            override fun onResponse(call: okhttp3.Call, response: okhttp3.Response) = response.use { r ->
                try {
                    if (!r.isSuccessful) throw HttpError(r.code, r.body.string().take(2000))
                    cont.resume(read(r.body))
                } catch (e: Exception) {
                    cont.resumeWithException(e)
                }
            }
        })
    }

    /** A 16 kHz mono WAV to transcribe, with the context hint (docs/asr.md): {text, raw, fixed, ...}. */
    suspend fun asr(wav: ByteArray, hint: JSONObject): JSONObject {
        // A header is ASCII: anything else in the draft goes as a JSON escape.
        val h = buildString { for (c in hint.toString()) if (c.code < 0x80) append(c) else append("\\u%04x".format(c.code)) }
        val req = request("api/asr").header("X-Seimei-Asr", h).post(wav.toRequestBody(WAV)).build()
        return JSONObject(await(req) { it.string() })
    }

    /** Streams a file up to the server; [open] is read once, never held in memory whole. */
    suspend fun upload(name: String, open: () -> InputStream): JSONObject {
        val body = object : RequestBody() {
            override fun contentType() = OCTET
            override fun writeTo(sink: BufferedSink) {
                // Anything but an IOException thrown here would crash OkHttp's thread, not fail the call.
                val input = try {
                    open()
                } catch (e: IOException) {
                    throw e
                } catch (e: Exception) {
                    throw IOException("cannot read the file", e)
                }
                input.use { sink.writeAll(it.source()) }
            }
        }
        val req = request("api/upload?name=" + URLEncoder.encode(name, "UTF-8")).post(body).build()
        return JSONObject(await(req) { it.string() })
    }

    /** Streams a server file into [out], telling [progress] the bytes so far. */
    suspend fun download(path: String, out: OutputStream, progress: (Long) -> Unit = {}) = await(request(path).build()) { body ->
        val src = body.source()
        val buf = okio.Buffer()
        var done = 0L
        out.sink().buffer().use { sink ->
            while (true) {
                val n = src.read(buf, 1L shl 16)
                if (n < 0) break
                sink.write(buf, n)
                done += n
                progress(done)
            }
        }
    }

    @Volatile
    private var current: okhttp3.Call? = null

    /**
     * Closes the event stream's connection now.
     * Cancelling the coroutine alone waits for the blocked read, until the server next writes; meanwhile the server thinks the app is on screen.
     */
    fun closeStream() {
        current?.cancel()
    }

    /** The device's network changed: a connection over the old one can hang until its timeout, so the next calls open new ones. */
    fun dropConnections() {
        client.connectionPool.evictAll()
        current?.cancel()
    }

    /** Reads the event stream until it drops; each data line is one JSON event. */
    suspend fun stream(after: Long, onOpen: () -> Unit, onEvent: (JSONObject) -> Unit) = withContext(Dispatchers.IO) {
        val req = request("api/stream?after=$after&ping=45&cap=250").header("Accept", "text/event-stream").build()
        val call = client.newCall(req)
        current = call
        val ctx = currentCoroutineContext()
        ctx[kotlinx.coroutines.Job]?.invokeOnCompletion { call.cancel() }
        call.execute().use { r ->
            if (!r.isSuccessful) throw HttpError(r.code, "stream")
            onOpen()
            val src = r.body.source()
            while (true) {
                ctx.ensureActive()
                val line = src.readUtf8Line() ?: break
                if (line.startsWith("data:")) onEvent(JSONObject(line.substring(5).trim()))
            }
        }
    }

    /** Opens a WebSocket with this login: the voice call's socket. Pings find a dead link; no read timeout between messages, as the partner may be quiet. */
    fun socket(path: String, listener: okhttp3.WebSocketListener): okhttp3.WebSocket =
        client.newBuilder().readTimeout(0, TimeUnit.SECONDS).pingInterval(45, TimeUnit.SECONDS).build()
            .newWebSocket(request(path).build(), listener)

    companion object {
        val JSON = "application/json".toMediaType()
        val OCTET = "application/octet-stream".toMediaType()
        val WAV = "audio/wav".toMediaType()
    }
}
