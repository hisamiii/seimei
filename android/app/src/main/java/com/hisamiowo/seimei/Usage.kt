package com.hisamiowo.seimei

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale
import kotlin.math.max
import kotlin.math.roundToInt
import org.json.JSONArray
import org.json.JSONObject

private const val STALE_SEC = 15.0 * 60.0
private const val SESSION_LIMIT = 5

@Composable
private fun warnTextColor(): Color =
    LocalTokens.current.let { mix(it.warn, it.onWarnContainer, 0.40f) }

@Composable
private fun errorTextColor(): Color =
    LocalTokens.current.let { mix(it.error, it.onErrorContainer, 0.55f) }

@Composable
private fun toneTextColor(tone: String, normal: Color): Color =
    when (tone) {
        "bad" -> errorTextColor()
        "warn" -> warnTextColor()
        else -> normal
    }

private fun toneBg(tk: Tokens, tone: String): Color =
    when (tone) {
        "bad" -> tk.errorContainer
        "warn" -> tk.warnContainer
        else -> tk.container
    }

private fun segShape(i: Int, n: Int, open: Int): Shape {
    if (open < 0) return segment(i, n)
    val top = if (i == 0 || i == open || i == open + 1) 16.dp else 4.dp
    val bottom = if (i == n - 1 || i == open || i == open - 1) 16.dp else 4.dp
    return RoundedCornerShape(top, top, bottom, bottom)
}

@Composable
private fun SegBlock(
    shape: Shape,
    bg: Color = MaterialTheme.colorScheme.surfaceContainer,
    content: @Composable () -> Unit,
) = Box(Modifier.fillMaxWidth().clip(shape).background(bg)) { content() }

@Composable
private fun EmptySeg(text: String) {
    ListRow(
        segment(0, 1),
        bg = MaterialTheme.colorScheme.surfaceContainer,
        minHeight = 0.dp,
        padding = PaddingValues(horizontal = 20.dp, vertical = 18.dp),
    ) {
        Text(text, style = MaterialTheme.typography.bodyMedium, color = LocalTokens.current.text3)
    }
}

@Composable
private fun ExpandChevron(open: Boolean, tint: Color = LocalExtra.current.text3) {
    val deg by
        animateFloatAsState(
            if (open) 180f else 0f,
            if (reducedMotion()) snap() else ExpressiveMotion.fastSpatial(),
            label = "chev",
        )
    Icon(Icons.expand, null, Modifier.size(20.dp).rotate(deg), tint = tint)
}

@Composable
private fun ScopeToggle(scope: String, weekLabel: String, onScope: (String) -> Unit) =
    ConnectedButtonGroup(
        listOf("day" to "Today", "week" to weekLabel),
        scope,
        onScope,
        fillWidth = false,
        compact = true,
    )

@Composable
private fun SectionHead(title: String, trailing: @Composable (() -> Unit)? = null) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        GroupTitle(title, LocalTokens.current.text2)
        Spacer(Modifier.weight(1f))
        Box(Modifier.padding(end = 4.dp)) { trailing?.invoke() }
    }
}

private fun usageHarnesses(
    u: JSONObject?,
    today: JSONObject?,
    cost: JSONObject?,
    registry: Map<String, HarnessCaps>,
): List<Pair<String, String>> {
    val sources =
        listOfNotNull(
            u?.optJSONObject("by_harness"),
            today?.optJSONObject("by_harness"),
            cost?.optJSONObject("by_harness"),
            today?.optJSONObject("harnesses"),
        )
    fun titleFor(k: String): String {
        val clean = k.removePrefix("acp:")
        registry[clean]
            ?.label
            ?.takeIf { it.isNotEmpty() }
            ?.let {
                return it
            }
        for (src in sources) {
            src.optJSONObject(k)
                ?.str("title")
                ?.takeIf { it.isNotEmpty() }
                ?.let {
                    return it.removePrefix("acp:")
                }
        }
        return clean.cap()
    }
    fun present(k: String) = sources.any { it.has(k) }
    val out = linkedMapOf<String, String>()
    for (ord in
        listOf(
            u?.optJSONArray("order"),
            today?.optJSONArray("order"),
            cost?.optJSONArray("order"),
        )) {
        if (ord == null) continue
        for (i in 0 until ord.length()) {
            val k = ord.optString(i)
            if (k.isNotEmpty() && present(k) && k !in out) out[k] = titleFor(k)
        }
    }
    for (src in sources) {
        for (k in src.keys()) if (k !in out) out[k] = titleFor(k)
    }
    val c = cost?.str("harness").orEmpty()
    if (
        c.isNotEmpty() && c !in out && (cost?.optJSONObject("all")?.optLong("messages") ?: 0L) > 0
    ) {
        out[c] = titleFor(c)
    }
    return out.toList()
}

