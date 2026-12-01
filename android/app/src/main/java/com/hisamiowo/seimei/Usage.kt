package com.hisamiowo.seimei

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.SpringSpec
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.spring
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.indication
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONObject
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.roundToLong

private const val FIVE_H_SEC = 5.0 * 3600.0
private const val SEVEN_D_SEC = 7.0 * 86400.0
private const val STALE_SEC = 15.0 * 60.0
private const val SESSION_LIMIT = 5

private val EFFORT_SUFFIX = Regex("-(high|medium|low|minimal)$", RegexOption.IGNORE_CASE)
private val VENDOR_PREFIX = Regex("^[a-z]+-(?=opus|sonnet|haiku|fable|mythos)", RegexOption.IGNORE_CASE)
private val VER_2 = Regex("-(\\d+)-(\\d+)$")
private val VER_1 = Regex("-(\\d+)$")
private val SPARK_ICON = icon("M12 3l2.2 6.8L21 12l-6.8 2.2L12 21l-2.2-6.8L3 12l6.8-2.2z", stroke = 1.9f)

private fun <T> expressiveFastSpatial(): SpringSpec<T> = spring(dampingRatio = 0.6f, stiffness = 800f)

/** Usage stays neutral until 80% warn and 90% error. */
@Composable
fun toneColor(u: Double): Color = when {
    u >= 0.9 -> MaterialTheme.colorScheme.error
    u >= 0.8 -> LocalExtra.current.warn
    else -> LocalExtra.current.text2
}

/** Accessible warning text on neutral containers in both dark and light themes. */
@Composable
private fun warnTextColor(): Color {
    val tk = LocalTokens.current
    return mix(tk.warn, tk.onWarnContainer, 0.40f)
}

/** Accessible error text on neutral containers in both dark and light themes. */
@Composable
private fun errorTextColor(): Color {
    val tk = LocalTokens.current
    return mix(tk.error, tk.onErrorContainer, 0.55f)
}

private fun fmtTok(n: Long): String = when {
    n >= 1_000_000_000L -> {
        val v = n / 1e9
        val s = if (n >= 10_000_000_000L) "%.1f".format(Locale.US, v) else "%.2f".format(Locale.US, v)
        s.trimEnd('0').trimEnd('.') + "B"
    }
    n >= 1_000_000L -> {
        val v = n / 1e6
        val s = if (n >= 100_000_000L) "%.0f".format(Locale.US, v) else "%.1f".format(Locale.US, v)
        s.removeSuffix(".0") + "M"
    }
    n >= 1_000L -> "${(n / 1e3).roundToLong()}k"
    else -> "$n"
}

