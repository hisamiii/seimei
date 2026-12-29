package com.hisamiowo.seimei

import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.launch
import androidx.compose.runtime.snapshotFlow
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.FrameRateCategory
import androidx.compose.ui.Modifier
import androidx.compose.ui.preferredFrameRate
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONObject
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.TextField
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.foundation.layout.requiredSize

// The Tasks lane, as on the web page (tasks.js). Now: what needs the user, what runs and how far, and each shikigami's next.
// All tasks: one row per project; done items fold into "N done", and work done over a day ago goes to the Archived row.

/** One step of a shikigami's plan for its task: pending, in_progress or completed. */
data class Step(val title: String, val state: String)

data class Task(val id: String, val title: String, val project: String, val owner: String, val state: String, val worker: String?,
                val pos: Int = 0, val steps: List<Step> = emptyList(), val doneAt: Double = 0.0,
                /** Days a parked item (paused, or of a paused project) went untouched, from STALE_DAYS on; else 0. */
                val stale: Int = 0,
                val note: String = "") {
    val you get() = owner == "you"
    val mine get() = you && state == "open"
    val stepsDone get() = steps.count { it.state == "completed" }
    /** The step it's on, if its plan says. */
    val current get() = steps.firstOrNull { it.state == "in_progress" }?.title
}

/** The Now view: what needs the user, what runs, and each shikigami's next. */
data class Now(val asks: List<Task>, val review: List<Task>, val mine: List<Task>, val running: List<Task>, val next: List<Task>) {
    val needs get() = asks.size + review.size + mine.size
}

/** A project on All tasks: [live] in the order it shows, [done] newest first. */
data class Project(val name: String, val paused: Boolean, val live: List<Task>, val done: List<Task>)

/** [projects] with live work; [folded]: the ones with only done items, gone into the Archived row with [archived] more. */
data class Board(val tasks: List<Task>, val projects: List<Project>, val folded: List<String> = emptyList(), val archived: Int = 0) {
    val done get() = tasks.filter { it.state == "done" }
    /** Live tasks of projects that aren't paused. */
    val active get() = projects.filter { !it.paused }.flatMap { p -> p.live.filter { it.state != "paused" } }
    val nexts get() = nextOf(active).map { it.id }.toSet()
}

/** Within a project, a timeline: what waits for a check, the current item, the queue, what is parked. */
private val ORDER = mapOf("review" to 0, "asks" to 1, "running" to 1, "open" to 2)
/** A parked item untouched this long gets flagged; seimei asks the user whether it is dead (the server's PAUSED_STALE). */
private const val STALE_DAYS = 3

fun task(t: JSONObject, held: Set<String> = emptySet(), at: Double = System.currentTimeMillis() / 1000.0): Task {
    val state = t.str("state")
    val idle = at - maxOf(t.optDouble("since", 0.0).takeIf { !it.isNaN() } ?: 0.0, t.optDouble("updated", 0.0).takeIf { !it.isNaN() } ?: 0.0)
    val parked = state != "done" && (state == "paused" || t.str("project") in held)
    return Task(t.str("id"), t.str("title"), t.str("project"), t.str("owner"), state, t.str("worker").ifEmpty { null }, t.optInt("pos"),
        t.optJSONArray("steps").objects().map { Step(it.str("title"), it.str("state")) },
        t.optDouble("done_at", 0.0).takeIf { !it.isNaN() } ?: 0.0,
        if (parked && idle >= STALE_DAYS * 86400.0) (idle / 86400).toInt() else 0,
        t.str("note"))
}

/** Each shikigami's next: its first open task in queue order. */
fun nextOf(ts: List<Task>) = ts.sortedBy { it.pos }.filter { it.state == "open" && !it.you }.distinctBy { it.owner }

