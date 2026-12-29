package com.hisamiowo.seimei

import android.net.NetworkCapabilities
import java.io.*
import java.net.URLEncoder
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.*
import okhttp3.*
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import okio.Buffer
import okio.BufferedSink
import okio.buffer
import okio.sink
import okio.source
import org.json.JSONObject

fun transport(c: NetworkCapabilities?): String {
    if (c == null) return "none"
    val names =
        listOf(
            NetworkCapabilities.TRANSPORT_BLUETOOTH to "bluetooth",
            NetworkCapabilities.TRANSPORT_WIFI to "wifi",
            NetworkCapabilities.TRANSPORT_CELLULAR to "cellular",
            NetworkCapabilities.TRANSPORT_ETHERNET to "ethernet",
            NetworkCapabilities.TRANSPORT_VPN to "vpn",
        )
    return names
        .filter { c.hasTransport(it.first) }
        .joinToString("+") { it.second }
        .ifEmpty { "other" }
}

class HttpError(val code: Int, val body: String) : IOException("HTTP $code: ${body.take(200)}")

object SseEvent {
    fun parse(line: String): JSONObject? =
        if (line.startsWith("data:")) JSONObject(line.substring(5).trim()) else null
}

/** The server's HTTP API. After login every call carries the bearer token. */
class Api(server: String) {
    val base = server.trimEnd('/') + "/"
    private val origin = base.trimEnd('/')

    @Volatile
    var token: String? = null
        set(value) {
            if (field != value) {
                field = value
                synchronized(etags) { etags.clear() }
            }
        }

    @Volatile private var cookie: String? = null
    private val etags =
        object : LinkedHashMap<String, Pair<String, ByteArray>>(32, 0.75f, true) {
            override fun removeEldestEntry(
                eldest: MutableMap.MutableEntry<String, Pair<String, ByteArray>>?
            ) = size > 64
        }

    private val client =
        OkHttpClient.Builder()
            .connectTimeout(10, TimeUnit.SECONDS)
            .readTimeout(75, TimeUnit.SECONDS)
            .build()

    private fun request(path: String) =
        Request.Builder().url(base + path).apply {
            token?.let { header("Authorization", "Bearer $it") }
            cookie?.let { header("Cookie", it).header("Origin", origin) }
        }

    private fun read(r: Response): ByteArray {
        val body = r.body.bytes()
        if (!r.isSuccessful) throw HttpError(r.code, String(body).take(2000))
        return body
    }

    private suspend fun call(req: Request): ByteArray =
        withContext(Dispatchers.IO) {
            client.newCall(req).execute().use(::read)
        }

    suspend fun get(path: String): JSONObject =
        withContext(Dispatchers.IO) {
            val key = base + path
            val cached = synchronized(etags) { etags[key] }
            val req =
                request(path).apply { cached?.let { header("If-None-Match", it.first) } }.build()
            client.newCall(req).execute().use { r ->
                if (r.code == 304 && cached != null)
                    return@use JSONObject(String(cached.second, Charsets.UTF_8))
                val body = read(r)
                val tag = r.header("ETag")
                if (!tag.isNullOrEmpty() && body.size <= 512 * 1024)
                    synchronized(etags) { etags[key] = tag to body }
                JSONObject(String(body, Charsets.UTF_8))
            }
        }

    suspend fun bytes(path: String) = call(request(path).build())

    suspend fun text(path: String) = String(bytes(path.trimStart('/')), Charsets.UTF_8)

    private suspend fun json(
        method: String,
        path: String,
        body: JSONObject? = null,
        page: Boolean = false,
    ): JSONObject =
        withContext(Dispatchers.IO) {
            val req =
                request(path)
                    .apply {
                        if (page) header("Origin", origin)
                        val b = (body ?: JSONObject()).toString().toRequestBody(JSON)
                        when (method) {
                            "POST" -> post(b)
                            "PUT" -> put(b)
                        }
                    }
                    .build()
            client.newCall(req).execute().use { r ->
                val text = r.body.string()
                if (!r.isSuccessful) throw HttpError(r.code, text.take(2000))
                if (page) r.header("Set-Cookie")?.let { cookie = it.substringBefore(';') }
                JSONObject(text)
            }
        }