private fun fmtDur(sec: Double): String {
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

private fun fmtModel(raw: String): String {
    if (raw.isBlank()) return ""
    var s = raw.trim()
    s = s.replace(VENDOR_PREFIX, "")
    s = s.replace(EFFORT_SUFFIX, "")
    s = s.replace(VER_2, " $1.$2").replace(VER_1, " $1")
    if (s.startsWith("gpt-", ignoreCase = true)) {
        val cleaned = "GPT-" + s.substring(4).replace("-oss-", "-OSS-", ignoreCase = true).replace('-', ' ')
        return cleaned.split(' ').joinToString(" ") { w ->
            when (w.lowercase(Locale.US)) {
                "codex" -> "Codex"
                "mini" -> "Mini"
                "nano" -> "Nano"
                "luna" -> "Luna"
                else -> if (w.endsWith("b", ignoreCase = true) && w.dropLast(1).all { it.isDigit() }) w.uppercase(Locale.US) else w
            }
        }
    }
    return s.replace('-', ' ').split(' ').joinToString(" ") { w ->
        w.replaceFirstChar { it.uppercaseChar() }
    }
}

private fun shortModelName(raw: String): String {
    val full = fmtModel(raw)
    if (full.startsWith("Gemini ", ignoreCase = true) && full.endsWith(" Flash", ignoreCase = true)) return "Flash"
    if (full.startsWith("GPT-", ignoreCase = true) && full.endsWith(" Codex Mini", ignoreCase = true)) return "Mini"
    if (full.startsWith("Sonnet ", ignoreCase = true)) return "Sonnet"
    if (full.startsWith("Haiku ", ignoreCase = true)) return "Haiku"
    return full
}

private fun resetClock(t: Double): String {
    val z = ZoneId.systemDefault()
    val d = Instant.ofEpochMilli((t * 1000.0).toLong()).atZone(z)
    return if (d.toLocalDate() == LocalDate.now(z)) clock(t)
    else d.format(DateTimeFormatter.ofPattern("EEE")) + " " + clock(t)
}

private fun sinceDayLabel(ts: Double): String {
    if (ts <= 0.0) return "Since midnight"
    val z = ZoneId.systemDefault()
    val d = Instant.ofEpochMilli((ts * 1000.0).toLong()).atZone(z)
    return if (d.toLocalDate() == LocalDate.now(z)) "Since ${clock(ts)}"
    else "Since ${d.format(DateTimeFormatter.ofPattern("EEE"))} ${clock(ts)}"
}

private fun sinceDateLabel(ts: Double): String {
    if (ts <= 0.0) return ""
    val d = Instant.ofEpochMilli((ts * 1000.0).toLong()).atZone(ZoneId.systemDefault())
    return "Since ${d.format(DateTimeFormatter.ofPattern("MMM d"))}"
}

private val POOL_MODELS_RE = Regex("\\s+models$", RegexOption.IGNORE_CASE)
private val POOL_AND_RE = Regex("\\s+and\\s+", RegexOption.IGNORE_CASE)

private fun shortPoolName(group: String): String =
    group.trim().replace(POOL_MODELS_RE, "").replace(POOL_AND_RE, " & ")

private fun cardWindowLabel(key: String, w: JSONObject, poolName: String?): String {
    val win = w.str("window")
    if (key == "five_hour" || win == "5h") return "5-hour"
    if (key == "seven_day" || win == "weekly") return "Weekly"
    val raw = w.str("label").ifEmpty { key }
    if (!poolName.isNullOrEmpty() && raw.startsWith("$poolName ", ignoreCase = true)) {
        return raw.substring(poolName.length + 1)
    }
    return raw
}

private fun windowSpanSec(key: String, w: JSONObject): Double = when {
    key == "five_hour" || w.str("window") == "5h" -> FIVE_H_SEC
    key == "seven_day" || w.str("window") == "weekly" -> SEVEN_D_SEC
    else -> 0.0
}

private data class BurnProjection(val text: String, val tone: String)

private fun burnProjection(w: JSONObject, spanSec: Double): BurnProjection {
    val used = w.optDouble("utilization", 0.0)
    val resets = w.optDouble("resets_at", 0.0)
    val nowSec = System.currentTimeMillis() / 1000.0
    if (resets <= nowSec || spanSec <= 0.0) return BurnProjection("", "ok")
    val remSec = resets - nowSec
    val elapsed = (1.0 - remSec / spanSec).coerceIn(0.0, 1.0)
    if (used < 0.02 || elapsed < 0.08) return BurnProjection("", "ok")
    val atReset = used / elapsed
    if (atReset >= 1.0) {
        val rem = max(0.0, 1.0 - used)
        val rate = used / (elapsed * spanSec)
        val eta = if (rate > 0.0) rem / rate else 0.0
        val t = if (used >= 0.9 || eta < 3600.0) "bad" else "warn"
        return BurnProjection("Hits limit in ~${fmtDur(eta)}", t)
    }
    return BurnProjection("~${(atReset * 100.0).roundToInt()}% by reset", "ok")
}

private data class QuotaPool(val name: String, val windows: List<Pair<String, JSONObject>>)

private data class GroupedQuota(
    val primaryLabel: String?,
    val primary: List<Pair<String, JSONObject>>,
    val extras: List<QuotaPool>,
)

private fun groupQuota(h: JSONObject?): GroupedQuota {
    val win = h?.optJSONObject("windows") ?: return GroupedQuota(null, emptyList(), emptyList())
    val byGroup = linkedMapOf<String, MutableList<Pair<String, JSONObject>>>()
    for (k in win.keys()) {
        val w = win.optJSONObject(k) ?: continue
        if (w.isNull("utilization")) continue
        val g = shortPoolName(w.str("group"))
        byGroup.getOrPut(g) { mutableListOf() }.add(k to w)
    }
    if (byGroup.isEmpty()) return GroupedQuota(null, emptyList(), emptyList())
    val primaryKey = byGroup.entries.firstOrNull { (_, list) -> list.any { it.first == "five_hour" } }?.key
        ?: byGroup.keys.first()
    fun order(p: Pair<String, JSONObject>): Int = when {
        p.first == "five_hour" || p.second.str("window") == "5h" -> 0
        p.first == "seven_day" || p.second.str("window") == "weekly" -> 1
        else -> 2
    }
    val primary = byGroup[primaryKey].orEmpty().sortedBy(::order)
    val extras = byGroup.entries.filter { it.key != primaryKey }.map { (g, list) ->
        QuotaPool(g.ifEmpty { "Other" }, list.sortedBy(::order))
    }
    return GroupedQuota(if (byGroup.size > 1 && primaryKey.isNotEmpty()) primaryKey else null, primary, extras)
}

/** Every harness with quota, session, or cost data, primary first. */
private fun usageHarnesses(u: JSONObject?, today: JSONObject?, cost: JSONObject?): List<Pair<String, String>> {
    val out = linkedMapOf<String, String>()
    for (src in listOf(
        u?.optJSONObject("by_harness"),
        today?.optJSONObject("by_harness"),
        cost?.optJSONObject("by_harness"),
        today?.optJSONObject("harnesses"),
    )) {
        if (src == null) continue
        for (k in src.keys()) if (k !in out) out[k] = src.optJSONObject(k)?.str("title")?.ifEmpty { null } ?: k
    }
    val c = cost?.str("harness").orEmpty()
    if (c.isNotEmpty() && c !in out && (cost?.optJSONObject("all")?.optLong("messages") ?: 0L) > 0) out[c] = c
    return out.toList()
}

/** Animated segmented item container: computes all 4 corners and 6dp open separation from `(index, expandedIndex, count)`. */
@Composable
private fun SegmentedItem(
    index: Int,
    count: Int,
    expandedIndex: Int,
    containerColor: Color = MaterialTheme.colorScheme.surfaceContainer,
    content: @Composable () -> Unit,
) {
    val still = reducedMotion()
    val spec = if (still) snap<Dp>() else expressiveFastSpatial()
    val isOpen = index == expandedIndex
    val topTarget = if (index == 0 || isOpen || (expandedIndex >= 0 && index == expandedIndex + 1)) 20.dp else 4.dp
    val bottomTarget = if (index == count - 1 || isOpen || (expandedIndex >= 0 && index == expandedIndex - 1)) 20.dp else 4.dp
    val topGapTarget = if (isOpen && index > 0) 6.dp else 0.dp
    val bottomGapTarget = if (isOpen && index < count - 1) 6.dp else 0.dp

    val topCorner by animateDpAsState(topTarget, spec, label = "segTop")
    val bottomCorner by animateDpAsState(bottomTarget, spec, label = "segBot")
    val topGap by animateDpAsState(topGapTarget, spec, label = "gapTop")
    val bottomGap by animateDpAsState(bottomGapTarget, spec, label = "gapBot")

    Box(
        Modifier
            .fillMaxWidth()
            .padding(top = topGap, bottom = bottomGap)
            .clip(RoundedCornerShape(topStart = topCorner, topEnd = topCorner, bottomEnd = bottomCorner, bottomStart = bottomCorner))
            .background(containerColor)
            .animateContentSize(if (still) snap() else expressiveFastSpatial()),
    ) {
        content()
    }
}

@Composable
private fun ExpandChevron(open: Boolean, tint: Color = LocalExtra.current.text3) {
    val still = reducedMotion()
    val deg by animateFloatAsState(if (open) 180f else 0f, if (still) snap() else expressiveFastSpatial(), label = "chev")
    Icon(Icons.expand, null, Modifier.size(20.dp).rotate(deg), tint = tint)
}

@Composable
fun UsageTab(vm: Seimei) {
    val u = vm.usage
    val today = vm.usageToday
    val cost = vm.cost
    val scroll = rememberScrollState()
    LaunchedEffect(scroll) { snapshotFlow { scroll.value > 0 }.collect { vm.lifted = it } }

    val harnesses = usageHarnesses(u, today, cost)
    val defaultKey = u?.str("harness")?.takeIf { k -> harnesses.any { it.first == k } } ?: harnesses.firstOrNull()?.first.orEmpty()
    val active = vm.usageHarness.takeIf { p -> p != "all" && harnesses.any { it.first == p } } ?: defaultKey

    var scope by remember(active) { mutableStateOf("day") }
    var cacheScope by remember(active) { mutableStateOf("day") }
    var openSessionId by remember(active) { mutableStateOf<String?>(null) }
    var showAllSessions by remember(active) { mutableStateOf(false) }
    var openPeriod by remember(active) { mutableStateOf<String?>(null) }
    var openPoolIdx by remember(active) { mutableStateOf(-1) }
    var openCacheRow by remember(active) { mutableStateOf(-1) }

    val byUsage = u?.optJSONObject("by_harness")
        ?: if (u?.optJSONObject("windows") != null) JSONObject().put(u.str("harness"), u) else JSONObject()
    val hUsage = byUsage.optJSONObject(active)
    val hToday = today?.optJSONObject("by_harness")?.optJSONObject(active)
    val hCost = cost?.optJSONObject("by_harness")?.optJSONObject(active)
        ?: cost?.takeIf { it.str("harness") == active }

    val hasWeeklyQuota = hToday?.optBoolean("has_weekly_quota", false)
        ?: hCost?.optBoolean("has_weekly_quota", false)
        ?: ((hUsage?.optJSONObject("windows")?.optJSONObject("seven_day")?.optDouble("resets_at", 0.0) ?: 0.0) > 0.0)
    val weekLabel = if (hasWeeklyQuota) "Quota week" else "7 days"

    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(scroll)
            .padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 48.dp),
        verticalArrangement = Arrangement.spacedBy(24.dp),
    ) {
        if (harnesses.size > 1) {
            HarnessPicker(harnesses, active) { vm.pickHarness(it) }
        }

        // 1. Quota
        QuotaSection(
            hUsage = hUsage,
            loaded = u != null,
            openPoolIdx = openPoolIdx,
            onTogglePool = { idx -> openPoolIdx = if (openPoolIdx == idx) -1 else idx },
            onRefresh = { vm.refreshCost() },
        )

        // 2. Agents & sessions
        SessionsSection(
            vm = vm,
            today = today,
            hToday = hToday,
            activeHarness = active,
            scope = scope,
            weekLabel = weekLabel,
            openSessionId = openSessionId,
            showAll = showAllSessions,
            onScope = { scope = it; openSessionId = null; showAllSessions = false },
            onToggleSession = { id -> openSessionId = if (openSessionId == id) null else id },
            onShowAll = { showAllSessions = true },
        )

        // 3. API-equivalent
        ApiEquivalentSection(
            cost = cost,
            hCost = hCost,
            weekLabel = weekLabel,
            openPeriod = openPeriod,
            onTogglePeriod = { k -> openPeriod = if (openPeriod == k) null else k },
        )

        // 4. Cache
        CacheSection(
            hCost = hCost,
            cacheScope = cacheScope,
            weekLabel = weekLabel,
            openRow = openCacheRow,
            onScope = { cacheScope = it },
            onToggleRow = { idx -> openCacheRow = if (openCacheRow == idx) -1 else idx },
            onFocusSession = { sid ->
                val dayList = hToday?.optJSONArray("day").objects()
                val weekList = hToday?.optJSONArray("week").objects()
                val inSame = (if (cacheScope == "day") dayList else weekList).any { it.str("id") == sid }
                scope = if (inSame) cacheScope else if (cacheScope == "day") "week" else "day"
                showAllSessions = true
                openSessionId = sid
            },
        )
    }
}