@Composable
fun UsageTab(vm: Seimei) {
    val u = vm.usage
    val today = vm.usageToday
    val cost = vm.cost
    val scroll = rememberScrollState()
    LaunchedEffect(scroll) {
        snapshotFlow { scroll.value > 0 }.collect { vm.lifted = it }
    }
    val harnesses = usageHarnesses(u, today, cost, vm.harnesses)
    val defaultKey =
        u?.str("harness")?.takeIf { k -> harnesses.any { it.first == k } }
            ?: harnesses.firstOrNull()?.first.orEmpty()
    val active =
        vm.usageHarness.takeIf { p -> p != "all" && harnesses.any { it.first == p } } ?: defaultKey
    var scope by remember(active) { mutableStateOf("day") }
    var cacheScope by remember(active) { mutableStateOf("day") }
    var openSessionId by remember(active) { mutableStateOf<String?>(null) }
    var showAllSessions by remember(active) { mutableStateOf(false) }
    var openPeriod by remember(active) { mutableStateOf<String?>(null) }
    var openPoolIdx by remember(active) { mutableStateOf(-1) }
    var openCacheRow by remember(active) { mutableStateOf(-1) }
    val byUsage =
        u?.optJSONObject("by_harness")
            ?: if (u?.optJSONObject("windows") != null) JSONObject().put(u.str("harness"), u)
            else JSONObject()
    val hUsage = byUsage.optJSONObject(active)
    val hToday = today?.optJSONObject("by_harness")?.optJSONObject(active)
    val hCost =
        cost?.optJSONObject("by_harness")?.optJSONObject(active)
            ?: cost?.takeIf { it.str("harness") == active }
    val weekLabel =
        hToday?.str("week_label")?.ifEmpty { null }
            ?: hCost?.str("week_label")?.ifEmpty { null }
            ?: hUsage?.str("week_label")?.ifEmpty { null }
            ?: "7 days"
    Column(
        Modifier.fillMaxSize()
            .verticalScroll(scroll)
            .padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 48.dp),
        verticalArrangement = Arrangement.spacedBy(24.dp),
    ) {
        if (harnesses.size > 1) ConnectedButtonGroup(harnesses, active, vm::pickHarness)
        QuotaSection(
            hUsage,
            u != null,
            vm.costRefreshing,
            openPoolIdx,
            onTogglePool = { idx -> openPoolIdx = if (openPoolIdx == idx) -1 else idx },
            onRefresh = { vm.refreshCost(force = true) },
        )
        SessionsSection(
            vm,
            today,
            hToday,
            active,
            scope,
            weekLabel,
            openSessionId,
            showAllSessions,
            onScope = {
                scope = it
                openSessionId = null
                showAllSessions = false
            },
            onToggleSession = { id -> openSessionId = if (openSessionId == id) null else id },
            onShowAll = { showAllSessions = true },
        )
        EstimatedCostSection(cost, hCost, weekLabel, openPeriod) { k ->
            openPeriod = if (openPeriod == k) null else k
        }
        CacheSection(
            hCost,
            cacheScope,
            weekLabel,
            openCacheRow,
            onScope = { cacheScope = it },
            onToggleRow = { idx -> openCacheRow = if (openCacheRow == idx) -1 else idx },
            onFocusSession = { sid ->
                val inSame =
                    hToday?.optJSONArray(if (cacheScope == "day") "day" else "week").objects().any {
                        it.str("id") == sid
                    }
                scope = if (inSame) cacheScope else if (cacheScope == "day") "week" else "day"
                showAllSessions = true
                openSessionId = sid
            },
        )
    }
}