    suspend fun post(path: String, body: JSONObject = JSONObject()): JSONObject =
        json("POST", path, body)

    suspend fun put(path: String, body: JSONObject = JSONObject()): JSONObject =
        json("PUT", path, body)

    suspend fun postAsPage(path: String, body: JSONObject = JSONObject()): JSONObject =
        json("POST", path, body, page = true)

    val pageSession
        get() = cookie != null

    suspend fun endPageSession() {
        if (cookie == null) return
        try {
            postAsPage("api/auth/logout")
        } catch (_: IOException) {} finally {
            cookie = null
        }
    }

    private suspend fun <T> await(req: Request, read: (okhttp3.ResponseBody) -> T): T =
        suspendCancellableCoroutine { cont ->
            val call = client.newCall(req)
            cont.invokeOnCancellation { call.cancel() }
            call.enqueue(
                object : okhttp3.Callback {
                    override fun onFailure(call: okhttp3.Call, e: IOException) =
                        cont.resumeWithException(e)

                    override fun onResponse(call: okhttp3.Call, response: okhttp3.Response) =
                        response.use { r ->
                            runCatching {
                                    if (!r.isSuccessful)
                                        throw HttpError(r.code, r.body.string().take(2000))
                                    read(r.body)
                                }
                                .fold({ cont.resume(it) }, { cont.resumeWithException(it) })
                        }
                }
            )
        }

    suspend fun asr(wav: ByteArray, hint: JSONObject): JSONObject {
        val h = buildString {
            for (c in hint.toString()) if (c.code < 0x80) append(c)
            else append("\\u%04x".format(c.code))
        }
        val req = request("api/asr").header("X-Seimei-Asr", h).post(wav.toRequestBody(WAV)).build()
        return JSONObject(await(req) { it.string() })
    }

    suspend fun upload(name: String, open: () -> InputStream): JSONObject {
        val body =
            object : RequestBody() {
                override fun contentType() = OCTET

                override fun writeTo(sink: BufferedSink) {
                    val input = runCatching {
                        open()
                    }
                        .getOrElse {
                            if (it is IOException) throw it
                            throw IOException("cannot read the file", it)
                        }
                    input.use { sink.writeAll(it.source()) }
                }
            }
        val req = request("api/upload?name=" + URLEncoder.encode(name, "UTF-8")).post(body).build()
        return JSONObject(await(req) { it.string() })
    }

    suspend fun download(
        path: String,
        out: OutputStream,
        progress: (Long) -> Unit = {},
    ) =
        await(request(path).build()) { body ->
            val src = body.source()
            val buf = Buffer()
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

    @Volatile private var current: okhttp3.Call? = null

    fun closeStream() {
        current?.cancel()
    }

    fun dropConnections() {
        client.connectionPool.evictAll()
        current?.cancel()
    }

    suspend fun stream(
        after: Long,
        onOpen: () -> Unit,
        onEvent: (JSONObject) -> Unit,
    ) =
        withContext(Dispatchers.IO) {
            val req =
                request("api/stream?after=$after&ping=45&cap=250")
                    .header("Accept", "text/event-stream")
                    .build()
            val call = client.newCall(req).also { current = it }
            val ctx = currentCoroutineContext()
            ctx[Job]?.invokeOnCompletion { call.cancel() }
            call.execute().use { r ->
                if (!r.isSuccessful) throw HttpError(r.code, "stream")
                onOpen()
                val src = r.body.source()
                while (true) {
                    ctx.ensureActive()
                    val line = src.readUtf8Line() ?: break
                    SseEvent.parse(line)?.let(onEvent)
                }
            }
        }

    fun socket(path: String, listener: WebSocketListener): WebSocket =
        client
            .newBuilder()
            .readTimeout(0, TimeUnit.SECONDS)
            .pingInterval(45, TimeUnit.SECONDS)
            .build()
            .newWebSocket(request(path).build(), listener)

    companion object {
        val JSON = "application/json".toMediaType()
        val OCTET = "application/octet-stream".toMediaType()
        val WAV = "audio/wav".toMediaType()
    }
}
