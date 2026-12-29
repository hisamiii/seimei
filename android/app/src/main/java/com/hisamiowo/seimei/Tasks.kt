package com.hisamiowo.seimei

import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.*
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import org.json.JSONObject

data class Step(val title: String, val state: String)

data class Task(
    val id: String,
    val title: String,
    val project: String,
    val owner: String,
    val state: String,
    val worker: String?,
    val pos: Int = 0,
    val steps: List<Step> = emptyList(),
    val doneAt: Double = 0.0,
    val stale: Int = 0,
    val note: String = "",
) {
    val you
        get() = owner == "you"

    val mine
        get() = you && state == "open"

    val stepsDone
        get() = steps.count { it.state == "completed" }

    val current
        get() = steps.firstOrNull { it.state == "in_progress" }?.title
}

data class Now(
    val asks: List<Task>,
    val review: List<Task>,
    val mine: List<Task>,
    val running: List<Task>,
    val next: List<Task>,
) {
    val needs
        get() = asks.size + review.size + mine.size
}

data class Project(
    val name: String,
    val paused: Boolean,
    val live: List<Task>,
    val done: List<Task>,
)

data class Board(
    val tasks: List<Task>,
    val projects: List<Project>,
    val folded: List<String> = emptyList(),
    val archived: Int = 0,
) {
    val done
        get() = tasks.filter { it.state == "done" }

    val active
        get() =
            projects.filter { !it.paused }.flatMap { p -> p.live.filter { it.state != "paused" } }

    val nexts
        get() = nextOf(active).map { it.id }.toSet()
}

private val ORDER = mapOf("review" to 0, "asks" to 1, "running" to 1, "open" to 2)
private const val STALE_DAYS = 3

fun task(
    t: JSONObject,
    held: Set<String> = emptySet(),
    at: Double = System.currentTimeMillis() / 1000.0,
): Task {
    val r = JsonReader(t)
    val state = r.str("state")
    val idle = at - maxOf(r.double("since"), r.double("updated"))
    val parked = state != "done" && (state == "paused" || r.str("project") in held)
    return Task(
        r.str("id"),
        r.str("title"),
        r.str("project"),
        r.str("owner"),
        state,
        r.str("worker").ifEmpty { null },
        r.int("pos"),
        r.list("steps").map { Step(it.str("title"), it.str("state")) },
        r.double("done_at"),
        if (parked && idle >= STALE_DAYS * 86400.0) (idle / 86400).toInt() else 0,
        r.str("note"),
    )
}

fun nextOf(ts: List<Task>) =
    ts.sortedBy { it.pos }.filter { it.state == "open" && !it.you }.distinctBy { it.owner }

fun board(b: JSONObject): Board {
    val r = JsonReader(b)
    val held = r.list("projects").filter { it.optBoolean("paused") }.map { it.str("name") }.toSet()
    val tasks = r.list("tasks").map { task(it, held) }
    fun rank(ts: List<Task>) =
        when {
            ts.isEmpty() -> 4
            ts.any { it.state == "asks" } -> 0
            ts.any { it.state == "review" } -> 1
            ts.any { it.state == "running" } -> 2
            else -> 3
        }
    val projects =
        r.list("projects")
            .mapNotNull { p ->
                val name = p.str("name")
                val ts = tasks.filter { it.project == name }
                if (ts.isEmpty()) return@mapNotNull null
                Project(
                    name,
                    p.optBoolean("paused"),
                    ts.filter { it.state != "done" }
                        .sortedWith(compareBy({ ORDER[it.state] ?: 3 }, { it.pos })),
                    ts.filter { it.state == "done" }.sortedByDescending { it.doneAt },
                )
            }
            .withIndex()
            .sortedWith(compareBy({ rank(it.value.live) }, { it.index }))
            .map { it.value }
    val (live, folded) = projects.partition { it.live.isNotEmpty() }
    return Board(tasks, live, folded.map { it.name }, r.int("archived"))
}

fun now(b: Board): Now {
    val ts = b.active.sortedBy { it.pos }
    return Now(
        ts.filter { it.state == "asks" },
        ts.filter { it.state == "review" },
        ts.filter { it.mine },
        ts.filter { it.state == "running" },
        nextOf(ts),
    )
}

