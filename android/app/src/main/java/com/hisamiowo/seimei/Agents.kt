package com.hisamiowo.seimei

import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.runtime.snapshotFlow
import androidx.compose.animation.core.Easing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.ui.FrameRateCategory
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.preferredFrameRate
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.withStyle
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.graphics.Shape
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.DropdownMenu
import androidx.compose.ui.draw.shadow
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.Button
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.ui.semantics.Role
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject

/** Working agents, and how many things wait on the user. */
fun agentCounts(vm: Seimei): Pair<Int, Int> {
    val all = (vm.workers.map(::fromWorker) + vm.sessions.map { fromSession(it, vm.seen) }).filter { !it.archived }
    return all.count { it.state == "work" } to all.count { it.state == "ask" }
}

// ---------- the list ----------

@Composable
fun AgentsTab(vm: Seimei) {
    if (vm.archOpen) return ArchiveList(vm)
    var showAll by remember { mutableStateOf(false) }
    val (items, ask, work, idle) = remember(vm.workers, vm.sessions, vm.seen) {
        val active = (vm.workers.filter { it.str("state") in ACTIVE }.map(::fromWorker) + vm.sessions.map { fromSession(it, vm.seen) })
            .filter { !it.archived }
        fun by(st: String) = active.filter { it.state == st }.sortedByDescending { it.since }
        listOf(active, by("ask"), by("work"), by("idle"))
    }
    // One given to the user (released) is with their sessions now.
    val done = remember(vm.allWorkers, vm.workers) {
        (vm.allWorkers ?: vm.workers).filter { it.str("state") !in ACTIVE && !it.optBoolean("archived") && it.str("state") != "released" }
            .sortedByDescending { it.optDouble("updated") }
            .map(::fromWorker)
    }
    val archived = remember(vm.allWorkers, vm.workers, vm.sessions, vm.seen) { archivedAgents(vm) }
    if (items.isEmpty() && done.isEmpty() && archived.isEmpty()) {
        EmptyState(Icons.agents, "No shikigami or sessions yet", "Ask ${vm.brand} to summon a shikigami or open a terminal session.")
        return
    }
    val groups = listOf(Triple("Needs you", PEACH, ask), Triple("Working", MAUVE, work), Triple("Idle", LocalExtraText3, idle))
    val list = rememberLazyListState()
    LaunchedEffect(list) { snapshotFlow { list.canScrollBackward }.collect { vm.lifted = it } }
    LazyColumn(Modifier.fillMaxSize(), state = list, contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp)) {
        for ((title, color, list) in groups) {
            if (list.isEmpty()) continue
            item("h-$title") { GroupTitle(title, color) }
            itemsIndexed(list, key = { _, it -> "${it.kind}-${it.id}" }) { i, a ->
                val shape = segment(i, list.size, if (a.state == "ask") 28.dp else 20.dp, if (a.state == "ask") 8.dp else 4.dp)
                if (a.state == "idle") SwipeToArchive(a, vm, shape) { AgentRow(a, shape = shape, gap = false) { vm.open(a) } }
                else AgentRow(a, shape = shape) { vm.open(a) }
            }
        }
        if (done.isNotEmpty()) {
            val shown = if (showAll) done else done.take(15)
            item("h-done") { GroupTitle("Finished", LocalExtraText3) }
            itemsIndexed(shown, key = { _, it -> "done-${it.id}" }) { i, a ->
                val shape = segment(i, shown.size)
                SwipeToArchive(a, vm, shape) { AgentRow(a, shape = shape, gap = false) { vm.open(a) } }
            }
            if (done.size > shown.size) item("all") {
                Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                    TextButton({ showAll = true }) {
                        Text("Show all ${done.size}", style = MaterialTheme.typography.labelLarge.copy(fontFeatureSettings = "tnum"))
                    }
                }
            }
        }
        if (archived.isNotEmpty()) item("archived") { ArchivedRow(archived.size) { vm.archOpen = true } }
    }
}

// ---------- the archive: hidden from the list, never stopped or deleted ----------

fun archivedAgents(vm: Seimei): List<Agent> =
    ((vm.allWorkers ?: vm.workers).filter { it.optBoolean("archived") && it.str("state") !in ACTIVE && it.str("state") != "released" }.map(::fromWorker) +
        vm.sessions.filter { it.optBoolean("archived") }.map { fromSession(it, vm.seen) }).sortedByDescending { it.since }

/** The text a search match shows in, and where the match sits: the line, else the task or project around it. */
fun searchLine(a: Agent, q: String): Pair<String, Int> {
    if (q.isEmpty()) return a.line to -1
    val text = if (a.line.lowercase().contains(q)) a.line else a.find.drop(1).firstOrNull { it.lowercase().contains(q) } ?: a.line
    val i = text.lowercase().indexOf(q)
    // A match far into the line keeps a few words before it in view; the cut falls between words.
    if (i <= 40) return text to i
    val from = text.lastIndexOf(' ', i - 24) + 1
    return "…" + text.substring(from) to i - from + 1
}

/** Swipe left to archive (in the Archived list: to bring it back). */
@Composable
fun SwipeToArchive(a: Agent, vm: Seimei, shape: Shape = RoundedCornerShape(20.dp), content: @Composable () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val state = rememberSwipeToDismissBoxState()
    val scope = rememberCoroutineScope()
    // A tick when the swipe crosses the mark where letting go archives
    val haptic = LocalHapticFeedback.current
    LaunchedEffect(state) {
        snapshotFlow { state.targetValue }.collect { if (it == SwipeToDismissBoxValue.EndToStart) haptic.performHapticFeedback(HapticFeedbackType.GestureThresholdActivate) }
    }
    SwipeToDismissBox(
        state,
        modifier = Modifier.padding(bottom = 2.dp),
        backgroundContent = {
            Row(Modifier.fillMaxSize().clip(shape).background(cs.secondaryContainer).padding(end = 24.dp),
                horizontalArrangement = Arrangement.End, verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.shelf, null, Modifier.size(20.dp), tint = cs.onSecondaryContainer)
                Spacer(Modifier.width(8.dp))
                Text(if (a.archived) "Unarchive" else "Archive", style = MaterialTheme.typography.labelLarge, color = cs.onSecondaryContainer)
            }
        },
        enableDismissFromStartToEnd = false,
        onDismiss = {
            if (it == SwipeToDismissBoxValue.EndToStart) vm.setArchived(a, !a.archived)
            // The list keeps a row's saved state by key: left dismissed, a row brought back by Undo would dismiss again.
            scope.launch { state.snapTo(SwipeToDismissBoxValue.Settled) }
        },
    ) {
        Box(Modifier.clip(shape).semantics {
            customActions = listOf(CustomAccessibilityAction(if (a.archived) "Unarchive" else "Archive") { vm.setArchived(a, !a.archived); true })
        }) { content() }
    }
}

@Composable
fun ArchivedRow(n: Int, sub: String = "$n archived ${if (n == 1) "agent" else "agents"}", onClick: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    Row(
        Modifier.fillMaxWidth().padding(top = 12.dp).heightIn(min = 64.dp).clip(RoundedCornerShape(20.dp))
            .background(cs.surfaceContainer).clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(42.dp).clip(RoundedCornerShape(8.dp)).background(cs.surfaceContainerHigh), contentAlignment = Alignment.Center) {
            Icon(Icons.shelf, null, Modifier.size(20.dp), tint = LocalExtra.current.text3)
        }
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text("Archived", style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium)
            Text(sub, style = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = "tnum"), color = LocalExtra.current.text3)
        }
        Icon(Icons.chev, null, Modifier.size(20.dp), tint = LocalExtra.current.text3)
    }
}