fun board(b: JSONObject): Board {
    val held = b.optJSONArray("projects").objects().filter { it.optBoolean("paused") }.map { it.str("name") }.toSet()
    val tasks = b.optJSONArray("tasks").objects().map { task(it, held) }
    fun rank(ts: List<Task>) = when {
        ts.isEmpty() -> 4
        ts.any { it.state == "asks" } -> 0
        ts.any { it.state == "review" } -> 1
        ts.any { it.state == "running" } -> 2
        else -> 3
    }
    val projects = b.optJSONArray("projects").objects().mapNotNull { p ->
        val name = p.str("name")
        val ts = tasks.filter { it.project == name }
        if (ts.isEmpty()) return@mapNotNull null
        Project(name, p.optBoolean("paused"),
            ts.filter { it.state != "done" }.sortedWith(compareBy({ ORDER[it.state] ?: 3 }, { it.pos })),
            ts.filter { it.state == "done" }.sortedByDescending { it.doneAt })
    }.withIndex().sortedWith(compareBy({ rank(it.value.live) }, { it.index })).map { it.value }
    // A project with only done items folds away into the Archived row
    val (live, folded) = projects.partition { it.live.isNotEmpty() }
    return Board(tasks, live, folded.map { it.name }, b.optInt("archived"))
}

fun now(b: Board): Now {
    val ts = b.active.sortedBy { it.pos }
    return Now(ts.filter { it.state == "asks" }, ts.filter { it.state == "review" }, ts.filter { it.mine },
        ts.filter { it.state == "running" }, nextOf(ts))
}

/** A project's summary in words a person would say: (text, tone), tone "warn" for what needs the user, "run" for what runs. */
fun summary(p: Project): List<Pair<String, String>> {
    val ts = p.live
    fun n(f: (Task) -> Boolean) = ts.count(f)
    return buildList {
        n { it.state == "asks" }.takeIf { it > 0 }?.let { add((if (it == 1) "1 question" else "$it questions") to "warn") }
        n { it.state == "review" }.takeIf { it > 0 }?.let { add("$it review" to "warn") }
        n { it.mine }.takeIf { it > 0 }?.let { add("$it for you" to "warn") }
        n { it.state == "running" }.takeIf { it > 0 }?.let { add("$it running" to "run") }
        n { it.state == "open" && !it.you }.takeIf { it > 0 }?.let { add("$it open" to "") }
        ts.maxOfOrNull { it.stale }?.takeIf { it > 0 }?.let { add("untouched $it days" to "warn") }
    }
}

@Composable
fun TasksTab(vm: Seimei) {
    val raw = vm.board
    val b = remember(raw) { raw?.let(::board) }
    var view by rememberSaveable { mutableStateOf("now") }
    // Done items shown in full, per project, and the paused projects: for this visit only, like the web page
    var doneShown by rememberSaveable { mutableStateOf(listOf<String>()) }
    var pausedShown by rememberSaveable { mutableStateOf(false) }
    var moreMine by rememberSaveable { mutableStateOf(false) }
    var detailTask by remember { mutableStateOf<Task?>(null) }
    if (vm.taskArchOpen) return TaskArchive(vm, b)
    Column(Modifier.fillMaxSize()) {
        if (b == null || (b.tasks.isEmpty() && b.archived == 0)) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                if (b == null) {
                    Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        Loader(40.dp)
                        Text("Loading tasks…", style = MaterialTheme.typography.bodyMedium, color = LocalExtra.current.text3)
                    }
                } else {
                    EmptyState(Icons.list, "No tasks", "Tasks from your projects appear here.")
                }
            }
            return@Column
        }
        val list = rememberLazyListState()
        val nowBoard = remember(b) { now(b) }
        LaunchedEffect(list) { snapshotFlow { list.canScrollBackward }.collect { vm.lifted = it } }
        LazyColumn(Modifier.fillMaxSize(), state = list, contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 24.dp)) {
            item(key = "view") { ViewSwitch(view) { view = it } }
            if (view == "now") nowItems(vm, nowBoard, moreMine, onMore = { moreMine = true }, onDetail = { detailTask = it })
            else allItems(vm, b, doneShown, pausedShown,
                fold = { doneShown = if (it in doneShown) doneShown - it else doneShown + it },
                paused = { pausedShown = !pausedShown },
                onDetail = { detailTask = it })
        }
    }
    detailTask?.let { t -> TaskDetailSheet(vm, t) { detailTask = null } }
}