private data class QuotaRow(val bg: Color, val content: @Composable () -> Unit)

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
    val grouped =
        pools.filter { it !== primaryPool }.map { it to "" } +
            accounts.map { it to it.str("detail") }
    val errOffset = if (errMsg.isNotEmpty()) 1 else 0
    val totalItems = errOffset + primary.size + grouped.size
    val expandedIndex = if (openPoolIdx >= 0) errOffset + primary.size + openPoolIdx else -1
    val surface = MaterialTheme.colorScheme.surfaceContainer
    val rows = buildList {
        if (errMsg.isNotEmpty())
            add(
                QuotaRow(tk.errorContainer) {
                    Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 14.dp)) {
                        Text(
                            "Couldn't refresh usage",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                            color = tk.onErrorContainer,
                        )
                        Text(
                            errMsg,
                            style = MaterialTheme.typography.bodySmall,
                            color = tk.onErrorContainer,
                        )
                    }
                }
            )
        primary.forEachIndexed { idx, w ->
            add(
                QuotaRow(toneBg(tk, w.str("tone"))) {
                    QuotaCardBody(w, compact = idx > 0)
                }
            )
        }
        grouped.forEachIndexed { gIdx, (entry, detail) ->
            add(
                QuotaRow(surface) {
                    ExpandableQuotaGroup(
                        entry.str("name").ifEmpty { "Account" },
                        detail,
                        entry.optJSONArray("windows").objects(),
                        openPoolIdx == gIdx,
                    ) {
                        onTogglePool(gIdx)
                    }
                }
            )
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (primaryLabel.isNotEmpty())
            Text(
                primaryLabel,
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.Medium,
                color = tk.text3,
                modifier = Modifier.padding(horizontal = 16.dp),
            )
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            if (rows.isEmpty())
                EmptySeg(if (loaded) "No quota readings for this harness yet" else "Loading quota…")
            else
                rows.forEachIndexed { i, r ->
                    SegBlock(segShape(i, rows.size, expandedIndex), r.bg) { r.content() }
                }
        }
        val updated = hUsage?.optDouble("updated", 0.0) ?: 0.0
        val stale =
            updated > 0.0 &&
                (System.currentTimeMillis() / 1000.0 - updated > STALE_SEC ||
                    primary.any { it.optBoolean("stale") })
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                if (updated > 0.0)
                    Text(
                        if (stale) "Updated ${clock(updated)} (stale)"
                        else "Updated ${clock(updated)}",
                        style =
                            MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                        fontWeight = if (stale) FontWeight.Medium else FontWeight.Normal,
                        color = if (stale) warnTextColor() else tk.text3,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                if (updated > 0.0 && hUsage?.isNull("source") == true)
                    Text(
                        "From session turns",
                        style = MaterialTheme.typography.labelSmall,
                        color = tk.text3,
                    )
            }
            TextButton(
                onClick = onRefresh,
                enabled = !refreshing,
                modifier = Modifier.heightIn(min = 48.dp),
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

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ExpandableQuotaGroup(
    name: String,
    detail: String,
    windows: List<JSONObject>,
    isOpen: Boolean,
    onToggle: () -> Unit,
) {
    val tk = LocalTokens.current
    Column {
        Row(
            Modifier.fillMaxWidth()
                .heightIn(min = 56.dp)
                .clickable(enabled = windows.isNotEmpty(), onClick = onToggle)
                .padding(start = 20.dp, end = 16.dp, top = 12.dp, bottom = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    name,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = tk.text2,
                )
                if (!isOpen)
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        for (wv in windows) {
                            val lbl =
                                wv.str("label").ifEmpty { wv.str("name") }.lowercase(Locale.US)
                            Text(
                                "${pct(wv.optDouble("utilization", 0.0))} $lbl",
                                style =
                                    MaterialTheme.typography.labelMedium.copy(
                                        fontFeatureSettings = "tnum"
                                    ),
                                color = toneTextColor(wv.str("tone"), tk.text3),
                            )
                        }
                        if (detail.isNotEmpty())
                            Text(
                                detail,
                                style = MaterialTheme.typography.labelMedium,
                                color = tk.text3,
                            )
                    }
            }
            if (windows.isNotEmpty()) ExpandChevron(isOpen)
        }
        if (isOpen)
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                windows.forEach { wv ->
                    val subBg =
                        when (wv.str("tone")) {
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

@Composable
private fun QuotaCardBody(w: JSONObject, compact: Boolean) {
    val tk = LocalTokens.current
    val used = w.optDouble("utilization", 0.0)
    val tone = w.str("tone")
    val tinted = tone == "bad" || tone == "warn"
    val fg =
        when (tone) {
            "bad" -> tk.onErrorContainer
            "warn" -> tk.onWarnContainer
            else -> tk.text
        }
    val subFg = if (tinted) fg.copy(alpha = 0.88f) else tk.text3
    val barFill =
        when (tone) {
            "bad" -> tk.error
            "warn" -> tk.warn
            else -> tk.primary
        }
    val barTrack = if (tinted) fg.copy(alpha = 0.20f) else mix(tk.outline, tk.surface, 0.45f)
    val proj = w.optJSONObject("projection")
    val projText = proj?.str("text").orEmpty()
    val projTone = proj?.str("tone").orEmpty().ifEmpty { "ok" }
    val resets = w.optDouble("resets_at", 0.0)
    val remSec = resets - System.currentTimeMillis() / 1000.0
    val detail = w.str("detail")
    val leftFoot =
        when {
            resets > 0.0 && remSec > 0.0 -> "Resets in ${fmtDur(remSec)}"
            resets > 0.0 || w.optBoolean("stale") -> "Window reset, awaiting update"
            detail.isNotEmpty() -> detail
            else -> "No active window"
        }
    val rightFoot =
        when {
            resets > 0.0 && remSec > 0.0 -> detail.ifEmpty { resetClock(resets) }
            (resets > 0.0 || w.optBoolean("stale")) && detail.isNotEmpty() -> detail
            else -> ""
        }
    Column(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(
            Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                w.str("label"),
                Modifier.weight(1f),
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
                color = fg,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (projText.isNotEmpty())
                Text(
                    projText,
                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                    fontWeight = if (projTone != "ok") FontWeight.SemiBold else FontWeight.Medium,
                    color = if (tinted) fg else toneTextColor(projTone, tk.text3),
                    textAlign = TextAlign.End,
                    maxLines = 1,
                )
        }
        Row(
            verticalAlignment = Alignment.Bottom,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                pct(used),
                fontSize = if (compact) 28.sp else 36.sp,
                lineHeight = if (compact) 36.sp else 44.sp,
                fontWeight = FontWeight.SemiBold,
                color = fg,
                style = TNUM,
            )
            Text(
                "used",
                style = MaterialTheme.typography.bodyMedium,
                color = subFg,
                modifier = Modifier.padding(bottom = 4.dp),
            )
        }
        LinearProgressIndicator(
            progress = { used.toFloat().coerceIn(0f, 1f) },
            color = barFill,
            trackColor = barTrack,
            strokeCap = StrokeCap.Round,
            gapSize = 4.dp,
            modifier = Modifier.fillMaxWidth().height(10.dp),
        )
        Text(
            listOf(leftFoot, rightFoot).filter { it.isNotEmpty() }.joinToString("  "),
            style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
            color = subFg,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (resets > 0.0 && remSec > 0.0 && detail.isNotEmpty())
            Text(
                resetClock(resets),
                style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"),
                color = subFg,
            )
    }
}

@Composable
private fun SessionTile(s: JSONObject) {
    val tk = LocalTokens.current
    when (s.str("who")) {
        "yours" ->
            Box(
                Modifier.size(40.dp).clip(RoundedCornerShape(12.dp)).background(tk.tonal),
                Alignment.Center,
            ) {
                Icon(Icons.bash, null, Modifier.size(19.dp), tint = tk.onTonal)
            }
        "seimei" ->
            Box(
                Modifier.size(40.dp).clip(CircleShape).background(tk.containerHighest),
                Alignment.Center,
            ) {
                Glyph(20.dp)
            }
        "thread" ->
            Box(
                Modifier.size(40.dp).clip(CircleShape).background(tk.containerHigh),
                Alignment.Center,
            ) {
                Icon(Icons.thread, null, Modifier.size(19.dp), tint = tk.text2)
            }
        else -> {
            val state = s.str("state")
            val bg =
                when (state) {
                    "working" -> tk.primaryContainer
                    "asking" -> tk.warn
                    else -> tk.containerHigh
                }
            val fg =
                when (state) {
                    "working" -> tk.onPrimaryContainer
                    "asking" -> tk.onWarn
                    else -> tk.text2
                }
            val shapeName =
                remember(s.str("name"), s.str("id")) {
                    shapeOf(s.str("name").ifEmpty { s.str("id") })
                }
            Box(
                Modifier.size(40.dp).clip(shape(shapeName)).background(bg),
                Alignment.Center,
            ) {
                Icon(Icons.pulse, null, Modifier.size(19.dp), tint = fg)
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
    val rows =
        remember(today, hToday, activeHarness, scope) {
            when {
                hToday != null ->
                    hToday.optJSONArray(if (scope == "week") "week" else "day").objects()
                scope == "day" && today != null ->
                    today.optJSONArray("sessions").objects().filter {
                        it.str("harness") == activeHarness
                    }
                else -> emptyList()
            }
        }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        SectionHead(
            if (rows.isEmpty()) "Agents & sessions" else "Agents & sessions  ${rows.size}",
            trailing = { ScopeToggle(scope, weekLabel, onScope) },
        )
        if (today == null) return EmptySeg("Calculating usage…")
        if (rows.isEmpty()) {
            return EmptySeg(
                if (scope == "day") "No sessions today"
                else "No sessions in ${weekLabel.lowercase(Locale.US)}"
            )
        }
        val split = hToday?.optJSONObject(if (scope == "week") "week_split" else "day_split")
        val yoursUsd =
            split?.optDouble("yours_usd", 0.0)
                ?: rows.filter { it.str("who") == "yours" }.sumOf { it.optDouble("usd", 0.0) }
        val agentsUsd =
            split?.optDouble("agents_usd", 0.0)
                ?: max(0.0, rows.sumOf { it.optDouble("usd", 0.0) } - yoursUsd)
        Text(
            "${usd(yoursUsd)} yours  ${usd(agentsUsd)} agents",
            Modifier.padding(horizontal = 16.dp),
            style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
            fontWeight = FontWeight.Medium,
            color = tk.text2,
        )
        val shouldCollapse = !showAll && rows.size > SESSION_LIMIT + 1
        val visible = if (shouldCollapse) rows.take(SESSION_LIMIT) else rows
        val count = visible.size + if (shouldCollapse) 1 else 0
        val expandedIndex = visible.indexOfFirst { it.str("id") == openSessionId }
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            visible.forEachIndexed { idx, s ->
                val sid = s.str("id")
                SegBlock(segShape(idx, count, expandedIndex)) {
                    SessionRowContent(vm, s, isOpen = idx == expandedIndex) {
                        onToggleSession(sid)
                    }
                }
            }
            if (shouldCollapse)
                ListRow(
                    segShape(visible.size, count, expandedIndex),
                    bg = MaterialTheme.colorScheme.surfaceContainer,
                    onClick = onShowAll,
                    minHeight = 48.dp,
                    padding = PaddingValues(0.dp),
                ) {
                    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                        Text(
                            "Show all ${rows.size} sessions",
                            style = MaterialTheme.typography.labelLarge,
                            fontWeight = FontWeight.Medium,
                            color = tk.primary,
                        )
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
    isOpen: Boolean,
    onToggle: () -> Unit,
) {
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
        ListRow(
            RoundedCornerShape(0.dp),
            bg = Color.Transparent,
            onClick = onToggle,
            minHeight = 68.dp,
            padding = PaddingValues(horizontal = 14.dp, vertical = 12.dp),
            leading = { SessionTile(s) },
            trailing = {
                Spacer(Modifier.width(12.dp))
                Text(
                    (if (s.isNull("usd")) "${s.optLong("calls")} calls"
                    else usd(s.optDouble("usd"))) + "\n${fmtTok(totalTok)} tokens",
                    style = MaterialTheme.typography.bodyLarge.copy(fontFeatureSettings = "tnum"),
                    fontWeight = FontWeight.SemiBold,
                    color = tk.text,
                    textAlign = TextAlign.End,
                )
                ExpandChevron(isOpen)
            },
        ) {
            Text(
                s.str("name").let {
                    if (who == "seimei" && (it.isEmpty() || it == "seimei")) vm.brand
                    else it.ifEmpty { s.str("id") }
                },
                style = MaterialTheme.typography.bodyLarge,
                fontWeight = FontWeight.Medium,
                color = tk.text,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (modelTxt.isNotEmpty())
                    Text(
                        modelTxt,
                        style = MaterialTheme.typography.labelMedium,
                        color = tk.text2,
                    )
                if (roleLabel.isNotEmpty())
                    Text(
                        roleLabel,
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight =
                            if (state == "working" || state == "asking") FontWeight.Medium
                            else FontWeight.Normal,
                        color =
                            when (state) {
                                "working" -> tk.primary
                                "asking" -> warnTextColor()
                                else -> tk.text3
                            },
                    )
                if (!isOpen && cTone != "ok")
                    Text(
                        "$cPct cache",
                        style =
                            MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                        fontWeight = FontWeight.SemiBold,
                        color = toneTextColor(cTone, tk.text3),
                    )
            }
        }
        if (isOpen)
            Column(
                Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 14.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Fact("Cache hit", "$cPct${if (cTone != "ok") "  low caching" else ""}")
                Fact(
                    "Tokens",
                    "in ${fmtTok(tIn)}  cache read ${fmtTok(tCr)}  " +
                        "cache write ${if (tCw > 0L) fmtTok(tCw) else "0"}  out ${fmtTok(tOut)}",
                )
                val cfg =
                    listOfNotNull(
                            s.str("effort").takeIf { it.isNotEmpty() && it != "default" },
                            s.str("context").takeIf { it.isNotEmpty() }?.let { "$it context" },
                        )
                        .joinToString(", ")
                val reo =
                    s.str("reopened_text").let {
                        if (it.isNotEmpty() && vm.brand != DEFAULT_BRAND) {
                            it.replace(" seimei", " ${vm.brand}")
                        } else {
                            it
                        }
                    }
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    listOf(
                            "Config" to cfg,
                            "Share" to s.str("share_text"),
                            "Time" to s.str("time_text"),
                            "Reopened" to reo,
                            "Source" to s.str("source"),
                        )
                        .forEach { (k, v) -> if (v.isNotEmpty()) Fact(k, v) }
                    s.str("cwd")
                        .takeIf { it.isNotEmpty() }
                        ?.let { Fact("Folder", home(it), mono = true) }
                }
                val workerId = s.str("worker_id")
                val threadId = s.str("thread_id")
                val canJump =
                    who == "seimei" ||
                        (who == "shikigami" && workerId.isNotEmpty()) ||
                        (who == "thread" && threadId.isNotEmpty())
                if (canJump)
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                        PressButton(
                            onClick = {
                                when (who) {
                                    "seimei" -> vm.show("chat")
                                    "thread" -> vm.openThread(threadId)
                                    else -> vm.openWorker(workerId)
                                }
                            },
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) {
                            Text(
                                when (who) {
                                    "seimei" -> "Open chat"
                                    "thread" -> "Open thread"
                                    else -> "Open agent"
                                },
                                style = MaterialTheme.typography.labelLarge,
                            )
                            Spacer(Modifier.width(6.dp))
                            Icon(Icons.open, null, Modifier.size(16.dp))
                        }
                    }
            }
    }
}

@Composable
private fun EstimatedCostSection(
    cost: JSONObject?,
    hCost: JSONObject?,
    weekLabel: String,
    openPeriod: String?,
    onTogglePeriod: (String) -> Unit,
) {
    val tk = LocalTokens.current
    if (cost == null) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            SectionHead("Estimated cost")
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
    val wkStart = hCost.optDouble("week_start", 0.0)
    val expandedIndex =
        when (openPeriod) {
            "week" -> if (wkModels.size > 1) 0 else -1
            "day" -> if (dayModels.size > 1) 1 else -1
            "all" -> if (allModels.size > 1) 2 else -1
            else -> -1
        }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        val meta =
            if (hCost.optBoolean("has_weekly_quota", false)) sinceDayLabel(wkStart)
            else sinceDateLabel(wkStart)
        SectionHead(
            "Estimated cost",
            trailing = {
                if (meta.isNotEmpty())
                    Text(
                        meta,
                        style =
                            MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                        color = tk.text3,
                    )
            },
        )
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            SegBlock(segShape(0, 3, expandedIndex)) {
                WeekCard(wk, wkModels, weekLabel, expandedIndex == 0, wkModels.size > 1) {
                    onTogglePeriod("week")
                }
            }
            SegBlock(segShape(1, 3, expandedIndex)) {
                PeriodRowContent(
                    "Today",
                    sinceDayLabel(hCost.optDouble("day_start", 0.0)),
                    day,
                    dayModels,
                    expandedIndex == 1,
                ) {
                    onTogglePeriod("day")
                }
            }
            SegBlock(segShape(2, 3, expandedIndex)) {
                PeriodRowContent(
                    "All time",
                    sinceDateLabel(hCost.optDouble("first_ts", 0.0)),
                    all,
                    allModels,
                    expandedIndex == 2,
                ) {
                    onTogglePeriod("all")
                }
            }
        }
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            val left =
                if (hCost.optBoolean("estimated")) "Estimated at published API rates"
                else
                    "Prices as of ${hCost.str("prices_checked").ifEmpty { cost.str("prices_checked") }}"
            Text(
                left,
                Modifier.weight(1f),
                style = MaterialTheme.typography.labelMedium,
                color = tk.text3,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                "This server only",
                style = MaterialTheme.typography.labelMedium,
                color = tk.text3,
            )
        }
    }
}

@Composable
private fun WeekCard(
    wk: JSONObject,
    wkModels: List<JSONObject>,
    weekLabel: String,
    isOpen: Boolean,
    expandable: Boolean,
    onToggle: () -> Unit,
) {
    val tk = LocalTokens.current
    val y = wk.optJSONObject("yield")
    val wkUtil =
        if (y != null && !y.isNull("weekly_utilization")) y.optDouble("weekly_utilization")
        else null
    val canProj = wkUtil != null && wkUtil >= 0.05 && y != null && !y.isNull("at_100_pct")
    val footLeft =
        when {
            wkUtil == null ->
                "${fmtTok(wk.optLong("output_tokens"))} out, " +
                    "${fmtTok(wk.optLong("input_tokens"))} in"
            canProj -> "~${usd(y.optDouble("per_pct"))} per 1%"
            else -> "${pct(wkUtil)} of weekly"
        }
    val rightLabel: String
    val rightValue: String
    val rightStyle: TextStyle
    val rightColor: Color
    when {
        wkUtil == null -> {
            rightLabel = "Volume"
            rightValue = "${fmtTok(wk.optLong("total_tokens"))} tokens"
            rightStyle = MaterialTheme.typography.bodyMedium
            rightColor = tk.text3
        }
        canProj -> {
            rightLabel = "At 100%"
            rightValue = "~${usd(y.optDouble("at_100_pct"))}"
            rightStyle = MaterialTheme.typography.titleLarge
            rightColor = tk.primary
        }
        else -> {
            rightLabel = "Full-week estimate"
            rightValue = "After 5% used"
            rightStyle = MaterialTheme.typography.bodyMedium
            rightColor = tk.text3
        }
    }
    Column {
        Column(
            Modifier.fillMaxWidth()
                .then(if (expandable) Modifier.clickable { onToggle() } else Modifier)
                .padding(start = 20.dp, end = 16.dp, top = 18.dp, bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Bottom,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        weekLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = tk.text3,
                    )
                    Text(
                        usd(wk.optDouble("usd", 0.0)),
                        style =
                            MaterialTheme.typography.displaySmall.copy(
                                fontFeatureSettings = "tnum"
                            ),
                        fontWeight = FontWeight.SemiBold,
                        color = tk.text,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        "$rightLabel  $rightValue",
                        style = rightStyle.copy(fontFeatureSettings = "tnum"),
                        fontWeight = if (canProj) FontWeight.SemiBold else null,
                        color = rightColor,
                    )
                    if (expandable) ExpandChevron(isOpen)
                }
            }
            val modelSplit = if (expandable && !isOpen) wk.str("model_split") else ""
            Text(
                listOf(footLeft, modelSplit).filter { it.isNotEmpty() }.joinToString("  "),
                style = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = "tnum"),
                color = tk.text2,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (isOpen) ModelBreakdownList(wkModels, wk.optJSONArray("unpriced"))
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
        ListRow(
            RoundedCornerShape(0.dp),
            bg = Color.Transparent,
            onClick = if (expandable) onToggle else null,
            minHeight = 64.dp,
            padding = PaddingValues(start = 20.dp, end = 14.dp, top = 12.dp, bottom = 12.dp),
            trailing = {
                Column(
                    horizontalAlignment = Alignment.End,
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        usd(p.optDouble("usd", 0.0)),
                        style =
                            MaterialTheme.typography.bodyLarge.copy(fontFeatureSettings = "tnum"),
                        fontWeight = FontWeight.SemiBold,
                        color = tk.text,
                    )
                    Text(
                        "${fmtTok(p.optLong("total_tokens"))} tokens",
                        style =
                            MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                        color = tk.text3,
                    )
                }
                if (expandable) ExpandChevron(isOpen)
            },
        ) {
            Text(
                label,
                style = MaterialTheme.typography.bodyLarge,
                fontWeight = FontWeight.Medium,
                color = tk.text,
            )
            if (since.isNotEmpty())
                Text(
                    since,
                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                    color = tk.text3,
                )
        }
        if (isOpen) ModelBreakdownList(models, p.optJSONArray("unpriced"))
    }
}

