package com.hisamiowo.seimei

import android.annotation.SuppressLint
import android.media.*
import android.media.AudioFormat.CHANNEL_IN_MONO
import android.media.AudioFormat.ENCODING_PCM_16BIT
import android.media.AudioRecord.STATE_INITIALIZED
import android.media.MediaRecorder.AudioSource.VOICE_RECOGNITION
import androidx.compose.runtime.*
import java.io.*
import java.nio.*
import kotlinx.coroutines.*
import kotlinx.coroutines.selects.select
import okhttp3.*
import okio.ByteString.Companion.toByteString
import org.json.*

class Dictation(val host: Host) {
    interface Host {
        val scope: CoroutineScope
        val api: Api
        val voiceNoteMode: Boolean
            get() = false

        fun onVoiceNote(target: String, wav: ByteArray) {}

        fun tell(text: String, retry: (() -> Unit)?)
    }

    enum class State {
        IDLE,
        RECORDING,
        TRANSCRIBING,
    }

    var state by mutableStateOf(State.IDLE)
        private set

    var target by mutableStateOf("")
        private set

    var levels by mutableStateOf(List(BARS) { 0f })
        private set

    var seconds by mutableStateOf(0)
        private set

    val results = mutableStateListOf<String>()

    var partial by mutableStateOf("")
        private set

    var waiting by mutableStateOf(false)
        private set

    private val dictated = HashMap<String, String>()
    private var job: Job? = null
    private var kept: List<ByteArray> = emptyList()
    private var keptHint: JSONObject? = null

    private class Slot {
        var done = false
        var cancelled = false
        var shown = false
        var text = ""
        var wav: ByteArray? = null
        var failed = false
    }

    private inner class Run(val target: String, val hint: JSONObject) {
        val slots = HashMap<Int, Slot>()
        var next = 0
        var total = Int.MAX_VALUE
        var dropped = false
        val failed = ArrayList<ByteArray>()
        var said = hint.optString("draft")
        var added = ""
        var ws: WebSocket? = null
        var wsReady = false
        var wsFailed = false
        val preFrames = ArrayList<ShortArray>()
        val streamDone = CompletableDeferred<Unit>()
        @Volatile var lastHeardMs = System.currentTimeMillis()

        fun onUi(block: () -> Unit) {
            host.scope.launch { if (run === this@Run && !dropped) block() }
        }

        fun closeWs() {
            synchronized(this) {
                ws?.close(1000, null)
                ws = null
            }
        }
    }

    private var run: Run? = null

    private fun recount(r: Run) {
        val n = synchronized(r) { r.slots.any { (seq, slot) -> seq >= r.next && !slot.cancelled } }
        if (run === r) waiting = n
    }

    @SuppressLint("MissingPermission")
    fun start(target: String, hint: JSONObject) {
        if (state != State.IDLE) return
        this.target = target
        state = State.RECORDING
        seconds = 0
        levels = List(BARS) { 0f }
        results.clear()
        partial = ""
        waiting = false
        val r = Run(target, hint)
        run = r
        val voiceNote = host.voiceNoteMode
        val voiceBuf = if (voiceNote) ByteArrayOutputStream() else null
        val cut =
            Phrases(
                send = { seq, frames -> host.scope.launch { send(r, seq, frames) } },
                cancel = { seq ->
                    synchronized(r) {
                            r.slots[seq]
                                ?.takeIf { !it.shown }
                                ?.let {
                                    it.cancelled = true
                                    true
                                } ?: false
                        }
                        .also { recount(r) }
                },
            )
        fun switchToFallback() {
            synchronized(r) {
                if (r.wsFailed || r.wsReady) return
                r.wsFailed = true
                val old = r.ws
                r.ws = null
                old?.close(1000, null)
                if (!r.dropped) for (f in r.preFrames) cut.push(f)
                r.preFrames.clear()
            }
        }
        r.ws = openSocket(r, hint, ::switchToFallback)
        job =
            host.scope.launch {
                val ok =
                    withContext(Dispatchers.IO) {
                        record(r, cut, voiceNote, voiceBuf, ::switchToFallback)
                    }
                if (!ok) {
                    r.closeWs()
                    state = State.IDLE
                    run = null
                    host.tell("Couldn't open the microphone", null)
                    return@launch
                }
                if (r.dropped) {
                    r.closeWs()
                    return@launch
                }
                if (voiceNote) {
                    finishVoiceNote(r, voiceBuf)
                    return@launch
                }
                state = State.TRANSCRIBING
                val useStream = synchronized(r) { r.wsReady && r.ws != null }
                if (useStream) {
                    finishStream(r)
                    return@launch
                }
                switchToFallback()
                synchronized(r) {
                    cut.end()
                    r.total = cut.seq
                }
                flush(r)
            }
    }