/** Now / All tasks: shared M3E connected button group. */
@Composable
private fun ViewSwitch(view: String, pick: (String) -> Unit) {
    ConnectedButtonGroup(
        options = listOf("now" to "Now", "all" to "All tasks"),
        selected = view,
        onSelect = pick,
        modifier = Modifier.padding(vertical = 4.dp),
    )
}

@Composable
private fun TaskGroupTitle(title: String, n: Int?, color: Color) {
    Text(buildAnnotatedString {
        append(title)
        if (n != null) withStyle(SpanStyle(fontWeight = FontWeight.Normal, color = color.copy(alpha = .75f))) { append("  $n") }
    }, color = color, style = MaterialTheme.typography.titleSmall.copy(fontFeatureSettings = "tnum"), fontWeight = FontWeight.SemiBold,
        modifier = Modifier.padding(start = 4.dp, top = 20.dp, bottom = 8.dp).semantics { heading() })
}

private fun LazyListScope.group(key: String, rows: List<Pair<String, @Composable (Shape) -> Unit>>, outer: Dp = 16.dp, inner: Dp = 4.dp) {
    itemsIndexed(rows, key = { _, r -> "$key:${r.first}" }) { i, (_, row) ->
        if (i > 0) Spacer(Modifier.height(2.dp))
        row(segment(i, rows.size, outer, inner))
    }
}

private fun LazyListScope.nowItems(vm: Seimei, n: Now, moreMine: Boolean, onMore: () -> Unit, onDetail: (Task) -> Unit) {
    if (n.needs > 0) {
        item(key = "needs") { TaskGroupTitle("Needs you", n.needs, LocalTokens.current.warn) }
        val mine = if (moreMine) n.mine else n.mine.take(1)
        val rows = buildList<Pair<String, @Composable (Shape) -> Unit>> {
            n.asks.forEach { t -> add(t.id to { s -> TaskRow(vm, t, s, "ask", listOf(t.owner, "question"), warm = true, onOpen = { onDetail(t) }) }) }
            n.review.forEach { t -> add(t.id to { s -> TaskRow(vm, t, s, "review", listOf(t.owner, "review"), warm = true, onOpen = { onDetail(t) }) }) }
            mine.forEach { t -> add(t.id to { s -> TaskRow(vm, t, s, "you", listOf("your task"), warm = true, onOpen = { onDetail(t) }) }) }
            if (n.mine.size > mine.size) add("more" to { s -> More("Show ${n.mine.size - mine.size} more", s, onMore) })
        }
        group("n", rows)
    } else item(key = "clear") { AllClear(vm) }
    if (n.running.isNotEmpty()) {
        item(key = "running") { TaskGroupTitle("Running", n.running.size, MaterialTheme.colorScheme.primary) }
        group("r", n.running.map { t -> t.id to { s: Shape -> TaskRow(vm, t, s, "run", listOfNotNull(t.owner, t.current), bar = true, onOpen = { onDetail(t) }) } })
    }
    if (n.next.isNotEmpty()) {
        item(key = "next") { TaskGroupTitle("Up next", null, LocalExtra.current.text2) }
        group("x", n.next.map { t -> t.id to { s: Shape -> TaskRow(vm, t, s, "open", listOf(t.owner), onOpen = { onDetail(t) }) } })
    }
}

