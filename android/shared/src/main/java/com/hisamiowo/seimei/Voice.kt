package com.hisamiowo.seimei

import java.nio.*
import kotlin.math.*
import org.json.*

object Voice {
    const val RATE = 16000
    const val FRAME = 320
    const val ECHO_S = 0.3
    const val GATE_TAIL = 0.3
    const val GATE_KEEP = 15
    val SPEEDS = listOf(0.9, 1.0, 1.1, 1.2, 1.3)

    fun nextSpeed(v: Double?) = SPEEDS[(SPEEDS.indexOf(v ?: 1.0) + 1) % SPEEDS.size]

    fun speedText(v: Double?) = "%.1f×".format(java.util.Locale.ROOT, v ?: 1.0)

    fun path(speed: Double?, callId: String? = null, resume: String? = null): String {
        val p =
            listOfNotNull(
                speed?.takeIf { it in SPEEDS }?.let { "speed=$it" },
                resume?.takeIf { it.isNotEmpty() }?.let { "resume=$it" }
                    ?: callId?.takeIf { it.isNotEmpty() }?.let { "call=$it" },
            )
        return if (p.isEmpty()) "api/voice/ws" else "api/voice/ws?" + p.joinToString("&")
    }

    fun up(type: String) = JSONObject().put("type", type).toString()

    fun bytes(f: ShortArray): ByteArray =
        ByteBuffer.allocate(f.size * 2)
            .order(ByteOrder.LITTLE_ENDIAN)
            .also { b -> for (x in f) b.putShort(x) }
            .array()

    fun samples(b: ByteArray): ShortArray =
        ByteBuffer.wrap(b).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer().let { s ->
            ShortArray(s.remaining()).also { s.get(it) }
        }

    fun level(f: ShortArray) = ((frameDb(f) + 60) / 50).coerceIn(0.0, 1.0).toFloat()
}

sealed interface VoiceMsg {
    data class State(val state: String) : VoiceMsg

    data object Flush : VoiceMsg

    data class Saying(val text: String) : VoiceMsg

    data class Said(val who: String, val text: String) : VoiceMsg

    data class Error(val text: String) : VoiceMsg

    data class Mute(val muted: Boolean) : VoiceMsg

    companion object {
        fun parse(text: String): VoiceMsg? {
            val m =
                try {
                    JSONObject(text)
                } catch (e: JSONException) {
                    return null
                }
            return when (m.str("type")) {
                "state" -> State(m.str("state"))
                "flush" -> Flush
                "saying" -> Saying(m.str("text"))
                "said" -> Said(m.str("who"), m.str("text"))
                "error" -> Error(m.str("text"))
                "mute" -> Mute(m.optBoolean("muted"))
                else -> null
            }
        }
    }
}

class Barge(echo: Double = ECHO_START) {
    private val c = CUT
    private val vad = Vad(c)
    private var onset = 0
    private var quiet = 0
    private var fired = false
    var echo = echo
        private set

    fun push(f: ShortArray, playDb: Double?): Boolean {
        var v = vad.voice(f, onset >= ONSET_MS / c.frameMs)
        if (playDb != null) {
            val over = frameDb(f) - playDb
            if (over <= echo + ECHO_DB) {
                echo = max(over, echo - ECHO_FALL_DB * c.frameMs / 1000)
                v = false
            }
        }
        onset = if (v) onset + 1 else 0
        quiet = if (v) 0 else quiet + 1
        if (quiet * c.frameMs >= c.silenceMs) fired = false
        if (playDb == null || fired || onset * c.frameMs < ONSET_MS) return false
        fired = true
        return true
    }

    fun talking() = onset * c.frameMs >= ONSET_MS

    companion object {
        val CUT = Phrases.Cut(marginDb = 10.0, minDb = -42.0)
        const val ONSET_MS = 120
        const val ECHO_DB = 6.0
        const val ECHO_START = 10.0
        const val ECHO_FALL_DB = 15.0

        fun learned(last: Double?) =
            if (last == null || last.isNaN()) ECHO_START else minOf(ECHO_START, last + 3)
    }
}

class Playlog {
    private val played = ArrayDeque<DoubleArray>()
    var until = 0.0
        private set

    fun push(seconds: Double, db: Double, now: Double): Double {
        val at = max(now, until)
        until = at + seconds
        played.addLast(doubleArrayOf(at, until, db))
        return at
    }