fun summary(p: Project): List<Pair<String, String>> {
    val ts = p.live
    fun n(f: (Task) -> Boolean) = ts.count(f)
    return buildList {
        n { it.state == "asks" }
            .takeIf { it > 0 }
            ?.let { add((if (it == 1) "1 question" else "$it questions") to "warn") }
        n { it.state == "review" }.takeIf { it > 0 }?.let { add("$it review" to "warn") }
        n { it.mine }.takeIf { it > 0 }?.let { add("$it for you" to "warn") }
        n { it.state == "running" }.takeIf { it > 0 }?.let { add("$it running" to "run") }
        n { it.state == "open" && !it.you }.takeIf { it > 0 }?.let { add("$it open" to "") }
        ts.maxOfOrNull { it.stale }?.takeIf { it > 0 }?.let { add("untouched $it days" to "warn") }
    }
}

private fun liveKind(t: Task) =
    when {
        t.state == "asks" -> "ask"
        t.state == "review" -> "review"
        t.state == "running" -> "run"
        t.stale > 0 -> if (t.you) "you" else "open"
        t.you -> "you"
        else -> "open"
    }

private fun partsFor(t: Task, kind: String, inset: Boolean, nexts: Set<String>): List<String> {
    val own = if (inset && t.owner != t.project && !t.you) listOf(t.owner) else emptyList()
    return when (kind) {
        "ask" -> if (inset) own + "question" else listOf(t.owner, "question")
        "review" -> if (inset) own + "review" else listOf(t.owner, "review")
        "run" -> if (inset) own + (t.current ?: "running") else listOfNotNull(t.owner, t.current)
        "done" -> own + "done"
        "archive" ->
            listOf(t.project) +
                (if (t.you || t.owner == t.project) emptyList() else listOf(t.owner)) +
                "done"
        "you" ->
            if (inset) listOf(if (t.state == "paused") "paused" else "your task")
            else listOf("your task")
        else ->
            if (inset)
                own +
                    when {
                        t.stale > 0 -> t.state + "untouched ${t.stale} days"
                        t.id in nexts -> "next"
                        t.state == "paused" -> "paused"
                        else -> "open"
                    }
            else listOf(t.owner)
    }
}

@Composable
fun TasksTab(vm: Seimei) {
    val raw = vm.board
    val b = remember(raw) { raw?.let(::board) }
    var view by rememberSaveable { mutableStateOf("now") }
    var doneShown by rememberSaveable { mutableStateOf(listOf<String>()) }
    var pausedShown by rememberSaveable { mutableStateOf(false) }
    var moreMine by rememberSaveable { mutableStateOf(false) }
    var detailTask by remember { mutableStateOf<Task?>(null) }
    if (vm.taskArchOpen) return TaskArchive(vm, b)
    Column(Modifier.fillMaxSize()) {
        if (b == null || (b.tasks.isEmpty() && b.archived == 0)) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                if (b == null)
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Loader(40.dp)
                        Text(
                            "Loading tasks…",
                            style = MaterialTheme.typography.bodyMedium,
                            color = LocalExtra.current.text3,
                        )
                    }
                else EmptyState(Icons.list, "No tasks", "Tasks from your projects appear here.")
            }
            return@Column
        }
        val list = rememberLazyListState()
        val nowBoard = remember(b) { now(b) }
        LaunchedEffect(list) { snapshotFlow { list.canScrollBackward }.collect { vm.lifted = it } }
        LazyColumn(
            Modifier.fillMaxSize(),
            state = list,
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 24.dp),
        ) {
            item("view") { ViewSwitch(view) { view = it } }
            if (view == "now")
                nowItems(vm, nowBoard, moreMine, { moreMine = true }, { detailTask = it })
            else
                allItems(
                    vm,
                    b,
                    doneShown,
                    pausedShown,
                    { doneShown = if (it in doneShown) doneShown - it else doneShown + it },
                    { pausedShown = !pausedShown },
                    { detailTask = it },
                )
        }
    }
    detailTask?.let { t -> TaskDetailSheet(vm, t) { detailTask = null } }
}

@Composable
private fun ViewSwitch(view: String, pick: (String) -> Unit) =
    ConnectedButtonGroup(
        listOf("now" to "Now", "all" to "All tasks"),
        view,
        pick,
        Modifier.padding(vertical = 4.dp),
    )