@Composable
private fun ModelBreakdownList(models: List<JSONObject>, unpriced: JSONArray?) {
    val tk = LocalTokens.current
    Column(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, bottom = 14.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        models.forEach { m ->
            val cr = m.optLong("cache_read")
            val cw = m.optLong("cache_write")
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    "${m.str("display_model")}  ${m.optInt("share_pct")}%  " +
                        usd(m.optDouble("usd", 0.0)),
                    style = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = "tnum"),
                    fontWeight = FontWeight.Medium,
                    color = tk.text,
                )
                Text(
                    listOfNotNull(
                            "${fmtTok(m.optLong("total_tokens"))} tokens",
                            "${fmtTok(m.optLong("output"))} out",
                            "${fmtTok(m.optLong("input"))} in",
                            cr.takeIf { it > 0L }?.let { "${fmtTok(it)} read" },
                            cw.takeIf { it > 0L }?.let { "${fmtTok(it)} write" },
                        )
                        .joinToString("  "),
                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                    color = tk.text3,
                )
            }
        }
        if (unpriced != null && unpriced.length() > 0) {
            val names = List(unpriced.length()) { unpriced.getString(it) }.joinToString(", ")
            Text(
                "Unpriced models counted as \$0: $names",
                style = MaterialTheme.typography.labelMedium,
                color = tk.text3,
            )
        }
    }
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
    val c = hCost?.optJSONObject("cache")?.optJSONObject(cacheScope) ?: return
    val invTone = c.str("invalidation_tone").ifEmpty { "ok" }
    val invSum = c.optJSONObject("invalidation_summary")
    val causeItems = c.optJSONArray("cause_list").objects()
    val flagged = c.optJSONArray("flagged_sessions").objects()
    val count = if (flagged.isNotEmpty()) 3 else 2
    val expandedIndex = if (openRow in 1 until count) openRow else -1
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        SectionHead("Cache", trailing = { ScopeToggle(cacheScope, weekLabel, onScope) })
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            SegBlock(segShape(0, count, expandedIndex)) {
                val ttl = c.optJSONObject("ttl_display")
                val ttlLabel =
                    ttl?.str("label").orEmpty().let {
                        if (it.isEmpty() || it == "TTL (LRU)") "Cache lifetime" else it
                    }
                Column(
                    Modifier.fillMaxWidth().padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Fact("Hit rate", c.str("hit_pct").ifEmpty { "0%" })
                    Fact(
                        "Saved",
                        "~${usd(c.optDouble("saved_usd", 0.0).roundToInt().toDouble())}",
                    )
                    Fact(
                        ttlLabel,
                        "${ttl?.str("val").orEmpty().ifEmpty { "None" }}  " +
                            ttl?.str("note").orEmpty(),
                    )
                }
            }
            SegBlock(segShape(1, count, expandedIndex)) {
                val isOpen = expandedIndex == 1
                Column {
                    Row(
                        Modifier.fillMaxWidth()
                            .clickable { onToggleRow(1) }
                            .padding(horizontal = 16.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f)) {
                            Text(
                                "Invalidations",
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                                color = tk.text2,
                            )
                            Text(
                                "${c.str("invalidation_pct").ifEmpty { "0%" }} of turns",
                                style =
                                    MaterialTheme.typography.labelMedium.copy(
                                        fontFeatureSettings = "tnum"
                                    ),
                                color = toneTextColor(invTone, tk.text3),
                            )
                        }
                        if (!isOpen)
                            Text(
                                invSum?.str("text").orEmpty().ifEmpty { "0 rebuilds" },
                                style =
                                    MaterialTheme.typography.labelMedium.copy(
                                        fontFeatureSettings = "tnum"
                                    ),
                                color = tk.text3,
                            )
                        ExpandChevron(isOpen)
                    }
                    if (isOpen)
                        Column(
                            Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            for (item in causeItems) Fact(
                                item.str("label"),
                                "${item.optLong("count")}",
                            )
                        }
                }
            }
            if (flagged.isNotEmpty())
                SegBlock(segShape(2, count, expandedIndex)) {
                    val isOpen = expandedIndex == 2
                    Column {
                        Row(
                            Modifier.fillMaxWidth()
                                .clickable { onToggleRow(2) }
                                .padding(horizontal = 16.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                "${flagged.size} low-cache " +
                                    "${if (flagged.size == 1) "session" else "sessions"}",
                                Modifier.weight(1f),
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                                color =
                                    toneTextColor(flagged[0].str("cache_tone"), warnTextColor()),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            if (!isOpen)
                                Text(
                                    "${flagged[0].str("name")} ${flagged[0].str("cache_pct")}",
                                    style =
                                        MaterialTheme.typography.labelMedium.copy(
                                            fontFeatureSettings = "tnum"
                                        ),
                                    color = tk.text3,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            ExpandChevron(isOpen)
                        }
                        if (isOpen)
                            Column(
                                Modifier.fillMaxWidth()
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                for (f in flagged) {
                                    val fm =
                                        f.str("display_model").ifEmpty {
                                            fmtModel(f.str("model"))
                                        }
                                    ListRow(
                                        RoundedCornerShape(12.dp),
                                        bg = tk.containerHigh,
                                        onClick = { onFocusSession(f.str("id")) },
                                        minHeight = 48.dp,
                                        padding =
                                            PaddingValues(horizontal = 14.dp, vertical = 10.dp),
                                    ) {
                                        Text(
                                            "${f.str("name")}  ${f.str("cache_pct")}",
                                            style =
                                                MaterialTheme.typography.bodyMedium.copy(
                                                    fontFeatureSettings = "tnum"
                                                ),
                                            fontWeight = FontWeight.Medium,
                                            color =
                                                toneTextColor(
                                                    f.str("cache_tone"),
                                                    warnTextColor(),
                                                ),
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        if (fm.isNotEmpty())
                                            Text(
                                                fm,
                                                style = MaterialTheme.typography.labelMedium,
                                                color = tk.text3,
                                            )
                                    }
                                }
                            }
                    }
                }
        }
    }
}

