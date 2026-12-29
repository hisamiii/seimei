package com.hisamiowo.seimei

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import androidx.wear.compose.foundation.lazy.TransformingLazyColumn
import androidx.wear.compose.foundation.lazy.TransformingLazyColumnItemScope
import androidx.wear.compose.foundation.lazy.TransformingLazyColumnScope
import androidx.wear.compose.foundation.lazy.TransformingLazyColumnState
import androidx.wear.compose.foundation.lazy.items
import androidx.wear.compose.foundation.lazy.itemsIndexed
import androidx.wear.compose.foundation.lazy.rememberTransformingLazyColumnState
import androidx.wear.compose.material3.EdgeButton
import androidx.wear.compose.material3.EdgeButtonSize
import androidx.wear.compose.material3.Icon
import androidx.wear.compose.material3.MaterialTheme
import androidx.wear.compose.material3.ScreenScaffold
import androidx.wear.compose.material3.ScrollIndicator
import androidx.wear.compose.material3.lazy.TransformationSpec
import androidx.wear.compose.material3.lazy.rememberTransformationSpec
import com.hisamiowo.seimei.shared.R
import com.hisamiowo.seimei.wear.BuildConfig
import kotlinx.coroutines.delay
import org.json.JSONObject
import java.time.LocalDate

/** Wear M3E list screen backed by ScreenScaffold + TransformingLazyColumn with responsive round-bezel insets and ScrollIndicator. */
@Composable
fun Screen(
    state: TransformingLazyColumnState = rememberTransformingLazyColumnState(),
    top: Dp? = null,
    bottom: Dp? = null,
    edgeButton: (@Composable BoxScope.() -> Unit)? = null,
    content: TransformingLazyColumnScope.(TransformationSpec) -> Unit,
) {
    val spec = rememberTransformationSpec()
    val hInset = bezelHorizontalInset()
    val basePad = PaddingValues(
        start = hInset,
        end = hInset,
        top = top ?: bezelTopInset(),
        bottom = bottom ?: bezelBottomInset(edgeButton != null),
    )
    if (edgeButton != null) {
        ScreenScaffold(
            scrollState = state,
            contentPadding = basePad,
            scrollIndicator = { ScrollIndicator(state, Modifier.align(Alignment.CenterEnd)) },
            edgeButton = edgeButton,
        ) { pad ->
            TransformingLazyColumn(
                state = state,
                contentPadding = pad,
                verticalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier.fillMaxSize(),
            ) { content(spec) }
        }
    } else {
        ScreenScaffold(
            scrollState = state,
            contentPadding = basePad,
            scrollIndicator = { ScrollIndicator(state, Modifier.align(Alignment.CenterEnd)) },
        ) { pad ->
            TransformingLazyColumn(
                state = state,
                contentPadding = pad,
                verticalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier.fillMaxSize(),
            ) { content(spec) }
        }
    }
}

/** Adaptive relative timestamp leaf so list screens do not recompose every 30s; paused in ambient/background and stops at 24h. */
@Composable
fun RelativeTimeText(
    since: Double,
    done: Boolean,
    color: androidx.compose.ui.graphics.Color,
    size: androidx.compose.ui.unit.TextUnit = SMALL0,
    format: (String) -> String = { it },
) {
    val amb = ambient()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val label by produceState(if (done) whenText(since) else short(since), since, done, amb, lifecycle) {
        if (amb) return@produceState
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                value = if (done) whenText(since) else short(since)
                val ageS = maxOf(0L, (System.currentTimeMillis() / 1000.0 - since).toLong())
                val wait = when {
                    ageS < 3600L -> 30_000L
                    ageS < 86_400L -> 15 * 60_000L
                    else -> break
                }
                delay(wait)
            }
        }
    }
    T(format(label), size = size, color = color, lines = 1, tnum = true)
}

