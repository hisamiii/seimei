package com.hisamiowo.seimei

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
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
import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale
import kotlin.math.max
import kotlin.math.roundToInt

private const val STALE_SEC = 15.0 * 60.0
private const val SESSION_LIMIT = 5

/** Accessible warning text on neutral containers in both dark and light themes. */
@Composable
private fun warnTextColor(): Color = LocalTokens.current.let { mix(it.warn, it.onWarnContainer, 0.40f) }

/** Accessible error text on neutral containers in both dark and light themes. */
@Composable
private fun errorTextColor(): Color = LocalTokens.current.let { mix(it.error, it.onErrorContainer, 0.55f) }

@Composable
private fun toneTextColor(tone: String, normal: Color): Color = when (tone) {
    "bad" -> errorTextColor()
    "warn" -> warnTextColor()
    else -> normal
}

@Composable
private fun EmptySeg(text: String) {
    SegmentedItem(0, 1, -1) {
        Text(
            text,
            fontSize = 14.sp,
            lineHeight = 20.sp,
            color = LocalTokens.current.text3,
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 18.dp),
        )
    }
}

/** Every harness with quota, session, or cost data, honoring configured server order. */
private fun usageHarnesses(u: JSONObject?, today: JSONObject?, cost: JSONObject?): List<Pair<String, String>> {
    val sources = listOfNotNull(
        u?.optJSONObject("by_harness"),
        today?.optJSONObject("by_harness"),
        cost?.optJSONObject("by_harness"),
        today?.optJSONObject("harnesses"),
    )
    fun titleFor(k: String): String {
        for (src in sources) {
            val t = src.optJSONObject(k)?.str("title").orEmpty()
            if (t.isNotEmpty()) return t
        }
        return k
    }
    fun present(k: String): Boolean = sources.any { it.has(k) }

    val out = linkedMapOf<String, String>()
    for (ord in listOf(u?.optJSONArray("order"), today?.optJSONArray("order"), cost?.optJSONArray("order"))) {
        if (ord == null) continue
        for (i in 0 until ord.length()) {
            val k = ord.optString(i)
            if (k.isNotEmpty() && present(k) && k !in out) out[k] = titleFor(k)
        }
    }
    for (src in sources) {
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
    val spec = if (still) snap<Dp>() else ExpressiveMotion.fastSpatial()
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
            .animateContentSize(if (still) snap() else ExpressiveMotion.fastSpatial()),
    ) {
        content()
    }
}