fun metricFacts(m: JSONObject, brand: String = DEFAULT_BRAND): List<Pair<String, String>> {
    val t = m.optJSONObject("tokens") ?: JSONObject()
    val by = m.optJSONObject("followups_by") ?: JSONObject()
    val asks = m.optInt("asks")
    val follow = m.optInt("followups")
    val from =
        listOfNotNull(
            by.optInt("seimei").takeIf { it > 0 }?.let { "$it from $brand" },
            by.optInt("user").takeIf { it > 0 }?.let { "$it from you" },
        )
    val rounds =
        listOfNotNull(
                if (follow > 0) {
                    "${if (follow == 1) "Once" else "$follow times"} (${from.joinToString(", ")})"
                } else if (asks == 0) {
                    "Never"
                } else {
                    null
                },
                asks.takeIf { it > 0 }?.let { "$it ${if (it == 1) "question" else "questions"}" },
            )
            .joinToString(", ")
    val tokParts =
        listOfNotNull(
                "${fmtTok(t.optLong("input"))} in",
                "${fmtTok(t.optLong("cache_read"))} cache read",
                t.optLong("cache_write").takeIf { it > 0L }?.let { "${fmtTok(it)} cache write" },
                "${fmtTok(t.optLong("output"))} out",
            )
            .joinToString(", ")
    return listOf(
        "Cost" to
            "${usd(m.optDouble("usd"))}" +
                "${if (m.optBoolean("adopted")) ", with its time as your session" else ""}",
        "Tokens" to tokParts,
        "Time" to "${fmtDur(m.optDouble("wall"))}, busy ${fmtDur(m.optDouble("busy"))}",
        "Reopened" to rounds,
    ) +
        m.optJSONArray("tunes").objects().let { tunes ->
            if (tunes.isEmpty()) {
                emptyList()
            } else {
                listOf(
                    "Changes" to
                        tunes.joinToString(", ") {
                            "${it.str("what")} at ${clock(it.optDouble("t"))}"
                        }
                )
            }
        }
}

@Composable
fun UsageRing(vm: Seimei, on: Boolean = false) {
    val w = primaryUsageWindow(vm.usage)
    val util = w?.optDouble("utilization", 0.0) ?: 0.0
    val cs = MaterialTheme.colorScheme
    val tone =
        when {
            w == null -> Color.Transparent
            vm.usage?.str("status") == "rejected" || util >= 0.9 -> cs.error
            util >= 0.8 -> LocalExtra.current.warn
            on -> cs.onPrimaryContainer
            else -> LocalExtra.current.text2
        }
    Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
        CircularProgressIndicator(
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