private fun LazyListScope.allItems(vm: Seimei, b: Board, doneShown: List<String>, pausedShown: Boolean, fold: (String) -> Unit, paused: () -> Unit, onDetail: (Task) -> Unit) {
    val nexts = b.nexts
    fun rows(ps: List<Project>) = ps.flatMap { p ->
        val open = vm.boardOpen.optBoolean(p.name)
        buildList<Pair<String, @Composable (Shape) -> Unit>> {
            add("p:${p.name}" to { s -> ProjectRow(p, open, s) { vm.toggleProject(p.name, !open) } })
            if (!open) return@buildList
            fun own(t: Task) = if (t.owner == t.project || t.you) emptyList() else listOf(t.owner)
            if (p.done.isNotEmpty()) {
                val shown = p.name in doneShown
                add("f:${p.name}" to { s -> Fold(if (shown) "Hide done" else "${p.done.size} done", s) { fold(p.name) } })
                if (shown) p.done.asReversed().forEach { t -> add(t.id to { s -> TaskRow(vm, t, s, "done", own(t) + "done", inset = true, ref = true, onOpen = { onDetail(t) }) }) }
            }
            p.live.forEach { t ->
                add(t.id to { s ->
                    when {
                        t.state == "asks" -> TaskRow(vm, t, s, "ask", own(t) + "question", inset = true, warm = true, ref = true, onOpen = { onDetail(t) })
                        t.state == "review" -> TaskRow(vm, t, s, "review", own(t) + "review", inset = true, ref = true, onOpen = { onDetail(t) })
                        t.state == "running" -> TaskRow(vm, t, s, "run", own(t) + (t.current ?: "running"), inset = true, bar = true, ref = true, onOpen = { onDetail(t) })
                        t.stale > 0 -> TaskRow(vm, t, s, if (t.you) "you" else "open", own(t) + t.state + "untouched ${t.stale} days",
                            inset = true, ref = !t.you, onOpen = { onDetail(t) })
                        t.you -> TaskRow(vm, t, s, "you", listOf(if (t.state == "paused") "paused" else "your task"), inset = true, onOpen = { onDetail(t) })
                        else -> TaskRow(vm, t, s, "open", own(t) + (if (t.id in nexts) "next" else if (t.state == "paused") "paused" else "open"),
                            inset = true, ref = true, onOpen = { onDetail(t) })
                    }
                })
            }
        }
    }
    group("b", rows(b.projects.filter { !it.paused }))
    val held = b.projects.filter { it.paused }
    val done = b.done.size + b.archived
    val archived = @Composable {
        ArchivedRow(done, if (b.folded.isEmpty()) "$done done" else "${b.folded.joinToString(", ")}: all done") {
            vm.taskArchOpen = true
            vm.loadTaskArch()
        }
    }
    if (held.isEmpty()) {
        if (done > 0) item(key = "archived") { archived() }
        return
    }
    item(key = "paused") {
        val n = held.size
        Column(Modifier.padding(top = 12.dp)) {
            ProjectRow(Project(if (n == 1) "1 paused project" else "$n paused projects", true, emptyList(), emptyList()), pausedShown,
                if (pausedShown) segment(0, 2) else RoundedCornerShape(16.dp), sub = held.joinToString(", ") { it.name }, onClick = paused)
        }
    }
    if (pausedShown) {
        item(key = "paused-gap") { Spacer(Modifier.height(2.dp)) }
        val rs = rows(held)
        itemsIndexed(rs, key = { _, r -> "h:${r.first}" }) { i, (_, row) ->
            if (i > 0) Spacer(Modifier.height(2.dp))
            row(if (i == rs.size - 1) RoundedCornerShape(4.dp, 4.dp, 16.dp, 16.dp) else RoundedCornerShape(4.dp))
        }
    }
    if (done > 0) item(key = "archived") { archived() }
}

