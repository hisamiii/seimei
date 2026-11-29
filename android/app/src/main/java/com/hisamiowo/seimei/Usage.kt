package com.hisamiowo.seimei

import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.snapshotFlow
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONObject
import androidx.compose.ui.graphics.compositeOver
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import androidx.compose.foundation.layout.heightIn
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.spring
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.ui.semantics.Role

@Composable
/** Usage is neutral (primary is for working); the error tone only near the limit. */
fun toneColor(u: Double): Color = if (u >= 0.9) MaterialTheme.colorScheme.error else LocalExtra.current.text2

/** Every harness with a reading or tokens today, the dispatcher's first: (key, name). */
private fun usageHarnesses(u: JSONObject?, today: JSONObject?, cost: JSONObject?): List<Pair<String, String>> {
    val out = linkedMapOf<String, String>()
    for (src in listOf(u?.optJSONObject("by_harness"), today?.optJSONObject("harnesses"))) {
        if (src == null) continue
        for (k in src.keys()) if (k !in out) out[k] = src.optJSONObject(k)?.str("title")?.ifEmpty { null } ?: k
    }
    val c = cost?.str("harness").orEmpty()
    if (c.isNotEmpty() && c !in out && (cost?.optJSONObject("all")?.optLong("messages") ?: 0L) > 0) out[c] = c
    return out.toList()
}

@Composable
fun UsageTab(vm: Seimei) {
    val u = vm.usage
    val today = vm.usageToday
    val cs = MaterialTheme.colorScheme
    val scroll = rememberScrollState()
    LaunchedEffect(scroll) { snapshotFlow { scroll.value > 0 }.collect { vm.lifted = it } }
    val harnesses = usageHarnesses(u, today, vm.cost)
    val pick = vm.usageHarness.takeIf { p -> p == "all" || harnesses.any { it.first == p } } ?: "all"
    val shows = { k: String -> pick == "all" || pick == k }
    val titles = harnesses.toMap()
    // The page gap is 14, a section's own gap 8, every list one segmented group
    Column(Modifier.fillMaxSize().verticalScroll(scroll).padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 40.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)) {
        if (harnesses.size > 1) HarnessPicker(harnesses, pick) { vm.pickHarness(it) }
        // A server without by_harness has one set of windows.
        val by = u?.optJSONObject("by_harness")
            ?: if (u?.optJSONObject("windows") != null) JSONObject().put(u.str("harness"), u) else JSONObject()
        val shown = by.keys().asSequence().filter(shows).toList()
        var any = false
        for (k in shown) {
            val h = by.getJSONObject(k)
            val windows = usageWindows(h)
            if (windows.isEmpty()) continue
            any = true
            val title = h.str("title").ifEmpty { k }
            if (shown.size > 1) Heading(title)
            for ((_, label, w) in windows) {
                val util = w.optDouble("utilization", 0.0)
                val tone = toneColor(util)
                Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(28.dp)).background(cs.surfaceContainer).padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 16.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Row(verticalAlignment = Alignment.Bottom) {
                        Text(label, fontWeight = FontWeight.SemiBold, fontSize = 16.sp, lineHeight = 24.sp, modifier = Modifier.weight(1f).padding(bottom = 4.dp))
                        Text(pct(util), fontSize = 34.sp, lineHeight = 40.sp, fontWeight = FontWeight.SemiBold, color = tone, style = TNUM)
                    }
                    // M3X linear progress: the active part, a 4dp gap, the rest of the track; no stop dot
                    LinearProgressIndicator(
                        progress = { util.toFloat().coerceIn(0f, 1f) }, color = tone, trackColor = LocalTokens.current.containerHighest,
                        strokeCap = StrokeCap.Round, gapSize = 4.dp, drawStopIndicator = {},
                        modifier = Modifier.fillMaxWidth().height(8.dp),
                    )
                    val resets = w.optDouble("resets_at", 0.0)
                    if (resets > 0) Text(resetText(resets), fontSize = 14.sp, lineHeight = 20.sp, color = LocalExtra.current.text2)
                }
            }
            h.optDouble("updated", 0.0).takeIf { it > 0 }?.let {
                Note(if (!h.isNull("source")) "Updated ${clock(it)} · $title" else "Updated ${clock(it)}")
            }
        }
        if (!any) Note("No usage yet")

        if (today != null) TodaySection(today, shows)
        else SeimeiToday(u, shows)
        val cost = vm.cost
        val costHarness = cost?.str("harness").orEmpty()
        // Hidden once loaded empty: a server whose sessions all run on harnesses without prices.
        if (shows(costHarness) && (cost == null || (cost.optJSONObject("all")?.optLong("messages") ?: 0L) > 0)) {
            CostSection(cost, if (harnesses.size > 1 && costHarness.isNotEmpty()) "At API prices · ${titles[costHarness] ?: costHarness}" else "At API prices")
        }
        // A server without harness keys shows every shikigami.
        MetricsSection(vm.metrics?.filter { it.str("harness").isEmpty() || shows(it.str("harness")) })
    }
}