/** M3 Expressive connected button group (48dp touch targets, no checkmarks, spring pill morph). */
@Composable
private fun HarnessPicker(list: List<Pair<String, String>>, pick: String, onPick: (String) -> Unit) {
    val cs = MaterialTheme.colorScheme
    val still = reducedMotion()
    val spec = if (still) snap<Dp>() else expressiveFastSpatial()
    Row(Modifier.fillMaxWidth().selectableGroup(), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        for ((i, h) in list.withIndex()) {
            val on = h.first == pick
            val inner by animateDpAsState(if (on) 24.dp else 8.dp, spec, label = "hcorner")
            val start = if (i == 0) 24.dp else inner
            val end = if (i == list.lastIndex) 24.dp else inner
            Box(
                Modifier
                    .weight(1f)
                    .heightIn(min = 48.dp)
                    .clip(RoundedCornerShape(start, end, end, start))
                    .background(if (on) cs.primary else cs.surfaceContainer)
                    .selectable(on, role = Role.RadioButton) { onPick(h.first) },
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    h.second,
                    color = if (on) cs.onPrimary else LocalExtra.current.text2,
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                    fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 12.dp),
                )
            }
        }
    }
}

@Composable
private fun ScopeToggle(scope: String, weekLabel: String, onScope: (String) -> Unit) {
    val tk = LocalTokens.current
    val still = reducedMotion()
    val spec = if (still) snap<Dp>() else expressiveFastSpatial()
    val items = listOf("day" to "Today", "week" to weekLabel)
    Row(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        for ((i, item) in items.withIndex()) {
            val on = item.first == scope
            val inner by animateDpAsState(if (on) 24.dp else 8.dp, spec, label = "scorner")
            val start = if (i == 0) 24.dp else inner
            val end = if (i == items.lastIndex) 24.dp else inner
            val src = remember { MutableInteractionSource() }
            val shape = RoundedCornerShape(start, end, end, start)
            Box(
                Modifier
                    .heightIn(min = 48.dp)
                    .selectable(on, interactionSource = src, indication = null, role = Role.RadioButton) { onScope(item.first) },
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    Modifier
                        .height(36.dp)
                        .clip(shape)
                        .background(if (on) tk.tonal else tk.container)
                        .indication(src, LocalIndication.current),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        item.second,
                        color = if (on) tk.onTonal else tk.text2,
                        fontSize = 12.sp,
                        lineHeight = 16.sp,
                        fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium,
                        maxLines = 1,
                        modifier = Modifier.padding(horizontal = 12.dp),
                    )
                }
            }
        }
    }
}

// ---------- 1. Quota ----------