/** Adaptive countdown leaf for timer watches and quota resets; pauses in ambient/background. */
@Composable
private fun CountdownText(
    targetSec: Double,
    color: androidx.compose.ui.graphics.Color,
    size: androidx.compose.ui.unit.TextUnit = SMALL0,
    align: TextAlign? = null,
    render: (Double) -> String,
) {
    val amb = ambient()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val label by produceState(render(targetSec), targetSec, amb, lifecycle) {
        if (amb) return@produceState
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                value = render(targetSec)
                val remS = (targetSec - System.currentTimeMillis() / 1000.0).toLong()
                val wait = when {
                    remS <= 0L -> break
                    remS < 3600L -> 30_000L
                    else -> 15 * 60_000L
                }
                delay(wait)
            }
        }
    }
    T(label, size = size, color = color, lines = 1, align = align, tnum = true)
}

// ---------- the drawer ----------

/** The drawer: the phone's sections in its order, as one TransformingLazyColumn down the round screen. */
@Composable
fun Drawer(vm: Model) {
    val t = LocalT.current
    @Composable
    fun TransformingLazyColumnItemScope.Head(label: String, spec: TransformationSpec, to: Screen) {
        Row(
            transformMod(spec).fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(24.dp))
                .clickable { vm.go(to) }.padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            T(label, Modifier.weight(1f), SMALL, t.text2, FontWeight.SemiBold, 1)
            Ico(Icons.chev, 16.dp, t.text3)
        }
    }

    @Composable
    fun Rule() = Box(Modifier.height(6.dp).fillMaxWidth(), contentAlignment = Alignment.Center) {
        Box(Modifier.padding(horizontal = 24.dp).fillMaxWidth().height(1.dp).background(t.containerHigh))
    }

    @Composable
    fun Time(s: String) = T(s, size = SMALL0, color = t.text3, lines = 1, tnum = true)

    Screen(
        edgeButton = {
            EdgeButton(onClick = { vm.go(Screen.Settings) }, buttonSize = EdgeButtonSize.Small) {
                Ico(Icons.tune, 18.dp, t.onPrimary, desc = "Settings")
            }
        },
    ) { spec ->
        item("seimei") {
            ListRow(vm.brand, spec, bg = t.primaryContainer, color = t.onPrimaryContainer, lead = { Glyph(20.dp) }) { vm.go(Screen.Home) }
        }
        item("r1") { Rule() }
        item("h-threads") { Head("Side threads", spec, Screen.Threads) }
        items(vm.threads.take(3), key = { "t" + it.str("id") }) { th ->
            val u = th.optInt("unread")
            ListRow(th.str("name"), spec, lead = { Ico(Icons.thread, 18.dp) }, trail = if (u > 0) ({ CountBadge(u) }) else null) {
                vm.go(Screen.Agent("thread", th.str("id")))
            }
        }
        if (vm.threadsArchived > 0) item("arch") { ListRow("Archived", spec, lead = { Ico(Icons.shelf, 18.dp) }) { vm.go(Screen.Threads) } }
        item("r2") { Rule() }
        item("h-agents") { Head("Agents", spec, Screen.Agents) }
        items(vm.recentAgents(4), key = { "a" + it.kind + it.id }) { a ->
            ListRow(a.name, spec, lead = { Tile(a, 20.dp) }, trail = { RelativeTimeText(a.since, a.state == "done", t.text3) }) { vm.go(Screen.Agent(a.kind, a.id)) }
        }
        item("r3") { Rule() }
        item("watches") {
            val wBadge = vm.panels.firstOrNull { it.id == "watches" }?.badge?.ifEmpty { null } ?: vm.watches.size.takeIf { it > 0 }?.toString()
            ListRow("Watches", spec, lead = { Ico(Icons.watch.getValue("time"), 18.dp) },
                trail = wBadge?.let { { Time(it) } }) { vm.go(Screen.Watches) }
        }
        item("files") { ListRow("Files", spec, lead = { Ico(Icons.files, 18.dp) }) { vm.go(Screen.Files) } }
        item("r5") { Rule() }
        item("usage") {
            val w = vm.usage?.optJSONObject("windows")?.optJSONObject("five_hour")
            ListRow("Usage", spec, lead = { UsageRing(w?.optDouble("utilization", 0.0) ?: 0.0, 18.dp) },
                trail = w?.let { { Time(pct(it.optDouble("utilization"))) } }) { vm.go(Screen.Usage) }
        }
    }
}