@Composable
fun ArchiveList(vm: Seimei) {
    val close = {
        vm.archOpen = false
        vm.archQuery = ""
    }
    val gesture = predictiveBack(onBack = close)
    val all = remember(vm.allWorkers, vm.workers, vm.sessions, vm.seen) { archivedAgents(vm) }
    val q = vm.archQuery.trim().lowercase()
    val hits = remember(all, q) { if (q.isEmpty()) all else all.filter { a -> a.find.any { it.lowercase().contains(q) } } }
    LazyColumn(Modifier.fillMaxSize().then(gesture), contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp)) {
        item("ahead") {
            Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(close, Modifier.size(48.dp)) { Icon(Icons.back, "Back to agents", Modifier.size(22.dp)) }
                Text("Archived", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                Text(if (q.isEmpty()) "${all.size}" else "${hits.size} of ${all.size}",
                    style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = "tnum"), color = LocalExtra.current.text3,
                    modifier = Modifier.padding(end = 8.dp))
            }
        }
        item("search") {
            TextField(vm.archQuery, { vm.archQuery = it }, Modifier.fillMaxWidth().padding(top = 4.dp, bottom = 8.dp), singleLine = true,
                placeholder = { Text("Search") },
                leadingIcon = { Icon(Icons.search, null, Modifier.size(20.dp)) },
                trailingIcon = { if (vm.archQuery.isNotEmpty()) IconButton({ vm.archQuery = "" }) { Icon(Icons.close, "Clear search", Modifier.size(18.dp)) } },
                shape = RoundedCornerShape(24.dp), colors = fieldColors())
        }
        if (hits.isEmpty()) item("none") {
            Text(if (q.isEmpty()) "Nothing archived. Idle ones move here after 12 hours." else "No matches",
                Modifier.fillMaxWidth().padding(32.dp), color = LocalExtra.current.text3, style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
        }
        itemsIndexed(hits, key = { _, it -> "arch-${it.kind}-${it.id}" }) { i, a ->
            val shape = segment(i, hits.size)
            SwipeToArchive(a, vm, shape) { AgentRow(a, q, shape = shape, gap = false) { vm.open(a) } }
        }
    }
}

val LocalExtraText3: Color @Composable get() = LocalTokens.current.text3

fun Seimei.open(a: Agent) = when (a.kind) {
    "worker" -> openWorker(a.id)
    "thread" -> openThread(a.id)
    else -> openSession(a.id.toLong())
}

@Composable
fun GroupTitle(title: String, color: Color) =
    Text(title, color = color, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 16.dp, top = 20.dp, bottom = 8.dp).semantics { heading() })

/** A row's corners in a segmented group: big outer ones on the group's ends, small ones between the rows. */
fun segment(i: Int, n: Int, outer: Dp = 20.dp, inner: Dp = 4.dp): Shape =
    RoundedCornerShape(if (i == 0) outer else inner, if (i == 0) outer else inner, if (i == n - 1) outer else inner, if (i == n - 1) outer else inner)

/** The user turned animations off (Remove animations, or animator duration scale 0): motion goes, states stay. */
@Composable
fun reducedMotion(): Boolean {
    val ctx = LocalContext.current
    val state = LocalLifecycleOwner.current.lifecycle.currentStateAsState().value
    return remember(state) {
        android.provider.Settings.Global.getFloat(ctx.contentResolver, android.provider.Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f
    }
}

private val SPRING_K = floatArrayOf(0f, .103f, .3f, .506f, .684f, .817f, .907f, .962f, .994f, 1.009f, 1.014f, 1.014f, 1.012f, 1.008f, 1.006f, 1.003f, 1f)

/** The expressive spatial spring as an easing, the same linear() fit as the web's --spring. */
val SpringEasing = Easing { t ->
    val x = t * (SPRING_K.size - 1)
    val i = x.toInt().coerceAtMost(SPRING_K.size - 2)
    SPRING_K[i] + (SPRING_K[i + 1] - SPRING_K[i]) * (x - i)
}

/** A tile in its owner's identity shape, as on the web (style.css).
 * A working one morphs between that shape and the soft burst and turns slowly in the draw phase. */
@Composable
fun ShapeTile(name: String, size: Dp, bg: Color, working: Boolean = false, content: @Composable () -> Unit) {
    val shapeName = remember(name) { shapeOf(name) }
    val started = LocalLifecycleOwner.current.lifecycle.currentStateAsState().value.isAtLeast(Lifecycle.State.STARTED)
    if (!working || !started || !LocalTabVisible.current || reducedMotion()) {
        Box(Modifier.size(size).clip(shape(shapeName)).background(bg), contentAlignment = Alignment.Center) { content() }
        return
    }
    val me = SHAPES.getValue(shapeName)
    val burst = SHAPES.getValue("soft-burst")
    val phase = remember(name) { phaseOf(name) }
    val run = rememberInfiniteTransition("tile")
    // The morph goes there and back on the spring (2.4 s each way), started at the name's phase.
    val clock = run.animateFloat(0f, 4800f, infiniteRepeatable(tween(4800, easing = LinearEasing)), "morph")
    val turn = run.animateFloat(0f, 360f, infiniteRepeatable(tween(9000, easing = LinearEasing)), "turn")
    val path = remember { Path() }
    Box(
        Modifier.size(size).preferredFrameRate(FrameRateCategory.Normal).graphicsLayer().drawBehind {
            val at = (clock.value + phase) % 4800f
            val t = SpringEasing.transform(if (at < 2400f) at / 2400f else (4800f - at) / 2400f)
            writePolyPath(path, me, burst, t, this.size.width, this.size.height)
            rotate(turn.value) { drawPath(path, bg) }
        },
        contentAlignment = Alignment.Center,
    ) { content() }
}

@Composable
fun AgentTile(a: Agent) {
    val t = LocalTokens.current
    val cs = MaterialTheme.colorScheme
    // A live one wears its identity shape (a working one morphs it, with a centered upright glyph); finished ones are circles.
    if (a.state != "done") {
        val (bg, color) = when (a.state) {
            "ask" -> t.warn to t.onWarn
            "work" -> cs.primary to cs.onPrimary
            "idle" -> t.containerHighest to (if (a.bad) cs.error else LocalExtra.current.text2)
            else -> cs.surfaceContainerHigh to (if (a.bad) cs.error else LocalExtra.current.text2)
        }
        ShapeTile(a.name, 44.dp, bg, a.state == "work") {
            val icon = when (a.state) {
                "ask" -> Icons.question
                "work" -> a.icon ?: if (a.kind == "session") Icons.bash else Icons.spark
                "idle" -> a.icon ?: Icons.clock
                else -> null
            }
            if (icon != null) Icon(icon, null, Modifier.size(20.dp), tint = color)
        }
        return
    }
    val glyph = when {
        a.bad -> Icons.alert
        a.end == "stopped" -> Icons.stopped
        a.end == "interrupted" -> Icons.restarted
        else -> Icons.check
    }
    Box(Modifier.size(44.dp).clip(CircleShape).background(cs.surfaceContainerHigh), contentAlignment = Alignment.Center) {
        Icon(glyph, null, Modifier.size(20.dp), tint = if (a.bad) cs.error else LocalExtra.current.text2)
    }
}

/** Leaf relative timestamp so list screens do not recompose every 30s; adapts cadence by age and stops at 24h. */
@Composable
fun RelativeTimeText(
    since: Double,
    done: Boolean,
    style: androidx.compose.ui.text.TextStyle,
    color: Color,
    fontWeight: FontWeight? = null,
) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val label by produceState(if (done) whenText(since) else short(since), since, done, lifecycle) {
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
    Text(label, style = style, color = color, fontWeight = fontWeight)
}

@Composable
fun AgentRow(a: Agent, query: String = "", shape: Shape = RoundedCornerShape(20.dp), gap: Boolean = true, onClick: () -> Unit) {
    val t = LocalTokens.current
    val cs = MaterialTheme.colorScheme
    val ask = a.state == "ask"
    Column {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 64.dp).clip(shape)
            .background(if (ask) t.warnContainer else if (a.state == "done") cs.surfaceContainer.copy(alpha = .55f).compositeOver(cs.surfaceContainerLow) else cs.surfaceContainer)
            .clickable(onClick = onClick)
            .padding(start = 10.dp, end = 16.dp, top = if (ask) 12.dp else 10.dp, bottom = if (ask) 12.dp else 10.dp),
        verticalAlignment = if (ask) Alignment.Top else Alignment.CenterVertically,
    ) {
        AgentTile(a)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                // Name and tag take the room left of the time, so the time lines up at the right edge.
                Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                    // Who asks has an emphasized name
                    Text(a.name, style = MaterialTheme.typography.bodyLarge, fontWeight = if (ask) FontWeight.Bold else FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        color = if (ask) t.onWarnContainer else if (a.state == "done" || a.archived) LocalExtra.current.text2 else Color.Unspecified, modifier = Modifier.weight(1f, fill = false))
                    // A thread that went to seimei says so
                    if (a.sent > 0) Text("Sent", Modifier.padding(start = 8.dp).clip(RoundedCornerShape(8.dp)).background(cs.secondaryContainer)
                        .padding(horizontal = 6.dp, vertical = 1.dp), style = MaterialTheme.typography.labelSmall,
                        color = cs.onSecondaryContainer)
                    if (a.quiet) Text("Quiet", Modifier.padding(start = 8.dp).clip(RoundedCornerShape(8.dp)).background(cs.surfaceContainerHigh)
                        .padding(horizontal = 6.dp, vertical = 1.dp), style = MaterialTheme.typography.labelSmall,
                        color = LocalExtra.current.text2)
                }
                Spacer(Modifier.width(8.dp))
                // New since you looked: the time in primary, no dot
                RelativeTimeText(
                    since = a.since,
                    done = a.state == "done",
                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                    color = if (a.fresh) cs.primary else if (ask) t.onWarnContainer.copy(alpha = .8f) else LocalExtra.current.text3,
                    fontWeight = if (a.fresh) FontWeight.Medium else null,
                )
            }
            Spacer(Modifier.height(3.dp))
            // One paragraph, the project inline, so a wrapped question starts its second line at the edge
            val (line, at) = searchLine(a, query)
            val mark = MaterialTheme.colorScheme.primary.copy(alpha = .3f)
            Text(buildAnnotatedString {
                if (a.project.isNotEmpty() && a.project != a.name) withStyle(SpanStyle(fontWeight = FontWeight.Medium,
                    color = if (ask) t.onWarnContainer else LocalExtra.current.text2)) { append("${a.project} · ") }
                val start = length
                append(line)
                if (at >= 0) addStyle(SpanStyle(background = mark), start + at, start + at + query.length)
            }, style = MaterialTheme.typography.bodyMedium, maxLines = if (ask) 2 else 1, overflow = TextOverflow.Ellipsis,
                color = when (a.state) { "ask" -> t.onWarnContainer; "work" -> cs.onSurface; else -> LocalExtra.current.text3 })
        }
    }
    if (gap) Spacer(Modifier.height(2.dp))
    }
}