private fun row(
    vm: Seimei,
    t: Task,
    kind: String,
    open: ((Task) -> Unit)? = null,
    inset: Boolean = false,
    pad: Dp = 16.dp,
    q: String = "",
    ref: Boolean = false,
    nexts: Set<String> = emptySet(),
): GroupRow =
    GroupRow(t.id) { s ->
        TaskRow(vm, t, s, kind, inset, pad, q, ref, nexts, open?.let { { it(t) } })
    }

private fun LazyListScope.nowItems(
    vm: Seimei,
    n: Now,
    moreMine: Boolean,
    onMore: () -> Unit,
    onDetail: (Task) -> Unit,
) {
    if (n.needs > 0) {
        item("needs") { GroupTitle("Needs you  ${n.needs}", LocalTokens.current.warn) }
        val mine = if (moreMine) n.mine else n.mine.take(1)
        val rows = buildList {
            n.asks.forEach { add(row(vm, it, "ask", onDetail)) }
            n.review.forEach { add(row(vm, it, "review", onDetail)) }
            mine.forEach { add(row(vm, it, "you", onDetail)) }
            if (n.mine.size > mine.size)
                add(
                    GroupRow("more") { s ->
                        More("Show ${n.mine.size - mine.size} more", s, onMore)
                    }
                )
        }
        grouped("n", rows)
    } else item("clear") { AllClear(vm) }
    if (n.running.isNotEmpty()) {
        item("running") {
            GroupTitle("Running  ${n.running.size}", MaterialTheme.colorScheme.primary)
        }
        grouped("r", n.running.map { row(vm, it, "run", onDetail) })
    }
    if (n.next.isNotEmpty()) {
        item("next") { GroupTitle("Up next", LocalExtra.current.text2) }
        grouped("x", n.next.map { row(vm, it, "open", onDetail) })
    }
}

private fun LazyListScope.allItems(
    vm: Seimei,
    b: Board,
    doneShown: List<String>,
    pausedShown: Boolean,
    fold: (String) -> Unit,
    paused: () -> Unit,
    onDetail: (Task) -> Unit,
) {
    val nexts = b.nexts
    fun rows(ps: List<Project>) = ps.flatMap { p ->
        val open = vm.boardOpen.optBoolean(p.name)
        buildList {
            add(
                GroupRow("p:${p.name}") { s ->
                    ProjectRow(p, open, s) { vm.toggleProject(p.name, !open) }
                }
            )
            if (!open) return@buildList
            if (p.done.isNotEmpty()) {
                val shown = p.name in doneShown
                add(
                    GroupRow("f:${p.name}") { s ->
                        Fold(if (shown) "Hide done" else "${p.done.size} done", s) { fold(p.name) }
                    }
                )
                if (shown)
                    p.done.asReversed().forEach {
                        add(row(vm, it, "done", onDetail, inset = true, ref = true))
                    }
            }
            p.live.forEach {
                add(
                    row(
                        vm,
                        it,
                        liveKind(it),
                        onDetail,
                        inset = true,
                        ref = true,
                        nexts = nexts,
                    )
                )
            }
        }
    }
    grouped("b", rows(b.projects.filter { !it.paused }))
    val held = b.projects.filter { it.paused }
    val done = b.done.size + b.archived
    if (held.isNotEmpty()) {
        item("paused-top") { Spacer(Modifier.height(12.dp)) }
        val pausedRows = buildList {
            add(
                GroupRow("paused") { s ->
                    ProjectRow(
                        Project(
                            if (held.size == 1) "1 paused project"
                            else "${held.size} paused projects",
                            true,
                            emptyList(),
                            emptyList(),
                        ),
                        pausedShown,
                        s,
                        sub = held.joinToString(", ") { it.name },
                        onClick = paused,
                    )
                }
            )
            if (pausedShown) addAll(rows(held))
        }
        grouped("paused", pausedRows)
    }
    if (done > 0)
        item("archived") {
            ArchivedRow(
                done,
                if (b.folded.isEmpty()) "$done done"
                else "${b.folded.joinToString(", ")}: all done",
            ) {
                vm.taskArchOpen = true
                vm.loadTaskArch()
            }
        }
}