/** The archive, in the Agents archive's form: every done item (today's from the board, older from the server) by day, searchable. */
@Composable
private fun TaskArchive(vm: Seimei, b: Board?) {
    val close = {
        vm.taskArchOpen = false
        vm.taskArchQuery = ""
    }
    val gesture = predictiveBack(onBack = close)
    val all = remember(b, vm.taskArch) {
        val old = vm.taskArch.map { task(it) }
        val ids = old.map { it.id }.toSet()
        ((b?.done.orEmpty()).filter { it.id !in ids } + old).sortedByDescending { it.doneAt }
    }
    val q = vm.taskArchQuery.trim().lowercase()
    val hits = remember(all, q) { if (q.isEmpty()) all else all.filter { t -> listOf(t.id, t.title, t.project, t.owner).any { it.lowercase().contains(q) } } }
    LazyColumn(Modifier.fillMaxSize().then(gesture), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp)) {
        item("ahead") {
            Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(close, Modifier.size(48.dp)) { Icon(Icons.back, "Back to tasks", Modifier.size(22.dp)) }
                Text("Archived", Modifier.weight(1f), fontSize = 18.sp, fontWeight = FontWeight.Medium)
                Text(if (q.isEmpty()) "${all.size}" else "${hits.size} of ${all.size}",
                    style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = "tnum"), color = LocalExtra.current.text3,
                    modifier = Modifier.padding(end = 8.dp))
            }
        }
        item("search") {
            TextField(vm.taskArchQuery, { vm.taskArchQuery = it }, Modifier.fillMaxWidth().padding(top = 4.dp, bottom = 8.dp), singleLine = true,
                placeholder = { Text("Search") },
                leadingIcon = { Icon(Icons.search, null, Modifier.size(20.dp)) },
                trailingIcon = { if (vm.taskArchQuery.isNotEmpty()) IconButton({ vm.taskArchQuery = "" }) { Icon(Icons.close, "Clear search", Modifier.size(18.dp)) } },
                shape = RoundedCornerShape(24.dp), colors = fieldColors())
        }
        if (hits.isEmpty()) item("none") {
            Text(if (q.isEmpty()) "Nothing done yet. Done items move here a day after." else "No matches",
                Modifier.fillMaxWidth().padding(32.dp), color = LocalExtra.current.text3, fontSize = 14.sp, textAlign = TextAlign.Center)
        }
        // By the day they were done, as the activity log
        for ((day, ts) in hits.groupBy { dayLabel(it.doneAt) }) {
            item("d:$day") { TaskGroupTitle(day, null, LocalExtra.current.text2) }
            group("a:$day", ts.map { t ->
                t.id to { s: Shape ->
                    TaskRow(vm, t, s, "done", listOf(t.project) + (if (t.you || t.owner == t.project) emptyList() else listOf(t.owner)),
                        inset = true, ref = true, pad = 16.dp, q = q)
                }
            })
        }
    }
}