// ---------- the page of one agent ----------

@Composable
fun ContextRing(pct: Int?, onClick: () -> Unit) {
    val n = (pct ?: 0).coerceIn(0, 100)
    val track = MaterialTheme.colorScheme.surfaceContainerHighest
    val fill = if (n >= 80) PEACH else LocalExtra.current.text3
    Box(
        Modifier.size(48.dp).clip(CircleShape).clickable(onClick = onClick)
            .semantics { contentDescription = if (pct == null) "Details" else "Context $n% used" },
        contentAlignment = Alignment.Center,
    ) {
        // No context figure yet: an info icon, not an empty track that reads as a spinner.
        if (pct == null) {
            Icon(Icons.info, null, Modifier.size(22.dp), tint = LocalExtra.current.text2)
            return@Box
        }
        Canvas(Modifier.size(32.dp)) {
            val w = 3.dp.toPx()
            val r = Size(size.width - w, size.height - w)
            drawArc(track, 0f, 360f, false, Offset(w / 2, w / 2), r, style = Stroke(w))
            drawArc(fill, -90f, 360f * n / 100, false, Offset(w / 2, w / 2), r, style = Stroke(w, cap = StrokeCap.Round))
        }
        Text("$n", style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"), fontWeight = FontWeight.SemiBold, color = LocalExtra.current.text2)
    }
}

private fun sessionStoppable(pg: Page): Boolean =
    pg.kind == "session" && pg.row.str("status") == "busy" &&
        if (pg.row.has("stoppable")) pg.row.optBoolean("stoppable") else (pg.reach == null || pg.row.str("kind") == "dsh")

/** Why the composer cannot type into this session, or null. */
fun blocked(pg: Page): String? {
    if (pg.kind == "worker") return null
    if (pg.kind == "thread") return if (pg.row.str("shikigami").isNotEmpty()) "Now a shikigami" else null
    val ask = pg.ask
    // Without the terminal a message still goes through seimei (SendMessage), an answer does not.
    pg.reach?.let { if (pg.via !in setOf("seimei", "job") || ask != null) return if (ask != null) "Answer on the server" else it }
    if (ask != null && !ask.optBoolean("answerable")) return "Answer on the server"
    if (pg.row.str("status") == "waiting" && ask == null) return "${pg.row.str("waiting_text").ifEmpty { "Waiting on the server" }}. Answer it there."
    return null
}

@Composable
fun AgentPage(vm: Seimei, pg: Page) {
    // The details toggle is a state change, not a screen: a plain handler
    BackHandler(enabled = pg.details) { pg.details = false }
    val gesture = predictiveBack(!pg.details) { vm.closePage() }
    val cs = MaterialTheme.colorScheme
    val thread = pg.kind == "thread"
    val draft = thread && pg.id.isEmpty()
    val a = when (pg.kind) {
        "worker" -> fromWorker(pg.row)
        "thread" -> fromThread(pg.row)
        else -> fromSession(pg.row, vm.seen)
    }
    var zoom by remember { mutableStateOf<String?>(null) }
    var sending by remember { mutableStateOf(false) }
    var confirmHandoff by remember { mutableStateOf(false) }
    if (sending) SendSheet(vm, pg) { sending = false }
    if (confirmHandoff) {
        val isWorker = pg.kind == "worker"
        AlertDialog(
            onDismissRequest = { confirmHandoff = false },
            title = { Text(if (isWorker) "Take over ${a.name}?" else "Hand off ${a.name}?") },
            text = {
                Text(if (isWorker) "Moves ${a.name} to your own terminal session and closes this page."
                    else "Creates an approval card in Chat to hand ${a.name} off to ${vm.brand}.")
            },
            confirmButton = {
                Button({
                    confirmHandoff = false
                    vm.handoff(pg)
                }) { Text(if (isWorker) "Take over" else "Hand off") }
            },
            dismissButton = { TextButton({ confirmHandoff = false }) { Text("Cancel") } },
        )
    }
    @OptIn(ExperimentalLayoutApi::class)
    val imeVisible = WindowInsets.isImeVisible
    Surface(Modifier.fillMaxSize().then(gesture), color = cs.surface) {
        Column(Modifier.fillMaxSize().statusBarsPadding().imePadding().then(if (!imeVisible) Modifier.navigationBarsPadding() else Modifier)) {
            Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).padding(start = 4.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(vm::closePage, Modifier.size(48.dp)) {
                    if (thread && vm.unread > 0) {
                        BadgedBox(badge = {
                            Badge(containerColor = cs.primary, contentColor = cs.onPrimary) {
                                Text(if (vm.unread > 99) "99+" else "${vm.unread}",
                                    style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"))
                            }
                        }) {
                            Icon(Icons.back, "Back, ${vm.unread} unread in chat", Modifier.size(22.dp))
                        }
                    } else {
                        Icon(Icons.back, "Back", Modifier.size(22.dp))
                    }
                }
                Column(Modifier.weight(1f)) {
                    // The name at 22, then the project (text-2, medium) and the state in its colour, at 12
                    Text(if (draft) "New side thread" else a.name, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (thread) {
                        val word = if (draft) "New" else if (a.state == "work") "Working" else if (pg.row.str("shikigami").isNotEmpty()) "Shikigami" else "Idle"
                        Text(listOf(pg.row.str("model"), word).filter { it.isNotEmpty() }.joinToString(" · "), Modifier.padding(top = 2.dp),
                            style = MaterialTheme.typography.labelMedium, maxLines = 1,
                            color = if (a.state == "work") cs.primary else LocalExtra.current.text3)
                    } else Row(Modifier.padding(top = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                        if (a.project.isNotEmpty() && a.project != a.name) {
                            Text(
                                a.project,
                                Modifier.weight(1f, fill = false),
                                style = MaterialTheme.typography.labelMedium,
                                color = LocalExtra.current.text2,
                                fontWeight = FontWeight.Medium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(" · ", style = MaterialTheme.typography.labelMedium, color = LocalExtra.current.text3)
                        }
                        val word = when (a.state) {
                            "ask" -> "Needs you"
                            "work" -> "Working"
                            "idle" -> "Idle"
                            else -> stateText(pg.row)
                        }
                        val ago = short(a.since)
                        val base = if (a.state == "done" || ago == "now") word else "$word · $ago"
                        Text(if (a.quiet) "$base · quiet" else base,
                            style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                            color = when (a.state) { "ask" -> PEACH; "work" -> cs.primary; else -> LocalExtra.current.text3 },
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                // Confirmed handoff between seimei and the user.
                val canHand = if (pg.kind == "worker") pg.row.optBoolean("started", true) && pg.row.str("state") !in setOf("released", "starting")
                    else pg.row.opt("adoptable") as? Boolean ?: (pg.row.str("kind") in setOf("interactive", "background"))
                // A thread's Share: once it has said something, while it is not a shikigami
                if (thread && !draft && pg.row.str("shikigami").isEmpty() && pg.items.any { it is Item.Msg && it.role == "assistant" })
                    FilledTonalButton({ sending = true }, Modifier.heightIn(min = 48.dp).semantics { contentDescription = "Send to ${vm.brand}" },
                        contentPadding = PaddingValues(horizontal = 16.dp)) {
                        Text("Share", style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Medium, maxLines = 1)
                    }
                if (!thread && canHand) FilledTonalButton({ confirmHandoff = true }, Modifier.heightIn(min = 48.dp)
                    .semantics { contentDescription = if (pg.kind == "worker") "Take over ${a.name}" else "Hand ${a.name} off to ${vm.brand}" },
                    contentPadding = PaddingValues(horizontal = 16.dp)) {
                    Text(if (pg.kind == "worker") "Take over" else "Hand off", style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Medium, maxLines = 1)
                }
                Spacer(Modifier.width(8.dp))
                if (!draft) ContextRing(a.context) { pg.details = true }
            }
            if (thread && pg.row.str("shikigami").isNotEmpty()) Row(
                Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 4.dp).clip(RoundedCornerShape(16.dp))
                    .background(cs.surfaceContainer).padding(start = 14.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.check, null, Modifier.size(20.dp), tint = LocalExtra.current.text3)
                Spacer(Modifier.width(12.dp))
                Text("Became a shikigami", Modifier.weight(1f).padding(vertical = 6.dp), fontSize = 14.sp, lineHeight = 19.sp, color = LocalExtra.current.text2)
                TextButton({ vm.openWorker(pg.row.str("shikigami")) }) { Text("Open") }
            } else if (a.archived) Row(
                Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 4.dp).clip(RoundedCornerShape(16.dp))
                    .background(cs.surfaceContainer).padding(start = 14.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.shelf, null, Modifier.size(20.dp), tint = LocalExtra.current.text3)
                Spacer(Modifier.width(12.dp))
                Text(if (pg.kind != "session") "Archived. A message brings it back." else "Archived, still running",
                    Modifier.weight(1f).padding(vertical = 6.dp), fontSize = 14.sp, lineHeight = 19.sp, color = LocalExtra.current.text2)
                TextButton({ vm.setArchived(a, false) }) { Text("Unarchive") }
            }
            // Rows added below keep the first visible row in place, so follow is judged only while the list scrolls.
            val list = rememberLazyListState()
            val scope = rememberCoroutineScope()
            var follow by remember { mutableStateOf(true) }
            LaunchedEffect(list) {
                snapshotFlow { Triple(list.isScrollInProgress, list.firstVisibleItemIndex, list.firstVisibleItemScrollOffset) }
                    .collect { (moving, i, off) -> if (moving) follow = i == 0 && off < 160 }
            }
            val rows = pg.items.asReversed()
            LaunchedEffect(pg.items.lastOrNull()?.key, pg.sent.size, pg.ask?.str("tool_id"), pg.live?.str("tool_id")) {
                if (follow) {
                    list.scrollToItem(0)
                    follow = true
                }
            }
            Box(Modifier.weight(1f).fillMaxWidth()) {
                LazyColumn(
                    Modifier.fillMaxSize(), state = list, reverseLayout = true,
                    // A short thread sits on the composer, as a chat does
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Bottom),
                ) {
                    pg.ask?.let { ask -> item("ask-${ask.str("tool_id")}") { QuestionCard(vm, pg, ask) } }
                    if (pg.kind == "worker" && pg.row.str("state") == "asking" && pg.row.str("question").isNotEmpty()) item("wask") {
                        QuestionCard(vm, pg, JSONObject().put("text", pg.row.str("question")))
                    }
                    items(pg.sent.asReversed(), key = { "p" + it.cid }) { PendingMsg(it, vm) }
                    items(rows, key = { it.key }, contentType = { it::class }) { Row(it, vm, pg.live) { f -> zoom = f } }
                    if (rows.isEmpty() && pg.sent.isEmpty() && !draft) item("empty") { NotePill("Nothing yet", "") }
                }
                if (!follow) {
                    Row(
                        Modifier.align(Alignment.BottomEnd).padding(16.dp).height(48.dp)
                            .shadow(3.dp, RoundedCornerShape(16.dp)).clip(RoundedCornerShape(16.dp))
                            .background(cs.secondaryContainer)
                            .clickable {
                                scope.launch {
                                    list.animateScrollToItem(0)
                                    follow = true
                                }
                            }
                            .semantics(mergeDescendants = true) { contentDescription = "Jump to latest" }
                            .padding(start = 14.dp, end = 18.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(Icons.down, null, Modifier.size(20.dp), tint = cs.onSecondaryContainer)
                        Text("Latest", style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Medium, color = cs.onSecondaryContainer)
                    }
                }
            }
            PageComposer(vm, pg, a)
        }
    }
    if (pg.details) if (thread) ThreadDetails(vm, pg) else Details(vm, pg)
    zoom?.let { Zoom(vm, it) { zoom = null } }
}

@Composable
fun QuestionCard(vm: Seimei, pg: Page, ask: JSONObject) {
    val q = ask.optJSONArray("questions")?.optJSONObject(0)
    val canTap = ask.optBoolean("answerable") && pg.reach == null
    // Survives rotation; after a send the options unlock again in 10 s if the same question is still open.
    var picked by rememberSaveable(ask.str("tool_id")) { mutableStateOf(0) }
    var sentAt by rememberSaveable(ask.str("tool_id")) { mutableStateOf(0L) }
    LaunchedEffect(sentAt) {
        if (sentAt > 0) {
            delay(maxOf(0L, 10_000 - (System.currentTimeMillis() - sentAt)))
            picked = 0
            sentAt = 0
        }
    }
    val tk = LocalTokens.current
    // The warm card of a decision: the question glyph on a warn tile, the question, the options a segmented list
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(28.dp)).background(tk.warnContainer).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(verticalAlignment = Alignment.Top) {
            Box(Modifier.size(40.dp).clip(RoundedCornerShape(12.dp)).background(tk.warn), contentAlignment = Alignment.Center) {
                Icon(Icons.question, null, Modifier.size(18.dp), tint = tk.onWarn)
            }
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(q?.str("question") ?: ask.str("text").ifEmpty { "A question" }, fontSize = 16.sp, lineHeight = 24.sp,
                    fontWeight = FontWeight.Medium, color = tk.onWarnContainer, modifier = Modifier.semantics { heading() })
            }
        }
        if (q != null && pg.reach == null) Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            val opts = q.optJSONArray("options").objects()
            for ((i, o) in opts.withIndex()) {
                val n = i + 1
                val sh = segment(i, opts.size, 12.dp, 4.dp)
                Column(
                    Modifier.fillMaxWidth().heightIn(min = 56.dp).clip(sh)
                        .background(tk.warn.copy(alpha = .10f).compositeOver(tk.warnContainer))
                        .then(if (picked == n) Modifier.border(2.dp, MaterialTheme.colorScheme.primary, sh) else Modifier)
                        .clickable(enabled = canTap && picked == 0) {
                            picked = n
                            vm.pageAnswer(n) { ok -> if (ok) sentAt = System.currentTimeMillis() else picked = 0 }
                        }
                        .padding(horizontal = 14.dp, vertical = 12.dp)
                        .alpha(if (canTap || picked == n) 1f else .7f),
                    verticalArrangement = Arrangement.spacedBy(3.dp, Alignment.CenterVertically),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(o.str("label"), fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = tk.onWarnContainer, modifier = Modifier.weight(1f))
                        if (picked == n && sentAt > 0) Text("Sent", fontSize = 12.sp, color = MaterialTheme.colorScheme.primary)
                    }
                    if (o.str("description").isNotEmpty()) Text(o.str("description"), fontSize = 12.sp, lineHeight = 16.sp, color = tk.onWarnContainer.copy(alpha = .82f))
                }
            }
        }
        if (q != null && !canTap) Text("Answer on the server", fontSize = 12.sp, color = tk.onWarnContainer.copy(alpha = .82f), modifier = Modifier.padding(horizontal = 4.dp))
    }
}