@Composable
private fun TaskArchive(vm: Seimei, b: Board?) {
    val close = {
        vm.taskArchOpen = false
        vm.taskArchQuery = ""
    }
    val all =
        remember(b, vm.taskArch) {
            val old = vm.taskArch.map { task(it) }
            val ids = old.map { it.id }.toSet()
            ((b?.done.orEmpty()).filter { it.id !in ids } + old).sortedByDescending { it.doneAt }
        }
    val q = vm.taskArchQuery.trim().lowercase()
    val hits =
        remember(all, q) {
            if (q.isEmpty()) all
            else
                all.filter { t ->
                    listOf(t.id, t.title, t.project, t.owner).any { it.lowercase().contains(q) }
                }
        }
    ArchiveScreen(
        "Archived",
        vm.taskArchQuery,
        { vm.taskArchQuery = it },
        if (q.isEmpty()) "${all.size}" else "${hits.size} of ${all.size}",
        if (q.isEmpty()) "Nothing done yet. Done items move here a day after." else "No matches",
        close,
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
    ) {
        for ((day, ts) in hits.groupBy { dayLabel(it.doneAt) }) {
            item("d:$day") { GroupTitle(day, LocalExtra.current.text2) }
            grouped(
                "a:$day",
                ts.map {
                    row(vm, it, "archive", inset = true, pad = 16.dp, q = q, ref = true)
                },
            )
        }
    }
}

@Composable
private fun TaskDetailSheet(vm: Seimei, t: Task, done: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val tk = LocalTokens.current
    val x = LocalExtra.current
    SheetScaffold(done, if (t.id.startsWith("#")) "Task ${t.id}" else "Task") {
        Md(t.title, 16, cs.onSurface)
        val facts = buildList {
            if (t.project.isNotEmpty()) add("Project" to t.project)
            if (t.owner.isNotEmpty()) add("Owner" to if (t.you) "You" else t.owner)
            add("State" to if (t.state == "asks") "Question" else t.state.cap())
            if (t.stale > 0) add("Idle" to "${t.stale} days")
        }
        GroupedColumn(facts.map { (k, v) -> GroupRow(k) { s -> Fact(k, v, shape = s) } })
        if (t.note.isNotEmpty())
            Box(
                Modifier.fillMaxWidth()
                    .clip(RoundedCornerShape(16.dp))
                    .background(cs.surfaceContainerHigh)
                    .padding(14.dp)
            ) {
                Md(t.note, 14, x.text2)
            }
        if (t.steps.isNotEmpty()) {
            Text(
                "Steps (${t.stepsDone} of ${t.steps.size})",
                style = MaterialTheme.typography.labelLarge.copy(fontFeatureSettings = "tnum"),
                color = x.text2,
            )
            GroupedColumn(
                t.steps.mapIndexed { i, step -> GroupRow("$i") { s -> StepRow(step, s) } }
            )
        }
        val worker = t.worker
        val actions = buildList {
            if (worker != null)
                add(
                    PressSpec(
                        "Open agent",
                        {
                            done()
                            vm.openWorker(worker)
                        },
                        Icons.agents,
                    )
                )
            if (t.you) {
                val isDone = t.state == "done"
                add(
                    PressSpec(
                        if (isDone) "Reopen task" else "Mark done",
                        {
                            vm.tick(t.id, !isDone)
                            done()
                        },
                        Icons.check,
                    )
                )
            }
        }
        if (actions.isNotEmpty()) PressButtonGroup(actions, Modifier.fillMaxWidth())
    }
}

@Composable
private fun StepRow(step: Step, shape: Shape) {
    val cs = MaterialTheme.colorScheme
    val tk = LocalTokens.current
    val x = LocalExtra.current
    val done = step.state == "completed"
    val active = step.state == "in_progress"
    ListRow(
        shape,
        bg = if (active) cs.primaryContainer else cs.surfaceContainerHigh,
        minHeight = 48.dp,
        padding = PaddingValues(horizontal = 14.dp, vertical = 10.dp),
        leading = {
            Icon(
                if (done) Icons.check else if (active) Icons.pulse else Icons.clock,
                null,
                Modifier.size(18.dp),
                tint = if (done) tk.ok else if (active) cs.onPrimaryContainer else x.text3,
            )
        },
    ) {
        Text(
            mdInline(step.title),
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = if (active) FontWeight.Medium else FontWeight.Normal,
            color = if (done) x.text3 else if (active) cs.onPrimaryContainer else cs.onSurface,
        )
    }
}