@Composable
private fun QuotaSection(
    hUsage: JSONObject?,
    loaded: Boolean,
    openPoolIdx: Int,
    onTogglePool: (Int) -> Unit,
    onRefresh: () -> Unit,
) {
    val tk = LocalTokens.current
    val grouped = remember(hUsage) { groupQuota(hUsage) }
    val totalItems = grouped.primary.size + grouped.extras.size
    val expandedIndex = if (openPoolIdx >= 0) grouped.primary.size + openPoolIdx else -1

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (!grouped.primaryLabel.isNullOrEmpty()) {
            Text(
                grouped.primaryLabel,
                fontSize = 12.sp,
                lineHeight = 16.sp,
                fontWeight = FontWeight.Medium,
                color = tk.text3,
                modifier = Modifier.padding(horizontal = 16.dp),
            )
        }

        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            if (totalItems == 0) {
                SegmentedItem(0, 1, -1) {
                    Text(
                        if (loaded) "No quota readings for this harness yet" else "Loading quota...",
                        fontSize = 14.sp,
                        lineHeight = 20.sp,
                        color = tk.text3,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 18.dp),
                    )
                }
            } else {
                grouped.primary.forEachIndexed { idx, (key, w) ->
                    val used = w.optDouble("utilization", 0.0)
                    val bg = when {
                        used >= 0.9 -> tk.errorContainer
                        used >= 0.8 -> tk.warnContainer
                        else -> tk.container
                    }
                    SegmentedItem(idx, totalItems, expandedIndex, containerColor = bg) {
                        QuotaCardBody(
                            label = cardWindowLabel(key, w, grouped.primaryLabel),
                            w = w,
                            spanSec = windowSpanSec(key, w),
                            compact = idx > 0,
                        )
                    }
                }
                grouped.extras.forEachIndexed { pIdx, pool ->
                    val segIdx = grouped.primary.size + pIdx
                    val isOpen = openPoolIdx == pIdx
                    SegmentedItem(segIdx, totalItems, expandedIndex) {
                        Column {
                            Row(
                                Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 56.dp)
                                    .clickable { onTogglePool(pIdx) }
                                    .padding(start = 20.dp, end = 16.dp, top = 12.dp, bottom = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(pool.name, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = tk.text2)
                                    if (!isOpen) {
                                        Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                                            for ((wk, wv) in pool.windows) {
                                                val lbl = cardWindowLabel(wk, wv, pool.name).lowercase(Locale.US)
                                                Text(
                                                    "${pct(wv.optDouble("utilization", 0.0))} $lbl",
                                                    fontSize = 12.sp,
                                                    lineHeight = 16.sp,
                                                    color = tk.text3,
                                                    style = TNUM,
                                                )
                                            }
                                        }
                                    }
                                }
                                ExpandChevron(isOpen)
                            }
                            if (isOpen) {
                                for ((wi, pair) in pool.windows.withIndex()) {
                                    HorizontalDivider(color = tk.outline.copy(alpha = if (wi == 0) 0.22f else 0.16f))
                                    val (wk, wv) = pair
                                    val used = wv.optDouble("utilization", 0.0)
                                    val subBg = when {
                                        used >= 0.9 -> tk.errorContainer
                                        used >= 0.8 -> tk.warnContainer
                                        else -> Color.Transparent
                                    }
                                    Box(Modifier.fillMaxWidth().background(subBg)) {
                                        QuotaCardBody(
                                            label = cardWindowLabel(wk, wv, pool.name),
                                            w = wv,
                                            spanSec = windowSpanSec(wk, wv),
                                            compact = true,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Footer: updated clock, stale warning, refresh action
        val updated = hUsage?.optDouble("updated", 0.0) ?: 0.0
        val stale = updated > 0.0 && (System.currentTimeMillis() / 1000.0 - updated > STALE_SEC
            || grouped.primary.any { it.second.optBoolean("stale") })
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            if (updated > 0.0) {
                Text(
                    if (stale) "Updated ${clock(updated)} (stale)" else "Updated ${clock(updated)}",
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    fontWeight = if (stale) FontWeight.Medium else FontWeight.Normal,
                    color = if (stale) warnTextColor() else tk.text3,
                    style = TNUM,
                )
            } else {
                Spacer(Modifier.width(1.dp))
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                if (updated > 0.0 && hUsage?.isNull("source") == true) {
                    Text("From session turns", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                }
                Box(
                    Modifier
                        .heightIn(min = 48.dp)
                        .clip(RoundedCornerShape(24.dp))
                        .clickable(onClick = onRefresh)
                        .padding(horizontal = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text("Refresh", fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium, color = tk.primary)
                }
            }
        }
    }
}

@Composable
private fun QuotaCardBody(label: String, w: JSONObject, spanSec: Double, compact: Boolean) {
    val tk = LocalTokens.current
    val used = w.optDouble("utilization", 0.0)
    val isBad = used >= 0.9
    val isWarn = !isBad && used >= 0.8
    val fg = when {
        isBad -> tk.onErrorContainer
        isWarn -> tk.onWarnContainer
        else -> tk.text
    }
    val subFg = when {
        isBad -> tk.onErrorContainer.copy(alpha = 0.88f)
        isWarn -> tk.onWarnContainer.copy(alpha = 0.88f)
        else -> tk.text3
    }
    val barFill = when {
        isBad -> tk.error
        isWarn -> tk.warn
        else -> tk.primary
    }
    val barTrack = when {
        isBad -> tk.onErrorContainer.copy(alpha = 0.20f)
        isWarn -> tk.onWarnContainer.copy(alpha = 0.20f)
        else -> mix(tk.outline, tk.surface, 0.45f)
    }
    val proj = burnProjection(w, spanSec)
    val projColor = when {
        isBad -> tk.onErrorContainer
        isWarn -> tk.onWarnContainer
        proj.tone == "bad" -> errorTextColor()
        proj.tone == "warn" -> warnTextColor()
        else -> tk.text3
    }
    val resets = w.optDouble("resets_at", 0.0)
    val remSec = resets - System.currentTimeMillis() / 1000.0
    val leftFoot = when {
        resets > 0.0 && remSec > 0.0 -> "Resets in ${fmtDur(remSec)}"
        w.optBoolean("stale") -> "Window reset, awaiting update"
        else -> "No active window"
    }
    val rightFoot = if (resets > 0.0 && remSec > 0.0) resetClock(resets) else ""

    Column(Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            Text(label, fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold, color = fg)
            if (proj.text.isNotEmpty()) {
                Text(
                    proj.text,
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    fontWeight = if (proj.tone != "ok") FontWeight.SemiBold else FontWeight.Medium,
                    color = projColor,
                    style = TNUM,
                    textAlign = TextAlign.End,
                )
            }
        }
        Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(
                pct(used),
                fontSize = if (compact) 28.sp else 36.sp,
                lineHeight = if (compact) 36.sp else 44.sp,
                fontWeight = FontWeight.SemiBold,
                color = fg,
                style = TNUM,
            )
            Text("used", fontSize = 14.sp, lineHeight = 20.sp, color = subFg, modifier = Modifier.padding(bottom = 4.dp))
        }
        LinearProgressIndicator(
            progress = { used.toFloat().coerceIn(0f, 1f) },
            color = barFill,
            trackColor = barTrack,
            strokeCap = StrokeCap.Round,
            gapSize = 4.dp,
            drawStopIndicator = {},
            modifier = Modifier.fillMaxWidth().height(10.dp),
        )
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(leftFoot, fontSize = 12.sp, lineHeight = 16.sp, color = subFg, style = TNUM)
            if (rightFoot.isNotEmpty()) {
                Text(rightFoot, fontSize = 12.sp, lineHeight = 16.sp, color = subFg, style = TNUM)
            }
        }
    }
}

// ---------- 2. Agents & sessions ----------

private fun fmtRatePct(p: Double): String {
    if (!p.isFinite() || p <= 0.0) return "0%"
    val tenths = (p.coerceAtMost(100.0) * 10.0).roundToInt()
    return when {
        tenths <= 0 -> "0%"
        tenths >= 1000 -> "100%"
        else -> "%.1f%%".format(Locale.US, tenths / 10.0)
    }
}

private fun sessionCachePct(s: JSONObject): Double {
    if (!s.isNull("cache_hit_pct")) return s.optDouble("cache_hit_pct", 100.0)
    val totalIn = s.optLong("input") + s.optLong("cache_read") + s.optLong("cache_write")
    return if (totalIn > 0L) (s.optLong("cache_read").toDouble() / totalIn) * 100.0 else 100.0
}

private fun sessionCacheTone(pct: Double): String = when {
    pct < 55.0 -> "bad"
    pct < 75.0 -> "warn"
    else -> "ok"
}

private fun reopenedLine(s: JSONObject, brand: String = DEFAULT_BRAND): String {
    if (s.str("who") != "shikigami") return ""
    val f = s.optInt("followups")
    val asks = s.optInt("asks")
    val by = s.optJSONObject("followups_by") ?: JSONObject()
    val from = listOfNotNull(
        by.optInt("seimei").takeIf { it > 0 }?.let { "$it $brand" },
        by.optInt("user").takeIf { it > 0 }?.let { "$it you" },
    ).joinToString(", ")
    val parts = mutableListOf<String>()
    if (f > 0) parts += "${if (f == 1) "Once" else "$f times"}${if (from.isNotEmpty()) " ($from)" else ""}"
    else parts += "Never"
    if (asks > 0) parts += "$asks ${if (asks == 1) "question" else "questions"}"
    return parts.joinToString(", ")
}

@Composable
private fun SessionTile(s: JSONObject) {
    val tk = LocalTokens.current
    val who = s.str("who")
    val state = s.str("state")
    when (who) {
        "yours" -> Box(
            Modifier.size(40.dp).clip(RoundedCornerShape(12.dp)).background(tk.tonal),
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.bash, null, Modifier.size(19.dp), tint = tk.onTonal)
        }
        "seimei" -> Box(
            Modifier.size(40.dp).clip(CircleShape).background(tk.containerHighest),
            contentAlignment = Alignment.Center,
        ) {
            Glyph(20.dp)
        }
        "thread" -> Box(
            Modifier.size(40.dp).clip(CircleShape).background(tk.containerHigh),
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.thread, null, Modifier.size(19.dp), tint = tk.text2)
        }
        else -> {
            val bg = when (state) {
                "working" -> tk.primaryContainer
                "asking" -> tk.warn
                else -> tk.containerHigh
            }
            val fg = when (state) {
                "working" -> tk.onPrimaryContainer
                "asking" -> tk.onWarn
                else -> tk.text2
            }
            val shapeName = remember(s.str("name"), s.str("id")) { shapeOf(s.str("name").ifEmpty { s.str("id") }) }
            Box(
                Modifier.size(40.dp).clip(shape(shapeName)).background(bg),
                contentAlignment = Alignment.Center,
            ) {
                Icon(SPARK_ICON, null, Modifier.size(19.dp), tint = fg)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SessionsSection(
    vm: Seimei,
    today: JSONObject?,
    hToday: JSONObject?,
    activeHarness: String,
    scope: String,
    weekLabel: String,
    openSessionId: String?,
    showAll: Boolean,
    onScope: (String) -> Unit,
    onToggleSession: (String) -> Unit,
    onShowAll: () -> Unit,
) {
    val tk = LocalTokens.current
    val rows = remember(today, hToday, activeHarness, scope) {
        if (hToday != null) {
            hToday.optJSONArray(if (scope == "week") "week" else "day").objects()
        } else if (scope == "day" && today != null) {
            today.optJSONArray("sessions").objects().filter { it.str("harness") == activeHarness }
        } else {
            emptyList()
        }
    }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Agents & sessions", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = tk.text2)
                if (rows.isNotEmpty()) {
                    Text("${rows.size}", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM, modifier = Modifier.padding(bottom = 1.dp))
                }
            }
            ScopeToggle(scope, weekLabel, onScope)
        }

        if (today == null) {
            SegmentedItem(0, 1, -1) {
                Text("Adding up...", fontSize = 14.sp, lineHeight = 20.sp, color = tk.text3, modifier = Modifier.padding(horizontal = 20.dp, vertical = 18.dp))
            }
            return@Column
        }

        if (rows.isEmpty()) {
            SegmentedItem(0, 1, -1) {
                Text(
                    if (scope == "day") "No sessions today" else "No sessions in ${weekLabel.lowercase(Locale.US)}",
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                    color = tk.text3,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 18.dp),
                )
            }
            return@Column
        }

        val totalUsd = rows.sumOf { it.optDouble("usd", 0.0) }
        val yoursUsd = rows.filter { it.str("who") == "yours" }.sumOf { it.optDouble("usd", 0.0) }
        val agentsUsd = max(0.0, totalUsd - yoursUsd)

        Row(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(usd(yoursUsd), fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium, color = tk.text2, style = TNUM)
                Text("yours", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(usd(agentsUsd), fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium, color = tk.text2, style = TNUM)
                Text("agents", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
            }
        }

        // Only collapse when more than 1 row would be hidden behind the Show all button.
        val shouldCollapse = !showAll && rows.size > SESSION_LIMIT + 1
        val visible = if (shouldCollapse) rows.take(SESSION_LIMIT) else rows
        val count = visible.size + if (shouldCollapse) 1 else 0
        val expandedIndex = visible.indexOfFirst { it.str("id") == openSessionId }

        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            visible.forEachIndexed { idx, s ->
                val sid = s.str("id")
                val isOpen = idx == expandedIndex
                SegmentedItem(idx, count, expandedIndex) {
                    SessionRowContent(
                        vm = vm,
                        s = s,
                        totalUsd = totalUsd,
                        scope = scope,
                        weekLabel = weekLabel,
                        isOpen = isOpen,
                        onToggle = { onToggleSession(sid) },
                    )
                }
            }
            if (shouldCollapse) {
                SegmentedItem(visible.size, count, expandedIndex) {
                    Box(
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = 48.dp)
                            .clickable(onClick = onShowAll),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            "Show all ${rows.size} sessions",
                            fontSize = 14.sp,
                            lineHeight = 20.sp,
                            fontWeight = FontWeight.Medium,
                            color = tk.primary,
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SessionRowContent(
    vm: Seimei,
    s: JSONObject,
    totalUsd: Double,
    scope: String,
    weekLabel: String,
    isOpen: Boolean,
    onToggle: () -> Unit,
) {
    val tk = LocalTokens.current
    val who = s.str("who")
    val state = s.str("state")
    val cpct = sessionCachePct(s)
    val cTone = sessionCacheTone(cpct)
    val modelTxt = fmtModel(s.str("model"))
    val roleLabel = when {
        state == "working" -> "working"
        state == "asking" -> "needs you"
        who == "seimei" -> null
        who == "yours" -> "yours"
        who == "thread" -> "side thread"
        else -> "shikigami"
    }
    val showRole = roleLabel != null && !(cTone != "ok" && roleLabel == "shikigami")
    val tIn = s.optLong("input")
    val tCr = s.optLong("cache_read")
    val tCw = s.optLong("cache_write")
    val tOut = s.optLong("output")
    val totalTok = tIn + tCr + tCw + tOut

    Column {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 68.dp)
                .clickable(onClick = onToggle)
                .padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            SessionTile(s)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    s.str("name").let { if (who == "seimei" && (it.isEmpty() || it == "seimei")) vm.brand else it.ifEmpty { s.str("id") } },
                    fontSize = 16.sp,
                    lineHeight = 24.sp,
                    fontWeight = FontWeight.Medium,
                    color = tk.text,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(0.dp)) {
                    if (modelTxt.isNotEmpty()) {
                        Text(modelTxt, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text2)
                    }
                    if (showRole) {
                        val rColor = when (state) {
                            "working" -> tk.primary
                            "asking" -> warnTextColor()
                            else -> tk.text3
                        }
                        Text(
                            roleLabel,
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            fontWeight = if (state == "working" || state == "asking") FontWeight.Medium else FontWeight.Normal,
                            color = rColor,
                        )
                    }
                    if (!isOpen && cTone != "ok") {
                        Text(
                            "${fmtRatePct(cpct)} cache",
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = if (cTone == "bad") errorTextColor() else warnTextColor(),
                            style = TNUM,
                        )
                    }
                }
            }
            Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    if (s.isNull("usd")) "${s.optLong("calls")} calls" else usd(s.optDouble("usd")),
                    fontSize = 16.sp,
                    lineHeight = 24.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = tk.text,
                    style = TNUM,
                )
                Text("${fmtTok(totalTok)} tok", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
            }
            ExpandChevron(isOpen)
        }

        if (isOpen) {
            Column(
                Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 14.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                HorizontalDivider(color = tk.outline.copy(alpha = 0.22f))

                // Cache hit row (no duplicate read count when healthy; WCAG AA on warn/error containers)
                val cBg = when (cTone) {
                    "bad" -> tk.errorContainer
                    "warn" -> tk.warnContainer
                    else -> tk.containerHigh
                }
                val cFg = when (cTone) {
                    "bad" -> tk.onErrorContainer
                    "warn" -> tk.onWarnContainer
                    else -> tk.text
                }
                val cLblFg = when (cTone) {
                    "bad" -> tk.onErrorContainer
                    "warn" -> tk.onWarnContainer
                    else -> tk.text2
                }
                Row(
                    Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(12.dp))
                        .background(cBg)
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text("Cache hit", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = cLblFg)
                    Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(fmtRatePct(cpct), fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = cFg, style = TNUM)
                        if (cTone != "ok") {
                            Text("low caching", fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium, color = cFg.copy(alpha = 0.88f))
                        }
                    }
                }

                // 4-column token grid: Input | Cache read | Cache write | Output
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    TokenCell("Input", fmtTok(tIn), Modifier.weight(1f))
                    TokenCell("Cache read", fmtTok(tCr), Modifier.weight(1f))
                    TokenCell("Cache write", if (tCw > 0L) fmtTok(tCw) else "0", Modifier.weight(1f))
                    TokenCell("Output", fmtTok(tOut), Modifier.weight(1f))
                }

                HorizontalDivider(color = tk.outline.copy(alpha = 0.22f))

                // Key-value facts
                val effort = s.str("effort").takeIf { it.isNotEmpty() && it != "default" }
                val ctx = s.str("context").takeIf { it.isNotEmpty() }?.let { "$it ctx" }
                val cfg = listOfNotNull(effort, ctx).joinToString(", ")
                val shareParts = mutableListOf<String>()
                if (!s.isNull("weekly_quota_share_pct")) {
                    val w = s.optDouble("weekly_quota_share_pct", 0.0)
                    if (w > 0.0) {
                        val wf = if (w < 10.0) "%.1f".format(Locale.US, w) else "${w.roundToInt()}"
                        shareParts += "~$wf% weekly"
                    }
                }
                if (totalUsd > 0.0 && !s.isNull("usd")) {
                    val sh = max(1, ((s.optDouble("usd") / totalUsd) * 100.0).roundToInt())
                    shareParts += "$sh% ${if (scope == "day") "today" else weekLabel.lowercase(Locale.US)}"
                }
                val wall = s.optDouble("wall_sec", 0.0)
                val busy = s.optDouble("busy_sec", 0.0)
                val reo = reopenedLine(s, vm.brand)
                val src = s.str("source")
                val cwd = s.str("cwd")

                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (cfg.isNotEmpty()) UsageFact("Config", cfg)
                    if (shareParts.isNotEmpty()) UsageFact("Share", shareParts.joinToString(", "))
                    if (wall > 0.0 || busy > 0.0) {
                        UsageFact("Time", if (busy > 0.0) "${fmtDur(wall)}, busy ${fmtDur(busy)}" else fmtDur(wall))
                    }
                    if (reo.isNotEmpty()) UsageFact("Reopened", reo)
                    if (src.isNotEmpty()) UsageFact("Source", src)
                    if (cwd.isNotEmpty()) UsageFact("Folder", home(cwd), mono = true)
                }

                // Jump action button (48dp pill)
                val workerId = s.str("worker_id")
                val threadId = s.str("thread_id")
                val canJump = who == "seimei" || (who == "shikigami" && workerId.isNotEmpty()) || (who == "thread" && threadId.isNotEmpty())
                if (canJump) {
                    val btnLabel = when (who) {
                        "seimei" -> "Open chat"
                        "thread" -> "Open thread"
                        else -> "Open agent"
                    }
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                        FilledTonalButton(
                            onClick = {
                                when (who) {
                                    "seimei" -> vm.show("chat")
                                    "thread" -> vm.openThread(threadId)
                                    else -> vm.openWorker(workerId)
                                }
                            },
                            shape = RoundedCornerShape(24.dp),
                            colors = ButtonDefaults.filledTonalButtonColors(containerColor = tk.tonal, contentColor = tk.onTonal),
                            contentPadding = PaddingValues(horizontal = 18.dp, vertical = 12.dp),
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) {
                            Text(btnLabel, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium)
                            Spacer(Modifier.width(6.dp))
                            Icon(Icons.open, null, Modifier.size(16.dp))
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TokenCell(label: String, value: String, modifier: Modifier = Modifier) {
    val tk = LocalTokens.current
    Column(modifier, verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(label, fontSize = 11.sp, lineHeight = 16.sp, color = tk.text3, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(value, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = tk.text, style = TNUM)
    }
}

@Composable
private fun UsageFact(label: String, value: String, mono: Boolean = false) {
    val tk = LocalTokens.current
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
        Text(label, fontSize = 14.sp, lineHeight = 20.sp, color = tk.text3, modifier = Modifier.width(76.dp))
        Text(
            value,
            fontSize = if (mono) 12.sp else 14.sp,
            lineHeight = 20.sp,
            fontFamily = if (mono) FontFamily.Monospace else Sans,
            color = tk.text2,
            style = TNUM,
            modifier = Modifier.weight(1f),
        )
    }
}

// ---------- 3. API-equivalent ----------

private data class ModelRow(
    val id: String,
    val name: String,
    val short: String,
    val usd: Double,
    val inp: Long,
    val cr: Long,
    val cw: Long,
    val out: Long,
) {
    val totalTok: Long get() = inp + cr + cw + out
}

private fun parseModels(p: JSONObject?): List<ModelRow> {
    val models = p?.optJSONObject("models") ?: return emptyList()
    return models.keys().asSequence().map { id ->
        val m = models.getJSONObject(id)
        ModelRow(
            id = id,
            name = fmtModel(id),
            short = shortModelName(id),
            usd = m.optDouble("usd", 0.0),
            inp = m.optLong("input"),
            cr = m.optLong("cache_read"),
            cw = m.optLong("cache_write"),
            out = m.optLong("output"),
        )
    }.sortedByDescending { it.usd }.toList()
}

@Composable
private fun ApiEquivalentSection(
    cost: JSONObject?,
    hCost: JSONObject?,
    weekLabel: String,
    openPeriod: String?,
    onTogglePeriod: (String) -> Unit,
) {
    val tk = LocalTokens.current
    if (cost == null) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp)) {
                Text("API-equivalent", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = tk.text2)
            }
            SegmentedItem(0, 1, -1) {
                Text("Adding up...", fontSize = 14.sp, lineHeight = 20.sp, color = tk.text3, modifier = Modifier.padding(horizontal = 20.dp, vertical = 18.dp))
            }
        }
        return
    }
    if (hCost == null || (hCost.optJSONObject("all")?.optLong("messages") ?: 0L) == 0L) return

    val wk = hCost.optJSONObject("week") ?: JSONObject()
    val day = hCost.optJSONObject("day") ?: JSONObject()
    val all = hCost.optJSONObject("all") ?: JSONObject()
    val wkModels = remember(wk) { parseModels(wk) }
    val dayModels = remember(day) { parseModels(day) }
    val allModels = remember(all) { parseModels(all) }

    val hasWk = hCost.optBoolean("has_weekly_quota", false)
    val wkStart = hCost.optDouble("week_start", 0.0)
    val dayStart = hCost.optDouble("day_start", 0.0)
    val firstTs = hCost.optDouble("first_ts", 0.0)

    val expandedIndex = when (openPeriod) {
        "week" -> if (wkModels.size > 1) 0 else -1
        "day" -> if (dayModels.size > 1) 1 else -1
        "all" -> if (allModels.size > 1) 2 else -1
        else -> -1
    }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text("API-equivalent", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = tk.text2)
            val meta = if (hasWk) sinceDayLabel(wkStart) else sinceDateLabel(wkStart)
            if (meta.isNotEmpty()) Text(meta, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
        }

        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            // Hero row: Quota week / 7 days
            SegmentedItem(0, 3, expandedIndex) {
                val isOpen = expandedIndex == 0
                val expandable = wkModels.size > 1
                val y = hCost.optJSONObject("yield")
                val wkUtil = if (y != null && !y.isNull("weekly_utilization")) y.optDouble("weekly_utilization") else null
                val canProj = wkUtil != null && wkUtil >= 0.05 && y != null && !y.isNull("at_100_pct")
                val wkUsd = wk.optDouble("usd", 0.0)
                val totalTok = wkModels.sumOf { it.totalTok }
                val outTok = wkModels.sumOf { it.out }
                val inTok = wkModels.sumOf { it.inp + it.cr + it.cw }
                val footLeft = when {
                    wkUtil == null -> "${fmtTok(outTok)} out, ${fmtTok(inTok)} in"
                    canProj -> "~${usd(y.optDouble("per_pct"))} per 1%"
                    else -> "${pct(wkUtil)} of weekly"
                }
                val modelSplit = if (expandable && !isOpen) {
                    val denom = if (wkUsd > 0.0) wkUsd else 1.0
                    wkModels.joinToString(", ") { "${((it.usd / denom) * 100.0).roundToInt()}% ${it.short}" }
                } else ""

                Column {
                    Column(
                        Modifier
                            .fillMaxWidth()
                            .then(if (expandable) Modifier.clickable { onTogglePeriod("week") } else Modifier)
                            .padding(start = 20.dp, end = 16.dp, top = 18.dp, bottom = 16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.SpaceBetween) {
                            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(weekLabel, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                                Text(usd(wkUsd), fontSize = 36.sp, lineHeight = 44.sp, fontWeight = FontWeight.SemiBold, color = tk.text, style = TNUM)
                            }
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    when {
                                        wkUtil == null -> {
                                            Text("Volume", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                                            Text("${fmtTok(totalTok)} tok", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = tk.text3, style = TNUM)
                                        }
                                        canProj -> {
                                            Text("At 100%", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                                            Text("~${usd(y.optDouble("at_100_pct"))}", fontSize = 22.sp, lineHeight = 28.sp, fontWeight = FontWeight.SemiBold, color = tk.primary, style = TNUM)
                                        }
                                        else -> {
                                            Text("Full-week estimate", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                                            Text("After 5% used", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = tk.text3)
                                        }
                                    }
                                }
                                if (expandable) ExpandChevron(isOpen)
                            }
                        }
                        HorizontalDivider(color = tk.outline.copy(alpha = 0.22f))
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                            Text(footLeft, fontSize = 14.sp, lineHeight = 20.sp, color = tk.text2, style = TNUM, maxLines = 1)
                            if (modelSplit.isNotEmpty()) {
                                Spacer(Modifier.width(12.dp))
                                Text(modelSplit, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM, textAlign = TextAlign.End, modifier = Modifier.weight(1f, fill = false))
                            }
                        }
                    }
                    if (isOpen) ModelBreakdownList(wkUsd, wkModels, wk.optJSONArray("unpriced"))
                }
            }

            // Today row
            SegmentedItem(1, 3, expandedIndex) {
                PeriodRowContent("Today", sinceDayLabel(dayStart), day, dayModels, expandedIndex == 1) { onTogglePeriod("day") }
            }

            // All time row
            SegmentedItem(2, 3, expandedIndex) {
                PeriodRowContent("All time", sinceDateLabel(firstTs), all, allModels, expandedIndex == 2) { onTogglePeriod("all") }
            }
        }

        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), horizontalArrangement = Arrangement.SpaceBetween) {
            val left = if (hCost.optBoolean("estimated")) "Estimated at published API rates"
            else "Prices of ${hCost.str("prices_checked").ifEmpty { cost.str("prices_checked") }}"
            Text(left, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
            Text("This server only", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
        }
    }
}