    private fun openSocket(
        r: Run,
        hint: JSONObject,
        switchToFallback: () -> Unit,
    ): WebSocket? {
        if (host.voiceNoteMode) {
            r.wsFailed = true
            return null
        }
        return try {
            host.api.socket(
                "api/asr/ws",
                object : WebSocketListener() {
                    override fun onOpen(webSocket: WebSocket, response: Response) {
                        webSocket.send(
                            JSONObject(hint.toString())
                                .put("type", "start")
                                .put("client", "phone")
                                .toString()
                        )
                    }

                    override fun onMessage(webSocket: WebSocket, text: String) {
                        val m =
                            try {
                                JSONObject(text)
                            } catch (e: Exception) {
                                return
                            }
                        when (m.optString("type")) {
                            "ready" ->
                                synchronized(r) {
                                    if (r.dropped || r.wsFailed || r.ws !== webSocket) return
                                    r.wsReady = true
                                    for (f in r.preFrames) webSocket.send(
                                        Voice.bytes(f).toByteString()
                                    )
                                    r.preFrames.clear()
                                }
                            "partial" -> {
                                val t = m.optString("text").trim()
                                r.lastHeardMs = System.currentTimeMillis()
                                r.onUi { partial = t }
                            }
                            "final" -> {
                                val t = m.optString("text").trim()
                                r.lastHeardMs = System.currentTimeMillis()
                                r.onUi {
                                    partial = ""
                                    if (t.isNotEmpty()) {
                                        r.added = (r.added + " " + t).trim()
                                        r.said = (r.said + " " + t).trim()
                                        results.add(t)
                                    }
                                }
                            }
                            "done" -> r.streamDone.complete(Unit)
                            "error" -> {
                                val err = m.optString("text")
                                if (!r.wsReady) switchToFallback()
                                else {
                                    r.onUi {
                                        host.tell(err.ifEmpty { "Couldn't transcribe" }, null)
                                    }
                                    r.streamDone.complete(Unit)
                                }
                            }
                        }
                    }

                    fun closed() {
                        if (!r.wsReady) switchToFallback() else r.streamDone.complete(Unit)
                    }

                    override fun onClosed(webSocket: WebSocket, code: Int, reason: String) =
                        closed()

                    override fun onFailure(
                        webSocket: WebSocket,
                        t: Throwable,
                        response: Response?,
                    ) = closed()
                },
            )
        } catch (e: Exception) {
            r.wsFailed = true
            null
        }
    }

    private fun openRecord(): AudioRecord? {
        val min = AudioRecord.getMinBufferSize(RATE, CHANNEL_IN_MONO, ENCODING_PCM_16BIT)
        val rec =
            try {
                AudioRecord(
                    VOICE_RECOGNITION,
                    RATE,
                    CHANNEL_IN_MONO,
                    ENCODING_PCM_16BIT,
                    maxOf(min, FRAME * 2 * 16),
                )
            } catch (e: Exception) {
                return null
            }
        if (rec.state != STATE_INITIALIZED) {
            rec.release()
            return null
        }
        return rec
    }

