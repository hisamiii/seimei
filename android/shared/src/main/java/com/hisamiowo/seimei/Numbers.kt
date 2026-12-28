package com.hisamiowo.seimei

import org.json.JSONObject
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import java.util.Locale
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.roundToInt
import kotlin.math.roundToLong

val WINDOWS = listOf("five_hour" to "5-hour", "seven_day" to "Weekly")
private val WINDOW_NAMES = WINDOWS.toMap()

/** Utilization fraction (0.0..1.0) formatted with up to two decimals, stripping trailing zeros. */
fun pct(u: Double): String {
    val p = if (u.isFinite() && u > 0.0) u * 100.0 else 0.0
    val s = "%.2f".format(Locale.US, p).trimEnd('0').trimEnd('.')
    return "$s%"
}

/** Usage windows to display, in order: pool order when present, else all labeled windows. */
fun usageWindows(u: JSONObject?): List<Triple<String, String, JSONObject>> {
    if (u == null) return emptyList()
    val pools = u.optJSONArray("pools")
    if (pools != null && pools.length() > 0) {
        val out = mutableListOf<Triple<String, String, JSONObject>>()
        for (i in 0 until pools.length()) {
            val p = pools.optJSONObject(i) ?: continue
            val wins = p.optJSONArray("windows") ?: continue
            for (j in 0 until wins.length()) {
                val w = wins.optJSONObject(j) ?: continue
                val k = w.optString("key").ifEmpty { "w_${i}_$j" }
                val label = w.optString("label").ifEmpty { WINDOW_NAMES[k] ?: k }
                out += Triple(k, label, w)
            }
        }
        if (out.isNotEmpty()) return out
    }
    val win = u.optJSONObject("windows") ?: return emptyList()
    if (u.optString("source") == "agy" || u.optString("source") == "command") {
        val out = mutableListOf<Triple<String, String, JSONObject>>()
        for (k in win.keys()) {
            val w = win.optJSONObject(k) ?: continue
            val label = w.optString("label").ifEmpty { WINDOW_NAMES[k] ?: k }
            out += Triple(k, label, w)
        }
        return out
    }
    val out = mutableListOf<Triple<String, String, JSONObject>>()
    val seen = mutableSetOf<String>()
    for ((k, def) in WINDOWS) {
        val w = win.optJSONObject(k) ?: continue
        seen += k
        out += Triple(k, w.optString("label").ifEmpty { def }, w)
    }
    for (k in win.keys()) {
        if (k in seen) continue
        val w = win.optJSONObject(k) ?: continue
        val label = w.optString("label")
        if (label.isNotEmpty()) out += Triple(k, label, w)
    }
    return out
}

fun tokens(n: Long): String = when {
    n >= 1_000_000_000 -> "%.1fB".format(Locale.US, n / 1e9)
    n >= 1_000_000 -> "%.1fM".format(Locale.US, n / 1e6)
    n >= 1_000 -> "${Math.round(n / 1e3)}k"
    else -> "$n"
}

/** Token count for usage breakdowns: up to two decimals in billions, no trailing .0. */
fun fmtTok(n: Long): String = when {
    n >= 1_000_000_000L -> {
        val v = n / 1e9
        (if (n >= 10_000_000_000L) "%.1f" else "%.2f").format(Locale.US, v).trimEnd('0').trimEnd('.') + "B"
    }
    n >= 1_000_000L -> {
        val v = n / 1e6
        (if (n >= 100_000_000L) "%.0f" else "%.1f").format(Locale.US, v).removeSuffix(".0") + "M"
    }
    n >= 1_000L -> "${(n / 1e3).roundToLong()}k"
    else -> "$n"
}

/** Cents only below $100: past that they are noise. */
fun usd(n: Double): String = if (n >= 100) "$" + "%,d".format(Locale.US, Math.round(n)) else "$" + "%.2f".format(Locale.US, n)

private val MODEL_VENDOR_PREFIX = Regex("^[a-z]+-(?=opus|sonnet|haiku|fable|mythos)", RegexOption.IGNORE_CASE)
private val MODEL_EFFORT_SUFFIX = Regex("-(high|medium|low|minimal)$", RegexOption.IGNORE_CASE)
private val MODEL_VER_2 = Regex("-(\\d+)-(\\d+)$")
private val MODEL_VER_1 = Regex("-(\\d+)$")
private val FMT_EEE = DateTimeFormatter.ofPattern("EEE")
private val FMT_MMM_D = DateTimeFormatter.ofPattern("MMM d")

/** A model id as its product name: the vendor prefix goes, "opus-5-5" reads as "Opus 5.5". */
fun modelName(k: String): String = k.trim().replace(MODEL_VENDOR_PREFIX, "").replace(MODEL_VER_2, " $1.$2")
    .replace(MODEL_VER_1, " $1").replaceFirstChar { it.uppercase() }