/** seimei's mark: the star in a primary-container circle. */
@Composable
fun Glyph(size: Dp) {
    val t = LocalT.current
    Box(Modifier.size(size).clip(CircleShape).background(t.primaryContainer), contentAlignment = Alignment.Center) {
        Icon(painterResource(R.drawable.ic_seimei_monochrome), null, Modifier.requiredSize(size * 1.2f), tint = t.onPrimaryContainer)
    }
}

/** A timer's time: its clock today, the weekday and clock after. */
fun due(t: Double): String {
    if (t <= 0 || t.isNaN()) return ""
    if (dayOf(t) == LocalDate.now()) return clock(t)
    return dayOf(t).dayOfWeek.getDisplayName(java.time.format.TextStyle.SHORT, java.util.Locale.getDefault()) + " " + clock(t)
}

@Composable
fun UsageRing(util: Double, size: Dp) {
    val t = LocalT.current
    Canvas(Modifier.size(size)) {
        val w = this.size.minDimension * 3f / 24f
        val inset = this.size.minDimension * 3.5f / 24f
        val s = Size(this.size.width - 2 * inset, this.size.height - 2 * inset)
        drawArc(t.containerHighest, 0f, 360f, false, Offset(inset, inset), s, style = Stroke(w))
        drawArc(if (util >= .9) t.error else t.text2, -90f, 360f * util.toFloat().coerceIn(0f, 1f), false, Offset(inset, inset), s,
            style = Stroke(w, cap = StrokeCap.Round))
    }
}

// ---------- agents ----------

/** Agents by state, as the phone's tab groups them: needs you, working, idle. */
@Composable
fun Agents(vm: Model) {
    val t = LocalT.current
    val all = vm.agents()
    fun by(st: String) = all.filter { it.state == st }.sortedByDescending { it.since }
    val groups = listOf(Triple("Needs you", t.warn, by("ask")), Triple("Working", t.primary, by("work")), Triple("Idle", t.text3, by("idle")))
    Screen(top = 36.dp) { spec ->
        if (all.isEmpty()) item("none") { T("No agents", Modifier.padding(top = 48.dp), BODY, t.text3, align = TextAlign.Center) }
        for ((title, color, list) in groups) {
            if (list.isEmpty()) continue
            item("h$title") { Label(title, color) }
            itemsIndexed(list, key = { _, a -> a.kind + a.id }) { i, a -> AgentRow(a, spec, segment(i, list.size)) { vm.open(a) } }
            item("g$title") { Gap(2.dp) }
        }
    }
}

@Composable
fun TransformingLazyColumnItemScope.AgentRow(a: Agent, spec: TransformationSpec, shape: androidx.compose.ui.graphics.Shape, onClick: () -> Unit) {
    val t = LocalT.current
    val ask = a.state == "ask"
    Row(
        transformMod(spec).fillMaxWidth().heightIn(min = if (ask) 52.dp else 48.dp).clip(shape)
            .background(if (ask) t.warnContainer else t.container).clickable(onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Tile(a, 24.dp)
        if (ask) Column(Modifier.weight(1f)) {
            T(a.name, size = BODY, color = t.onWarnContainer, weight = FontWeight.Bold, lines = 1)
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                T(a.line, Modifier.weight(1f), SMALL, t.onWarnContainer, lines = 1)
                RelativeTimeText(a.since, a.state == "done", t.onWarnContainer.copy(alpha = .8f))
            }
        } else {
            T(a.name, Modifier.weight(1f), BODY, t.text, FontWeight.Medium, 1)
            RelativeTimeText(a.since, a.state == "done", t.text3)
        }
    }
}

// ---------- one agent ----------