@Composable
fun PageComposer(vm: Seimei, pg: Page, a: Agent) {
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(Seimei.MAX_FILES)) { vm.pageAttach(it) }
    val pickFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { vm.pageAttach(it) }
    var menu by remember { mutableStateOf(false) }
    val cs = MaterialTheme.colorScheme
    val why = blocked(pg)
    Column(Modifier.fillMaxWidth().onSizeChanged { vm.pageBarPx = it.height }.padding(start = 12.dp, end = 12.dp, bottom = 12.dp)) {
        val note = pg.note ?: why
        if (note != null) Text(note, fontSize = 13.sp, color = if (pg.note != null) cs.error else LocalExtra.current.text3,
            modifier = Modifier.padding(start = 4.dp, end = 4.dp, bottom = 8.dp))
        // A draft thread about a message of seimei's shows which one
        val quote = pg.row.optJSONObject("quote")?.str("text")?.takeIf { pg.kind == "thread" && pg.id.isEmpty() && it.isNotEmpty() }
        if (quote != null) Row(Modifier.padding(start = 4.dp, end = 4.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.reply, null, Modifier.size(16.dp), tint = LocalExtra.current.text3)
            Spacer(Modifier.width(8.dp))
            Text(anchorText(quote), fontSize = 13.sp, color = LocalExtra.current.text3, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (pg.files.isNotEmpty()) Row(Modifier.padding(bottom = 8.dp).sideScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (d in pg.files) Box(Modifier.clip(RoundedCornerShape(12.dp))) {
                val preview = d.preview
                if (preview != null) Box(Modifier.size(64.dp), contentAlignment = Alignment.Center) {
                    Image(preview, d.name, Modifier.fillMaxSize().alpha(if (d.uploading) .55f else 1f),
                        contentScale = ContentScale.Crop)
                    if (d.uploading) Loader(20.dp, contained = false)
                    if (d.gif) GifBadge(Modifier.align(Alignment.BottomStart).padding(4.dp))
                } else Row(
                    Modifier.height(64.dp).widthIn(max = 200.dp).background(cs.surfaceContainerHigh)
                        .padding(start = 12.dp, end = 30.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (d.uploading) Loader(20.dp, contained = false)
                    else Icon(Icons.doc, null, Modifier.size(20.dp), tint = LocalExtra.current.text2)
                    Spacer(Modifier.width(8.dp))
                    Text(d.name, style = MaterialTheme.typography.bodySmall, color = LocalExtra.current.text2, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                // A 48dp touch area in the corner around the small visible circle.
                Box(Modifier.align(Alignment.TopEnd).size(48.dp).clip(RoundedCornerShape(topEnd = 12.dp, bottomStart = 12.dp))
                    .clickable { vm.pageDetach(d) }, contentAlignment = Alignment.TopEnd) {
                    Box(Modifier.padding(2.dp).size(22.dp).clip(CircleShape).background(Color.Black.copy(alpha = .6f)), contentAlignment = Alignment.Center) {
                        Icon(Icons.close, "Remove ${d.name}", Modifier.size(12.dp), tint = Color.White)
                    }
                }
            }
        }
        Row(verticalAlignment = Alignment.Bottom) {
            val name = if (a.name.length > 22) a.name.take(21).trim() + "…" else a.name
            val x = LocalTokens.current
            val asking = pg.ask != null || (pg.kind == "worker" && pg.row.str("state") == "asking")
            val d = vm.dictation
            // The 52 pill of the chat's composer, the attach button inside it
            if (d.state == Dictation.State.RECORDING && d.target == pg.chatKey) RecordingBar(d, pg.draft, Modifier.weight(1f))
            else Row(Modifier.weight(1f).heightIn(min = 52.dp).clip(RoundedCornerShape(26.dp)).background(cs.surfaceContainerHigh),
                verticalAlignment = Alignment.Bottom) {
                Box(Modifier.padding(start = 4.dp, bottom = 2.dp)) {
                    IconButton({ menu = true }, Modifier.size(48.dp), enabled = why == null) {
                        Icon(Icons.attach, "Attach photos or files", Modifier.size(22.dp), tint = x.text3)
                    }
                    DropdownMenu(menu, { menu = false }) {
                        DropdownMenuItem({ Text("Photos") }, {
                            menu = false
                            pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                        }, leadingIcon = { Icon(Icons.photo, null) })
                        DropdownMenuItem({ Text("Files") }, {
                            menu = false
                            pickFiles.launch(arrayOf("*/*"))
                        }, leadingIcon = { Icon(Icons.doc, null) })
                    }
                }
                val hint = when {
                    pg.kind == "thread" && pg.id.isEmpty() -> "Ask on the side"
                    why != null -> if (pg.kind == "thread") why else "Can't reply from here right now"
                    asking -> "Your answer"
                    else -> "Message $name"
                }
                DraftField(pg.draft, { pg.draft = it }, hint, pg.chatKey, d,
                    Modifier.weight(1f).padding(start = 8.dp, end = if (vm.asrOn) 0.dp else 16.dp, top = 15.dp, bottom = 15.dp),
                    maxLines = 6, enabled = why == null,
                    onReceiveContent = { uris, mime, hold -> vm.pageAttach(uris, mime, hold) })
                if (vm.asrOn) MicSlot(d, pg.chatKey, enabled = why == null) { vm.asrHint(pg.chatKey, pg.draft) }
            }
            Spacer(Modifier.width(8.dp))
            val typing = pg.draft.isNotBlank() || pg.files.isNotEmpty()
            // Asking: the answer goes through Send; Stop is in the details sheet.
            val runs = when (pg.kind) {
                "thread" -> pg.row.str("state") in setOf("running", "starting")
                "worker" -> pg.row.str("state") in ACTIVE && pg.row.str("state") != "asking"
                "session" -> sessionStoppable(pg)
                else -> false
            }
            LaunchedEffect(runs) { if (!runs) pg.stopping = false }
            LaunchedEffect(pg.stopping) {
                if (pg.stopping) {
                    delay(3000)
                    pg.stopping = false
                }
            }
            if (runs && !typing) {
                // The square Stop: 16 corners on primary-container
                Box(Modifier.size(52.dp).clip(RoundedCornerShape(16.dp))
                    .background(if (pg.stopping) cs.onSurface.copy(alpha = .12f) else cs.primaryContainer)
                    .clickable(enabled = !pg.stopping, onClickLabel = if (pg.stopping) "Stopping" else "Stop") {
                        pg.stopping = true
                        vm.workerStop(pg.id, pg.kind) { pg.stopping = false }
                    }
                    .semantics { contentDescription = if (pg.stopping) "Stopping" else "Stop" },
                    contentAlignment = Alignment.Center) {
                    Box(Modifier.size(14.dp).clip(RoundedCornerShape(4.dp))
                        .background(if (pg.stopping) cs.onSurface.copy(alpha = .38f) else cs.onPrimaryContainer))
                }
            } else {
                FilledIconButton(vm::pageSend, Modifier.size(52.dp), enabled = typing && why == null) {
                    Icon(Icons.send, "Send", Modifier.size(20.dp))
                }
            }
        }
    }
}

@Composable
fun Fact(key: String, value: String, mono: Boolean = false) {
    if (value.isEmpty()) return
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp)) {
        Text(key, style = MaterialTheme.typography.bodyMedium, color = LocalExtra.current.text3, modifier = Modifier.width(104.dp))
        Text(value,
            style = (if (mono) MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace) else MaterialTheme.typography.bodyMedium)
                .copy(fontFeatureSettings = "tnum"))
    }
}

/** A tappable fact: model, effort and permissions of a live shikigami open the Change sheet. */
@Composable
fun TuneFact(key: String, value: String, shape: Shape = RoundedCornerShape(14.dp), onClick: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(shape).background(cs.surfaceContainerHigh).clickable(onClick = onClick)
        .padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(key, style = MaterialTheme.typography.bodyMedium, color = LocalExtra.current.text3, modifier = Modifier.width(104.dp))
        Text(value.ifEmpty { "default" }, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
        Icon(Icons.chev, null, Modifier.size(18.dp), tint = LocalExtra.current.text3)
    }
}

val EFFORTS = listOf("low", "medium", "high", "xhigh", "max")
val MODELS = listOf("opus", "sonnet", "haiku")
val MODE_LABEL = mapOf("plan" to "Plan first", "default" to "Ask first", "acceptEdits" to "Allow edits", "auto" to "Auto",
    "dontAsk" to "Allowed only", "bypassPermissions" to "Bypass")
val MODE_NOTE = mapOf("acceptEdits" to "Commands still ask", "auto" to "Agent decides", "dontAsk" to "Never asks",
    "bypassPermissions" to "Deny rules still apply")

data class HarnessCaps(
    val models: List<String>?,
    val effort: Boolean,
    val efforts: List<String> = if (effort) EFFORTS else emptyList(),
    val label: String = "",
)

data class ParsedHarnesses(
    val map: Map<String, HarnessCaps>,
    val default: String,
    val thread: String = default,
)

private fun org.json.JSONArray?.strList(): List<String> =
    if (this == null) emptyList() else (0 until length()).mapNotNull { optString(it).takeIf(String::isNotEmpty) }

private fun parseHarnessObj(id: String, v: JSONObject): HarnessCaps {
    val models = v.optJSONArray("models")?.strList()
    val efforts = v.optJSONArray("efforts")?.strList()
    val effort = when {
        efforts != null -> efforts.isNotEmpty()
        v.has("effort") -> v.optBoolean("effort", true)
        v.has("supports_effort") -> v.optBoolean("supports_effort", true)
        else -> true
    }
    return HarnessCaps(models, effort, efforts ?: if (effort) EFFORTS else emptyList(), v.str("label").ifEmpty { id })
}

fun parseHarnesses(hello: JSONObject?): ParsedHarnesses {
    if (hello == null) return ParsedHarnesses(emptyMap(), "", "")
    val raw = hello.optJSONObject("harnesses")
    if (raw != null) {
        val def = raw.str("default").ifEmpty { hello.str("default_harness") }.ifEmpty { hello.str("harness") }
        val thread = raw.str("thread").ifEmpty { def }
        val out = linkedMapOf<String, HarnessCaps>()
        val items = raw.optJSONArray("items")
        if (items != null && items.length() > 0) {
            for (i in 0 until items.length()) {
                val v = items.optJSONObject(i) ?: continue
                val id = v.str("id").removePrefix("acp:")
                if (id.isNotEmpty()) out[id] = parseHarnessObj(id, v)
            }
        } else {
            val list = raw.optJSONObject("list") ?: raw
            for (k in list.keys()) {
                val v = list.optJSONObject(k) ?: continue
                val id = k.removePrefix("acp:")
                out[id] = parseHarnessObj(id, v)
            }
        }
        return ParsedHarnesses(out, def, thread)
    }
    val def = hello.str("default_harness").ifEmpty { hello.str("harness") }
    val top = hello.optJSONArray("models").strList()
    return ParsedHarnesses(
        if (top.isNotEmpty()) mapOf("default" to HarnessCaps(top, true, EFFORTS)) else emptyMap(),
        def,
        def,
    )
}

private fun lookupHarness(map: Map<String, HarnessCaps>, raw: String): HarnessCaps? {
    val id = raw.trim().removePrefix("acp:")
    if (id.isEmpty()) return null
    return map[id] ?: map[raw.trim()]
}

private fun harnessEntry(row: JSONObject, map: Map<String, HarnessCaps>, fallback: String): HarnessCaps? {
    if (map.isEmpty()) return null
    val model = row.str("model")
    lookupHarness(map, row.str("harness"))?.let { return it }
    if (model.isNotEmpty()) map.values.firstOrNull { it.models != null && model in it.models }?.let { return it }
    return lookupHarness(map, fallback) ?: map["default"] ?: map.values.firstOrNull()
}

fun harnessModels(row: JSONObject, map: Map<String, HarnessCaps>, fallback: String = ""): List<String> {
    val inline = row.optJSONArray("models").strList()
    if (inline.isNotEmpty()) return inline
    val entry = harnessEntry(row, map, fallback)
    val base = if (entry?.models != null) {
        if (entry.models.isEmpty()) return emptyList()
        entry.models.toMutableList()
    } else {
        MODELS.toMutableList()
    }
    val model = row.str("model")
    if (model.isNotEmpty() && model !in base) base.add(0, model)
    return base
}

fun harnessEfforts(row: JSONObject, map: Map<String, HarnessCaps>, fallback: String = ""): List<String> {
    if (row.has("effort_supported") && !row.optBoolean("effort_supported", true)) return emptyList()
    if (row.has("supports_effort") && !row.optBoolean("supports_effort", true)) return emptyList()
    row.optJSONArray("efforts")?.let { return it.strList() }
    val entry = harnessEntry(row, map, fallback) ?: return EFFORTS
    return if (entry.effort) entry.efforts.ifEmpty { EFFORTS } else emptyList()
}

private fun pillLabel(v: String): String = when (v) {
    "medium" -> "Med"
    "xhigh" -> "XHigh"
    else -> v.cap()
}

@Composable
fun Pills(values: List<String>, on: String, pick: (String) -> Unit) {
    ConnectedButtonGroup(values.map { it to pillLabel(it) }, on, pick)
}

/** One sheet for effort, model and permissions: only the user changes these here (seimei's tune tool does effort and model). */
@Composable
fun ChangeSheet(vm: Seimei, pg: Page, done: () -> Unit) {
    val r = pg.row
    val cs = MaterialTheme.colorScheme
    val scope = rememberCoroutineScope()
    val models = vm.modelsFor(r)
    val efforts = vm.effortsFor(r)
    val effortNow = r.str("effort_next").ifEmpty { r.str("effort") }.ifEmpty { r.str("effort_now") }
    var effort by remember { mutableStateOf(effortNow.ifEmpty { "high" }) }
    var model by remember { mutableStateOf(r.str("model")) }
    var mode by remember { mutableStateOf(r.str("mode")) }
    var sending by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    if (efforts.isNotEmpty()) {
        Text("Effort", style = MaterialTheme.typography.labelLarge, color = LocalExtra.current.text3)
        Pills(efforts, effort) { effort = it }
    }
    if (models.isNotEmpty()) {
        Text("Model", style = MaterialTheme.typography.labelLarge, color = LocalExtra.current.text3)
        Pills(models, model) { model = it }
    }
    Text("From its next turn. A new model rebuilds the cache once.",
        style = MaterialTheme.typography.bodySmall, color = LocalExtra.current.text3)
    Text("Permissions", style = MaterialTheme.typography.labelLarge, color = LocalExtra.current.text3)
    val shown = listOf("plan", "default", "acceptEdits", "bypassPermissions").let { if (r.str("mode") in it) it else it.take(3) + r.str("mode") + it.last() }
    Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        for ((i, m) in shown.withIndex()) {
            val picked = m == mode
            val note = MODE_NOTE[m].orEmpty()
            Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(segment(i, shown.size))
                    .background(if (picked) cs.primaryContainer else cs.surfaceContainerHigh)
                    .selectable(selected = picked, role = Role.RadioButton) { mode = m }
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                RadioButton(selected = picked, onClick = null)
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f)) {
                    Text(MODE_LABEL[m] ?: m, style = MaterialTheme.typography.bodyLarge,
                        color = if (picked) cs.onPrimaryContainer else cs.onSurface)
                    if (note.isNotEmpty()) Text(note, style = MaterialTheme.typography.bodySmall,
                        color = if (picked) cs.onPrimaryContainer.copy(alpha = .8f) else LocalExtra.current.text3)
                }
            }
        }
    }
    error?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = cs.error) }
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
        TextButton(done) { Text("Cancel") }
        Spacer(Modifier.width(8.dp))
        Button({
            val body = JSONObject()
            if (efforts.isNotEmpty() && effort != effortNow) body.put("effort", effort)
            if (models.isNotEmpty() && model != r.str("model")) body.put("model", model)
            if (mode != r.str("mode")) body.put("mode", mode)
            if (body.length() == 0) return@Button done()
            sending = true
            scope.launch {
                error = vm.workerTune(pg, body)
                sending = false
                if (error == null) done()
            }
        }, enabled = !sending) { Text("Apply") }
    }
}