@Composable
private fun TaskLeading(vm: Seimei, t: Task, kind: String) {
    val tk = LocalTokens.current
    if (kind == "ask" || kind == "review") {
        ShapeTile(t.owner, 40.dp, tk.warn) {
            Icon(
                if (kind == "ask") Icons.question else Icons.review,
                null,
                Modifier.size(20.dp),
                tint = tk.onWarn,
            )
        }
    } else if (t.you) Tick(vm, t, Modifier)
}

@Composable
private fun TaskRow(
    vm: Seimei,
    t: Task,
    shape: Shape,
    kind: String,
    inset: Boolean = false,
    pad: Dp = 16.dp,
    q: String = "",
    ref: Boolean = false,
    nexts: Set<String> = emptySet(),
    open: (() -> Unit)? = null,
) {
    val tk = LocalTokens.current
    val x = LocalExtra.current
    val cs = MaterialTheme.colorScheme
    val warm = kind == "ask" || kind == "review"
    val bg =
        if (warm) tk.warnContainer else if (inset) cs.surfaceContainerHigh else cs.surfaceContainer
    val sub = if (warm) tk.onWarnContainer.copy(alpha = .88f) else x.text3
    val click = open ?: t.worker?.let { w -> { vm.openWorker(w) } }
    val tile = !inset && warm
    val parts =
        partsFor(t, kind, inset, nexts) +
            (if (ref && t.id.startsWith("#")) listOf(t.id) else emptyList())
    val title = mdInline(t.title)
    val at = if (q.isEmpty()) -1 else title.text.lowercase().indexOf(q)
    val content: @Composable () -> Unit = {
        ListRow(
            shape,
            bg = bg,
            onClick = click,
            minHeight = if (inset) 56.dp else 64.dp,
            padding = PaddingValues(start = pad, end = 16.dp, top = 12.dp, bottom = 12.dp),
            leading = if (tile || t.you) ({ TaskLeading(vm, t, kind) }) else null,
        ) {
            Text(
                if (at < 0) title
                else
                    buildAnnotatedString {
                        append(title)
                        addStyle(
                            SpanStyle(background = cs.primary.copy(alpha = .3f)),
                            at,
                            at + q.length,
                        )
                    },
                style = MaterialTheme.typography.bodyLarge,
                fontWeight = if (warm && !inset) FontWeight.Bold else FontWeight.Medium,
                color =
                    if (warm) tk.onWarnContainer
                    else if (kind == "done" || kind == "archive") x.text3 else cs.onSurface,
                maxLines = if (warm) 2 else 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                parts.joinToString(", "),
                style = MaterialTheme.typography.bodyMedium,
                color = sub,
                maxLines = if (warm) 2 else 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (kind == "run") StepBar(t)
        }
    }
    SwipeToTick(vm, t, shape) { content() }
}

@Composable
private fun SwipeToTick(vm: Seimei, t: Task, shape: Shape, content: @Composable () -> Unit) {
    if (!t.you || t.state == "done") return content()
    SwipeAction({ vm.tick(t.id, true) }, "Done", Icons.check, shape) { content() }
}

@Composable
private fun Tick(vm: Seimei, t: Task, modifier: Modifier) {
    val done = t.state == "done"
    val tk = LocalTokens.current
    Box(modifier.size(40.dp), contentAlignment = Alignment.Center) {
        Box(
            Modifier.requiredSize(48.dp)
                .clip(CircleShape)
                .clickable { vm.tick(t.id, !done) }
                .semantics {
                    role = Role.Checkbox
                    toggleableState = if (done) ToggleableState.On else ToggleableState.Off
                    contentDescription = if (done) "Reopen ${t.title}" else "Tick off ${t.title}"
                },
            contentAlignment = Alignment.Center,
        ) {
            if (done) Icon(Icons.check, null, Modifier.size(20.dp), tint = tk.ok)
            else Box(Modifier.size(24.dp).border(2.dp, tk.warn, CircleShape))
        }
    }
}

@Composable
private fun StepBar(t: Task) {
    val cs = MaterialTheme.colorScheme
    val track = LocalTokens.current.containerHighest
    Row(
        Modifier.fillMaxWidth().padding(top = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val bar = Modifier.weight(1f).height(6.dp)
        if (t.steps.isEmpty())
            LinearProgressIndicator(
                color = cs.primary,
                trackColor = track,
                strokeCap = StrokeCap.Round,
                gapSize = 4.dp,
                modifier = bar,
            )
        else {
            LinearProgressIndicator(
                progress = { (t.stepsDone.toFloat() / t.steps.size).coerceIn(0.06f, 1f) },
                color = cs.primary,
                trackColor = track,
                strokeCap = StrokeCap.Round,
                gapSize = 4.dp,
                modifier = bar,
            )
            Spacer(Modifier.width(12.dp))
            Text(
                "${t.stepsDone} of ${t.steps.size}",
                style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                color = LocalExtra.current.text3,
            )
        }
    }
}

@Composable
private fun ProjectRow(
    p: Project,
    open: Boolean,
    shape: Shape,
    sub: String? = null,
    onClick: () -> Unit,
) {
    val x = LocalExtra.current
    val cs = MaterialTheme.colorScheme
    val subText =
        sub
            ?: if (p.live.isEmpty()) if (p.done.size == 1) "1 done" else "${p.done.size} done"
            else summary(p).joinToString(", ") { it.first }
    ListRow(
        shape,
        Modifier.semantics(mergeDescendants = true) {
            role = Role.Button
            stateDescription = if (open) "Expanded" else "Collapsed"
        },
        bg = if (open && sub == null) cs.surfaceContainerHigh else cs.surfaceContainer,
        onClick = onClick,
        minHeight = 64.dp,
        padding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
        trailing = {
            Icon(if (open) Icons.expand else Icons.chev, null, Modifier.size(20.dp), tint = x.text3)
        },
    ) {
        Text(
            p.name,
            style = MaterialTheme.typography.bodyLarge,
            fontWeight = FontWeight.SemiBold,
            color = if (sub != null) x.text2 else cs.onSurface,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            subText,
            style = MaterialTheme.typography.bodyMedium,
            color = x.text3,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun SimpleRow(
    text: String,
    shape: Shape,
    bg: Color,
    fg: Color,
    icon: ImageVector? = null,
    onClick: () -> Unit,
) {
    val ok = LocalTokens.current.ok
    ListRow(
        shape,
        bg = bg,
        onClick = onClick,
        minHeight = 48.dp,
        padding = PaddingValues(horizontal = 16.dp),
        leading =
            if (icon != null) {
                { Icon(icon, null, Modifier.size(18.dp), tint = ok) }
            } else null,
    ) {
        Text(
            text,
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = FontWeight.Medium,
            color = fg,
        )
    }
}

@Composable
private fun More(text: String, shape: Shape, onClick: () -> Unit) {
    val tk = LocalTokens.current
    SimpleRow(text, shape, tk.warnContainer, tk.onWarnContainer, onClick = onClick)
}

@Composable
private fun Fold(text: String, shape: Shape, onClick: () -> Unit) {
    SimpleRow(
        text,
        shape,
        MaterialTheme.colorScheme.surfaceContainerHigh,
        LocalExtra.current.text3,
        Icons.check,
        onClick,
    )
}

@Composable
private fun AllClear(vm: Seimei) {
    val tk = LocalTokens.current
    val reduced = reducedMotion()
    val slowSpec = ExpressiveMotion.slowSpatial<Float>()
    val since =
        remember(vm.board) {
            vm.board?.let(::board)?.tasks?.maxOfOrNull { it.doneAt }?.takeIf { it > 0 }
                ?: (System.currentTimeMillis() / 1000.0)
        }
    val arrive = remember { Animatable(if (reduced) 1f else .4f) }
    LaunchedEffect(Unit) { if (!reduced) arrive.animateTo(1f, slowSpec) }
    ListRow(
        RoundedCornerShape(16.dp),
        Modifier.padding(top = 16.dp),
        bg = tk.okContainer,
        minHeight = 68.dp,
        padding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
        leading = {
            Box(
                Modifier.size(40.dp)
                    .graphicsLayer {
                        scaleX = arrive.value
                        scaleY = arrive.value
                    }
                    .clip(shape("very-sunny"))
                    .background(tk.ok),
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.check, null, Modifier.size(24.dp), tint = tk.onOk)
            }
        },
    ) {
        Text(
            "All clear",
            style = MaterialTheme.typography.titleMedium,
            fontWeight = FontWeight.Bold,
            color = tk.onOkContainer,
        )
        Text(
            "Since ${clock(since)}",
            style = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = "tnum"),
            color = tk.onOkContainer,
        )
    }
}