@Composable
fun AgentPage(vm: Model, pg: Page) {
    val t = LocalT.current
    val a = when (pg.kind) {
        "worker" -> fromWorker(pg.row)
        "thread" -> fromThread(pg.row)
        else -> fromSession(pg.row, vm.seen)
    }
    val list = rememberLazyListState()
    val lift = rememberLift(true)
    val runs = when (pg.kind) {
        "thread" -> pg.row.str("state") in setOf("running", "starting")
        "worker" -> pg.row.str("state") in ACTIVE && pg.row.str("state") != "asking"
        else -> false
    }
    // Like the chat: newest at the bottom, and a reader near the end follows it; a sent message or a new question brings it down.
    val follow = rememberFollow(list, Triple(pg.items.lastOrNull()?.key, pg.ask?.str("tool_id"), pg.row.str("question")), pg.sent.size,
        force = pg.ask != null)
    ScreenScaffold(scrollState = list, scrollIndicator = { ScrollIndicator(list, Modifier.align(Alignment.CenterEnd)) }) { _ ->
        Box(Modifier.fillMaxSize()) {
            Column(Modifier.fillMaxSize().padding(bottom = PILL_BOTTOM), horizontalAlignment = Alignment.CenterHorizontally) {
                Box(Modifier.weight(1f), contentAlignment = Alignment.Center) {
                    Log(list, lift, room = 30.dp) {
                        pg.note?.let { n -> item("note") { T(n, size = SMALL, color = t.warn) } }
                        val q = pg.row.str("question")
                        if (pg.kind == "worker" && pg.row.str("state") == "asking" && q.isNotEmpty()) item("wask") {
                            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(t.warnContainer).padding(10.dp)) { Md(q, t.onWarnContainer) }
                        }
                        pg.ask?.let { ask -> item("ask") { Question(vm, ask) } }
                        items(pg.sent.reversed(), key = { "p" + it.cid }) { Bubble(it.text, dim = true) }
                        items(pg.items.asReversed(), key = { it.key }, contentType = { it::class }) { ItemRow(it, vm, "p") }
                    }
                    JumpDown(list, follow)
                }
                Gap(4.dp)
                Composer(pg.draft, { pg.draft = it }, "Message ${a.name.ifEmpty { "agent" }}", pg.chatKey, vm, onSend = vm::pageSend,
                    stop = if (runs) ({ vm.workerStop(pg) }) else null)
            }
            PageHeader(lift, a)
        }
    }
}

/** The page's head, one line: the name, then its state and age in the state's colour. */
@Composable
private fun BoxScope.PageHeader(lift: Lift, a: Agent) {
    val t = LocalT.current
    val visible by remember(lift) { derivedStateOf { lift.fraction() > 0f } }
    if (!visible) return
    val word = when (a.state) {
        "ask" -> "Needs you"
        "work" -> "Working"
        "done" -> "Finished"
        else -> "Idle"
    }
    val fade = remember(t.surface) { Brush.verticalGradient(0f to t.surface, .8f to t.surface, 1f to t.surface.copy(alpha = 0f)) }
    Box(Modifier.align(Alignment.TopCenter).fillMaxWidth().height(LOG_TOP + 30.dp).background(fade))
    Row(
        Modifier.align(Alignment.TopCenter).padding(top = LOG_TOP, start = 30.dp, end = 30.dp)
            .graphicsLayer { translationY = (-12).dp.toPx() * (1f - lift.fraction()) },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        T(a.name, Modifier.weight(1f, fill = false), BODY_H, t.text, FontWeight.Medium, 1)
        val color = when (a.state) { "ask" -> t.warn; "work" -> t.primary; else -> t.text3 }
        if (a.state == "done") {
            T("  $word", size = LABEL, lines = 1, color = color)
        } else {
            RelativeTimeText(a.since, done = false, color = color, size = LABEL) { ago ->
                "  " + if (ago == "now") word else "$word, $ago"
            }
        }
    }
}

/** A session's open question: its options as buttons, the first tap answers. */
@Composable
private fun Question(vm: Model, ask: JSONObject) {
    val t = LocalT.current
    val q = ask.optJSONArray("questions")?.optJSONObject(0)
    var picked by rememberSaveable(ask.str("tool_id")) { mutableStateOf(0) }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp, 16.dp, 4.dp, 4.dp)).background(t.warnContainer).padding(8.dp)) {
            Md(q?.str("question") ?: ask.str("text").ifEmpty { "A question" }, t.onWarnContainer)
        }
        val opts = q?.optJSONArray("options").objects()
        for ((i, o) in opts.withIndex()) {
            val n = i + 1
            Box(Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(segment(i + 1, opts.size + 1)).background(if (picked == n) t.primaryContainer else t.container)
                .clickable(enabled = picked == 0 && ask.optBoolean("answerable", true)) {
                    picked = n
                    vm.pageAnswer(n) { ok -> if (!ok) picked = 0 }
                }.padding(horizontal = 10.dp, vertical = 10.dp), contentAlignment = Alignment.CenterStart) {
                T(o.str("label"), size = BODY, color = t.text, lines = 3)
            }
        }
    }
}