/** Full product name for any harness model id, stripping vendor and effort suffixes. */
fun fmtModel(raw: String): String {
    if (raw.isBlank()) return ""
    var s = raw.trim().replace(MODEL_VENDOR_PREFIX, "").replace(MODEL_EFFORT_SUFFIX, "")
    s = s.replace(MODEL_VER_2, " $1.$2").replace(MODEL_VER_1, " $1")
    if (s.startsWith("gpt-", ignoreCase = true)) {
        return "GPT-" + s.substring(4).replace('-', ' ').split(' ').joinToString(" ") { w ->
            when (w.lowercase(Locale.US)) {
                "oss" -> "OSS"
                "codex" -> "Codex"
                "mini" -> "Mini"
                "nano" -> "Nano"
                "luna" -> "Luna"
                else -> if (w.endsWith("b", ignoreCase = true) && w.length > 1 && w.dropLast(1).all { it.isDigit() }) w.uppercase(Locale.US) else w
            }
        }
    }
    return s.replace('-', ' ').split(' ').joinToString(" ") { it.replaceFirstChar { c -> c.uppercaseChar() } }
}

/** Compact duration for usage countdowns and elapsed times: 1s, 40m, 1h 52m, 14h, 3d 2h. */
fun fmtDur(sec: Double): String {
    val s = max(0.0, sec)
    if (s < 60.0) return "${max(1, s.roundToInt())}s"
    val mins = (s / 60.0).roundToInt()
    if (mins < 60) return "${mins}m"
    val hrs = mins / 60
    val remM = mins % 60
    if (hrs < 48) return if (remM > 0 && hrs < 12) "${hrs}h ${remM}m" else "${hrs}h"
    val days = hrs / 24
    val remH = hrs % 24
    return if (remH > 0) "${days}d ${remH}h" else "${days}d"
}

/** Clock time today, weekday and clock within 6 days, or calendar date and clock farther out. */
fun resetClock(t: Double): String {
    val z = ZoneId.systemDefault()
    val d = Instant.ofEpochMilli((t * 1000.0).toLong()).atZone(z)
    val today = LocalDate.now(z)
    val date = d.toLocalDate()
    return when {
        date == today -> clock(t)
        abs(ChronoUnit.DAYS.between(today, date)) > 6 -> "${d.format(FMT_MMM_D)}, ${clock(t)}"
        else -> "${d.format(FMT_EEE)} ${clock(t)}"
    }
}

/** Primary quota window for the drawer ring: five_hour when present, else the primary pool's first window. */
fun primaryUsageWindow(u: JSONObject?): JSONObject? {
    if (u == null) return null
    u.optJSONObject("windows")?.optJSONObject("five_hour")?.let { return it }
    val pools = u.optJSONArray("pools")
    if (pools != null && pools.length() > 0) {
        var chosen: JSONObject? = null
        for (i in 0 until pools.length()) {
            val p = pools.optJSONObject(i) ?: continue
            if (p.optBoolean("primary")) { chosen = p; break }
            if (chosen == null) chosen = p
        }
        chosen?.optJSONArray("windows")?.optJSONObject(0)?.let { return it }
    }
    val win = u.optJSONObject("windows")
    if (win != null) {
        var best: JSONObject? = null
        for (k in win.keys()) {
            val w = win.optJSONObject(k) ?: continue
            if (best == null || w.optDouble("utilization", 0.0) > best.optDouble("utilization", 0.0)) best = w
        }
        if (best != null) return best
    }
    val accounts = u.optJSONArray("accounts")
    if (accounts != null) {
        for (i in 0 until accounts.length()) {
            val a = accounts.optJSONObject(i) ?: continue
            a.optJSONArray("windows")?.optJSONObject(0)?.let { return it }
        }
    }
    return null
}

/** "Since HH:MM" today, "Since EEE HH:MM" earlier, or "Since midnight" when unset. */
fun sinceDayLabel(ts: Double): String = if (ts <= 0.0) "Since midnight" else "Since ${resetClock(ts)}"

/** "Since MMM d" for multi-day periods, or empty when unset. */
fun sinceDateLabel(ts: Double): String {
    if (ts <= 0.0) return ""
    val d = Instant.ofEpochMilli((ts * 1000.0).toLong()).atZone(ZoneId.systemDefault())
    return "Since ${d.format(FMT_MMM_D)}"
}

/** Compact duration from minutes: 40m, 2h, 1h 52m, 3d. */
private fun compactMinutes(mins: Long): String = when {
    mins < 60 -> "${mins}m"
    mins < 2880 -> {
        val h = mins / 60
        val rem = mins % 60
        if (rem == 0L) "${h}h" else "${h}h ${rem}m"
    }
    else -> "${Math.round(mins / 1440.0)}d"
}

fun resetText(t: Double, nowMs: Long = System.currentTimeMillis()): String {
    val mins = maxOf(0L, Math.round((t * 1000 - nowMs) / 60000.0))
    return "Resets ${resetClock(t)}, in ${compactMinutes(mins)}"
}

fun span(sec: Double): String {
    val s = maxOf(0L, Math.round(sec))
    return if (s < 60) "${s}s" else compactMinutes(Math.round(sec / 60.0))
}
