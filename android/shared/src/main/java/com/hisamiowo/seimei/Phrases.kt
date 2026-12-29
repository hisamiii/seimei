package com.hisamiowo.seimei

import kotlin.math.*

fun frameDb(f: ShortArray): Double {
    if (f.isEmpty()) return -100.0
    var s = 0.0
    for (x in f) s += x.toDouble() * x
    return 20 * log10(max(sqrt(s / f.size), 1.0) / 32768)
}

// Energy VAD: 100 ms smoothed level against the room's 5th-percentile floor over the last 10 s.
class Vad(private val c: Phrases.Cut) {
    private var n = 0
    private val powers = DoubleArray(5)
    private var powerCount = 0
    private var powerPos = 0
    private val histCap = max(1, 10000 / c.frameMs)
    private val ring = ShortArray(histCap)
    private val bins = IntArray(HIST_BINS)
    private var histLen = 0
    private var ringPos = 0

    fun voice(f: ShortArray, inPhrase: Boolean): Boolean {
        n++
        val db = frameDb(f)
        if (n * c.frameMs <= c.warmupMs) return false
        val p = 10.0.pow(db / 10)
        powers[powerPos] = p
        powerPos = (powerPos + 1) % 5
        if (powerCount < 5) powerCount++
        var powerSum = 0.0
        for (i in 0 until powerCount) powerSum += powers[i]
        val level = 10 * log10(max(powerSum / powerCount, 1e-12))
        // Digital silence (a muted mic) says nothing about the room.
        if (db > -85) {
            val bin = ((level - HIST_MIN_DB) * HIST_SCALE).roundToInt().coerceIn(0, HIST_BINS - 1)
            if (histLen == histCap) bins[ring[ringPos].toInt()]-- else histLen++
            ring[ringPos] = bin.toShort()
            bins[bin]++
            ringPos = (ringPos + 1) % histCap
        }
        var noise = -60.0
        if (histLen >= 10) {
            val target = floor(histLen / 20.0).toInt()
            var acc = 0
            for (b in 0 until HIST_BINS) {
                acc += bins[b]
                if (acc > target) {
                    noise = HIST_MIN_DB + b.toDouble() / HIST_SCALE
                    break
                }
            }
        }
        val margin = c.marginDb - if (inPhrase) c.holdDb else 0.0
        return level > max(noise + margin, c.minDb)
    }

    companion object {
        // 0.25 dB histogram bins across [-100, 0] dBFS for O(1) noise-floor lookup without sorting.
        private const val HIST_BINS = 400
        private const val HIST_MIN_DB = -100.0
        private const val HIST_SCALE = 4.0
    }
}

// Cuts dictation into phrases at pauses (docs/asr.md), as web/phrases.js does.
class Phrases(
    private val send: (Int, List<ShortArray>) -> Unit,
    private val cancel: (Int) -> Boolean,
    private val c: Cut = Cut(),
) {
    data class Cut(
        val frameMs: Int = 20,
        val silenceMs: Int = 400,
        val specMs: Int = 250,
        val maxPhraseMs: Int = 15000,
        val minVoiceMs: Int = 300,
        val prerollMs: Int = 500,
        val marginDb: Double = 8.0,
        val holdDb: Double = 6.0,
        val minDb: Double = -62.0,
        val warmupMs: Int = 400,
    )

    private fun frames(ms: Int) = (ms.toDouble() / c.frameMs).roundToInt()

    private val vad = Vad(c)
    private val pre = ArrayDeque<ShortArray>()
    private var phrase: MutableList<ShortArray>? = null
    private var voiced = 0
    private var quiet = 0
    private var onset = 0
    private var early: Int? = null
    var seq = 0
        private set

    val speaking
        get() = phrase != null

    fun push(f: ShortArray) {
        val v = vad.voice(f, phrase != null)
        val p = phrase
        if (p == null) {
            pre.addLast(f)
            if (pre.size > frames(c.prerollMs)) pre.removeFirst()
            onset = if (v) onset + 1 else 0
            if (onset >= frames(60)) {
                phrase = pre.toMutableList()
                pre.clear()
                voiced = onset
                quiet = 0
            }
            return
        }
        p.add(f)
        if (v) {
            voiced++
            val e = early
            if (quiet > 0 && e != null) {
                if (!cancel(e)) {
                    phrase = p.takeLast(quiet + 1).toMutableList()
                    voiced = 1
                }
                early = null
            }
            quiet = 0
        } else quiet++
        val now = phrase!!
        val enough = voiced * c.frameMs >= c.minVoiceMs
        if (c.specMs > 0 && quiet == frames(c.specMs) && early == null && enough) {
            early = seq
            send(seq++, now.toList())
        }
        if (quiet >= frames(c.silenceMs) || now.size >= frames(c.maxPhraseMs)) {
            if (early == null && enough)
                send(seq++, now.subList(0, now.size - max(0, quiet - frames(200))).toList())
            phrase = null
            voiced = 0
            quiet = 0
            onset = 0
            early = null
        }
    }

    fun end() {
        val p = phrase
        if (p != null && early == null && voiced * c.frameMs >= c.minVoiceMs)
            send(seq++, p.toList())
        phrase = null
    }
}
