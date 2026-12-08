package com.hisamiowo.seimei

import org.json.JSONObject
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

val WINDOWS = listOf("five_hour" to "5-hour", "seven_day" to "Weekly")
private val WINDOW_NAMES = WINDOWS.toMap()

/** Utilization fraction (0.0..1.0) formatted with up to two decimals, stripping trailing zeros. */
fun pct(u: Double): String {
    val p = if (u.isFinite() && u > 0.0) u * 100.0 else 0.0
    val s = "%.2f".format(Locale.US, p).trimEnd('0').trimEnd('.')
    return "$s%"
}

/** Usage windows to display, in order: all provider-labeled buckets for Antigravity, or the standard pair plus any labeled window. */
fun usageWindows(u: JSONObject?): List<Triple<String, String, JSONObject>> {
    val win = u?.optJSONObject("windows") ?: return emptyList()
    if (u.optString("source") == "agy") {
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

/** Cents only below $100: past that they are noise. */
fun usd(n: Double): String = if (n >= 100) "$" + "%,d".format(Locale.US, Math.round(n)) else "$" + "%.2f".format(Locale.US, n)

private val MODEL_VENDOR_PREFIX = Regex("^[a-z]+-(?=opus|sonnet|haiku|fable|mythos)", RegexOption.IGNORE_CASE)
private val MODEL_VER_2 = Regex("-(\\d+)-(\\d+)$")
private val MODEL_VER_1 = Regex("-(\\d+)$")

/** A model id as its product name: the vendor prefix goes, "opus-5-5" reads as "Opus 5.5". */
fun modelName(k: String): String = k.trim().replace(MODEL_VENDOR_PREFIX, "").replace(MODEL_VER_2, " $1.$2")
    .replace(MODEL_VER_1, " $1").replaceFirstChar { it.uppercase() }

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
    val left = compactMinutes(mins)
    val d = Instant.ofEpochMilli((t * 1000).toLong()).atZone(ZoneId.systemDefault())
    val at = if (dayOf(t) == java.time.LocalDate.now()) clock(t) else d.format(DateTimeFormatter.ofPattern("EEE")) + " " + clock(t)
    return "Resets $at, in $left"
}

fun span(sec: Double): String {
    val s = maxOf(0L, Math.round(sec))
    return if (s < 60) "${s}s" else compactMinutes(Math.round(sec / 60.0))
}