    fun level(now: Double): Double? {
        while (played.isNotEmpty() && played.first()[1] < now - Voice.ECHO_S) played.removeFirst()
        return played.filter { it[0] <= now }.maxOfOrNull { it[2] }
    }

    fun playing(now: Double) = now < until

    fun busy(now: Double) = now < until + Voice.GATE_TAIL

    fun cut(now: Double): Double = max(0.0, until - now).also { until = 0.0 }
}

class Jitter {
    val target
        get() = (late + MARGIN_S).coerceIn(MIN_S, MAX_S)

    var late = 0.0
        private set

    var lateMax = 0.0
        private set

    var stalls = 0
        private set

    private var last = Double.NEGATIVE_INFINITY
    private var got = 0.0
    private var best = 0.0
    private var dry = Double.NaN

    fun arrived(seconds: Double, now: Double) {
        if (!dry.isNaN()) {
            if (now - dry < STALL_S) {
                stalls++
                late = max(late, target + STEP_S - MARGIN_S)
            }
            dry = Double.NaN
        }
        late = max(0.0, late - FALL * max(0.0, now - last))
        if (now - last > BURST_GAP_S) {
            got = 0.0
            best = now
        }
        best = minOf(best, now - got)
        val lag = now - got - best
        late = max(late, lag)
        lateMax = max(lateMax, lag)
        got += seconds
        last = now
    }

    fun ready(queued: Double, now: Double) = queued >= target || (queued > 0 && now - last >= END_S)

    fun dried(now: Double) {
        dry = now
    }

    fun cut() {
        dry = Double.NaN
        last = Double.NEGATIVE_INFINITY
    }

    companion object {
        const val MIN_S = 0.15
        const val MAX_S = 0.25
        const val MARGIN_S = 0.05
        const val STEP_S = 0.05
        const val FALL = 0.02
        const val BURST_GAP_S = 0.6
        const val STALL_S = 0.6
        const val END_S = 0.15
    }
}

class Uplink(echo: Double, private val out: Out) {
    interface Out {
        fun level(): Double?

        fun busy(): Boolean

        fun barge()

        fun send(f: ShortArray)
    }

    val barge = Barge(echo)
    @Volatile var muted = false
    @Volatile var gate = true
    private val held = ArrayDeque<ShortArray>()
    private val silence = ShortArray(Voice.FRAME)
    var barges = 0
        private set

    var gated = 0
        private set

    var mic = 0f
        private set

    fun push(frame: ShortArray) {
        val quiet = muted
        val f =
            if (quiet) (if (frame.size == silence.size) silence else ShortArray(frame.size))
            else frame
        if (!quiet && barge.push(f, out.level())) {
            barges++
            out.barge()
            for (h in held) out.send(h)
            held.clear()
        }
        mic = if (quiet) 0f else Voice.level(f)
        if (!quiet && gate && out.busy()) {
            held.addLast(f)
            if (held.size > Voice.GATE_KEEP) held.removeFirst()
            gated++
            out.send(if (f.size == silence.size) silence else ShortArray(f.size))
        } else {
            held.clear()
            out.send(f)
        }
    }
}

class Shelf(hz: Double = HZ, db: Double = DB) {
    private val b0: Double
    private val b1: Double
    private val b2: Double
    private val a1: Double
    private val a2: Double
    private var x1 = 0.0
    private var x2 = 0.0
    private var y1 = 0.0
    private var y2 = 0.0

    init {
        val a = 10.0.pow(db / 40)
        val w = 2 * PI * hz / Voice.RATE
        val c = cos(w)
        val k = 2 * sqrt(a) * sin(w) / 2 * sqrt(2.0)
        val a0 = (a + 1) - (a - 1) * c + k
        b0 = a * ((a + 1) + (a - 1) * c + k) / a0
        b1 = -2 * a * ((a - 1) + (a + 1) * c) / a0
        b2 = a * ((a + 1) + (a - 1) * c - k) / a0
        a1 = 2 * ((a - 1) - (a + 1) * c) / a0
        a2 = ((a + 1) - (a - 1) * c - k) / a0
    }

    fun run(s: ShortArray) {
        for (i in s.indices) {
            val x = s[i].toDouble()
            val y = b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2
            x2 = x1
            x1 = x
            y2 = y1
            y1 = y
            s[i] = y.roundToInt().coerceIn(-32768, 32767).toShort()
        }
    }

    companion object {
        const val HZ = 5000.0
        const val DB = -4.0
    }
}