@Composable
private fun ExpandChevron(open: Boolean, tint: Color = LocalExtra.current.text3) {
    val deg by animateFloatAsState(if (open) 180f else 0f, if (reducedMotion()) snap() else ExpressiveMotion.fastSpatial(), label = "chev")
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
    val weekLabel = hToday?.str("week_label")?.ifEmpty { null }
        ?: hCost?.str("week_label")?.ifEmpty { null }
        ?: hUsage?.str("week_label")?.ifEmpty { null }
        ?: "7 days"

    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(scroll)
            .padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 48.dp),
        verticalArrangement = Arrangement.spacedBy(24.dp),
    ) {
        if (harnesses.size > 1) HarnessPicker(harnesses, active) { vm.pickHarness(it) }

        QuotaSection(
            hUsage = hUsage,
            loaded = u != null,
            refreshing = vm.costRefreshing,
            openPoolIdx = openPoolIdx,
            onTogglePool = { idx -> openPoolIdx = if (openPoolIdx == idx) -1 else idx },
            onRefresh = { vm.refreshCost(force = true) },
        )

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

        ApiEquivalentSection(
            cost = cost,
            hCost = hCost,
            weekLabel = weekLabel,
            openPeriod = openPeriod,
            onTogglePeriod = { k -> openPeriod = if (openPeriod == k) null else k },
        )

        CacheSection(
            hCost = hCost,
            cacheScope = cacheScope,
            weekLabel = weekLabel,
            openRow = openCacheRow,
            onScope = { cacheScope = it },
            onToggleRow = { idx -> openCacheRow = if (openCacheRow == idx) -1 else idx },
            onFocusSession = { sid ->
                val inSame = hToday?.optJSONArray(if (cacheScope == "day") "day" else "week").objects().any { it.str("id") == sid }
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
    val spec = if (reducedMotion()) snap<Dp>() else ExpressiveMotion.fastSpatial()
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
    val spec = if (reducedMotion()) snap<Dp>() else ExpressiveMotion.fastSpatial()
    val items = listOf("day" to "Today", "week" to weekLabel)
    Row(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        for ((i, item) in items.withIndex()) {
            val on = item.first == scope
            val inner by animateDpAsState(if (on) 24.dp else 8.dp, spec, label = "scorner")
            val start = if (i == 0) 24.dp else inner
            val end = if (i == items.lastIndex) 24.dp else inner
            val src = remember { MutableInteractionSource() }
            Box(
                Modifier
                    .heightIn(min = 48.dp)
                    .selectable(on, interactionSource = src, indication = null, role = Role.RadioButton) { onScope(item.first) },
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    Modifier
                        .height(36.dp)
                        .clip(RoundedCornerShape(start, end, end, start))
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

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun QuotaSection(
    hUsage: JSONObject?,
    loaded: Boolean,
    refreshing: Boolean,
    openPoolIdx: Int,
    onTogglePool: (Int) -> Unit,
    onRefresh: () -> Unit,
) {
    val tk = LocalTokens.current
    val pools = remember(hUsage) { hUsage?.optJSONArray("pools").objects() }
    val accounts = remember(hUsage) { hUsage?.optJSONArray("accounts").objects() }
    val errMsg = hUsage?.str("error").orEmpty()
    val primaryPool = pools.firstOrNull { it.optBoolean("primary") } ?: pools.firstOrNull()
    val primaryLabel = primaryPool?.str("name").orEmpty()
    val primary = primaryPool?.optJSONArray("windows").objects()
    val extras = pools.filter { it !== primaryPool }
    val errOffset = if (errMsg.isNotEmpty()) 1 else 0
    val totalItems = errOffset + primary.size + extras.size + accounts.size
    val expandedIndex = if (openPoolIdx >= 0) errOffset + primary.size + openPoolIdx else -1

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (primaryLabel.isNotEmpty()) {
            Text(
                primaryLabel,
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.Medium,
                color = tk.text3,
                modifier = Modifier.padding(horizontal = 16.dp),
            )
        }

        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            if (totalItems == 0) {
                EmptySeg(if (loaded) "No quota readings for this harness yet" else "Loading quota…")
            } else {
                if (errMsg.isNotEmpty()) {
                    SegmentedItem(0, totalItems, expandedIndex, containerColor = tk.errorContainer) {
                        Column(
                            Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 14.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Text("Usage hook failed", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = tk.onErrorContainer)
                            Text(errMsg, style = MaterialTheme.typography.bodySmall, color = tk.onErrorContainer)
                        }
                    }
                }
                primary.forEachIndexed { idx, w ->
                    val bg = when (w.str("tone")) {
                        "bad" -> tk.errorContainer
                        "warn" -> tk.warnContainer
                        else -> tk.container
                    }
                    SegmentedItem(errOffset + idx, totalItems, expandedIndex, containerColor = bg) {
                        QuotaCardBody(w, compact = idx > 0)
                    }
                }
                extras.forEachIndexed { pIdx, pool ->
                    val segIdx = errOffset + primary.size + pIdx
                    val isOpen = openPoolIdx == pIdx
                    val pWindows = pool.optJSONArray("windows").objects()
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
                                    Text(pool.str("name"), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = tk.text2)
                                    if (!isOpen) {
                                        FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                            for (wv in pWindows) {
                                                Text(
                                                    "${pct(wv.optDouble("utilization", 0.0))} ${wv.str("label").lowercase(Locale.US)}",
                                                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                                                    color = toneTextColor(wv.str("tone"), tk.text3),
                                                )
                                            }
                                        }
                                    }
                                }
                                ExpandChevron(isOpen)
                            }
                            if (isOpen) {
                                pWindows.forEachIndexed { wi, wv ->
                                    HorizontalDivider(color = tk.outline.copy(alpha = if (wi == 0) 0.22f else 0.16f))
                                    val subBg = when (wv.str("tone")) {
                                        "bad" -> tk.errorContainer
                                        "warn" -> tk.warnContainer
                                        else -> Color.Transparent
                                    }
                                    Box(Modifier.fillMaxWidth().background(subBg)) {
                                        QuotaCardBody(wv, compact = true)
                                    }
                                }
                            }
                        }
                    }
                }
                accounts.forEachIndexed { aIdx, acct ->
                    val toggleIdx = extras.size + aIdx
                    val segIdx = errOffset + primary.size + toggleIdx
                    val isOpen = openPoolIdx == toggleIdx
                    val aWindows = acct.optJSONArray("windows").objects()
                    val acctDetail = acct.str("detail")
                    SegmentedItem(segIdx, totalItems, expandedIndex) {
                        Column {
                            Row(
                                Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 56.dp)
                                    .clickable(enabled = aWindows.isNotEmpty()) { onTogglePool(toggleIdx) }
                                    .padding(start = 20.dp, end = 16.dp, top = 12.dp, bottom = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(
                                        acct.str("name").ifEmpty { "Account" },
                                        style = MaterialTheme.typography.titleSmall,
                                        fontWeight = FontWeight.SemiBold,
                                        color = tk.text2,
                                    )
                                    if (!isOpen) {
                                        FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                            for (wv in aWindows) {
                                                val wlabel = wv.str("label").ifEmpty { wv.str("name") }.lowercase(Locale.US)
                                                Text(
                                                    "${pct(wv.optDouble("utilization", 0.0))} $wlabel",
                                                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                                                    color = toneTextColor(wv.str("tone"), tk.text3),
                                                )
                                            }
                                            if (acctDetail.isNotEmpty()) {
                                                Text(acctDetail, style = MaterialTheme.typography.labelMedium, color = tk.text3)
                                            }
                                        }
                                    }
                                }
                                if (aWindows.isNotEmpty()) ExpandChevron(isOpen)
                            }
                            if (isOpen) {
                                aWindows.forEachIndexed { wi, wv ->
                                    HorizontalDivider(color = tk.outline.copy(alpha = if (wi == 0) 0.22f else 0.16f))
                                    val subBg = when (wv.str("tone")) {
                                        "bad" -> tk.errorContainer
                                        "warn" -> tk.warnContainer
                                        else -> Color.Transparent
                                    }
                                    Box(Modifier.fillMaxWidth().background(subBg)) {
                                        QuotaCardBody(wv, compact = true)
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        val updated = hUsage?.optDouble("updated", 0.0) ?: 0.0
        val stale = updated > 0.0 && (System.currentTimeMillis() / 1000.0 - updated > STALE_SEC || primary.any { it.optBoolean("stale") })
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                if (updated > 0.0) {
                    Text(
                        if (stale) "Updated ${clock(updated)} (stale)" else "Updated ${clock(updated)}",
                        style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                        fontWeight = if (stale) FontWeight.Medium else FontWeight.Normal,
                        color = if (stale) warnTextColor() else tk.text3,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (updated > 0.0 && hUsage?.isNull("source") == true) {
                    Text("From session turns", style = MaterialTheme.typography.labelSmall, color = tk.text3)
                }
            }
            Row(
                Modifier
                    .heightIn(min = 48.dp)
                    .clip(RoundedCornerShape(24.dp))
                    .clickable(enabled = !refreshing, onClick = onRefresh)
                    .padding(horizontal = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (refreshing) Loader(16.dp, contained = false, color = tk.primary)
                Text(
                    if (refreshing) "Refreshing…" else "Refresh",
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium,
                    color = tk.primary,
                )
            }
        }
    }
}

@Composable
private fun QuotaCardBody(w: JSONObject, compact: Boolean) {
    val tk = LocalTokens.current
    val used = w.optDouble("utilization", 0.0)
    val tone = w.str("tone")
    val isBad = tone == "bad"
    val isWarn = tone == "warn"
    val fg = if (isBad) tk.onErrorContainer else if (isWarn) tk.onWarnContainer else tk.text
    val subFg = if (isBad || isWarn) fg.copy(alpha = 0.88f) else tk.text3
    val barFill = if (isBad) tk.error else if (isWarn) tk.warn else tk.primary
    val barTrack = if (isBad || isWarn) fg.copy(alpha = 0.20f) else mix(tk.outline, tk.surface, 0.45f)

    val proj = w.optJSONObject("projection")
    val projText = proj?.str("text").orEmpty()
    val projTone = proj?.str("tone").orEmpty().ifEmpty { "ok" }
    val projColor = if (isBad || isWarn) fg else toneTextColor(projTone, tk.text3)

    val resets = w.optDouble("resets_at", 0.0)
    val remSec = resets - System.currentTimeMillis() / 1000.0
    val detail = w.str("detail")
    val leftFoot = when {
        resets > 0.0 && remSec > 0.0 -> "Resets in ${fmtDur(remSec)}"
        resets > 0.0 || w.optBoolean("stale") -> "Window reset, awaiting update"
        detail.isNotEmpty() -> detail
        else -> "No active window"
    }
    val rightFoot = when {
        resets > 0.0 && remSec > 0.0 -> detail.ifEmpty { resetClock(resets) }
        (resets > 0.0 || w.optBoolean("stale")) && detail.isNotEmpty() -> detail
        else -> ""
    }
    val extraClock = if (resets > 0.0 && remSec > 0.0 && detail.isNotEmpty()) resetClock(resets) else ""

    Column(Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                w.str("label"),
                Modifier.weight(1f),
                fontSize = 16.sp,
                lineHeight = 24.sp,
                fontWeight = FontWeight.SemiBold,
                color = fg,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (projText.isNotEmpty()) {
                Text(
                    projText,
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    fontWeight = if (projTone != "ok") FontWeight.SemiBold else FontWeight.Medium,
                    color = projColor,
                    style = TNUM,
                    textAlign = TextAlign.End,
                    maxLines = 1,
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
            modifier = Modifier.fillMaxWidth().height(10.dp),
        )
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(leftFoot, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                color = subFg, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (rightFoot.isNotEmpty()) Text(rightFoot, Modifier.padding(start = 8.dp),
                style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"), color = subFg)
        }
        if (extraClock.isNotEmpty()) {
            Text(extraClock, style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"), color = subFg)
        }
    }
}

// ---------- 2. Agents & sessions ----------

@Composable
private fun SessionTile(s: JSONObject) {
    val tk = LocalTokens.current
    when (s.str("who")) {
        "yours" -> Box(Modifier.size(40.dp).clip(RoundedCornerShape(12.dp)).background(tk.tonal), Alignment.Center) {
            Icon(Icons.bash, null, Modifier.size(19.dp), tint = tk.onTonal)
        }
        "seimei" -> Box(Modifier.size(40.dp).clip(CircleShape).background(tk.containerHighest), Alignment.Center) { Glyph(20.dp) }
        "thread" -> Box(Modifier.size(40.dp).clip(CircleShape).background(tk.containerHigh), Alignment.Center) {
            Icon(Icons.thread, null, Modifier.size(19.dp), tint = tk.text2)
        }
        else -> {
            val state = s.str("state")
            val bg = when (state) { "working" -> tk.primaryContainer; "asking" -> tk.warn; else -> tk.containerHigh }
            val fg = when (state) { "working" -> tk.onPrimaryContainer; "asking" -> tk.onWarn; else -> tk.text2 }
            val shapeName = remember(s.str("name"), s.str("id")) { shapeOf(s.str("name").ifEmpty { s.str("id") }) }
            Box(Modifier.size(40.dp).clip(shape(shapeName)).background(bg), Alignment.Center) {
                Icon(Icons.spark, null, Modifier.size(19.dp), tint = fg)
            }
        }
    }
}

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
        when {
            hToday != null -> hToday.optJSONArray(if (scope == "week") "week" else "day").objects()
            scope == "day" && today != null -> today.optJSONArray("sessions").objects().filter { it.str("harness") == activeHarness }
            else -> emptyList()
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
            EmptySeg("Calculating usage…")
            return@Column
        }
        if (rows.isEmpty()) {
            EmptySeg(if (scope == "day") "No sessions today" else "No sessions in ${weekLabel.lowercase(Locale.US)}")
            return@Column
        }

        val split = hToday?.optJSONObject(if (scope == "week") "week_split" else "day_split")
        val yoursUsd = split?.optDouble("yours_usd", 0.0)
            ?: rows.filter { it.str("who") == "yours" }.sumOf { it.optDouble("usd", 0.0) }
        val agentsUsd = split?.optDouble("agents_usd", 0.0)
            ?: max(0.0, rows.sumOf { it.optDouble("usd", 0.0) } - yoursUsd)

        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), horizontalArrangement = Arrangement.SpaceBetween) {
            for ((amt, lbl) in listOf(yoursUsd to "yours", agentsUsd to "agents")) {
                Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(usd(amt), fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium, color = tk.text2, style = TNUM)
                    Text(lbl, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                }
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
                SegmentedItem(idx, count, expandedIndex) {
                    SessionRowContent(vm, s, isOpen = idx == expandedIndex) { onToggleSession(sid) }
                }
            }
            if (shouldCollapse) {
                SegmentedItem(visible.size, count, expandedIndex) {
                    Box(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(onClick = onShowAll), Alignment.Center) {
                        Text("Show all ${rows.size} sessions", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = tk.primary)
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SessionRowContent(vm: Seimei, s: JSONObject, isOpen: Boolean, onToggle: () -> Unit) {
    val tk = LocalTokens.current
    val who = s.str("who")
    val state = s.str("state")
    val cTone = s.str("cache_tone").ifEmpty { "ok" }
    val cPct = s.str("cache_pct").ifEmpty { "100%" }
    val modelTxt = s.str("display_model").ifEmpty { fmtModel(s.str("model")) }
    val roleLabel = s.str("role_label")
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
                    if (modelTxt.isNotEmpty()) Text(modelTxt, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text2)
                    if (roleLabel.isNotEmpty()) {
                        val rColor = when (state) { "working" -> tk.primary; "asking" -> warnTextColor(); else -> tk.text3 }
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
                            "$cPct cache",
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = toneTextColor(cTone, tk.text3),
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
            Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                HorizontalDivider(color = tk.outline.copy(alpha = 0.22f))

                val cBg = when (cTone) { "bad" -> tk.errorContainer; "warn" -> tk.warnContainer; else -> tk.containerHigh }
                val cFg = when (cTone) { "bad" -> tk.onErrorContainer; "warn" -> tk.onWarnContainer; else -> tk.text }
                val cLblFg = if (cTone == "ok") tk.text2 else cFg
                Row(
                    Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(8.dp))
                        .background(cBg)
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text("Cache hit", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = cLblFg)
                    Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(cPct, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = cFg, style = TNUM)
                        if (cTone != "ok") {
                            Text("low caching", fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium, color = cFg.copy(alpha = 0.88f))
                        }
                    }
                }

                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    TokenCell("Input", fmtTok(tIn), Modifier.weight(1f))
                    TokenCell("Cache read", fmtTok(tCr), Modifier.weight(1f))
                    TokenCell("Cache write", if (tCw > 0L) fmtTok(tCw) else "0", Modifier.weight(1f))
                    TokenCell("Output", fmtTok(tOut), Modifier.weight(1f))
                }

                HorizontalDivider(color = tk.outline.copy(alpha = 0.22f))

                val cfg = listOfNotNull(
                    s.str("effort").takeIf { it.isNotEmpty() && it != "default" },
                    s.str("context").takeIf { it.isNotEmpty() }?.let { "$it ctx" },
                ).joinToString(", ")
                val shareText = s.str("share_text")
                val timeText = s.str("time_text")
                val reo = s.str("reopened_text").let {
                    if (it.isNotEmpty() && vm.brand != DEFAULT_BRAND) it.replace(" seimei", " ${vm.brand}") else it
                }
                val src = s.str("source")
                val cwd = s.str("cwd")

                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (cfg.isNotEmpty()) UsageFact("Config", cfg)
                    if (shareText.isNotEmpty()) UsageFact("Share", shareText)
                    if (timeText.isNotEmpty()) UsageFact("Time", timeText)
                    if (reo.isNotEmpty()) UsageFact("Reopened", reo)
                    if (src.isNotEmpty()) UsageFact("Source", src)
                    if (cwd.isNotEmpty()) UsageFact("Folder", home(cwd), mono = true)
                }

                val workerId = s.str("worker_id")
                val threadId = s.str("thread_id")
                val canJump = who == "seimei" || (who == "shikigami" && workerId.isNotEmpty()) || (who == "thread" && threadId.isNotEmpty())
                if (canJump) {
                    val btnLabel = when (who) { "seimei" -> "Open chat"; "thread" -> "Open thread"; else -> "Open agent" }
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
                Text("API-equivalent", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = tk.text2)
            }
            EmptySeg("Calculating usage…")
        }
        return
    }
    if (hCost == null || (hCost.optJSONObject("all")?.optLong("messages") ?: 0L) == 0L) return

    val wk = hCost.optJSONObject("week") ?: JSONObject()
    val day = hCost.optJSONObject("day") ?: JSONObject()
    val all = hCost.optJSONObject("all") ?: JSONObject()
    val wkModels = remember(wk) { wk.optJSONArray("model_list").objects() }
    val dayModels = remember(day) { day.optJSONArray("model_list").objects() }
    val allModels = remember(all) { all.optJSONArray("model_list").objects() }

    val hasWk = hCost.optBoolean("has_weekly_quota", false)
    val wkStart = hCost.optDouble("week_start", 0.0)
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
            SegmentedItem(0, 3, expandedIndex) {
                val isOpen = expandedIndex == 0
                val expandable = wkModels.size > 1
                val y = hCost.optJSONObject("yield")
                val wkUtil = if (y != null && !y.isNull("weekly_utilization")) y.optDouble("weekly_utilization") else null
                val canProj = wkUtil != null && wkUtil >= 0.05 && y != null && !y.isNull("at_100_pct")
                val footLeft = when {
                    wkUtil == null -> "${fmtTok(wk.optLong("output_tokens"))} out, ${fmtTok(wk.optLong("input_tokens"))} in"
                    canProj -> "~${usd(y.optDouble("per_pct"))} per 1%"
                    else -> "${pct(wkUtil)} of weekly"
                }
                val modelSplit = if (expandable && !isOpen) wk.str("model_split") else ""

                Column {
                    Column(
                        Modifier
                            .fillMaxWidth()
                            .then(if (expandable) Modifier.clickable { onTogglePeriod("week") } else Modifier)
                            .padding(start = 20.dp, end = 16.dp, top = 18.dp, bottom = 16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(weekLabel, style = MaterialTheme.typography.labelMedium, color = tk.text3)
                                Text(usd(wk.optDouble("usd", 0.0)), style = MaterialTheme.typography.displaySmall.copy(fontFeatureSettings = "tnum"),
                                    fontWeight = FontWeight.SemiBold, color = tk.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    when {
                                        wkUtil == null -> {
                                            Text("Volume", style = MaterialTheme.typography.labelMedium, color = tk.text3)
                                            Text("${fmtTok(wk.optLong("total_tokens"))} tok", style = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = "tnum"),
                                                fontWeight = FontWeight.Medium, color = tk.text3)
                                        }
                                        canProj -> {
                                            Text("At 100%", style = MaterialTheme.typography.labelMedium, color = tk.text3)
                                            Text("~${usd(y.optDouble("at_100_pct"))}", style = MaterialTheme.typography.titleLarge.copy(fontFeatureSettings = "tnum"),
                                                fontWeight = FontWeight.SemiBold, color = tk.primary)
                                        }
                                        else -> {
                                            Text("Full-week estimate", style = MaterialTheme.typography.labelMedium, color = tk.text3)
                                            Text("After 5% used", style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = tk.text3)
                                        }
                                    }
                                }
                                if (expandable) ExpandChevron(isOpen)
                            }
                        }
                        HorizontalDivider(color = tk.outline.copy(alpha = 0.22f))
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                            Text(footLeft, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = "tnum"),
                                color = tk.text2, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            if (modelSplit.isNotEmpty()) {
                                Spacer(Modifier.width(12.dp))
                                Text(modelSplit, style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"), color = tk.text3,
                                    textAlign = TextAlign.End, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                    }
                    if (isOpen) ModelBreakdownList(wkModels, wk.optJSONArray("unpriced"))
                }
            }

            SegmentedItem(1, 3, expandedIndex) {
                PeriodRowContent("Today", sinceDayLabel(hCost.optDouble("day_start", 0.0)), day, dayModels, expandedIndex == 1) { onTogglePeriod("day") }
            }
            SegmentedItem(2, 3, expandedIndex) {
                PeriodRowContent("All time", sinceDateLabel(hCost.optDouble("first_ts", 0.0)), all, allModels, expandedIndex == 2) { onTogglePeriod("all") }
            }
        }

        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            val left = if (hCost.optBoolean("estimated")) "Estimated at published API rates"
            else "Prices as of ${hCost.str("prices_checked").ifEmpty { cost.str("prices_checked") }}"
            Text(left, Modifier.weight(1f), style = MaterialTheme.typography.labelMedium, color = tk.text3, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text("This server only", style = MaterialTheme.typography.labelMedium, color = tk.text3)
        }
    }
}

@Composable
private fun PeriodRowContent(
    label: String,
    since: String,
    p: JSONObject,
    models: List<JSONObject>,
    isOpen: Boolean,
    onToggle: () -> Unit,
) {
    val tk = LocalTokens.current
    val expandable = models.size > 1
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
                Text(usd(p.optDouble("usd", 0.0)), fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold, color = tk.text, style = TNUM)
                Text("${fmtTok(p.optLong("total_tokens"))} tok", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
            }
            if (expandable) ExpandChevron(isOpen)
        }
        if (isOpen) ModelBreakdownList(models, p.optJSONArray("unpriced"))
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ModelBreakdownList(models: List<JSONObject>, unpriced: JSONArray?) {
    val tk = LocalTokens.current
    Column(Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, bottom = 14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        HorizontalDivider(color = tk.outline.copy(alpha = 0.22f))
        models.forEachIndexed { idx, m ->
            if (idx > 0) HorizontalDivider(color = tk.outline.copy(alpha = 0.14f))
            val cr = m.optLong("cache_read")
            val cw = m.optLong("cache_write")
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(m.str("display_model"), fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = tk.text)
                        Text("${m.optInt("share_pct")}%", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
                    }
                    Text(usd(m.optDouble("usd", 0.0)), fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = tk.text, style = TNUM)
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text("${fmtTok(m.optLong("total_tokens"))} tok", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
                    Text("${fmtTok(m.optLong("output"))} out", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
                    Text("${fmtTok(m.optLong("input"))} in", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
                    if (cr > 0L) Text("${fmtTok(cr)} read", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
                    if (cw > 0L) Text("${fmtTok(cw)} write", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM)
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

    val heroTone = c.str("cache_tone").ifEmpty { "ok" }
    val invTone = c.str("invalidation_tone").ifEmpty { "ok" }
    val invSum = c.optJSONObject("invalidation_summary")
    val invSumText = invSum?.str("text").orEmpty().ifEmpty { "0 rebuilds" }
    val hotMid = invSum?.optBoolean("hot") == true
    val causeItems = c.optJSONArray("cause_list").objects()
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
            SegmentedItem(0, count, expandedIndex) {
                val ttl = c.optJSONObject("ttl_display")
                Column(Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.SpaceBetween) {
                        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text("Hit rate", fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                            Text(
                                c.str("hit_pct").ifEmpty { "0%" },
                                fontSize = 36.sp,
                                lineHeight = 44.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = toneTextColor(heroTone, tk.text),
                                style = TNUM,
                            )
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
                            Text(ttl?.str("label").orEmpty().ifEmpty { "TTL" }, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                            Text(ttl?.str("val").orEmpty().ifEmpty { "None" }, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = tk.text, style = TNUM)
                        }
                        Text(ttl?.str("note").orEmpty(), fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3, style = TNUM, textAlign = TextAlign.End)
                    }
                }
            }

            SegmentedItem(1, count, expandedIndex) {
                val isOpen = expandedIndex == 1
                val invSubColor = toneTextColor(invTone, tk.text3)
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
                                "${c.str("invalidation_pct").ifEmpty { "0%" }} of turns",
                                fontSize = 12.sp,
                                lineHeight = 16.sp,
                                fontWeight = if (invTone != "ok") FontWeight.Medium else FontWeight.Normal,
                                color = invSubColor,
                                style = TNUM,
                            )
                        }
                        if (!isOpen) {
                            Text(
                                invSumText,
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
                                for (item in causeItems) {
                                    val cColor = toneTextColor(item.str("tone"), tk.text)
                                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                        Text("${item.optLong("count")}", fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold, color = cColor, style = TNUM)
                                        Text(item.str("label"), fontSize = 11.sp, lineHeight = 16.sp, color = tk.text3, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if (flagged.isNotEmpty()) {
                SegmentedItem(2, count, expandedIndex) {
                    val isOpen = expandedIndex == 2
                    val worstColor = toneTextColor(flagged[0].str("cache_tone"), warnTextColor())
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
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                                color = worstColor,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            if (!isOpen) {
                                Text(
                                    "${flagged[0].str("name")} ${flagged[0].str("cache_pct")}",
                                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                                    color = tk.text3,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f, fill = false),
                                )
                            }
                            ExpandChevron(isOpen)
                        }
                        if (isOpen) {
                            Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                for (f in flagged) {
                                    val fColor = toneTextColor(f.str("cache_tone"), warnTextColor())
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
                                            val fm = f.str("display_model").ifEmpty { fmtModel(f.str("model")) }
                                            if (fm.isNotEmpty()) Text(fm, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
                                        }
                                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                            Text(f.str("cache_pct"), fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = fColor, style = TNUM)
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
        if (follow > 0) "${if (follow == 1) "Once" else "$follow times"} (${from.joinToString(", ")})" else if (asks == 0) "Never" else null,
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

/** The Usage tab's icon: the primary window as a ring, tinted warn at >=80% and error at >=90%. */
@Composable
fun UsageRing(vm: Seimei, on: Boolean = false) {
    val w = primaryUsageWindow(vm.usage)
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