/** All, or one harness: an M3 Expressive connected button group; the picked button turns fully round. */
@Composable
private fun HarnessPicker(list: List<Pair<String, String>>, pick: String, onPick: (String) -> Unit) {
    val cs = MaterialTheme.colorScheme
    val all = listOf("all" to "All") + list
    val still = reducedMotion()
    Row(Modifier.fillMaxWidth().selectableGroup(), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        for ((i, h) in all.withIndex()) {
            val on = h.first == pick
            val inner by animateDpAsState(if (on) 20.dp else 8.dp, if (still) snap() else spring(), label = "corner")
            val start = if (i == 0) 20.dp else inner
            val end = if (i == all.lastIndex) 20.dp else inner
            Box(Modifier.weight(1f).heightIn(min = 40.dp).clip(RoundedCornerShape(start, end, end, start))
                .background(if (on) cs.primary else cs.surfaceContainerHigh)
                .selectable(on, role = Role.RadioButton) { onPick(h.first) }, contentAlignment = Alignment.Center) {
                Text(h.second, color = if (on) cs.onPrimary else cs.onSurface, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp))
            }
        }
    }
}

private val WHO = mapOf("yours" to "yours", "seimei" to "seimei", "shikigami" to "shikigami", "thread" to "side thread")

@Composable
private fun Tag(text: String, mine: Boolean) {
    val cs = MaterialTheme.colorScheme
    Text(text, fontSize = 11.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium, color = if (mine) cs.onSecondaryContainer else LocalExtra.current.text2,
        modifier = Modifier.clip(RoundedCornerShape(6.dp)).background(if (mine) cs.secondaryContainer else cs.surfaceContainerHighest).padding(horizontal = 6.dp))
}

/** Today: every session on this server, seimei's and the user's own, with each picked harness's totals. */
@Composable
private fun TodaySection(today: JSONObject, shows: (String) -> Boolean) {
    val cs = MaterialTheme.colorScheme
    val hs = today.optJSONObject("harnesses") ?: JSONObject()
    val keys = hs.keys().asSequence().filter(shows).toList()
    val rows = today.optJSONArray("sessions").objects().filter { shows(it.str("harness")) }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Heading("Today")
        if (rows.isEmpty()) {
            Note("No sessions today")
            return@Column
        }
        for (k in keys) {
            val h = hs.getJSONObject(k)
            val n = h.optInt("sessions")
            val spend = if (h.isNull("usd")) "" else " · ${usd(h.optDouble("usd"))}"
            val name = if (keys.size > 1) "${h.str("title")} · " else ""
            Note("$name$n ${if (n == 1) "session" else "sessions"} · ${tokens(h.optLong("output"))} out · " +
                "${tokens(h.optLong("input") + h.optLong("cache_read") + h.optLong("cache_write"))} in$spend")
        }
        var all by remember { mutableStateOf(false) }
        val shown = if (all) rows else rows.take(8)
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            for ((i, t) in shown.withIndex()) {
                Column(Modifier.fillMaxWidth().clip(segment(i, shown.size)).background(cs.surfaceContainer).padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(t.str("name"), fontWeight = FontWeight.Medium, fontSize = 16.sp, lineHeight = 24.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false))
                        val who = t.str("who")
                        Tag(WHO[who] ?: who, who == "yours")
                        if (keys.size > 1) Tag(hs.optJSONObject(t.str("harness"))?.str("title") ?: t.str("harness"), false)
                        Spacer(Modifier.weight(1f))
                        val calls = t.optLong("calls")
                        Text(if (t.isNull("usd")) "$calls ${if (calls == 1L) "call" else "calls"}" else usd(t.optDouble("usd")),
                            fontSize = 14.sp, lineHeight = 20.sp, color = LocalExtra.current.text3, style = TNUM)
                    }
                    Text("${tokens(t.optLong("output"))} out · ${tokens(t.optLong("input") + t.optLong("cache_read") + t.optLong("cache_write"))} in",
                        fontSize = 14.sp, lineHeight = 20.sp, color = LocalExtra.current.text3)
                }
            }
        }
        if (rows.size > 8 && !all) TextButton({ all = true }) { Text("Show all ${rows.size}") }
    }
}