@Composable
private fun PeriodRowContent(
    label: String,
    since: String,
    p: JSONObject,
    models: List<ModelRow>,
    isOpen: Boolean,
    onToggle: () -> Unit,
) {
    val tk = LocalTokens.current
    val expandable = models.size > 1
    val totalTok = models.sumOf { it.totalTok }
    val pUsd = p.optDouble("usd", 0.0)
    Column {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 64.dp)
                .then(if (expandable) Modifier.clickable(onClick = onToggle) else Modifier)
                .padding(start = 20.dp, end = 14.dp, top = 12.dp, bottom = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(label, fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight.Medium, color = tk.text)
                if (since.isNotEmpty()) Text(since, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
            }
            Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(usd(pUsd), fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold, color = tk.text, style = TNUM)
                Text("${fmtTok(totalTok)} tok", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
            }
            if (expandable) ExpandChevron(isOpen)
        }
        if (isOpen) ModelBreakdownList(pUsd, models, p.optJSONArray("unpriced"))
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ModelBreakdownList(totalUsd: Double, models: List<ModelRow>, unpriced: org.json.JSONArray?) {
    val tk = LocalTokens.current
    val denom = if (totalUsd > 0.0) totalUsd else 1.0
    Column(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, bottom = 14.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        HorizontalDivider(color = tk.outline.copy(alpha = 0.22f))
        models.forEachIndexed { idx, m ->
            if (idx > 0) HorizontalDivider(color = tk.outline.copy(alpha = 0.14f))
            val share = ((m.usd / denom) * 100.0).roundToInt()
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(m.name, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = tk.text)
                        Text("$share%", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
                    }
                    Text(usd(m.usd), fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = tk.text, style = TNUM)
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text("${fmtTok(m.totalTok)} tok", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
                    Text("${fmtTok(m.out)} out", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
                    Text("${fmtTok(m.inp)} in", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
                    if (m.cr > 0L) Text("${fmtTok(m.cr)} read", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
                    if (m.cw > 0L) Text("${fmtTok(m.cw)} write", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
                }
            }
        }
        if (unpriced != null && unpriced.length() > 0) {
            val names = List(unpriced.length()) { unpriced.getString(it) }.joinToString(", ")
            Text("Unpriced models counted as \$0: $names", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
        }
    }
}

// ---------- 4. Cache ----------

private data class TtlText(val label: String, val value: String, val note: String)

private fun ttlInfo(c: JSONObject): TtlText {
    if (c.str("ttl_kind") == "explicit") {
        val sec = c.optLong("explicit_ttl_sec", 0L)
        return when {
            sec >= 3600L -> TtlText("TTL", "1h", "From 1h cache writes")
            sec > 0L -> TtlText("TTL", "5m", "From 5m cache writes")
            else -> TtlText("TTL", "None", "No cache writes yet")
        }
    }
    val med = if (!c.isNull("observed_median_sec")) c.optDouble("observed_median_sec") else null
    val minM = if (!c.isNull("min_miss_sec")) c.optDouble("min_miss_sec") else null
    val maxH = if (!c.isNull("max_hit_sec")) c.optDouble("max_hit_sec") else null
    val v = when {
        med != null -> "~${fmtDur(med)} median"
        maxH != null -> ">${fmtDur(maxH)}"
        else -> "Measuring"
    }
    val note = when {
        minM != null && maxH != null -> {
            val lo = min(minM, maxH)
            val hi = max(minM, maxH)
            if (lo == hi) "${fmtDur(lo)} observed" else "${fmtDur(lo)} to ${fmtDur(hi)} range"
        }
        maxH != null -> "Survived up to ${fmtDur(maxH)}"
        minM != null -> "Missed after ${fmtDur(minM)}"
        else -> "Not enough gaps yet"
    }
    return TtlText("TTL (LRU)", v, note)
}

@Composable
private fun CacheSection(
    hCost: JSONObject?,
    cacheScope: String,
    weekLabel: String,
    openRow: Int,
    onScope: (String) -> Unit,
    onToggleRow: (Int) -> Unit,
    onFocusSession: (String) -> Unit,
) {
    val tk = LocalTokens.current
    val cacheRoot = hCost?.optJSONObject("cache") ?: return
    val c = cacheRoot.optJSONObject(cacheScope) ?: JSONObject()

    val hitPct = c.optDouble("hit_rate", 0.0) * 100.0
    val continuing = c.optLong("continuing_turns")
    val heroTone = if (continuing > 0L || hitPct > 0.0) when {
        hitPct < 60.0 -> "bad"
        hitPct < 80.0 -> "warn"
        else -> "ok"
    } else "ok"
    val invPct = c.optDouble("invalidation_rate", 0.0) * 100.0
    val invTone = when {
        invPct >= 20.0 -> "bad"
        invPct >= 10.0 -> "warn"
        else -> "ok"
    }
    val rebuilds = c.optLong("rebuilds")
    val causes = c.optJSONObject("causes") ?: JSONObject()
    val isExplicit = c.str("ttl_kind") == "explicit"
    val causeItems = listOf(
        if (isExplicit) Triple("ttl", "TTL", causes.optLong("ttl")) else Triple("idle", "idle", causes.optLong("idle")),
        Triple("mid", "mid-context", causes.optLong("mid_context")),
        Triple("compact", "compact", causes.optLong("compact")),
        Triple("evict", "eviction", causes.optLong("eviction")),
    )
    val flagged = c.optJSONArray("flagged_sessions").objects()
    val count = if (flagged.isNotEmpty()) 3 else 2
    val expandedIndex = if (openRow in 1 until count) openRow else -1

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text("Cache", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = tk.text2)
            ScopeToggle(cacheScope, weekLabel, onScope)
        }

        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            // Hero card: calm neutral; semantic color strictly on degraded hit rate number
            SegmentedItem(0, count, expandedIndex) {
                val hitColor = when (heroTone) {
                    "bad" -> errorTextColor()
                    "warn" -> warnTextColor()
                    else -> tk.text
                }
                val ttl = ttlInfo(c)
                Column(Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.SpaceBetween) {
                        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text("Hit rate", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                            Text(fmtRatePct(hitPct), fontSize = 36.sp, lineHeight = 44.sp, fontWeight = FontWeight.SemiBold, color = hitColor, style = TNUM)
                        }
                        Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text("Saved", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                            Text(
                                "~${usd(c.optDouble("saved_usd", 0.0).roundToInt().toDouble())}",
                                fontSize = 22.sp,
                                lineHeight = 28.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = tk.text,
                                style = TNUM,
                            )
                        }
                    }
                    HorizontalDivider(color = tk.outline.copy(alpha = 0.22f))
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                            Text(ttl.label, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                            Text(ttl.value, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = tk.text, style = TNUM)
                        }
                        Text(ttl.note, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM, textAlign = TextAlign.End)
                    }
                }
            }

            // Invalidations row
            SegmentedItem(1, count, expandedIndex) {
                val isOpen = expandedIndex == 1
                val invSubColor = when (invTone) {
                    "bad" -> errorTextColor()
                    "warn" -> warnTextColor()
                    else -> tk.text3
                }
                val hotMid = invTone != "ok" && causeItems[1].third >= 10L
                Column {
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = 56.dp)
                            .clickable { onToggleRow(1) }
                            .padding(start = 20.dp, end = 14.dp, top = 12.dp, bottom = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text("Invalidations", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = tk.text2)
                            Text(
                                "${fmtRatePct(invPct)} of turns",
                                fontSize = 12.sp,
                                lineHeight = 16.sp,
                                fontWeight = if (invTone != "ok") FontWeight.Medium else FontWeight.Normal,
                                color = invSubColor,
                                style = TNUM,
                            )
                        }
                        if (!isOpen) {
                            Text(
                                if (hotMid) "${causeItems[1].third} mid-context" else "$rebuilds ${if (rebuilds == 1L) "rebuild" else "rebuilds"}",
                                fontSize = 12.sp,
                                lineHeight = 16.sp,
                                fontWeight = if (hotMid) FontWeight.Medium else FontWeight.Normal,
                                color = if (hotMid) invSubColor else tk.text3,
                                style = TNUM,
                            )
                        }
                        ExpandChevron(isOpen)
                    }
                    if (isOpen) {
                        Column(Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, bottom = 14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            HorizontalDivider(color = tk.outline.copy(alpha = 0.22f))
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                for ((k, lbl, n) in causeItems) {
                                    val cColor = if (k == "mid" && n >= 10L) {
                                        if (heroTone == "bad") errorTextColor() else warnTextColor()
                                    } else tk.text
                                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                        Text("$n", fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold, color = cColor, style = TNUM)
                                        Text(lbl, fontSize = 11.sp, lineHeight = 16.sp, color = tk.text3, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Low-cache sessions row
            if (flagged.isNotEmpty()) {
                SegmentedItem(2, count, expandedIndex) {
                    val isOpen = expandedIndex == 2
                    val worstPct = flagged[0].optDouble("hit_rate", 0.0) * 100.0
                    val worstColor = if (sessionCacheTone(worstPct) == "bad") errorTextColor() else warnTextColor()
                    Column {
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .heightIn(min = 56.dp)
                                .clickable { onToggleRow(2) }
                                .padding(start = 20.dp, end = 14.dp, top = 12.dp, bottom = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Text(
                                "${flagged.size} low-cache ${if (flagged.size == 1) "session" else "sessions"}",
                                fontSize = 14.sp,
                                lineHeight = 20.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = worstColor,
                                modifier = Modifier.weight(1f),
                            )
                            if (!isOpen) {
                                Text(
                                    "${flagged[0].str("name")} ${fmtRatePct(worstPct)}",
                                    fontSize = 12.sp,
                                    lineHeight = 16.sp,
                                    color = tk.text3,
                                    style = TNUM,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            ExpandChevron(isOpen)
                        }
                        if (isOpen) {
                            Column(
                                Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 14.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                for (f in flagged) {
                                    val fpct = f.optDouble("hit_rate", 0.0) * 100.0
                                    val fColor = if (sessionCacheTone(fpct) == "bad") errorTextColor() else warnTextColor()
                                    Row(
                                        Modifier
                                            .fillMaxWidth()
                                            .heightIn(min = 48.dp)
                                            .clip(RoundedCornerShape(12.dp))
                                            .background(tk.containerHigh)
                                            .clickable { onFocusSession(f.str("id")) }
                                            .padding(horizontal = 14.dp, vertical = 10.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.SpaceBetween,
                                    ) {
                                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                            Text(f.str("name"), fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = tk.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                            val fm = fmtModel(f.str("model"))
                                            if (fm.isNotEmpty()) Text(fm, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                                        }
                                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                            Text(fmtRatePct(fpct), fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = fColor, style = TNUM)
                                            Icon(Icons.chev, null, Modifier.size(18.dp), tint = tk.text3)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
fun Heading(text: String) = Text(
    text,
    fontSize = 14.sp,
    lineHeight = 20.sp,
    fontWeight = FontWeight.SemiBold,
    color = LocalExtra.current.text2,
    modifier = Modifier.padding(top = 14.dp),
)

/** The facts of one shikigami's run, for the agent details sheet. */
fun metricFacts(m: JSONObject, brand: String = DEFAULT_BRAND): List<Pair<String, String>> {
    val t = m.optJSONObject("tokens") ?: JSONObject()
    val by = m.optJSONObject("followups_by") ?: JSONObject()
    val asks = m.optInt("asks")
    val follow = m.optInt("followups")
    val from = listOfNotNull(
        by.optInt("seimei").takeIf { it > 0 }?.let { "$it from $brand" },
        by.optInt("user").takeIf { it > 0 }?.let { "$it from you" },
    )
    val rounds = listOfNotNull(
        if (follow > 0) "${if (follow == 1) "Once" else "$follow times"} (${from.joinToString(", ")})" else "Never",
        asks.takeIf { it > 0 }?.let { "$it ${if (it == 1) "question" else "questions"}" },
    ).joinToString(", ")
    val tokParts = listOfNotNull(
        "${fmtTok(t.optLong("input"))} in",
        "${fmtTok(t.optLong("cache_read"))} cache read",
        t.optLong("cache_write").takeIf { it > 0L }?.let { "${fmtTok(it)} cache write" },
        "${fmtTok(t.optLong("output"))} out",
    ).joinToString(", ")
    return listOf(
        "Cost" to "${usd(m.optDouble("usd"))}${if (m.optBoolean("adopted")) ", with its time as your session" else ""}",
        "Tokens" to tokParts,
        "Time" to "${fmtDur(m.optDouble("wall"))}, busy ${fmtDur(m.optDouble("busy"))}",
        "Reopened" to rounds,
    ) + m.optJSONArray("tunes").objects().let { tunes ->
        if (tunes.isEmpty()) emptyList() else listOf(
            "Changes" to tunes.joinToString(", ") { "${it.str("what")} at ${clock(it.optDouble("t"))}" },
        )
    }
}

/** The Usage tab's icon: the 5-hour window as a ring, tinted warn at >=80% and error at >=90%. */
@Composable
fun UsageRing(vm: Seimei, on: Boolean = false) {
    val w = vm.usage?.optJSONObject("windows")?.optJSONObject("five_hour")
    val util = w?.optDouble("utilization", 0.0) ?: 0.0
    val cs = MaterialTheme.colorScheme
    val tone = when {
        w == null -> Color.Transparent
        vm.usage?.str("status") == "rejected" || util >= 0.9 -> cs.error
        util >= 0.8 -> LocalExtra.current.warn
        on -> cs.onPrimaryContainer
        else -> LocalExtra.current.text2
    }
    Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
        androidx.compose.material3.CircularProgressIndicator(
            progress = { util.toFloat().coerceIn(0f, 1f) },
            modifier = Modifier.size(19.4.dp),
            color = tone,
            trackColor = if (on) cs.onPrimaryContainer.copy(alpha = 0.25f) else cs.outlineVariant,
            strokeWidth = 2.4.dp,
            gapSize = 0.dp,
            strokeCap = StrokeCap.Round,
        )
    }
}
