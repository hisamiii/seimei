package com.hisamiowo.seimei

import java.time.*
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import java.util.Locale
import kotlin.math.*
import org.json.JSONObject

val WINDOWS = listOf("five_hour" to "5-hour", "seven_day" to "Weekly")
private val WINDOW_NAMES = WINDOWS.toMap()
private val GPT_WORDS =
    mapOf("oss" to "OSS", "codex" to "Codex", "mini" to "Mini", "nano" to "Nano", "luna" to "Luna")

fun pct(u: Double): String =
    "${"%.2f".format(Locale.US, if (u.isFinite() && u > 0.0) u * 100.0 else 0.0).trimEnd('0').trimEnd('.')}%"

fun usageWindows(u: JSONObject?): List<Triple<String, String, JSONObject>> {
    if (u == null) return emptyList()
    val out = mutableListOf<Triple<String, String, JSONObject>>()
    fun add(k: String, w: JSONObject, def: String = WINDOW_NAMES[k] ?: k) {
        out += Triple(k, w.optString("label").ifEmpty { def }, w)
    }
    val pools = u.optJSONArray("pools")
    if (pools != null && pools.length() > 0) {
        for (i in 0 until pools.length()) {
            val wins = pools.optJSONObject(i)?.optJSONArray("windows") ?: continue
            for (j in 0 until wins.length()) wins.optJSONObject(j)?.let {
                add(it.optString("key").ifEmpty { "w_${i}_$j" }, it)
            }
        }
        if (out.isNotEmpty()) return out
    }
    val win = u.optJSONObject("windows") ?: return emptyList()
    if (u.optString("source") in setOf("agy", "command")) {
        for (k in win.keys()) win.optJSONObject(k)?.let { add(k, it) }
        return out
    }
    val seen = mutableSetOf<String>()
    for ((k, def) in WINDOWS) win.optJSONObject(k)?.let {
        seen += k
        add(k, it, def)
    }
    for (k in win.keys()) if (k !in seen)
        win.optJSONObject(k)?.let { w ->
            w.optString("label").takeIf { it.isNotEmpty() }?.let { out += Triple(k, it, w) }
        }
    return out
}

fun tokens(n: Long): String =
    when {
        n >= 1_000_000_000 -> "%.1fB".format(Locale.US, n / 1e9)
        n >= 1_000_000 -> "%.1fM".format(Locale.US, n / 1e6)
        n >= 1_000 -> "${Math.round(n / 1e3)}k"
        else -> "$n"
    }

fun fmtTok(n: Long): String =
    when {
        n >= 1_000_000_000L ->
            (if (n >= 10_000_000_000L) "%.1f" else "%.2f")
                .format(Locale.US, n / 1e9)
                .trimEnd('0')
                .trimEnd('.') + "B"
        n >= 1_000_000L ->
            (if (n >= 100_000_000L) "%.0f" else "%.1f")
                .format(Locale.US, n / 1e6)
                .removeSuffix(".0") + "M"
        n >= 1_000L -> "${(n / 1e3).roundToLong()}k"
        else -> "$n"
    }

fun usd(n: Double): String =
    if (n >= 100) "$" + "%,d".format(Locale.US, Math.round(n))
    else "$" + "%.2f".format(Locale.US, n)

private val MODEL_VENDOR_PREFIX =
    Regex("^[a-z]+-(?=opus|sonnet|haiku|fable|mythos)", RegexOption.IGNORE_CASE)
private val MODEL_EFFORT_SUFFIX = Regex("-(high|medium|low|minimal)$", RegexOption.IGNORE_CASE)
private val MODEL_VER_2 = Regex("-(\\d+)-(\\d+)$")
private val MODEL_VER_1 = Regex("-(\\d+)$")
private val FMT_EEE = DateTimeFormatter.ofPattern("EEE")
private val FMT_MMM_D = DateTimeFormatter.ofPattern("MMM d")

