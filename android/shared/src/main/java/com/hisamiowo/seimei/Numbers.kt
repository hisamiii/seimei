package com.hisamiowo.seimei

import org.json.JSONObject
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

val WINDOWS = listOf("five_hour" to "5-hour", "seven_day" to "Weekly")
private val WINDOW_NAMES = WINDOWS.toMap()

/** Utilization fraction (0.0..1.0) formatted as a percentage with two decimal places. */
fun pct(u: Double): String = "%.2f%%".format(Locale.US, u * 100.0)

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

private val MODEL_VER_2 = Regex("-(\\d+)-(\\d+)$")
private val MODEL_VER_1 = Regex("-(\\d+)$")

/** A model id as its product name: the vendor prefix goes, "opus-5-5" reads as "Opus 5.5". */
fun modelName(k: String): String = k.removePrefix("claude-").replace(MODEL_VER_2, " $1.$2").replace(MODEL_VER_1, " $1")
    .replaceFirstChar { it.uppercase() }

fun resetText(t: Double): String {
    val mins = maxOf(0L, Math.round((t * 1000 - System.currentTimeMillis()) / 60000.0))
    val left = when {
        mins < 60 -> "$mins min"
        mins < 2880 -> "${mins / 60} h ${mins % 60} min"
        else -> "${Math.round(mins / 1440.0)} days"
    }
    val d = Instant.ofEpochMilli((t * 1000).toLong()).atZone(ZoneId.systemDefault())
    val at = if (dayOf(t) == java.time.LocalDate.now()) clock(t) else d.format(DateTimeFormatter.ofPattern("EEE")) + " " + clock(t)
    return "Resets $at, in $left"
}

fun span(sec: Double): String {
    val m = Math.round(sec / 60).toInt()
    return if (sec < 60) "${Math.round(sec)} s" else if (m < 60) "$m min" else "${m / 60} h ${"%02d".format(m % 60)} min"
}