    private fun streamFrame(r: Run, cut: Phrases, buf: ShortArray): Boolean =
        synchronized(r) {
            when {
                r.wsReady && r.ws != null -> {
                    r.ws?.send(Voice.bytes(buf).toByteString())
                    true
                }
                !r.wsFailed && r.ws != null ->
                    if (r.preFrames.size < PRE_FRAMES_MAX) {
                        r.preFrames.add(buf)
                        true
                    } else false
                else -> {
                    cut.push(buf)
                    false
                }
            }
        }

    @SuppressLint("MissingPermission")
    private suspend fun record(
        r: Run,
        cut: Phrases,
        voiceNote: Boolean,
        voiceBuf: ByteArrayOutputStream?,
        switchToFallback: () -> Unit,
    ): Boolean =
        withContext(Dispatchers.IO) {
            val rec = openRecord() ?: return@withContext false
            var frames = 0
            var heard = 0
            try {
                rec.startRecording()
                while (
                    isActive &&
                        state == State.RECORDING &&
                        frames < MAX_S * 50 &&
                        frames - heard < IDLE_S * 50
                ) {
                    val buf = ShortArray(FRAME)
                    var got = 0
                    while (got < FRAME) {
                        val n = rec.read(buf, got, FRAME - got)
                        if (n <= 0) break
                        got += n
                    }
                    if (got < FRAME) break
                    frames++
                    val db = frameDb(buf)
                    if (voiceNote) {
                        voiceBuf?.write(Voice.bytes(buf))
                        heard = frames
                    } else {
                        val streaming = streamFrame(r, cut, buf)
                        if (!streaming && !r.wsFailed && !r.wsReady && r.ws != null) {
                            switchToFallback()
                            synchronized(r) { cut.push(buf) }
                        }
                        if (streaming) {
                            if (db > -50.0 || System.currentTimeMillis() - r.lastHeardMs < 2000)
                                heard = frames
                        } else if (cut.speaking) heard = frames
                    }
                    if (frames % 2 == 0) {
                        val level = ((db + 60) / 50).coerceIn(0.0, 1.0).toFloat()
                        levels = levels.drop(1) + level
                    }
                    seconds = frames / 50
                }
            } finally {
                try {
                    rec.stop()
                } catch (e: IllegalStateException) {}
                rec.release()
            }
            true
        }

    private fun finishVoiceNote(r: Run, voiceBuf: ByteArrayOutputStream?) {
        val pcm = voiceBuf?.toByteArray() ?: ByteArray(0)
        if (run === r) run = null
        waiting = false
        state = State.IDLE
        if (pcm.size >= RATE * 2 / 5) host.onVoiceNote(r.target, wav(pcm))
    }

    private suspend fun finishStream(r: Run) {
        r.ws?.send(JSONObject().put("type", "end").toString())
        withTimeoutOrNull(3000L) { r.streamDone.await() }
        r.closeWs()
        if (r.dropped) return
        val left = partial.trim()
        partial = ""
        if (left.isNotEmpty()) {
            r.added = (r.added + " " + left).trim()
            r.said = (r.said + " " + left).trim()
            results.add(left)
        }
        if (r.added.isNotEmpty())
            dictated[r.target] = ((dictated[r.target] ?: "") + " " + r.added).trim()
        if (run === r) run = null
        waiting = false
        state = State.IDLE
    }

    fun stop() {
        if (state == State.RECORDING) state = State.TRANSCRIBING
    }

    fun drop() {
        if (state != State.RECORDING) return
        val cur = run
        cur?.dropped = true
        cur?.ws?.send(JSONObject().put("type", "drop").toString())
        cur?.ws?.close(1000, null)
        cur?.ws = null
        run = null
        results.clear()
        partial = ""
        waiting = false
        state = State.IDLE
        job?.cancel()
    }