@Composable
fun Details(vm: Seimei, pg: Page) {
    val r = pg.row
    val cs = MaterialTheme.colorScheme
    val tk = LocalTokens.current
    val scope = rememberCoroutineScope()
    var changing by remember { mutableStateOf(false) }
    LaunchedEffect(pg) { vm.loadMetrics(pg) }
    if (changing) {
        Sheet({ changing = false }, "Change ${r.str("name")}") { ChangeSheet(vm, pg) { changing = false } }
        return
    }
    Sheet({ pg.details = false }, r.str("name")) {
        Text(if (pg.kind == "worker") "Shikigami" else "Session ${r.str("kind")}".trim(),
            style = MaterialTheme.typography.bodySmall, color = LocalExtra.current.text3)
        // A permission card it waits on.
        if (pg.kind == "worker" && r.str("card").isNotEmpty()) Row(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(tk.warnContainer).padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.lock, null, Modifier.size(18.dp), tint = tk.onWarnContainer)
            Spacer(Modifier.width(10.dp))
            Text("Needs you: ${r.str("card").removePrefix("wants to ").substringBefore(':')}",
                style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = tk.onWarnContainer)
        }
        // Facts as a quiet key/value list; what can be done sits below as full-width tonal buttons.
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Fact("Folder", home(r.str("cwd")), mono = true)
            r.optJSONObject("worktree")?.let { wt ->
                val label = "${wt.str("branch")} of ${home(wt.str("repo"))}" + if (wt.optBoolean("removed")) " (removed)" else ""
                Fact("Worktree", label, mono = true)
            }
            val effort = r.str("effort").ifEmpty { r.str("effort_now") }
            val effortText = if (r.str("effort_next").isNotEmpty()) "${effort.ifEmpty { "default" }} → ${r.str("effort_next")} at its next turn"
                else if (effort.isEmpty()) "" else effort + if (pg.kind == "worker" && r.str("effort").isEmpty()) " · default" else ""
            // Model, effort and permissions of a live shikigami open the Change sheet; Wakeups toggles directly.
            val hasModel = vm.modelsFor(r).isNotEmpty()
            val hasEffort = vm.effortsFor(r).isNotEmpty()
            if (pg.kind == "worker" && r.str("state") !in listOf("released", "laptop")) {
                var muting by remember { mutableStateOf(false) }
                val quiet = r.optBoolean("quiet")
                val toggleQuiet = {
                    if (!muting) {
                        muting = true
                        scope.launch {
                            vm.workerTune(pg, JSONObject().put("quiet", !quiet))?.let { vm.snack = it }
                            muting = false
                        }
                    }
                }
                val rows = 2 + (if (hasModel) 1 else 0) + (if (hasEffort) 1 else 0)
                var idx = 0
                if (!hasModel) Fact("Model", r.str("model"))
                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    if (hasModel) TuneFact("Model", r.str("model"), segment(idx++, rows)) { changing = true }
                    if (hasEffort) TuneFact("Effort", effortText, segment(idx++, rows)) { changing = true }
                    TuneFact("Permissions", MODE_LABEL[r.str("mode")] ?: r.str("mode"), segment(idx++, rows)) { changing = true }
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(segment(idx, rows)).background(cs.surfaceContainerHigh)
                            .clickable(enabled = !muting, onClick = toggleQuiet).padding(horizontal = 14.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text("Wakeups", style = MaterialTheme.typography.bodyMedium, color = LocalExtra.current.text3, modifier = Modifier.width(104.dp))
                        Text(if (quiet) "Muted" else "On", style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
                        Switch(checked = !quiet, onCheckedChange = { toggleQuiet() }, enabled = !muting)
                    }
                }
            } else {
                Fact("Model", r.str("model"))
                Fact("Effort", effortText)
                if (pg.kind == "worker") Fact("Wakeups", if (r.optBoolean("quiet")) "Muted" else "On")
            }
            Fact("Compacts at", r.str("context_cap"))
            Fact("Subagents", r.str("subagents"))
            val chs = r.optJSONArray("channels").strList()
            if (chs.isNotEmpty()) Fact("Channels", chs.joinToString(", ") { "#$it" }, mono = true)
            val peers = r.optJSONArray("can_message").strList()
            if (peers.isNotEmpty()) Fact("Linked peers", "${peers.size} linked")
            Fact("Context", r.context()?.let { "$it% used" } ?: "")
            if (pg.kind == "worker") Fact("Started", atTime(r.optDouble("created")).let { if (it.startsWith("at ")) "today $it" else it }.cap())
            else Fact("Last active", atTime(r.optDouble("active")).let { if (it.startsWith("at ")) "today $it" else it }.cap())
            // What its run took (metrics.rs), once the server has priced it.
            if (pg.kind == "worker") pg.metrics?.let { m -> for ((k, v) in metricFacts(m, vm.brand)) Fact(k, v) }
        }
        val state = r.str("state")
        if (pg.kind == "worker" && state != "laptop" && state != "released" && r.optBoolean("started", true)) {
            // A running worker gets stopped first, so it takes a second tap.
            var armed by remember { mutableStateOf(false) }
            var sending by remember { mutableStateOf(false) }
            var error by remember { mutableStateOf<String?>(null) }
            FilledTonalButton({
                if (state in ACTIVE && !armed) {
                    armed = true
                    return@FilledTonalButton
                }
                sending = true
                scope.launch {
                    error = vm.workerLaptop(pg.id)
                    sending = false
                    armed = false
                }
            }, Modifier.fillMaxWidth().heightIn(min = 48.dp), enabled = !sending) {
                Icon(Icons.laptop, null, Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text(if (armed) "Stop and open in terminal" else "Open in terminal")
            }
            error?.let { Text("Couldn't open ${r.str("name")} on the server: $it", style = MaterialTheme.typography.bodySmall, color = cs.error) }
        }
        if ((pg.kind == "worker" && state in ACTIVE) || sessionStoppable(pg)) {
            FilledTonalButton({
                pg.stopping = true
                vm.workerStop(pg.id, pg.kind) { pg.stopping = false }
                pg.details = false
            }, Modifier.fillMaxWidth().heightIn(min = 48.dp), enabled = !pg.stopping, colors = ButtonDefaults.filledTonalButtonColors(
                containerColor = cs.error.copy(alpha = .16f).compositeOver(cs.surfaceContainer), contentColor = cs.error)) {
                Box(Modifier.size(12.dp).clip(RoundedCornerShape(3.dp)).background(cs.error))
                Spacer(Modifier.width(8.dp))
                Text("Stop ${r.str("name")}", maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        val agent = if (pg.kind == "worker") fromWorker(r) else fromSession(r, vm.seen)
        if (agent.state == "done" || agent.state == "idle") FilledTonalButton({
            pg.details = false
            vm.setArchived(agent, !agent.archived)
        }, Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
            Icon(Icons.shelf, null, Modifier.size(18.dp))
            Spacer(Modifier.width(8.dp))
            Text(if (agent.archived) "Unarchive" else "Archive")
        }
        if (pg.kind == "worker" && r.str("task").isNotEmpty()) TaskRow(r.str("task"), r.optJSONObject("now"))
        if (pg.kind == "session") Text(if (pg.via == "seimei") "Relayed via ${vm.brand} (terminal is read-only)."
            else if (pg.via == "job") "Messages go to its background job as your replies."
            else pg.reach ?: "Typed into its terminal on the server",
            style = MaterialTheme.typography.bodySmall, color = LocalExtra.current.text3)
    }
}

// Its board item now when it has one; the summon text, its first task, opens under it.
@Composable
fun TaskRow(text: String, now: JSONObject? = null) {
    var open by remember(text) { mutableStateOf(false) }
    val head = now?.let { "Now on ${it.str("id")}" } ?: "Task"
    val preview = now?.str("title") ?: text
    val full = if (now != null) "${now.str("title")}\n\nFirst task: $text" else text
    val cs = MaterialTheme.colorScheme
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(cs.surfaceContainerHigh)) {
        Row(Modifier.fillMaxWidth().heightIn(min = 52.dp).clickable { open = !open }.padding(start = 10.dp, end = 14.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(32.dp).clip(RoundedCornerShape(8.dp)).background(cs.secondaryContainer), contentAlignment = Alignment.Center) {
                Icon(Icons.list, null, Modifier.size(18.dp), tint = cs.onSecondaryContainer)
            }
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(head, fontSize = 14.sp, fontWeight = FontWeight.Medium)
                if (!open) Text(preview, fontSize = 13.sp, color = LocalExtra.current.text3, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Icon(Icons.chev, null, Modifier.size(20.dp).then(if (open) Modifier.rotate(90f) else Modifier), tint = LocalExtra.current.text3)
        }
        if (open) Text(full, fontSize = 14.sp, color = LocalExtra.current.text2,
            modifier = Modifier.heightIn(max = 240.dp).verticalScroll(rememberScrollState()).padding(start = 14.dp, end = 14.dp, bottom = 12.dp))
    }
}