/** Before api/usage/today answers (or on a server without it): the turns seimei saw today. */
@Composable
private fun SeimeiToday(u: JSONObject?, shows: (String) -> Boolean) {
    val cs = MaterialTheme.colorScheme
    val today = u?.optJSONObject("today")?.optJSONObject("sessions") ?: return
    val rows = today.keys().asSequence().map { it to today.getJSONObject(it) }
        .filter { it.second.str("harness").isEmpty() || shows(it.second.str("harness")) }
        .sortedByDescending { it.second.optLong("output") }.toList()
    if (rows.isEmpty()) return
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Heading("Today in seimei")
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            for ((i, r) in rows.withIndex()) {
                val (name, t) = r
                Column(Modifier.fillMaxWidth().clip(segment(i, rows.size)).background(cs.surfaceContainer).padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(name.removePrefix("shikigami "), fontWeight = FontWeight.Medium, fontSize = 16.sp, lineHeight = 24.sp, modifier = Modifier.weight(1f))
                        val turns = t.optInt("turns")
                        Spacer(Modifier.width(12.dp))
                        Text("$turns ${if (turns == 1) "turn" else "turns"}", fontSize = 14.sp, lineHeight = 20.sp, color = LocalExtra.current.text3)
                    }
                    Text("${tokens(t.optLong("output"))} out · ${tokens(t.optLong("input") + t.optLong("cache_read") + t.optLong("cache_write"))} in",
                        fontSize = 14.sp, lineHeight = 20.sp, color = LocalExtra.current.text3)
                }
            }
        }
    }
}

@Composable
fun Heading(text: String) = Text(text, fontSize = 14.sp, lineHeight = 22.sp, fontWeight = FontWeight.SemiBold, color = LocalExtra.current.text2,
    modifier = Modifier.padding(top = 14.dp))

@Composable
private fun Note(text: String) = Text(text, fontSize = 14.sp, lineHeight = 20.sp, color = LocalExtra.current.text3)

/** One row of a segmented list: the name, the amount large on the right, a chevron, the facts under the name. */
@Composable
private fun CostRow(shape: Shape, title: String, amount: String, sub: String, open: Boolean, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).clip(shape).background(MaterialTheme.colorScheme.surfaceContainer).clickable(onClick = onClick)
        .padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title, fontWeight = FontWeight.Medium, fontSize = 16.sp, lineHeight = 24.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(sub, fontSize = 12.sp, lineHeight = 18.sp, color = LocalExtra.current.text3, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Spacer(Modifier.width(8.dp))
        Text(amount, fontSize = 22.sp, lineHeight = 34.sp, fontWeight = FontWeight.SemiBold, style = TNUM)
        Spacer(Modifier.width(8.dp))
        Icon(Icons.chev, null, Modifier.size(18.dp).rotate(if (open) 90f else 0f), tint = LocalExtra.current.text3)
    }
}

/** What the tokens would cost on pay-as-you-go API prices; tap a period for its models. */
@Composable
fun CostSection(cost: JSONObject?, heading: String = "At API prices") {
    val cs = MaterialTheme.colorScheme
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Heading(heading)
        if (cost == null) {
            Note("Adding up…")
            return@Column
        }
        val since = Instant.ofEpochMilli((cost.optDouble("week_start") * 1000).toLong()).atZone(ZoneId.systemDefault())
            .format(DateTimeFormatter.ofPattern("EEE")) + " " + clock(cost.optDouble("week_start"))
        val rows = listOf(Triple("day", "Today", ""), Triple("week", "This week", "Since $since"), Triple("all", "All time", ""))
            .filter { cost.optJSONObject(it.first) != null }
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            for ((i, row) in rows.withIndex()) {
                val (key, label, sub) = row
                val p = cost.getJSONObject(key)
                var open by remember(key) { mutableStateOf(false) }
                CostRow(segment(i, rows.size), label, usd(p.optDouble("usd")),
                    listOf(sub, "%,d API calls".format(Locale.US, p.optLong("messages"))).filter { it.isNotEmpty() }.joinToString(" · "), open) { open = !open }
                if (open) Column(Modifier.padding(vertical = 6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    val models = p.optJSONObject("models") ?: JSONObject()
                    for (m in models.keys().asSequence().sortedByDescending { models.getJSONObject(it).optDouble("usd") }) {
                        val v = models.getJSONObject(m)
                        Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(cs.surfaceContainerLow).padding(horizontal = 12.dp, vertical = 8.dp)) {
                            Row {
                                Text(modelName(m), fontSize = 14.sp, modifier = Modifier.weight(1f))
                                Text(usd(v.optDouble("usd")), fontSize = 14.sp, style = TNUM)
                            }
                            Text("${tokens(v.optLong("output"))} out · ${tokens(v.optLong("input"))} in · ${tokens(v.optLong("cache_read"))} cache read · " +
                                "${tokens(v.optLong("cache_write"))} cache write", fontSize = 12.sp, color = LocalExtra.current.text3)
                        }
                    }
                    val unpriced = p.optJSONArray("unpriced")
                    if (unpriced != null && unpriced.length() > 0) Note("No price for ${List(unpriced.length()) { unpriced.getString(it) }.joinToString(", ")}, counted as \$0")
                }
            }
        }
        Note("Prices of ${cost.str("prices_checked")}. This server only.")
    }
}