fun modelName(k: String): String =
    k.trim()
        .replace(MODEL_VENDOR_PREFIX, "")
        .replace(MODEL_VER_2, " $1.$2")
        .replace(MODEL_VER_1, " $1")
        .replaceFirstChar { it.uppercase() }

fun fmtModel(raw: String): String {
    if (raw.isBlank()) return ""
    var s =
        raw.trim()
            .replace(MODEL_VENDOR_PREFIX, "")
            .replace(MODEL_EFFORT_SUFFIX, "")
            .replace(MODEL_VER_2, " $1.$2")
            .replace(MODEL_VER_1, " $1")
    if (s.startsWith("gpt-", ignoreCase = true))
        return "GPT-" +
            s.substring(4).replace('-', ' ').split(' ').joinToString(" ") { w ->
                GPT_WORDS[w.lowercase(Locale.US)]
                    ?: if (
                        w.endsWith("b", ignoreCase = true) &&
                            w.length > 1 &&
                            w.dropLast(1).all { it.isDigit() }
                    )
                        w.uppercase(Locale.US)
                    else w
            }
    return s.replace('-', ' ').split(' ').joinToString(" ") {
        it.replaceFirstChar { c -> c.uppercaseChar() }
    }
}

fun fmtDur(sec: Double): String {
    val s = max(0.0, sec)
    if (s < 60.0) return "${max(1, s.roundToInt())}s"
    val m = (s / 60.0).roundToInt()
    if (m < 60) return "${m}m"
    val h = m / 60
    return if (h < 48) (if (m % 60 > 0 && h < 12) "${h}h ${m % 60}m" else "${h}h")
    else if (h % 24 > 0) "${h / 24}d ${h % 24}h" else "${h / 24}d"
}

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

fun primaryUsageWindow(u: JSONObject?): JSONObject? {
    if (u == null) return null
    u.optJSONObject("windows")?.optJSONObject("five_hour")?.let {
        return it
    }
    val pools = u.optJSONArray("pools")
    if (pools != null && pools.length() > 0) {
        var chosen: JSONObject? = null
        for (i in 0 until pools.length()) {
            val p = pools.optJSONObject(i) ?: continue
            if (p.optBoolean("primary")) {
                chosen = p
                break
            }
            if (chosen == null) chosen = p
        }
        chosen?.optJSONArray("windows")?.optJSONObject(0)?.let {
            return it
        }
    }
    u.optJSONObject("windows")?.let { win ->
        win.keys()
            .asSequence()
            .mapNotNull { win.optJSONObject(it) }
            .maxByOrNull { it.optDouble("utilization", 0.0) }
            ?.let {
                return it
            }
    }
    val accounts = u.optJSONArray("accounts")
    if (accounts != null)
        for (i in 0 until accounts.length()) accounts
            .optJSONObject(i)
            ?.optJSONArray("windows")
            ?.optJSONObject(0)
            ?.let {
                return it
            }
    return null
}

fun sinceDayLabel(ts: Double): String =
    if (ts <= 0.0) "Since midnight" else "Since ${resetClock(ts)}"

fun sinceDateLabel(ts: Double): String =
    if (ts <= 0.0) ""
    else
        "Since ${Instant.ofEpochMilli((ts * 1000.0).toLong()).atZone(ZoneId.systemDefault()).format(FMT_MMM_D)}"

private fun compactMinutes(mins: Long): String =
    when {
        mins < 60 -> "${mins}m"
        mins < 2880 ->
            (mins / 60).let { h -> if (mins % 60 == 0L) "${h}h" else "${h}h ${mins % 60}m" }
        else -> "${Math.round(mins / 1440.0)}d"
    }

fun resetText(t: Double, nowMs: Long = System.currentTimeMillis()): String =
    "Resets ${resetClock(t)}, in ${compactMinutes(maxOf(0L, Math.round((t * 1000 - nowMs) / 60000.0)))}"

fun span(sec: Double): String =
    maxOf(0L, Math.round(sec)).let {
        if (it < 60) "${it}s" else compactMinutes(Math.round(sec / 60.0))
    }