    private suspend fun send(r: Run, seq: Int, frames: List<ShortArray>) {
        val slot = Slot()
        synchronized(r) { r.slots[seq] = slot }
        recount(r)
        val pcm = ByteBuffer.allocate(frames.size * FRAME * 2).order(ByteOrder.LITTLE_ENDIAN)
        for (f in frames) for (x in f) pcm.putShort(x)
        val audio = wav(pcm.array())
        slot.wav = audio
        try {
            slot.text = ask(audio, r.hint.put("draft", r.said.takeLast(2000)))
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            slot.failed = true
        }
        slot.done = true
        flush(r)
    }

    private suspend fun ask(audio: ByteArray, hint: JSONObject): String = coroutineScope {
        fun call() = async {
            runCatching {
                host.api.asr(audio, JSONObject(hint.toString())).optString("text").trim()
            }
        }
        val first = call()
        val quick = withTimeoutOrNull(SLOW_MS) { first.await() }
        if (quick != null) return@coroutineScope quick.getOrElse { call().await().getOrThrow() }
        val second = call()
        val won =
            select<Result<String>> {
                first.onAwait { it }
                second.onAwait { it }
            }
        won.getOrElse { (if (first.isCompleted) second else first).await().getOrThrow() }
            .also {
                first.cancel()
                second.cancel()
            }
    }

    private fun flush(r: Run) {
        if (r.dropped) return
        val out = ArrayList<String>()
        synchronized(r) {
            while (true) {
                val slot = r.slots[r.next] ?: break
                if (!slot.cancelled) {
                    if (!slot.done) break
                    slot.shown = true
                    if (slot.failed) slot.wav?.let { r.failed += it }
                    else if (slot.text.isNotEmpty()) out += slot.text
                }
                r.next++
            }
        }
        for (t in out) {
            r.added = (r.added + " " + t).trim()
            r.said = (r.said + " " + t).trim()
        }
        results.addAll(out)
        recount(r)
        if (r.next < r.total) return
        if (r.added.isNotEmpty())
            dictated[r.target] = ((dictated[r.target] ?: "") + " " + r.added).trim()
        if (run === r) run = null
        state = State.IDLE
        if (r.failed.isNotEmpty()) {
            kept = r.failed.toList()
            keptHint = r.hint
            host.tell(
                if (kept.size > 1) "Couldn't transcribe ${kept.size} phrases"
                else "Couldn't transcribe"
            ) {
                retry()
            }
        }
    }

    fun retry() {
        val audio = kept
        if (audio.isEmpty() || state != State.IDLE) return
        kept = emptyList()
        state = State.TRANSCRIBING
        host.scope.launch {
            val lost = ArrayList<ByteArray>()
            for (a in audio) {
                try {
                    val t = ask(a, keptHint ?: JSONObject())
                    if (t.isNotEmpty()) {
                        dictated[target] = ((dictated[target] ?: "") + " " + t).trim()
                        results.add(t)
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    lost += a
                }
            }
            state = State.IDLE
            if (lost.isNotEmpty()) {
                kept = lost
                host.tell("Couldn't transcribe") { retry() }
            }
        }
    }

    fun sent(target: String, text: String) {
        val said = dictated.remove(target) ?: return
        if (said == text.trim()) return
        host.scope.launch {
            try {
                host.api.post("api/asr/edit", JSONObject().put("dictated", said).put("sent", text))
            } catch (e: IOException) {}
        }
    }

    companion object {
        const val RATE = 16000
        const val FRAME = 320
        const val MAX_S = 600
        const val IDLE_S = 60
        const val SLOW_MS = 6000L
        const val BARS = 24
        const val PRE_FRAMES_MAX = 150

        fun wav(pcm: ByteArray): ByteArray {
            val b = ByteBuffer.allocate(44 + pcm.size).order(ByteOrder.LITTLE_ENDIAN)
            b.put("RIFF".toByteArray()).putInt(36 + pcm.size).put("WAVE".toByteArray())
            b.put("fmt ".toByteArray()).putInt(16).putShort(1).putShort(1)
            b.putInt(RATE).putInt(RATE * 2).putShort(2).putShort(16)
            b.put("data".toByteArray()).putInt(pcm.size).put(pcm)
            return b.array()
        }
    }
}