/** The facts of one shikigami's run, for the Usage list and its details sheet. */
fun metricFacts(m: JSONObject): List<Pair<String, String>> {
    val t = m.optJSONObject("tokens") ?: JSONObject()
    val by = m.optJSONObject("followups_by") ?: JSONObject()
    val asks = m.optInt("asks")
    val follow = m.optInt("followups")
    val from = listOfNotNull(by.optInt("seimei").takeIf { it > 0 }?.let { "$it from seimei" }, by.optInt("user").takeIf { it > 0 }?.let { "$it from you" })
    val rounds = listOfNotNull(
        if (follow > 0) "${if (follow == 1) "Once" else "$follow times"} (${from.joinToString(", ")})" else "Never",
        asks.takeIf { it > 0 }?.let { "$it ${if (it == 1) "question" else "questions"}" },
    ).joinToString(" · ")
    return listOf(
        "Cost" to "${usd(m.optDouble("usd"))}${if (m.optBoolean("adopted")) ", with its time as your session" else ""}",
        "Tokens" to "${tokens(t.optLong("input"))} in · ${tokens(t.optLong("cache_read"))} cache read · " +
            "${tokens(t.optLong("cache_write"))} cache write · ${tokens(t.optLong("output"))} out",
        "Time" to "${span(m.optDouble("wall"))}, busy ${span(m.optDouble("busy"))}",
        // Asks while it worked, messages after its first done, and whether one asked for more work.
        "Reopened" to rounds,
    ) + m.optJSONArray("tunes").objects().let { t ->
        // Effort, model or permissions changed on the way, oldest first.
        if (t.isEmpty()) emptyList() else listOf("Changes" to t.joinToString(" · ") {
            "${it.str("what")} at ${clock(it.optDouble("t"))}"
        })
    }
}

/** Each shikigami: what it was given, what it cost, how it went; tap one for its facts. */
@Composable
fun MetricsSection(list: List<JSONObject>?) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Heading("Shikigami")
        if (list == null) {
            Note("Adding up…")
            return@Column
        }
        if (list.isEmpty()) {
            Note("No shikigami yet")
            return@Column
        }
        val finished = list.filter { !it.isNull("first_done") }
        Note("${usd(list.sumOf { it.optDouble("usd") })} in all · ${finished.count { it.optBoolean("reopened") }} of ${finished.size} reopened")
        var all by remember { mutableStateOf(false) }
        val shown = if (all) list else list.take(8)
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            for ((i, m) in shown.withIndex()) {
                var open by remember(m.str("id")) { mutableStateOf(false) }
                val state = if (m.str("state") == "asking") "question" else m.str("state")
                CostRow(segment(i, shown.size), m.str("name"), usd(m.optDouble("usd")),
                    listOf(modelName(m.str("model")), m.str("effort"), m.str("context"), span(m.optDouble("wall")), state,
                        if (m.optBoolean("reopened")) "reopened" else "").filter { it.isNotEmpty() }.joinToString(" · "), open) { open = !open }
                if (open) Column(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Fact("Folder", home(m.str("cwd")), mono = true)
                    for ((k, v) in metricFacts(m).drop(1)) Fact(k, v)
                }
            }
        }
        if (list.size > 8 && !all) TextButton({ all = true }) { Text("Show all ${list.size}") }
    }
}

/** The Usage tab's icon: the 5-hour window as a ring (text-2 on an outline-variant track, on-primary on the pill). */
@Composable
fun UsageRing(vm: Seimei, on: Boolean = false) {
    val w = vm.usage?.optJSONObject("windows")?.optJSONObject("five_hour")
    val util = w?.optDouble("utilization", 0.0) ?: 0.0
    val cs = MaterialTheme.colorScheme
    val tone = when {
        on -> cs.onPrimary
        w == null -> Color.Transparent
        vm.usage?.str("status") == "rejected" -> cs.error
        else -> toneColor(util)
    }
    Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
        androidx.compose.material3.CircularProgressIndicator(
            progress = { util.toFloat().coerceIn(0f, 1f) }, modifier = Modifier.size(19.4.dp), color = tone,
            trackColor = if (on) cs.onPrimary.copy(alpha = .3f) else cs.outlineVariant, strokeWidth = 2.4.dp, gapSize = 0.dp,
            strokeCap = androidx.compose.ui.graphics.StrokeCap.Round,
        )
    }
}
