package com.hisamiowo.seimei

import android.annotation.SuppressLint
import android.content.Context
import android.media.*
import android.media.audiofx.*
import android.net.ConnectivityManager
import android.os.*
import androidx.compose.runtime.*
import java.util.UUID
import java.util.concurrent.*
import java.util.concurrent.atomic.*
import okhttp3.*
import okio.ByteString
import okio.ByteString.Companion.toByteString
import org.json.*

// One voice call (docs/voice.md): mic PCM16 up the socket, partner audio down to an AudioTrack, on its own threads.
class VoiceCall(
    private val ctx: Context,
    private val api: Api,
    val speed: Double?,
    echo: Double,
    private val host: Host,
    soft: Boolean = false,
) {
    interface Host {
        fun tell(text: String)

        fun ended(call: VoiceCall, why: String)
    }

    var state by mutableStateOf("connecting")
        private set

    var muted by mutableStateOf(false)
        private set

    @Volatile var trackLevels = true
    var levels by mutableStateOf(List(BARS) { 0f })
        private set

    var seconds by mutableStateOf(0)
        private set

    val since = System.currentTimeMillis() / 1000.0
    var talking by mutableStateOf(false)
        private set

    var playing by mutableStateOf(false)
        private set

    var saying by mutableStateOf("")
        private set

    val label
        get() = if (muted) "Muted" else LABELS[state] ?: ""

    val echo
        get() = up.barge.echo

    private val main = Handler(Looper.getMainLooper())
    private val am = ctx.getSystemService(AudioManager::class.java)
    private val lock = Any()
    private val log = Playlog()
    private val jitter = Jitter()
    // Each chunk carries the cut it belongs to: a chunk from before a cut never plays.
    private val queue = LinkedBlockingQueue<Chunk>()
    // Around track writes and flush, so a cut drops everything at once and written frames stay true.
    private val trackLock = Any()
    private var written = 0L
    private var partnerEnd = 0L
    private var ahead = Voice.RATE * AHEAD_MS / 1000
    private var wrote = 0L
    private var wrotePower = 0.0
    private var headBase = 0L
    @Volatile private var headTotal = 0L
    @Volatile private var route = ""
    @Volatile private var gen = 0
    @Volatile private var running = true
    @Volatile private var open = false
    @Volatile private var wasOpen = false
    @Volatile private var retryCount = 0
    private val callId = UUID.randomUUID().toString().replace("-", "").take(16)
    private var retryTask: Runnable? = null
    private val over = AtomicBoolean(false)
    private var ws: WebSocket? = null
    private var rec: AudioRecord? = null
    private var track: AudioTrack? = null
    private val effects = ArrayList<AudioEffect>()
    private var focus: AudioFocusRequest? = null
    private var mode = AudioManager.MODE_NORMAL
    @Volatile private var lineDone = false
    @Volatile private var heard = 0f
    @Volatile private var got = 0
    @Volatile private var played = 0.0
    @Volatile private var cutS = 0.0
    @Volatile private var flushes = 0
    private var aec = "none"
    private var ns = "none"
    private val offered = runCatching {
        AudioEffect.queryEffects()?.map { it.name } ?: emptyList()
    }
        .getOrDefault(emptyList())
    private val aecOffered = runCatching { AcousticEchoCanceler.isAvailable() }.getOrDefault(false)
    @Volatile private var fx = emptyList<String>()
    private val canceller = Aec.make()
    private var echoIn = 0.0
    private val shelf = if (soft) Shelf() else null
    @Volatile private var voiceIn = 0.0
    @Volatile private var voiceFrames = 0
    private var echoOut = 0.0
    private var echoFrames = 0
    @Volatile private var aheadMs = 0
    private val alive = AtomicInteger(2)

    private class Chunk(val gen: Int, val samples: ShortArray, val db: Double)

    private val up =
        Uplink(
            echo,
            object : Uplink.Out {
                override fun level() = synchronized(lock) { log.level(now()) }

                override fun busy() = synchronized(lock) { log.busy(now()) }

                override fun barge() {
                    cut()
                    text(Voice.up("barge"))
                }

                override fun send(f: ShortArray) {
                    if (open) ws?.send(Voice.bytes(f).toByteString())
                }
            },
        )

    private fun now() = System.nanoTime() / 1e9

    private fun makeRecord(): AudioRecord? {
        val min =
            AudioRecord.getMinBufferSize(
                Voice.RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
        val r =
            try {
                AudioRecord(
                    MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                    Voice.RATE,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    maxOf(min, Voice.FRAME * 2 * 16),
                )
            } catch (e: Exception) {
                return null
            }
        if (r.state != AudioRecord.STATE_INITIALIZED) {
            r.release()
            return null
        }
        return r
    }

    private fun makeTrack(session: Int): AudioTrack? {
        val outMin =
            AudioTrack.getMinBufferSize(
                Voice.RATE,
                AudioFormat.CHANNEL_OUT_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
        return try {
            AudioTrack.Builder()
                .setAudioAttributes(ATTRS)
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setSampleRate(Voice.RATE)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .build()
                )
                .setTransferMode(AudioTrack.MODE_STREAM)
                .setBufferSizeInBytes(maxOf(outMin, Voice.RATE * 2 * TRACK_MS / 1000))
                .setSessionId(session)
                .build()
                .also(::threshold)
        } catch (e: Exception) {
            null
        }
    }

    @SuppressLint("MissingPermission") // the voice button asks for it first
    fun start(): Boolean {
        route()
        val r = makeRecord() ?: return false.also { unroute() }
        rec = r
        // With the app's own canceller, the platform's are made only to switch them off: two cancellers would fight.
        val on = canceller == null
        aec = attach(r.audioSessionId, on) { AcousticEchoCanceler.create(it) }
        ns = attach(r.audioSessionId, on) { NoiseSuppressor.create(it) }
        up.gate = canceller == null && aec != "on"
        val t = makeTrack(r.audioSessionId)
        if (t == null) {
            for (fx in effects) fx.release()
            r.release()
            unroute()
            return false
        }
        track = t
        ws = api.socket(Voice.path(speed, callId = callId), listener)
        Thread(::record, "voice-mic").start()
        Thread(::playback, "voice-out").start()
        return true
    }

    // A streaming track starts only at its start threshold (the whole buffer by default); this one holds AHEAD_MS plus silence.
    private fun threshold(t: AudioTrack) {
        val n =
            if (Build.VERSION.SDK_INT >= 31) t.setStartThresholdInFrames(Voice.FRAME)
            else t.setBufferSizeInFrames(Voice.RATE * AHEAD_MS / 1000)
        if (n > 0) ahead = maxOf(ahead, n)
    }

    fun hangUp() = finish("")

    fun changeSpeed(v: Double) = text(JSONObject().put("type", "speed").put("speed", v).toString())

    fun toggleMute() {
        mute(!muted)
        text(JSONObject().put("type", "mute").put("muted", muted).toString())
    }

    private fun mute(on: Boolean) {
        muted = on
        up.muted = on
    }

    fun clearSaying() {
        saying = ""
        lineDone = false
    }

    @Suppress("DEPRECATION")
    private fun route() {
        mode = am.mode
        am.mode = AudioManager.MODE_IN_COMMUNICATION
        focus =
            AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                .setAudioAttributes(ATTRS)
                .build()
                .also(am::requestAudioFocus)
        if (Build.VERSION.SDK_INT >= 31) {
            val all = am.availableCommunicationDevices
            val d =
                all.firstOrNull { it.type in HEADSETS }
                    ?: all.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
            route = if (d == null) "none" else "${d.type}:${am.setCommunicationDevice(d)}"
        } else if (!am.isWiredHeadsetOn && !am.isBluetoothScoOn) {
            am.isSpeakerphoneOn = true
            route = "speakerphone"
        }
    }

    @Suppress("DEPRECATION")
    private fun unroute() {
        if (Build.VERSION.SDK_INT >= 31) am.clearCommunicationDevice()
        else am.isSpeakerphoneOn = false
        focus?.let(am::abandonAudioFocusRequest)
        am.mode = mode
    }

    private fun attach(session: Int, enable: Boolean, make: (Int) -> AudioEffect?): String {
        val e =
            try {
                make(session)
            } catch (e: Exception) {
                return "error: ${e.javaClass.simpleName} ${e.message ?: ""}".trim()
            } ?: return "none"
        effects += e
        return try {
            e.enabled = enable
            if (e.enabled) "on" else "off"
        } catch (x: IllegalStateException) {
            "off"
        }
    }

    private fun record() {
        val r = rec ?: return
        var frames = 0
        try {
            r.startRecording()
            fx =
                runCatching {
                        r.activeRecordingConfiguration?.let { c ->
                            (c.effects + c.clientEffects).map { it.name }.distinct()
                        } ?: emptyList()
                    }
                    .getOrDefault(emptyList())
            while (running) {
                val buf = ShortArray(Voice.FRAME)
                var n = 0
                while (n < buf.size && running) {
                    val k = r.read(buf, n, buf.size - n)
                    if (k <= 0) break
                    n += k
                }
                if (!running) break
                if (n < buf.size) {
                    finish("The microphone stopped")
                    break
                }
                frames++
                canceller?.let { clean(it, buf) }
                up.push(buf)
                if (!muted && up.barge.talking()) {
                    voiceIn += power(buf)
                    voiceFrames++
                }
                if (frames % 4 == 0) tick(frames)
                if (frames % (STATS_S * 50) == 0) stats()
            }
        } finally {
            try {
                r.stop()
            } catch (e: IllegalStateException) {}
            for (e in effects) e.release()
            r.release()
            if (alive.decrementAndGet() == 0) canceller?.release()
        }
    }

    private fun clean(c: Aec, f: ShortArray) {
        val before = power(f)
        c.near(f, aheadMs + 40)
        if (synchronized(lock) { log.playing(now()) }) {
            echoIn += before
            echoOut += power(f)
            echoFrames++
        }
    }

    private fun power(f: ShortArray): Double {
        var s = 0.0
        for (x in f) s += x.toDouble() * x
        return s / f.size / (32768.0 * 32768.0)
    }

    private fun tick(frames: Int) {
        val p = synchronized(lock) { log.playing(now()) }
        val t = !muted && up.barge.talking()
        if (trackLevels) {
            val l = if (muted) 0f else if (p && !t) heard else up.mic
            levels = levels.drop(1) + l
        }
        val sec = frames / 50
        if (sec != seconds) seconds = sec
        if (t != talking) talking = t
        if (p != playing) playing = p
    }

    private fun write(t: AudioTrack, head: Chunk, off: Int, g: Int): Int =
        synchronized(trackLock) {
            val room = (ahead - (written - head(t))).toInt()
            if (g != gen) -1
            else if (room <= 0) 0
            else
                t.write(
                        head.samples,
                        off,
                        minOf(room, head.samples.size - off),
                        AudioTrack.WRITE_NON_BLOCKING,
                    )
                    .also {
                        if (it > 0) {
                            written += it
                            partnerEnd = written
                            wrote += it
                            for (i in off until off + it) wrotePower +=
                                head.samples[i].toDouble() * head.samples[i]
                            canceller?.far(head.samples, off, it)
                        }
                    }
        }

    private fun playback() {
        val t = track ?: return
        val pend = ArrayDeque<Chunk>()
        var g = gen
        var off = 0
        var waiting = true
        try {
            synchronized(trackLock) { t.play() }
            while (running) {
                if (g != gen) {
                    g = gen
                    pend.clear()
                    off = 0
                    waiting = true
                }
                var c =
                    if (pend.isEmpty() || waiting) queue.poll(15, TimeUnit.MILLISECONDS)
                    else queue.poll()
                while (c != null) {
                    if (c.gen == g) pend.addLast(c)
                    c = queue.poll()
                }
                val now = now()
                if (waiting) {
                    val queued = (pend.sumOf { it.samples.size } - off).toDouble() / Voice.RATE
                    if (!synchronized(lock) { jitter.ready(queued, now) }) {
                        fill(t, g)
                        continue
                    }
                    waiting = false
                }
                var full = false
                while (pend.isNotEmpty()) {
                    val head = pend.first()
                    val n = write(t, head, off, g)
                    if (n < 0) break
                    if (n == 0) {
                        full = true
                        break
                    }
                    synchronized(lock) { log.push(n.toDouble() / Voice.RATE, head.db, now) }
                    off += n
                    if (off == head.samples.size) {
                        pend.removeFirst()
                        off = 0
                    }
                }
                synchronized(trackLock) {
                    val h = head(t)
                    aheadMs = ((written - h) * 1000 / Voice.RATE).toInt()
                    headTotal = headBase + h
                }
                if (full) Thread.sleep(10)
                else if (pend.isEmpty() && g == gen) {
                    val dry = synchronized(trackLock) { head(t) >= partnerEnd }
                    if (dry) {
                        synchronized(lock) { jitter.dried(now) }
                        waiting = true
                    }
                    fill(t, g)
                }
            }
        } catch (e: InterruptedException) {} finally {
            try {
                t.stop()
            } catch (e: IllegalStateException) {}
            t.release()
            if (alive.decrementAndGet() == 0) canceller?.release()
        }
    }

    private fun head(t: AudioTrack) = t.playbackHeadPosition.toLong() and 0xffffffffL

    // Keep SILENCE_MS queued while no partner audio: a paused voice-call output goes to standby and loses the AEC reference.
    private fun fill(t: AudioTrack, g: Int) {
        synchronized(trackLock) {
            if (g != gen) return
            while (written - head(t) < Voice.RATE * SILENCE_MS / 1000) {
                val n = t.write(SILENCE, 0, SILENCE.size, AudioTrack.WRITE_NON_BLOCKING)
                if (n <= 0) return
                written += n
                canceller?.far(SILENCE, 0, n)
            }
        }
    }

    private fun cut() {
        synchronized(lock) {
            cutS += log.cut(now())
            jitter.cut()
        }
        gen++
        queue.clear()
        if (!running) return
        try {
            synchronized(trackLock) {
                track?.run {
                    headBase += head(this)
                    pause()
                    flush()
                    play()
                }
                written = 0
                partnerEnd = 0
            }
        } catch (e: IllegalStateException) {}
    }

    private fun text(s: String) {
        if (open) ws?.send(s)
    }

    private fun stats() {
        text(
            JSONObject()
                .put("type", "stats")
                .put("path", "audiotrack")
                .put("got", got)
                .put("played", round1(played))
                .put("barges", up.barges)
                .put("cut", round1(cutS))
                .put("flushes", flushes)
                .put("gated", round1(up.gated * Voice.FRAME.toDouble() / Voice.RATE))
                .put("echo", round1(echo))
                .put("muted", muted)
                .put(
                    "canceller",
                    if (canceller != null) "webrtc" else if (aec == "on") "platform" else "none",
                )
                .put("echoIn", echoDb(echoIn))
                .put("echoOut", echoDb(echoOut))
                .put(
                    "aec3",
                    canceller?.stats()?.let {
                        JSONArray(it.map { v -> if (v.isNaN()) null else round1(v) })
                    },
                )
                .put("aec", aec)
                .put("aecOffered", aecOffered)
                .put("ns", ns)
                .put("fx", JSONArray(fx))
                .put("wrote", round1(wrote.toDouble() / Voice.RATE))
                .put(
                    "outDb",
                    if (wrote == 0L) null
                    else
                        round1(
                            10 * Math.log10(maxOf(wrotePower / wrote / (32768.0 * 32768.0), 1e-10))
                        ),
                )
                .put("head", round1(headTotal.toDouble() / Voice.RATE))
                .put("route", route)
                .put(
                    "comm",
                    if (Build.VERSION.SDK_INT >= 31) am.communicationDevice?.type ?: -1 else -1,
                )
                .put("session", track?.audioSessionId == rec?.audioSessionId)
                .put("gate", up.gate)
                .put("callMode", am.mode == AudioManager.MODE_IN_COMMUNICATION)
                .put("mic", rec?.routedDevice?.type ?: -1)
                .put("speaker", track?.routedDevice?.type ?: -1)
                .put("phone", Build.MODEL)
                .put("net", net())
                .put("soft", shelf != null)
                .put(
                    "voiceDb",
                    if (voiceFrames == 0) null
                    else round1(10 * Math.log10(maxOf(voiceIn / voiceFrames, 1e-10))),
                )
                .put("underruns", track?.underrunCount ?: -1)
                .put(
                    "jitter",
                    synchronized(lock) {
                        jitter.run {
                            JSONObject()
                                .put("stalls", stalls)
                                .put("lateMs", Math.round(lateMax * 1000))
                                .put("prebufferMs", Math.round(target * 1000))
                        }
                    },
                )
                // Last: the server log keeps a stats line's first 600 characters, and this list is long.
                .put("effects", JSONArray(offered))
                .toString()
        )
    }

    private fun net() =
        try {
            ctx.getSystemService(ConnectivityManager::class.java).run {
                transport(getNetworkCapabilities(activeNetwork))
            }
        } catch (e: SecurityException) {
            "unknown"
        }

    private fun round1(v: Double) = Math.round(v * 10) / 10.0

    private fun echoDb(sum: Double) =
        if (echoFrames == 0) null else round1(10 * Math.log10(maxOf(sum / echoFrames, 1e-10)))

    private fun finish(why: String) {
        if (!over.compareAndSet(false, true)) return
        retryTask?.let(main::removeCallbacks)
        retryTask = null
        stats()
        text(Voice.up("end"))
        ws?.close(1000, null)
        open = false
        running = false
        unroute()
        main.post {
            saying = ""
            state = "ended"
            host.ended(this, why)
        }
    }

    private fun tryReconnect(code: Int?, httpCode: Int?): Boolean {
        if (over.get() || !running || !wasOpen) return false
        if (code == 1000 || httpCode in setOf(401, 403, 404)) return false
        val idx = retryCount
        if (idx >= RECONNECT_MS.size) return false
        retryCount = idx + 1
        open = false
        state = "reconnecting"
        val task = Runnable {
            retryTask = null
            if (!over.get() && running)
                ws = api.socket(Voice.path(speed, resume = callId), listener)
        }
        retryTask?.let(main::removeCallbacks)
        retryTask = task
        main.postDelayed(task, RECONNECT_MS[idx])
        return true
    }

    private val listener =
        object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                if (ws !== webSocket || !running) return
                val resuming = wasOpen
                wasOpen = true
                retryCount = 0
                open = true
                if (resuming && muted)
                    text(JSONObject().put("type", "mute").put("muted", true).toString())
            }

            override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                if (ws !== webSocket || !running) return
                val s = Voice.samples(bytes.toByteArray())
                if (s.isEmpty()) return
                shelf?.run(s)
                val secs = s.size.toDouble() / Voice.RATE
                synchronized(lock) { jitter.arrived(secs, now()) }
                heard = Voice.level(s)
                got++
                played += secs
                queue.add(Chunk(gen, s, frameDb(s)))
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                if (ws !== webSocket) return
                when (val m = VoiceMsg.parse(text)) {
                    is VoiceMsg.State -> {
                        state = m.state
                        if (m.state == "ended") finish("")
                    }
                    VoiceMsg.Flush -> {
                        flushes++
                        cut()
                    }
                    is VoiceMsg.Saying -> {
                        if (lineDone) clearSaying()
                        saying += m.text
                    }
                    is VoiceMsg.Said -> if (m.who == "partner") lineDone = true
                    is VoiceMsg.Error -> main.post { host.tell(m.text) }
                    is VoiceMsg.Mute -> main.post { mute(m.muted) }
                    null -> {}
                }
            }

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                if (ws !== webSocket) return
                webSocket.close(1000, null)
                if (!tryReconnect(code, null))
                    finish(if (!wasOpen) "Couldn't start the call" else "")
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                if (ws !== webSocket) return
                if (!tryReconnect(null, response?.code))
                    finish(if (!wasOpen) "Couldn't start the call" else "")
            }
        }

    companion object {
        const val BARS = 26
        const val STATS_S = 10
        const val TRACK_MS = 120
        const val AHEAD_MS = 60
        const val SILENCE_MS = 40
        private val RECONNECT_MS = longArrayOf(500L, 1000L, 2000L, 4000L, 4000L)
        private val LABELS =
            mapOf(
                "connecting" to "Connecting…",
                "listening" to "Listening",
                "speaking" to "Speaking",
                "reconnecting" to "Reconnecting…",
            )
        private val SILENCE = ShortArray(Voice.FRAME)
        private val HEADSETS =
            setOf(
                AudioDeviceInfo.TYPE_WIRED_HEADSET,
                AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
                AudioDeviceInfo.TYPE_USB_HEADSET,
                AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
                AudioDeviceInfo.TYPE_BLE_HEADSET,
                AudioDeviceInfo.TYPE_HEARING_AID,
            )
        private val ATTRS =
            AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                .build()
    }
}