// ---------- usage ----------

/** Usage: the 5-hour and weekly windows as responsive rings, then sessions, then API-equivalent costs. */
@Composable
fun Usage(vm: Model) {
    val t = LocalT.current
    val u = vm.usage
    val today = u?.optJSONObject("today")?.optJSONObject("sessions")
    Screen(top = 36.dp) { spec ->
        val windows = usageWindows(u)
        val active = u?.str("harness")?.ifEmpty { null } ?: u?.str("source").orEmpty()
        for ((rowIdx, pair) in windows.chunked(2).withIndex()) {
            item("rings-$rowIdx") {
                Row(
                    transformMod(spec).fillMaxWidth().padding(top = if (rowIdx == 0) 4.dp else 2.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
                ) {
                    for ((_, label, w) in pair) {
                        Gauge(w.optDouble("utilization", 0.0), label, w.optDouble("resets_at", 0.0), Modifier.weight(1f))
                    }
                }
            }
        }
        if (today != null && today.length() > 0) {
            item("h-today") { Label("Agents & sessions", t.text2, Modifier.padding(top = 4.dp)) }
            val rows = today.keys().asSequence().map { it to today.getJSONObject(it) }.sortedByDescending { it.second.optLong("output") }.toList()
            itemsIndexed(rows, key = { _, r -> "s" + r.first }) { i, (name, s) ->
                val turns = s.optInt("turns")
                UsageRow(name.removePrefix("shikigami "), "${tokens(s.optLong("output"))} out, ${tokens(s.optLong("input") + s.optLong("cache_read") + s.optLong("cache_write"))} in",
                    spec, segment(i, rows.size)) { T("$turns ${if (turns == 1) "turn" else "turns"}", size = SMALL0, color = t.text3, lines = 1, tnum = true) }
            }
        }
        val cost = vm.cost?.let { c ->
            if (active.isEmpty()) c
            else c.optJSONObject("by_harness")?.optJSONObject(active)
                ?: c.takeIf { it.str("harness") == active }
        }
        if (cost != null) {
            item("h-cost") { Label("API-equivalent", t.text2, Modifier.padding(top = 6.dp)) }
            val wkStart = cost.optDouble("week_start", 0.0)
            val since = if (wkStart > 0.0) sinceDayLabel(wkStart) else ""
            val rows = listOf(Triple("day", "Today", ""), Triple("week", "This week", since), Triple("all", "All time", ""))
                .filter { cost.optJSONObject(it.first) != null }
            itemsIndexed(rows, key = { _, r -> "c" + r.first }) { i, (key, label, sub) ->
                val p = cost.getJSONObject(key)
                UsageRow(label, listOf(sub, "%,d calls".format(java.util.Locale.US, p.optLong("messages"))).filter { it.isNotEmpty() }.joinToString(", "),
                    spec, segment(i, rows.size)) { T(usd(p.optDouble("usd")), size = BODY1, weight = FontWeight.SemiBold, lines = 1, tnum = true) }
            }
        }
    }
}

@Composable
private fun TransformingLazyColumnItemScope.UsageRow(
    title: String,
    sub: String,
    spec: TransformationSpec,
    shape: androidx.compose.ui.graphics.Shape,
    trail: @Composable () -> Unit,
) {
    val t = LocalT.current
    Row(
        transformMod(spec).fillMaxWidth().heightIn(min = 48.dp).clip(shape).background(t.container).padding(horizontal = 10.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            T(title, size = BODY, weight = FontWeight.Medium, lines = 1)
            T(sub, size = LABEL, color = t.text3, lines = 2, tnum = true)
        }
        trail()
    }
}

/** One window as a ring open at the bottom: dynamic vertical layout so large fonts never clip on round bezels. */
@Composable
private fun Gauge(util: Double, label: String, resets: Double, modifier: Modifier = Modifier) {
    val t = LocalT.current
    val tone = if (util >= .9) t.error else t.text2
    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
        Box(Modifier.size(64.dp), contentAlignment = Alignment.Center) {
            Canvas(Modifier.fillMaxSize()) {
                val w = 4.5.dp.toPx()
                val r = (size.minDimension - w) / 2f
                val tl = Offset(center.x - r, center.y - r)
                val s = Size(2 * r, 2 * r)
                val fill = 240f * util.toFloat().coerceIn(0f, 1f)
                // Clockwise from 8 o'clock to 4 o'clock: 240 degrees, the gap at the bottom.
                if (fill < 233f) drawArc(t.containerHighest, 150f + fill + 7f, 240f - fill - 7f, false, tl, s, style = Stroke(w, cap = StrokeCap.Round))
                if (fill > 0f) drawArc(tone, 150f, fill, false, tl, s, style = Stroke(w, cap = StrokeCap.Round))
            }
            T(pct(util), size = SMALL1, color = tone, weight = FontWeight.SemiBold, lines = 1, tnum = true)
        }
        T(label, size = SMALL, weight = FontWeight.SemiBold, lines = 1, align = TextAlign.Center)
        if (resets > 0) CountdownText(resets, t.text2, size = LABEL, align = TextAlign.Center) { resetText(it).substringAfter(", ") }
    }
}