/** Task detail sheet: rendered Markdown title/note, steps checklist, and agent/tick actions. */
@Composable
private fun TaskDetailSheet(vm: Seimei, t: Task, done: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val tk = LocalTokens.current
    val x = LocalExtra.current
    val heading = if (t.id.startsWith("#")) "Task ${t.id}" else "Task"
    Sheet(done, heading) {
        Md(t.title, 16, cs.onSurface)
        val facts = buildList {
            if (t.project.isNotEmpty()) add("Project" to t.project)
            if (t.owner.isNotEmpty()) add("Owner" to if (t.you) "You" else t.owner)
            add("State" to t.state.cap())
            if (t.stale > 0) add("Idle" to "${t.stale} days")
        }
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            facts.forEachIndexed { idx, (k, v) -> Fact(k, v, shape = segment(idx, facts.size)) }
        }
        if (t.note.isNotEmpty()) {
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(cs.surfaceContainerHigh).padding(14.dp)) {
                Md(t.note, 14, x.text2)
            }
        }
        if (t.steps.isNotEmpty()) {
            Text("Steps (${t.stepsDone} of ${t.steps.size})", style = MaterialTheme.typography.labelLarge.copy(fontFeatureSettings = "tnum"), color = x.text2)
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                t.steps.forEachIndexed { i, step ->
                    val completed = step.state == "completed"
                    val active = step.state == "in_progress"
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(segment(i, t.steps.size))
                            .background(if (active) cs.primaryContainer else cs.surfaceContainerHigh)
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(
                            if (completed) Icons.check else if (active) Icons.spark else Icons.clock,
                            null,
                            Modifier.size(18.dp),
                            tint = when {
                                completed -> tk.ok
                                active -> cs.onPrimaryContainer
                                else -> x.text3
                            },
                        )
                        Text(
                            mdInline(step.title),
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = if (active) FontWeight.Medium else FontWeight.Normal,
                            color = when {
                                completed -> x.text3
                                active -> cs.onPrimaryContainer
                                else -> cs.onSurface
                            },
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
        }
        if (t.worker != null) {
            FilledTonalButton({ done(); vm.openWorker(t.worker) }, Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                Icon(Icons.agents, null, Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text("Open agent")
            }
        }
        if (t.you) {
            val isDone = t.state == "done"
            FilledTonalButton({ vm.tick(t.id, !isDone); done() }, Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                Icon(Icons.check, null, Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text(if (isDone) "Reopen task" else "Mark done")
            }
        }
    }
}

/** A row: consistent 16dp horizontal axis across Now, All tasks, and Archive. */
@Composable
private fun TaskRow(vm: Seimei, t: Task, shape: Shape, kind: String, parts: List<String>, warm: Boolean = false, inset: Boolean = false,
                    bar: Boolean = false, ref: Boolean = false, pad: Dp = 16.dp, q: String = "", onOpen: (() -> Unit)? = null) {
    val tk = LocalTokens.current
    val x = LocalExtra.current
    val cs = MaterialTheme.colorScheme
    val bg = when {
        warm -> tk.warnContainer
        inset -> cs.surfaceContainerHigh
        else -> cs.surfaceContainer
    }
    val sub = if (warm) tk.onWarnContainer.copy(alpha = .72f) else x.text3
    val clickAction: (() -> Unit)? = onOpen ?: t.worker?.let { w -> { vm.openWorker(w) } }
    SwipeToTick(vm, t, shape) { Row(
        Modifier.fillMaxWidth().heightIn(min = if (inset) 56.dp else 64.dp).clip(shape).background(bg)
            .then(if (clickAction != null) Modifier.clickable(onClick = clickAction) else Modifier)
            .padding(start = pad, end = 16.dp, top = 12.dp, bottom = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val tile = !inset && (kind == "ask" || kind == "review")
        if (tile) {
            val ask = kind == "ask"
            val tileBg = if (ask || warm) tk.warn else cs.primary
            val tileFg = if (ask || warm) tk.onWarn else cs.onPrimary
            ShapeTile(t.owner, 40.dp, tileBg) {
                Icon(if (ask) Icons.question else Icons.review, null, Modifier.size(20.dp), tint = tileFg)
            }
            Spacer(Modifier.width(12.dp))
        } else if (t.you) {
            Tick(vm, t, Modifier.padding(end = 12.dp))
        }
        Column(Modifier.weight(1f)) {
            val loud = warm && !inset
            val mark = cs.primary.copy(alpha = .3f)
            val at = if (q.isEmpty()) -1 else t.title.lowercase().indexOf(q)
            Text(buildAnnotatedString {
                append(t.title)
                if (at >= 0) addStyle(SpanStyle(background = mark), at, at + q.length)
            }, fontSize = 16.sp, lineHeight = 24.sp, fontWeight = if (loud) FontWeight.Bold else FontWeight.Medium,
                color = when { loud -> tk.onWarnContainer; kind == "done" -> x.text3; else -> cs.onSurface },
                maxLines = if (warm || kind == "ask" || kind == "review") 2 else 1, overflow = TextOverflow.Ellipsis)
            Text(buildAnnotatedString {
                val all = parts + (if (ref && t.id.startsWith("#")) listOf(t.id) else emptyList())
                all.forEachIndexed { i, p ->
                    if (i > 0) append(", ")
                    if (p == "next" && i == all.indexOf("next")) withStyle(SpanStyle(color = cs.primary)) { append(p) }
                    else if (p.startsWith("untouched ")) withStyle(SpanStyle(color = tk.warn, fontWeight = FontWeight.Medium)) { append(p) }
                    else append(p)
                }
            }, fontSize = 14.sp, lineHeight = 20.sp, color = sub, maxLines = if (warm) 2 else 1, overflow = TextOverflow.Ellipsis)
            if (bar) StepBar(t)
        }
    } }
}

/** An open task of the user's: swipe right to tick it off, with the same Undo as the circle, which stays the accessible way. */
@Composable
private fun SwipeToTick(vm: Seimei, t: Task, shape: Shape, content: @Composable () -> Unit) {
    if (!t.you || t.state == "done") return content()
    val tk = LocalTokens.current
    val state = rememberSwipeToDismissBoxState()
    val scope = rememberCoroutineScope()
    // A tick when the swipe crosses the mark where letting go completes it
    val haptic = LocalHapticFeedback.current
    LaunchedEffect(state) {
        snapshotFlow { state.targetValue }.collect { if (it == SwipeToDismissBoxValue.StartToEnd) haptic.performHapticFeedback(HapticFeedbackType.GestureThresholdActivate) }
    }
    // A swipe to the right on the row ticks it: the drawer leaves it alone.
    SwipeToDismissBox(
        state,
        modifier = Modifier.ownSwipe { right -> right },
        backgroundContent = {
            Row(Modifier.fillMaxSize().clip(shape).background(tk.okContainer).padding(start = 20.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.check, null, Modifier.size(20.dp), tint = tk.onOkContainer)
                Spacer(Modifier.width(8.dp))
                Text("Done", fontSize = 14.sp, fontWeight = FontWeight.Medium, color = tk.onOkContainer)
            }
        },
        enableDismissFromEndToStart = false,
        onDismiss = {
            if (it == SwipeToDismissBoxValue.StartToEnd) vm.tick(t.id, true)
            // Settle at once: the board redraws the row as done, and Undo brings it back as it was.
            scope.launch { state.snapTo(SwipeToDismissBoxValue.Settled) }
        },
    ) { content() }
}

/** The user's own task: an empty circle that ticks it off, a check that takes it back. */
@Composable
private fun Tick(vm: Seimei, t: Task, modifier: Modifier) {
    val done = t.state == "done"
    val tk = LocalTokens.current
    // It sits in the 40 spot of the tiles; the 48 touch target spills 4 around it
    Box(modifier.size(40.dp), contentAlignment = Alignment.Center) {
        Box(
            Modifier.requiredSize(48.dp).clip(CircleShape).clickable { vm.tick(t.id, !done) }.semantics {
                role = Role.Checkbox
                toggleableState = if (done) ToggleableState.On else ToggleableState.Off
                contentDescription = if (done) "Reopen ${t.title}" else "Tick off ${t.title}"
            },
            contentAlignment = Alignment.Center,
        ) {
            if (done) Icon(Icons.check, null, Modifier.size(20.dp), tint = tk.ok)
            else Box(Modifier.size(24.dp).drawBehind {
                drawCircle(tk.warn, size.minDimension / 2 - 1.dp.toPx(), style = Stroke(2.dp.toPx()))
            })
        }
    }
}

/** Step progress of a running task: calm native Material 3 linear bar (no infinite wave) + tabular step count. */
@Composable
private fun StepBar(t: Task) {
    val cs = MaterialTheme.colorScheme
    val track = LocalTokens.current.containerHighest
    val progress = if (t.steps.isEmpty()) 0.18f else (t.stepsDone.toFloat() / t.steps.size).coerceIn(0.06f, 1f)
    Row(Modifier.fillMaxWidth().padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        LinearProgressIndicator(
            progress = { progress },
            color = cs.primary,
            trackColor = track,
            strokeCap = StrokeCap.Round,
            gapSize = 4.dp,
            modifier = Modifier.weight(1f).height(6.dp),
        )
        if (t.steps.isNotEmpty()) {
            Spacer(Modifier.width(12.dp))
            Text("${t.stepsDone} of ${t.steps.size}",
                style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"), color = LocalExtra.current.text3)
        }
    }
}

@Composable
private fun ProjectRow(p: Project, open: Boolean, shape: Shape, sub: String? = null, onClick: () -> Unit) {
    val tk = LocalTokens.current
    val x = LocalExtra.current
    val cs = MaterialTheme.colorScheme
    Row(
        Modifier.fillMaxWidth().heightIn(min = 64.dp).clip(shape).background(if (open && sub == null) cs.surfaceContainerHigh else cs.surfaceContainer)
            .clickable(onClick = onClick)
            .semantics(mergeDescendants = true) { role = Role.Button; stateDescription = if (open) "Expanded" else "Collapsed" }
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(p.name, fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold,
                color = if (sub != null) x.text2 else cs.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(buildAnnotatedString {
                if (sub != null) append(sub)
                else if (p.live.isEmpty()) append(if (p.done.size == 1) "1 done" else "${p.done.size} done")
                else summary(p).forEachIndexed { i, (s, tone) ->
                    if (i > 0) append(", ")
                    when (tone) {
                        "warn" -> withStyle(SpanStyle(color = tk.warn, fontWeight = FontWeight.Medium)) { append(s) }
                        "run" -> withStyle(SpanStyle(color = cs.primary)) { append(s) }
                        else -> append(s)
                    }
                }
            }, fontSize = 14.sp, lineHeight = 20.sp, color = x.text3, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Icon(if (open) Icons.expand else Icons.chev, null, Modifier.size(20.dp), tint = x.text3)
    }
}

@Composable
private fun More(text: String, shape: Shape, onClick: () -> Unit) {
    val tk = LocalTokens.current
    Box(Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(shape).background(tk.warnContainer).clickable(onClick = onClick).padding(horizontal = 16.dp),
        contentAlignment = Alignment.CenterStart) {
        Text(text, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = tk.onWarnContainer)
    }
}

@Composable
private fun Fold(text: String, shape: Shape, onClick: () -> Unit) {
    val x = LocalExtra.current
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(shape).background(MaterialTheme.colorScheme.surfaceContainerHigh)
        .clickable(onClick = onClick).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.check, null, Modifier.size(18.dp), tint = LocalTokens.current.ok)
        Spacer(Modifier.width(12.dp))
        Text(text, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = x.text3)
    }
}

/** In Needs you's place when nothing waits: one row at a needs row's height, on the done tone. */
@Composable
private fun AllClear(vm: Seimei) {
    val tk = LocalTokens.current
    val reduced = reducedMotion()
    val slowSpec = ExpressiveMotion.slowSpatial<Float>()
    val since = remember(vm.board) { vm.board?.let(::board)?.tasks?.maxOfOrNull { it.doneAt }?.takeIf { it > 0 } ?: (System.currentTimeMillis() / 1000.0) }
    Row(Modifier.fillMaxWidth().padding(top = 16.dp).heightIn(min = 68.dp).clip(RoundedCornerShape(16.dp)).background(tk.okContainer)
        .padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        // The very sunny tile arrives on the slow expressive spring and then stays still at idle.
        val arrive = remember { Animatable(if (reduced) 1f else .4f) }
        LaunchedEffect(Unit) { if (!reduced) arrive.animateTo(1f, slowSpec) }
        Box(Modifier.size(40.dp).graphicsLayer { scaleX = arrive.value; scaleY = arrive.value }
            .clip(shape("very-sunny")).background(tk.ok), contentAlignment = Alignment.Center) {
            Icon(Icons.check, null, Modifier.size(24.dp), tint = tk.onOk)
        }
        Spacer(Modifier.width(16.dp))
        Column {
            Text("All clear", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, color = tk.onOkContainer)
            Text("Since ${clock(since)}", style = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = "tnum"), color = tk.onOkContainer)
        }
    }
}