// ---------- the drawer's other screens ----------

@Composable
fun Threads(vm: Model) {
    val t = LocalT.current
    val all = vm.allThreads ?: vm.threads
    val (archived, open) = all.partition { it.optBoolean("archived") }
    Screen { spec ->
        item("h") { Label("Side threads", t.text2) }
        if (all.isEmpty()) item("none") { T("No side threads", Modifier.padding(top = 30.dp), BODY, t.text3, align = TextAlign.Center) }
        items(open, key = { "o" + it.str("id") }) { th -> ThreadRow(vm, th, spec) }
        if (archived.isNotEmpty()) item("ha") { Label("Archived", t.text3) }
        items(archived, key = { "a" + it.str("id") }) { th -> ThreadRow(vm, th, spec) }
    }
}

@Composable
private fun TransformingLazyColumnItemScope.ThreadRow(vm: Model, th: JSONObject, spec: TransformationSpec) {
    val u = th.optInt("unread")
    ListRow(th.str("name"), spec, lead = { Ico(Icons.thread, 18.dp) }, trail = if (u > 0) ({ CountBadge(u) }) else null) {
        vm.push(Screen.Agent("thread", th.str("id")))
    }
}

@Composable
fun Watches(vm: Model) {
    val t = LocalT.current
    val groups = listOf("time" to "Timers", "exits" to "When it exits", "reboot" to "After reboot", "ping" to "Pings")
    Screen { spec ->
        if (vm.watches.isEmpty()) item("none") { T("No watches", Modifier.padding(top = 48.dp), BODY, t.text3, align = TextAlign.Center) }
        for ((g, title) in groups) {
            val rows = vm.watches.filter { it.str("group") == g }
            if (rows.isEmpty()) continue
            item("h$g") { Label(title, t.text3) }
            items(rows, key = { "w" + it.str("id") }) { w ->
                ListRow(w.str("title"), spec, lead = { Ico(Icons.watch[g] ?: Icons.watch.getValue("ping"), 18.dp) },
                    trail = if (g == "time") ({ CountdownText(w.optDouble("at"), t.text3, render = ::due) }) else null)
            }
        }
    }
}

@Composable
fun Files(vm: Model) {
    val t = LocalT.current
    val items = vm.gallery
    Screen { spec ->
        if (items != null && items.isEmpty()) item("none") { T("No files yet", Modifier.padding(top = 48.dp), BODY, t.text3, align = TextAlign.Center) }
        items(items.orEmpty().take(40), key = { "f" + it.str("file") }) { f ->
            Box(transformMod(spec).fillMaxWidth().padding(vertical = 2.dp)) {
                if (f.str("type") == "image") Picture(f.str("file"), "", vm)
                else Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(t.container)
                        .padding(horizontal = 10.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Ico(Icons.doc, 16.dp, t.text3)
                    Column(Modifier.weight(1f)) {
                        T(f.str("name"), size = BODY, color = t.text2, lines = 2)
                        val bytes = f.optLong("bytes")
                        if (bytes > 0) T(sizeText(bytes), size = LABEL, color = t.text3, lines = 1, tnum = true)
                    }
                }
            }
        }
    }
}

@Composable
fun SettingsScreen(vm: Model) {
    val t = LocalT.current
    val ctx = LocalContext.current
    Screen { spec ->
        item("h") { Label("Theme", t.text2) }
        items(availableThemes(vm.customTheme).filter { it != "material-you" }, key = { it }) { name ->
            val picked = vm.theme == name
            val label = if (name == CUSTOM_THEME) vm.customTheme?.optString("name")?.ifEmpty { null } ?: "Custom"
                else themeDisplayName(ctx, name)
            ListRow(
                label,
                spec,
                bg = if (picked) t.primaryContainer else t.container,
                color = if (picked) t.onPrimaryContainer else t.text,
                lead = { if (picked) Ico(Icons.check, 18.dp, t.onPrimaryContainer) },
            ) { vm.pickTheme(name) }
        }
        item("server") {
            T(vm.prefs.server.substringAfter("://").trimEnd('/'), Modifier.fillMaxWidth().padding(top = 10.dp, start = 16.dp, end = 16.dp), SMALL, t.text3, lines = 2,
                align = TextAlign.Center)
        }
        item("version") {
            T(BuildConfig.VERSION_NAME, Modifier.fillMaxWidth(), size = LABEL, color = t.text3, lines = 1, align = TextAlign.Center, tnum = true)
        }
    }
}

// ---------- pairing ----------

/** Pairing: the server's address (when the build has none), a code from `seimei pair`, and a Wear M3E EdgeButton. */
@Composable
fun PairScreen(vm: Model) {
    val t = LocalT.current
    var server by rememberSaveable { mutableStateOf(vm.prefs.server) }
    var code by rememberSaveable { mutableStateOf("") }
    var editServer by rememberSaveable { mutableStateOf(vm.prefs.server.isEmpty()) }
    Screen(
        top = 34.dp,
        bottom = 64.dp,
        edgeButton = {
            EdgeButton(
                onClick = { vm.pair(server, code) },
                buttonSize = EdgeButtonSize.Small,
                enabled = !vm.pairBusy,
            ) {
                T(if (vm.pairBusy) "Pairing…" else "Pair", size = SMALL1, color = t.onPrimary, weight = FontWeight.SemiBold, lines = 1)
            }
        },
    ) { spec ->
        item("mark") { Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { Glyph(30.dp) } }
        item("g1") { Gap(4.dp) }
        if (editServer) item("server") { Field(server, { server = it }, "Server address", KeyboardType.Uri, spec) }
        else item("server") {
            Box(
                transformMod(spec).fillMaxWidth().heightIn(min = 48.dp).clip(CircleShape)
                    .clickable { editServer = true }.padding(horizontal = 14.dp),
                contentAlignment = Alignment.Center,
            ) {
                T(server.substringAfter("://").trimEnd('/'), size = SMALL, color = t.text2, lines = 1)
            }
        }
        item("code") { Field(code, { code = it }, "Pairing code", KeyboardType.Password, spec) }
        vm.pairError?.let { e ->
            item("err") {
                T(e, Modifier.fillMaxWidth().padding(top = 4.dp, start = 12.dp, end = 12.dp), SMALL, t.error, align = TextAlign.Center)
            }
        }
    }
}

@Composable
private fun TransformingLazyColumnItemScope.Field(text: String, onChange: (String) -> Unit, hint: String, type: KeyboardType, spec: TransformationSpec) {
    val t = LocalT.current
    // No suggestions: the code mixes letters and digits, and the keyboard keeps its digit key in reach.
    BasicTextField(
        text, onChange, transformMod(spec).fillMaxWidth(), singleLine = true,
        keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, keyboardType = type, imeAction = ImeAction.Done),
        textStyle = MaterialTheme.typography.bodyMedium.copy(color = t.text, textAlign = TextAlign.Center), cursorBrush = SolidColor(t.primary),
        decorationBox = { field ->
            Box(Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(24.dp)).background(t.containerHigh).padding(horizontal = 14.dp),
                contentAlignment = Alignment.Center) {
                if (text.isEmpty()) T(hint, size = SMALL1, color = t.text3, lines = 1)
                field()
            }
        },
    )
}
