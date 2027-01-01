package com.hisamiowo.seimei

import androidx.activity.compose.*
import androidx.activity.result.*
import androidx.activity.result.contract.*
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.selection.*
import androidx.compose.foundation.shape.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.geometry.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.drawscope.*
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import androidx.lifecycle.*
import androidx.lifecycle.compose.*
import kotlinx.coroutines.*
import org.json.JSONObject

fun agentCounts(vm: Seimei): Pair<Int, Int> {
  val all = (vm.workers.map(::fromWorker) + vm.sessions.map { fromSession(it, vm.seen) }).filter { !it.archived }
  return all.count { it.state == "work" } to all.count { it.state == "ask" }
}

internal fun agentRank(a: Agent): Int =
  when {
    a.state == "ask" || a.card.isNotEmpty() -> 0
    a.bad -> 1
    a.state == "work" -> 2
    a.state == "idle" -> 3
    else -> 4
  }

@Composable
internal fun ActionButton(onClick: () -> Unit, enabled: Boolean = true,
  colors: ButtonColors = ButtonDefaults.filledTonalButtonColors(), icon: @Composable () -> Unit, label: String
) =
  FilledTonalButton(onClick, Modifier.fillMaxWidth().heightIn(min = 48.dp), enabled = enabled, colors = colors) {
    icon()
    Spacer(Modifier.width(8.dp))
    Text(label)
  }

@Composable
private fun HeaderButton(label: String, desc: String, onClick: () -> Unit) =
  FilledTonalButton(onClick, Modifier.heightIn(min = 48.dp).semantics { contentDescription = desc },
    contentPadding = PaddingValues(horizontal = 16.dp)
  ) {
    Text(label, style = Type.labelLarge, fontWeight = FontWeight.Medium, maxLines = 1)
  }

internal fun harnessLabel(vm: Seimei, r: JSONObject): String {
  val id = r.str("harness").removePrefix("acp:").ifEmpty { vm.defaultHarness }
  return vm.harnesses[id]?.label?.ifEmpty { id.cap() } ?: id.cap()
}

@Composable
private fun ProjectHeader(name: String, active: Int, total: Int, open: Boolean, onClick: () -> Unit) {
  val still = reducedMotion()
  val turn by
    animateFloatAsState(if (open) 180f else 0f, if (still) snap<Float>() else ExpressiveMotion.fastSpatial(),
      label = "phTurn"
    )
  val meta = if (active > 0) "$active active" else "$total ${if (total == 1) "agent" else "agents"}"
  GroupTitle(
    name,
    color = Palette.text2,
    trailing = meta,
    modifier =
      Modifier.clickable(onClick = onClick).semantics {
        role = Role.Button
        stateDescription = if (open) "Expanded" else "Collapsed"
      },
    trailingContent = {
      Spacer(Modifier.width(4.dp))
      Icon(Icons.chev, null, Modifier.size(20.dp).rotate(turn), tint = Palette.text3)
    }
  )
}

@Composable
fun AgentsTab(vm: Seimei) {
  if (vm.archOpen) return ArchiveList(vm)
  var showAll by remember { mutableStateOf(false) }
  var collapsed by remember { mutableStateOf(setOf<String>()) }
  val all =
    remember(vm.allWorkers, vm.workers, vm.sessions, vm.seen) {
      val liveWorkers = vm.workers.filter { it.str("state") in ACTIVE }.map(::fromWorker)
      val liveIds = liveWorkers.mapTo(HashSet()) { it.id }
      val doneWorkers =
        (vm.allWorkers ?: vm.workers)
          .filter { it.str("id") !in liveIds && it.str("state") !in ACTIVE && it.str("state") != "released" }
          .map(::fromWorker)
      (liveWorkers + vm.sessions.map { fromSession(it, vm.seen) } + doneWorkers).filter { !it.archived }
    }
  val archived = remember(vm.allWorkers, vm.workers, vm.sessions, vm.seen) { archivedAgents(vm) }
  if (all.isEmpty() && archived.isEmpty()) {
    EmptyState(Icons.agents, "No agents or sessions yet",
      "Ask ${vm.brand} to start an agent or open a terminal session."
    )
    return
  }
  val (activeAgents, doneAgents) =
    remember(all) {
      val (done, rest) = all.partition { it.state == "done" }
      rest.sortedWith(compareBy<Agent>(::agentRank).thenByDescending { it.since }) to
        done.sortedByDescending { it.since }
    }
  val shownDone = if (showAll) doneAgents else doneAgents.take(15)
  val projectGroups =
    remember(activeAgents, shownDone) {
      (activeAgents + shownDone)
        .groupBy(::agentProject)
        .map { (project, rows) ->
          val sorted = rows.sortedWith(compareBy<Agent>(::agentRank).thenByDescending { it.since })
          Triple(project, sorted, sorted.count { it.state == "work" || it.state == "ask" })
        }
        .sortedWith(
          compareBy<Triple<String, List<Agent>, Int>> { it.first == "General" }
            .thenBy { if (it.third > 0) 0 else 1 }
            .thenByDescending { it.third }
            .thenByDescending { it.second.maxOf { r -> r.since } }
        )
    }
  val list = rememberLazyListState()
  LaunchedEffect(list) { snapshotFlow { list.canScrollBackward }.collect { vm.lifted = it } }
  LazyColumn(Modifier.fillMaxSize(), state = list,
    contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp)
  ) {
    for ((project, rows, active) in projectGroups) {
      val open = project !in collapsed
      item("h-proj-$project") {
        ProjectHeader(project, active, rows.size, open) {
          collapsed = if (open) collapsed + project else collapsed - project
        }
      }
      if (open)
        grouped(
          "p-$project",
          rows.map { a ->
            GroupRow("${a.kind}-${a.id}") { shape ->
              val retry = if (a.kind == "worker" && a.end == "failed") ({ vm.workerRetry(a.id) }) else null
              if (a.state == "idle" || a.state == "done")
                SwipeToArchive(a, vm, shape) {
                  AgentRow(a, shape = shape, gap = false, showProject = false, onRetry = retry) { vm.open(a) }
                }
              else AgentRow(a, shape = shape, showProject = false, onRetry = retry) { vm.open(a) }
            }
          }
        )
    }
    if (doneAgents.size > shownDone.size)
      item("all") {
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
          TextButton({ showAll = true }) {
            Text("Show all ${doneAgents.size} finished", style = Type.labelLarge.copy(fontFeatureSettings = "tnum"))
          }
        }
      }
    if (archived.isNotEmpty()) item("archived") { ArchivedRow(archived.size) { vm.archOpen = true } }
  }
}

fun archivedAgents(vm: Seimei): List<Agent> =
  ((vm.allWorkers ?: vm.workers)
      .filter { it.optBoolean("archived") && it.str("state") !in ACTIVE && it.str("state") != "released" }
      .map(::fromWorker) + vm.sessions.filter { it.optBoolean("archived") }.map { fromSession(it, vm.seen) })
    .sortedByDescending { it.since }

fun searchLine(a: Agent, q: String): Pair<String, Int> {
  if (q.isEmpty()) return a.line to -1
  val text =
    if (a.line.lowercase().contains(q)) a.line else a.find.drop(1).firstOrNull { it.lowercase().contains(q) } ?: a.line
  val i = text.lowercase().indexOf(q)
  if (i <= 40) return text to i
  val from = text.lastIndexOf(' ', i - 24) + 1
  return "…" + text.substring(from) to i - from + 1
}

@Composable
fun SwipeToArchive(a: Agent, vm: Seimei, shape: Shape = RoundedCornerShape(16.dp), content: @Composable () -> Unit) =
  SwipeAction({ vm.setArchived(a, !a.archived) }, if (a.archived) "Unarchive" else "Archive", Icons.shelf,
    shape = shape, gap = 0.dp
  ) { content() }

@Composable
fun ArchivedRow(n: Int, sub: String = "$n archived ${if (n == 1) "agent" else "agents"}", onClick: () -> Unit) {
  ListRow(
    RoundedCornerShape(16.dp),
    Modifier.padding(top = 12.dp),
    onClick = onClick,
    leading = {
      Box(Modifier.size(42.dp).clip(RoundedCornerShape(8.dp)).background(Colors.surfaceContainerHigh),
        contentAlignment = Alignment.Center
      ) {
        Icon(Icons.shelf, null, Modifier.size(20.dp), tint = Palette.text3)
      }
    },
    trailing = { Icon(Icons.chev, null, Modifier.size(20.dp), tint = Palette.text3) }
  ) {
    Text("Archived", style = Type.bodyLarge, fontWeight = FontWeight.Medium)
    Text(sub, style = Type.bodyMedium.copy(fontFeatureSettings = "tnum"), color = Palette.text3)
  }
}

@Composable
fun ArchiveList(vm: Seimei) {
  val close = {
    vm.archOpen = false
    vm.archQuery = ""
  }
  val all = remember(vm.allWorkers, vm.workers, vm.sessions, vm.seen) { archivedAgents(vm) }
  val q = vm.archQuery.trim().lowercase()
  val hits =
    remember(all, q) { if (q.isEmpty()) all else all.filter { a -> a.find.any { it.lowercase().contains(q) } } }
  ArchiveScreen("Archived", vm.archQuery, { vm.archQuery = it },
    if (q.isEmpty()) "${all.size}" else "${hits.size} of ${all.size}",
    if (q.isEmpty()) "Nothing archived. Idle ones move here after 12 hours." else "No matches", close
  ) {
    grouped(
      "arch",
      hits.map { a ->
        GroupRow("${a.kind}-${a.id}") { shape ->
          SwipeToArchive(a, vm, shape) { AgentRow(a, q, shape = shape, gap = false) { vm.open(a) } }
        }
      }
    )
  }
}

fun Seimei.open(a: Agent) =
  when (a.kind) {
    "worker" -> openWorker(a.id)
    "thread" -> openThread(a.id)
    else -> openSession(a.id.toLong())
  }

@Composable
fun ShapeTile(name: String, size: Dp, bg: Color, content: @Composable () -> Unit) {
  val shapeName = remember(name) { shapeOf(name) }
  Box(Modifier.size(size).clip(shape(shapeName)).background(bg), contentAlignment = Alignment.Center) { content() }
}

@Composable
fun AgentTile(a: Agent) {
  val t = Tk
  if (a.state != "done") {
    val (bg, color) =
      when (a.state) {
        "ask" -> t.warn to t.onWarn
        "work" -> Colors.primary to Colors.onPrimary
        "idle" -> t.containerHighest to (if (a.bad) Colors.error else Palette.text2)
        else -> Colors.surfaceContainerHigh to (if (a.bad) Colors.error else Palette.text2)
      }
    ShapeTile(a.name, 44.dp, bg) {
      val icon =
        when (a.state) {
          "ask" -> Icons.question
          "work" -> a.icon ?: if (a.kind == "session") Icons.bash else Icons.pulse
          "idle" -> a.icon ?: Icons.clock
          else -> null
        }
      if (icon != null) Icon(icon, null, Modifier.size(20.dp), tint = color)
    }
    return
  }
  val glyph =
    when {
      a.bad -> Icons.alert
      a.end == "stopped" -> Icons.stopped
      a.end == "interrupted" -> Icons.restarted
      else -> Icons.check
    }
  Box(
    Modifier.size(44.dp).clip(CircleShape).background(Colors.surfaceContainerHigh),
    contentAlignment = Alignment.Center
  ) {
    Icon(glyph, null, Modifier.size(20.dp), tint = if (a.bad) Colors.error else Palette.text2)
  }
}

@Composable
fun AgentRow(a: Agent, query: String = "", shape: Shape = RoundedCornerShape(16.dp), gap: Boolean = true,
  showProject: Boolean = true, onRetry: (() -> Unit)? = null, onClick: () -> Unit
) {
  val t = Tk
  val ask = a.state == "ask" || a.card.isNotEmpty()
  val meta =
    buildList {
      if (a.workerCount > 0)
        add(
          if (a.activeWorkers > 0) "${a.activeWorkers}/${a.workerCount} active"
          else "${a.workerCount} ${if (a.workerCount == 1) "agent" else "agents"}"
        )
      if (a.cohort.isNotEmpty()) add("cohort: ${a.cohort}")
      if (a.sent > 0) add("Sent")
      if (a.quiet) add("Quiet")
    }
  val metaColor =
    when {
      ask -> t.onWarnContainer.copy(alpha = .8f)
      a.bad -> t.onErrorContainer.copy(alpha = .8f)
      else -> Palette.text3
    }
  val bg =
    when {
      ask -> t.warnContainer
      a.bad -> t.errorContainer
      a.state == "done" -> Colors.surfaceContainer.copy(alpha = .55f).compositeOver(Colors.surfaceContainerLow)
      else -> Colors.surfaceContainer
    }
  ListRow(
    shape,
    modifier = Modifier.padding(bottom = if (gap) 2.dp else 0.dp),
    bg = bg,
    onClick = onClick,
    minHeight = if (meta.isNotEmpty()) 88.dp else 72.dp,
    padding =
      PaddingValues(start = 10.dp, end = 16.dp, top = if (ask) 12.dp else 10.dp, bottom = if (ask) 12.dp else 10.dp),
    leading = { AgentTile(a) },
    trailing =
      if (onRetry != null)
        ({
          FilledTonalButton(onClick = onRetry, modifier = Modifier.heightIn(min = 48.dp),
            contentPadding = PaddingValues(horizontal = 14.dp),
            colors = ButtonDefaults.filledTonalButtonColors(containerColor = t.error, contentColor = t.onError)
          ) {
            Text("Retry", style = Type.labelLarge, fontWeight = FontWeight.SemiBold)
          }
        })
      else null
  ) {
    Row(verticalAlignment = Alignment.CenterVertically) {
      Text(
        a.name,
        Modifier.weight(1f),
        style = Type.bodyLarge,
        fontWeight = if (ask || a.bad) FontWeight.SemiBold else FontWeight.Medium,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        color =
          when {
            ask -> t.onWarnContainer
            a.bad -> t.onErrorContainer
            a.state == "done" || a.archived -> Palette.text2
            else -> Color.Unspecified
          }
      )
      Spacer(Modifier.width(8.dp))
      RelativeTimeText(
        a.since,
        a.state == "done",
        Type.labelMedium.copy(fontFeatureSettings = "tnum"),
        when {
          a.fresh -> Colors.primary
          ask -> t.onWarnContainer.copy(alpha = .8f)
          a.bad -> t.onErrorContainer.copy(alpha = .8f)
          else -> Palette.text3
        },
        if (a.fresh) FontWeight.Medium else null
      )
    }
    Spacer(Modifier.height(3.dp))
    val (line, at) = searchLine(a, query)
    val displayLine = if (a.card.isNotEmpty() && a.state != "ask") a.card else line
    val mark = Colors.primary.copy(alpha = .3f)
    val rendered = mdInline(displayLine)
    val hit = if (at >= 0 && displayLine == line) rendered.text.lowercase().indexOf(query) else -1
    val project = a.workspaceName.ifEmpty { a.project }
    Text(
      buildAnnotatedString {
        if (showProject && project.isNotEmpty() && project != a.name)
          withStyle(
            SpanStyle(fontWeight = FontWeight.Medium,
              color = if (ask) t.onWarnContainer else if (a.bad) t.onErrorContainer else Palette.text2
            )
          ) {
            append("$project, ")
          }
        val start = length
        append(rendered)
        if (hit >= 0) addStyle(SpanStyle(background = mark), start + hit, start + hit + query.length)
      },
      style = Type.bodyMedium,
      maxLines = if (ask || a.bad) 2 else 1,
      overflow = TextOverflow.Ellipsis,
      color =
        when {
          ask -> t.onWarnContainer
          a.bad -> t.onErrorContainer
          a.state == "work" -> Colors.onSurface
          else -> Palette.text3
        }
    )
    if (meta.isNotEmpty())
      Text(
        meta.joinToString(", "),
        Modifier.padding(top = 2.dp),
        style = Type.labelSmall,
        color = metaColor,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis
      )
  }
}

@Composable
fun ContextRing(pct: Int?, onClick: () -> Unit) {
  val n = (pct ?: 0).coerceIn(0, 100)
  val track = Colors.surfaceContainerHighest
  val fill = if (n >= 80) PEACH else Palette.text3
  Box(
    Modifier.size(48.dp).clip(CircleShape).clickable(onClick = onClick).semantics {
      contentDescription = if (pct == null) "Details" else "Context $n% used"
    },
    contentAlignment = Alignment.Center
  ) {
    if (pct == null) {
      Icon(Icons.info, null, Modifier.size(22.dp), tint = Palette.text2)
      return@Box
    }
    Canvas(Modifier.size(32.dp)) {
      val w = 3.dp.toPx()
      val r = Size(size.width - w, size.height - w)
      drawArc(track, 0f, 360f, false, Offset(w / 2, w / 2), r, style = Stroke(w))
      drawArc(fill, -90f, 360f * n / 100, false, Offset(w / 2, w / 2), r, style = Stroke(w, cap = StrokeCap.Round))
    }
    Text("$n", style = Type.labelSmall.copy(fontFeatureSettings = "tnum"), fontWeight = FontWeight.SemiBold,
      color = Palette.text2
    )
  }
}

private fun sessionStoppable(pg: Page): Boolean =
  pg.kind == "session" &&
    pg.row.str("status") == "busy" &&
    if (pg.row.has("stoppable")) pg.row.optBoolean("stoppable") else (pg.reach == null || pg.row.str("kind") == "dsh")

fun blocked(pg: Page): String? {
  if (pg.kind == "worker" || pg.kind == "thread") return null
  val ask = pg.ask
  pg.reach?.let {
    if (pg.via !in setOf("seimei", "job") || ask != null) return if (ask != null) "Answer on the server" else it
  }
  if (ask != null && !ask.optBoolean("answerable")) return "Answer on the server"
  if (pg.row.str("status") == "waiting" && ask == null)
    return "${pg.row.str("waiting_text").ifEmpty { "Waiting on the server" }}. Answer it there."
  return null
}

@Composable
fun AgentPage(vm: Seimei, pg: Page) {
  BackHandler(enabled = pg.details) { pg.details = false }
  val gesture = predictiveBack(!pg.details) { vm.closePage() }
  val thread = pg.kind == "thread"
  val draft = thread && pg.id.isEmpty()
  val a =
    when (pg.kind) {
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
        Text(
          if (isWorker) "Moves ${a.name} to your own terminal session and closes this page."
          else "Creates an approval card in Chat to hand ${a.name} off to ${vm.brand}."
        )
      },
      confirmButton = {
        Button({
          confirmHandoff = false
          vm.handoff(pg)
        }) {
          Text(if (isWorker) "Take over" else "Hand off")
        }
      },
      dismissButton = { TextButton({ confirmHandoff = false }) { Text("Cancel") } },
    )
  }
  @OptIn(ExperimentalLayoutApi::class) val imeVisible = WindowInsets.isImeVisible
  Surface(Modifier.fillMaxSize().then(gesture), color = Colors.surface) {
    Column(
      Modifier.fillMaxSize().statusBarsPadding().imePadding()
        .then(if (!imeVisible) Modifier.navigationBarsPadding() else Modifier)
    ) {
      val canHand =
        if (pg.kind == "worker")
          pg.row.optBoolean("started", true) && pg.row.str("state") !in setOf("released", "starting")
        else pg.row.opt("adoptable") as? Boolean ?: (pg.row.str("kind") in setOf("interactive", "background"))
      ListRow(
        RoundedCornerShape(0.dp),
        bg = Color.Transparent,
        minHeight = 64.dp,
        padding = PaddingValues(start = 4.dp, end = 8.dp),
        leading = {
          IconButton(vm::closePage, Modifier.size(48.dp)) {
            if (thread && vm.unread > 0)
              BadgedBox(
                badge = {
                  Badge(containerColor = Colors.primary, contentColor = Colors.onPrimary) {
                    Text(if (vm.unread > 99) "99+" else "${vm.unread}",
                      style = Type.labelSmall.copy(fontFeatureSettings = "tnum")
                    )
                  }
                }
              ) {
                Icon(Icons.back, "Back, ${vm.unread} unread in chat", Modifier.size(22.dp))
              }
            else Icon(Icons.back, "Back", Modifier.size(22.dp))
          }
        },
        trailing = {
          if (
            thread && !draft && pg.items.any { it is Item.Msg && it.role == "assistant" }
          )
            HeaderButton("Share", "Send to ${vm.brand}") { sending = true }
          if (!thread && canHand)
            HeaderButton(if (pg.kind == "worker") "Take over" else "Hand off",
              if (pg.kind == "worker") "Take over ${a.name}" else "Hand ${a.name} off to ${vm.brand}"
            ) {
              confirmHandoff = true
            }
          Spacer(Modifier.width(8.dp))
          if (!draft) ContextRing(a.context) { pg.details = true }
        }
      ) {
        Text(if (draft) "New project" else a.name, style = Type.titleLarge, maxLines = 1,
          overflow = TextOverflow.Ellipsis
        )
        if (thread) {
          val wc = pg.row.optInt("worker_count")
          val word =
            if (draft) "New"
            else if (a.state == "work") "Working"
            else "Idle"
          val agentNote = if (wc > 0) "$wc ${if (wc == 1) "agent" else "agents"}" else ""
          Text(listOf(pg.row.str("model"), word, agentNote).filter { it.isNotEmpty() }.joinToString(", "),
            Modifier.padding(top = 2.dp), style = Type.labelMedium, maxLines = 1,
            color = if (a.state == "work") Colors.primary else Palette.text3
          )
        } else Row(Modifier.padding(top = 2.dp), verticalAlignment = Alignment.CenterVertically) {
          val project = a.workspaceName.ifEmpty { a.project }
          if (project.isNotEmpty() && project != a.name) {
            Text(project, Modifier.weight(1f, fill = false), style = Type.labelMedium, color = Palette.text2,
              fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis
            )
            Text(", ", style = Type.labelMedium, color = Palette.text3)
          }
          val word =
            when (a.state) {
              "ask" -> "Needs you"
              "work" -> "Working"
              "idle" -> "Idle"
              else -> stateText(pg.row)
            }
          val ago = short(a.since)
          val base = if (a.state == "done" || ago == "now") word else "$word, $ago"
          Text(
            if (a.quiet) "$base, quiet" else base,
            style = Type.labelMedium.copy(fontFeatureSettings = "tnum"),
            color =
              when (a.state) {
                "ask" -> PEACH
                "work" -> Colors.primary
                else -> Palette.text3
              },
            maxLines = 1,
            overflow = TextOverflow.Ellipsis
          )
        }
      }
      val wsKids = if (thread) {
        val arr = pg.row.optJSONArray("workers")
        List(arr?.length() ?: 0) { i -> arr!!.optJSONObject(i) }.filterNotNull()
      } else emptyList()
      if (wsKids.isNotEmpty()) {
        val stillChip = reducedMotion()
        val chipSpec = if (stillChip) snap<Dp>() else ExpressiveMotion.fastSpatial()
        Row(
          Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 4.dp),
          horizontalArrangement = Arrangement.spacedBy(2.dp)
        ) {
          wsKids.forEachIndexed { idx, cw ->
            val cid = cw.str("id")
            val coh = cw.str("cohort")
            val lbl = "${cw.str("name").ifEmpty { cid }} (${cw.str("state")})"
            val src = remember { MutableInteractionSource() }
            val pressed by src.collectIsPressedAsState()
            val inner by animateDpAsState(if (pressed) 4.dp else 8.dp, chipSpec, label = "wsChip$idx")
            val start = if (idx == 0) 20.dp else inner
            val end = if (idx == wsKids.lastIndex) 20.dp else inner
            val chipShape = RoundedCornerShape(start, end, end, start)
            Row(
              Modifier.heightIn(min = 48.dp)
                .clip(chipShape)
                .background(Colors.secondaryContainer)
                .clickable(interactionSource = src, indication = LocalIndication.current) { vm.openWorker(cid) }
                .padding(horizontal = 12.dp, vertical = 8.dp),
              verticalAlignment = Alignment.CenterVertically,
              horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
              Text(lbl, style = Type.labelMedium, fontWeight = FontWeight.Medium, color = Colors.onSecondaryContainer)
              if (coh.isNotEmpty())
                Text(
                  coh,
                  Modifier.clip(RoundedCornerShape(8.dp))
                    .background(Colors.tertiaryContainer)
                    .padding(horizontal = 6.dp, vertical = 1.dp),
                  style = Type.labelSmall,
                  color = Colors.onTertiaryContainer
                )
            }
          }
        }
      }
      if (a.archived)
        AgentNotice(Icons.shelf,
          if (pg.kind != "session") "Archived. A message brings it back." else "Archived, still running", "Unarchive"
        ) { vm.setArchived(a, false) }
      val list = rememberLazyListState()
      val rows = pg.items.asReversed()
      val follow =
        rememberFollow(list,
          "${pg.items.lastOrNull()?.key}:${pg.sent.size}:${pg.ask?.str("tool_id")}:${pg.live?.str("tool_id")}", 0
        )
      Box(Modifier.weight(1f).fillMaxWidth()) {
        LazyColumn(Modifier.fillMaxSize(), state = list, reverseLayout = true,
          contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
          verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Bottom)
        ) {
          pg.ask?.let { ask -> item("ask-${ask.str("tool_id")}") { QuestionCard(vm, pg, ask) } }
          if (pg.kind == "worker" && pg.row.str("state") == "asking" && pg.row.str("question").isNotEmpty())
            item("wask") { QuestionCard(vm, pg, JSONObject().put("text", pg.row.str("question"))) }
          items(pg.sent.asReversed(), key = { "p" + it.cid }) { PendingMsg(it, vm) }
          items(rows, key = { it.key }, contentType = { it::class }) { Row(it, vm, pg.live) { f -> zoom = f } }
          if (rows.isEmpty() && pg.sent.isEmpty() && !draft) item("empty") { NotePill("Nothing yet", "") }
        }
        if (!follow.on) JumpLatest(list, follow, Modifier.align(Alignment.BottomEnd))
      }
      PageComposer(vm, pg, a)
    }
  }
  if (pg.details) if (thread) ThreadDetails(vm, pg) else Details(vm, pg)
  zoom?.let { Zoom(vm, it) { zoom = null } }
}

@Composable
private fun AgentNotice(icon: ImageVector, text: String, action: String, onClick: () -> Unit) {
  ListRow(RoundedCornerShape(16.dp), modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 4.dp),
    bg = Colors.surfaceContainer, padding = PaddingValues(start = 14.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
    minHeight = 56.dp,
    leading = { Icon(icon, null, Modifier.size(20.dp), tint = Palette.text3) },
    trailing = { TextButton(onClick) { Text(action) } }
  ) {
    Text(text, Modifier.padding(vertical = 6.dp), style = Type.bodyMedium, color = Palette.text2)
  }
}

@Composable
private fun JumpLatest(list: LazyListState, follow: Follow, modifier: Modifier = Modifier) {
  val scope = rememberCoroutineScope()
  Row(
    modifier.padding(16.dp).height(48.dp).shadow(3.dp, RoundedCornerShape(16.dp))
      .clip(RoundedCornerShape(16.dp)).background(Colors.secondaryContainer)
      .clickable {
        scope.launch {
          list.animateScrollToItem(0)
          follow.on = true
        }
      }
      .semantics(mergeDescendants = true) { contentDescription = "Jump to latest" }
      .padding(start = 14.dp, end = 18.dp),
    verticalAlignment = Alignment.CenterVertically,
    horizontalArrangement = Arrangement.spacedBy(8.dp)
  ) {
    Icon(Icons.down, null, Modifier.size(20.dp), tint = Colors.onSecondaryContainer)
    Text("Latest", style = Type.labelLarge, fontWeight = FontWeight.Medium, color = Colors.onSecondaryContainer)
  }
}

@Composable
fun QuestionCard(vm: Seimei, pg: Page, ask: JSONObject) {
  val q = JsonReader(ask).list("questions").firstOrNull()
  val canTap = ask.optBoolean("answerable") && pg.reach == null
  var picked by rememberSaveable(ask.str("tool_id")) { mutableStateOf(0) }
  var sentAt by rememberSaveable(ask.str("tool_id")) { mutableStateOf(0L) }
  LaunchedEffect(sentAt) {
    if (sentAt > 0) {
      delay(maxOf(0L, 10_000 - (System.currentTimeMillis() - sentAt)))
      picked = 0
      sentAt = 0
    }
  }
  Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Tk.warnContainer).padding(16.dp),
    verticalArrangement = Arrangement.spacedBy(12.dp)
  ) {
    Row(verticalAlignment = Alignment.Top) {
      Box(Modifier.size(40.dp).clip(RoundedCornerShape(12.dp)).background(Tk.warn), contentAlignment = Alignment.Center
      ) {
        Icon(Icons.question, null, Modifier.size(18.dp), tint = Tk.onWarn)
      }
      Spacer(Modifier.width(12.dp))
      Column(Modifier.weight(1f)) {
        Text(q?.str("question") ?: ask.str("text").ifEmpty { "A question" }, fontSize = 16.sp, lineHeight = 24.sp,
          fontWeight = FontWeight.Medium, color = Tk.onWarnContainer, modifier = Modifier.semantics { heading() }
        )
      }
    }
    if (q != null && pg.reach == null) {
      val opts = JsonReader(q).list("options")
      GroupedColumn(
        opts.mapIndexed { i, o ->
          val n = i + 1
          GroupRow("$n") { shape ->
            val enabled = canTap && picked == 0
            ListRow(
              shape,
              modifier = Modifier.alpha(if (canTap || picked == n) 1f else .7f),
              bg = Tk.warn.copy(alpha = .10f).compositeOver(Tk.warnContainer),
              onClick =
                if (enabled)
                  ({
                    picked = n
                    vm.pageAnswer(n) { ok -> if (ok) sentAt = System.currentTimeMillis() else picked = 0 }
                  })
                else null,
              minHeight = 56.dp,
              padding = PaddingValues(horizontal = 14.dp, vertical = 12.dp)
            ) {
              Row(verticalAlignment = Alignment.CenterVertically) {
                Text(o.str("label"), style = Type.labelLarge, fontWeight = FontWeight.Medium,
                  color = Tk.onWarnContainer, modifier = Modifier.weight(1f)
                )
                if (picked == n && sentAt > 0) Text("Sent", style = Type.labelMedium, color = Colors.primary)
              }
              if (o.str("description").isNotEmpty()) {
                Spacer(Modifier.height(3.dp))
                Text(o.str("description"), style = Type.bodySmall,
                  color = Tk.onWarnContainer.copy(alpha = .82f)
                )
              }
            }
          }
        }
      )
    }
    if (q != null && !canTap)
      Text("Answer on the server", fontSize = 12.sp, color = Tk.onWarnContainer.copy(alpha = .82f),
        modifier = Modifier.padding(horizontal = 4.dp)
      )
  }
}

@Composable
fun PageComposer(vm: Seimei, pg: Page, a: Agent) {
  val pick =
    rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(Seimei.MAX_FILES)) {
      vm.pageAttach(it)
    }
  val pickFiles =
    rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { vm.pageAttach(it) }
  val why = blocked(pg)
  val name = if (a.name.length > 22) a.name.take(21).trim() + "…" else a.name
  val asking = pg.ask != null || (pg.kind == "worker" && pg.row.str("state") == "asking")
  val hint =
    when {
      pg.kind == "thread" && pg.id.isEmpty() -> "Ask on the side"
      why != null -> if (pg.kind == "thread") why else "Can't reply from here right now"
      asking -> "Your answer"
      else -> "Message $name"
    }
  val runs =
    when (pg.kind) {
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
  val note = pg.note ?: why
  val quote =
    pg.row.optJSONObject("quote")?.str("text")?.takeIf { pg.kind == "thread" && pg.id.isEmpty() && it.isNotEmpty() }
  ComposerBar(
    vm = vm,
    draft = pg.draft,
    onDraft = { pg.draft = it },
    hint = hint,
    target = pg.chatKey,
    asrChat = pg.chatKey,
    attachments = pg.files,
    onDetach = { if (it is Attachment.Doc) vm.pageDetach(it) },
    onPickPhotos = { pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
    onPickFiles = { pickFiles.launch(arrayOf("*/*")) },
    onReceiveContent = { uris, mime, hold -> vm.pageAttach(uris, mime, hold) },
    onSend = vm::pageSend,
    running = runs,
    stopping = pg.stopping,
    onStop = {
      pg.stopping = true
      vm.workerStop(pg.id, pg.kind) { pg.stopping = false }
    },
    enabled = why == null,
    maxLines = 6,
    modifier = Modifier.onSizeChanged { vm.pageBarPx = it.height }.padding(start = 12.dp, end = 12.dp, bottom = 12.dp),
    topSlot =
      if (note != null || quote != null)
        ({
          if (note != null)
            Text(note, fontSize = 13.sp, color = if (pg.note != null) Colors.error else Palette.text3,
              modifier = Modifier.padding(start = 4.dp, end = 4.dp, bottom = 8.dp)
            )
          if (quote != null)
            Row(Modifier.padding(start = 4.dp, end = 4.dp, bottom = 8.dp),
              verticalAlignment = Alignment.CenterVertically
            ) {
              Icon(Icons.reply, null, Modifier.size(16.dp), tint = Palette.text3)
              Spacer(Modifier.width(8.dp))
              Text(anchorText(quote), fontSize = 13.sp, color = Palette.text3, maxLines = 1,
                overflow = TextOverflow.Ellipsis
              )
            }
        })
      else null
  )
}

val EFFORTS = listOf("low", "medium", "high", "xhigh", "max")
val MODELS = listOf("opus", "sonnet", "haiku")
val MODE_LABEL =
  mapOf("plan" to "Plan first", "default" to "Ask first", "acceptEdits" to "Allow edits", "auto" to "Auto",
    "dontAsk" to "Allowed only", "bypassPermissions" to "Bypass"
  )
val MODE_NOTE =
  mapOf("acceptEdits" to "Commands still ask", "auto" to "Agent decides", "dontAsk" to "Never asks",
    "bypassPermissions" to "Deny rules still apply"
  )

data class HarnessCaps(val models: List<String>?, val effort: Boolean,
  val efforts: List<String> = if (effort) EFFORTS else emptyList(), val label: String = ""
)

data class ParsedHarnesses(val map: Map<String, HarnessCaps>, val default: String, val thread: String = default)

private fun parseHarnessObj(id: String, v: JSONObject): HarnessCaps {
  val r = JsonReader(v)
  val models = v.optJSONArray("models")?.strList()
  val efforts = v.optJSONArray("efforts")?.strList()
  val effort =
    when {
      efforts != null -> efforts.isNotEmpty()
      r.has("effort") -> r.bool("effort", true)
      r.has("supports_effort") -> r.bool("supports_effort", true)
      else -> true
    }
  return HarnessCaps(models, effort, efforts ?: if (effort) EFFORTS else emptyList(), r.str("label").ifEmpty { id })
}

fun parseHarnesses(hello: JSONObject?): ParsedHarnesses {
  if (hello == null) return ParsedHarnesses(emptyMap(), "", "")
  val h = JsonReader(hello)
  val raw = hello.optJSONObject("harnesses")
  if (raw != null) {
    val r = JsonReader(raw)
    val def = r.str("default").ifEmpty { h.str("default_harness") }.ifEmpty { h.str("harness") }.removePrefix("acp:")
    val thread = r.str("thread").ifEmpty { def }.removePrefix("acp:")
    val out = linkedMapOf<String, HarnessCaps>()
    val items = r.list("items")
    if (items.isNotEmpty())
      for (v in items) {
        val id = v.str("id").removePrefix("acp:")
        if (id.isNotEmpty()) out[id] = parseHarnessObj(id, v)
      }
    else {
      val list = raw.optJSONObject("list") ?: raw
      for (k in list.keys()) {
        val v = list.optJSONObject(k) ?: continue
        val id = k.removePrefix("acp:")
        out[id] = parseHarnessObj(id, v)
      }
    }
    return ParsedHarnesses(out, def, thread)
  }
  val def = h.str("default_harness").ifEmpty { h.str("harness") }.removePrefix("acp:")
  val top = h.strList("models")
  return ParsedHarnesses(if (top.isNotEmpty()) mapOf("default" to HarnessCaps(top, true, EFFORTS)) else emptyMap(), def,
    def
  )
}

private fun lookupHarness(map: Map<String, HarnessCaps>, raw: String): HarnessCaps? {
  val id = raw.trim().removePrefix("acp:")
  return if (id.isEmpty()) null else map[id] ?: map[raw.trim()]
}

private fun harnessEntry(row: JSONObject, map: Map<String, HarnessCaps>, fallback: String): HarnessCaps? {
  if (map.isEmpty()) return null
  val model = row.str("model")
  lookupHarness(map, row.str("harness"))?.let {
    return it
  }
  if (model.isNotEmpty())
    map.values
      .firstOrNull { it.models != null && model in it.models }
      ?.let {
        return it
      }
  return lookupHarness(map, fallback) ?: map["default"] ?: map.values.firstOrNull()
}

fun harnessModels(row: JSONObject, map: Map<String, HarnessCaps>, fallback: String = ""): List<String> {
  val r = JsonReader(row)
  val inline = r.strList("models")
  if (inline.isNotEmpty()) return inline
  val entry = harnessEntry(row, map, fallback)
  val base =
    if (entry?.models != null) {
      if (entry.models.isEmpty()) return emptyList()
      entry.models.toMutableList()
    } else MODELS.toMutableList()
  val model = r.str("model")
  if (model.isNotEmpty() && model !in base) base.add(0, model)
  return base
}

fun harnessEfforts(row: JSONObject, map: Map<String, HarnessCaps>, fallback: String = ""): List<String> {
  val r = JsonReader(row)
  if (r.has("effort_supported") && !r.bool("effort_supported", true)) return emptyList()
  if (r.has("supports_effort") && !r.bool("supports_effort", true)) return emptyList()
  row.optJSONArray("efforts")?.let {
    return it.strList()
  }
  val entry = harnessEntry(row, map, fallback) ?: return EFFORTS
  return if (entry.effort) entry.efforts.ifEmpty { EFFORTS } else emptyList()
}

private fun pillLabel(v: String): String =
  when (v) {
    "medium" -> "Med"
    "xhigh" -> "XHigh"
    else -> v.cap()
  }

@Composable
fun Pills(values: List<String>, on: String, pick: (String) -> Unit) =
  ConnectedButtonGroup(values.map { it to pillLabel(it) }, on, pick)

@Composable
fun ChangeSheet(vm: Seimei, pg: Page, done: () -> Unit) {
  val r = pg.row
  val scope = rememberCoroutineScope()
  val models = vm.modelsFor(r)
  val efforts = vm.effortsFor(r)
  val harnessLabel = harnessLabel(vm, r)
  val effortNow = r.str("effort_next").ifEmpty { r.str("effort") }.ifEmpty { r.str("effort_now") }
  var effort by remember { mutableStateOf(effortNow.ifEmpty { "high" }) }
  var model by remember { mutableStateOf(r.str("model")) }
  var mode by remember { mutableStateOf(r.str("mode")) }
  var sending by remember { mutableStateOf(false) }
  var error by remember { mutableStateOf<String?>(null) }
  if (harnessLabel.isNotEmpty()) Fact("Harness", harnessLabel)
  if (efforts.isNotEmpty()) {
    Text("Effort", style = Type.labelLarge, color = Palette.text3)
    Pills(efforts, effort) { effort = it }
  }
  if (models.isNotEmpty()) {
    Text("Model", style = Type.labelLarge, color = Palette.text3)
    Pills(models, model) { model = it }
  }
  Text("From its next turn. A new model rebuilds the cache once.", style = Type.bodySmall, color = Palette.text3)
  Text("Permissions", style = Type.labelLarge, color = Palette.text3)
  val shown =
    listOf("plan", "default", "acceptEdits", "bypassPermissions").let {
      if (r.str("mode") in it) it else it.take(3) + r.str("mode") + it.last()
    }
  GroupedColumn(
    shown.map { m ->
      GroupRow(m) { shape ->
        val picked = m == mode
        val note = MODE_NOTE[m].orEmpty()
        Row(
          Modifier.fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(shape)
            .background(if (picked) Colors.primaryContainer else Colors.surfaceContainerHigh)
            .selectable(selected = picked, role = Role.RadioButton) { mode = m }
            .padding(horizontal = 14.dp, vertical = 10.dp),
          verticalAlignment = Alignment.CenterVertically
        ) {
          RadioButton(selected = picked, onClick = null)
          Spacer(Modifier.width(12.dp))
          Column(Modifier.weight(1f)) {
            Text(MODE_LABEL[m] ?: m, style = Type.bodyLarge,
              color = if (picked) Colors.onPrimaryContainer else Colors.onSurface
            )
            if (note.isNotEmpty())
              Text(note, style = Type.bodySmall,
                color = if (picked) Colors.onPrimaryContainer.copy(alpha = .8f) else Palette.text3
              )
          }
        }
      }
    },
    modifier = Modifier.selectableGroup()
  )
  error?.let { Text(it, style = Type.bodySmall, color = Colors.error) }
  Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
    TextButton(done) { Text("Cancel") }
    Spacer(Modifier.width(8.dp))
    Button(
      {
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
      },
      enabled = !sending
    ) {
      Text("Apply")
    }
  }
}

@Composable
fun Details(vm: Seimei, pg: Page) {
  val r = pg.row
  val scope = rememberCoroutineScope()
  val clip = androidx.compose.ui.platform.LocalClipboard.current
  var changing by remember { mutableStateOf(false) }
  var showDetails by remember { mutableStateOf(false) }
  var muting by remember { mutableStateOf(false) }
  var armed by remember { mutableStateOf(false) }
  var sending by remember { mutableStateOf(false) }
  var actionError by remember { mutableStateOf<String?>(null) }
  LaunchedEffect(pg) { vm.loadMetrics(pg) }
  if (changing) {
    SheetScaffold({ changing = false }, "Change ${r.str("name")}") { ChangeSheet(vm, pg) { changing = false } }
    return
  }
  val isWorker = pg.kind == "worker"
  val state = r.str("state")
  val a = if (isWorker) fromWorker(r) else fromSession(r, vm.seen)
  val harnessDisplay = harnessLabel(vm, r)
  val effortNow = r.str("effort").ifEmpty { r.str("effort_now") }
  val effortText =
    if (r.str("effort_next").isNotEmpty())
      "${effortNow.ifEmpty { "default" }} -> ${r.str("effort_next")} at its next turn"
    else if (effortNow.isEmpty()) "" else effortNow
  val hasModel = vm.modelsFor(r).isNotEmpty()
  val hasEffort = vm.effortsFor(r).isNotEmpty()
  val tunable = isWorker && state !in listOf("released", "laptop")
  val m = pg.metrics
  val tok = m?.optJSONObject("tokens")
  val totalTok = listOf("input", "output", "cache_read", "cache_write").sumOf { tok?.optLong(it) ?: 0L }
  val cachedTok = (tok?.optLong("cache_read") ?: 0L) + (tok?.optLong("cache_write") ?: 0L)
  val costVal = if (m != null) usd(m.optDouble("usd")) else "--"
  val tokensVal = if (m != null) fmtTok(totalTok) else "--"
  val tokensSub =
    when {
      m == null -> "Loading"
      totalTok > 0L -> "${cachedTok * 100 / totalTok}% cached"
      else -> "No tokens yet"
    }
  val timeVal = if (m != null) fmtDur(m.optDouble("busy").takeIf { it > 0.0 } ?: m.optDouble("wall")) else "--"
  val createdAt = r.optDouble("created").takeIf { it > 0.0 } ?: r.optDouble("started")
  val timeSub =
    when {
      m == null && createdAt <= 0.0 -> "Loading"
      createdAt > 0.0 -> "Since ${clock(createdAt)}"
      else -> "Wall ${fmtDur(m?.optDouble("wall") ?: 0.0)}"
    }
  val statusWord =
    when (a.state) {
      "ask" -> "Needs you"
      "work" -> "Working"
      "idle" -> "Idle"
      else -> stateText(r)
    }
  val statusBg =
    when (a.state) {
      "ask" -> Tk.warnContainer
      "work" -> Colors.primaryContainer
      "idle" -> Colors.surfaceContainerHigh
      else -> if (a.bad) Tk.errorContainer else Colors.surfaceContainerHigh
    }
  val statusFg =
    when (a.state) {
      "ask" -> Tk.onWarnContainer
      "work" -> Colors.onPrimaryContainer
      "idle" -> Palette.text2
      else -> if (a.bad) Tk.onErrorContainer else Palette.text2
    }
  val canLaptop = isWorker && state != "laptop" && state != "released" && r.optBoolean("started", true)
  val activeWorker = isWorker && state in ACTIVE
  val stoppable = activeWorker || sessionStoppable(pg)
  val toggleQuiet = {
    if (!muting) {
      muting = true
      scope.launch {
        vm.workerTune(pg, JSONObject().put("quiet", !r.optBoolean("quiet")))?.let { vm.snack = it }
        muting = false
      }
    }
  }
  val facts =
    buildList<Triple<String, String, Boolean>> {
      fun fact(k: String, v: String, mono: Boolean = false) {
        if (v.isNotEmpty()) add(Triple(k, v, mono))
      }
      fact("Project", r.str("workspace_name").ifEmpty { r.str("workspace_id") })
      fact("Cohort", r.str("cohort"))
      if (!tunable || !hasModel) fact("Model", r.str("model"))
      if (!tunable && effortText.isNotEmpty()) fact("Effort", effortText)
      if (!tunable && isWorker) fact("Wakeups", if (r.optBoolean("quiet")) "Muted" else "On")
      r.optJSONObject("worktree")?.let { wt ->
        fact("Worktree",
          "${wt.str("branch")} of ${home(wt.str("repo"))}" + if (wt.optBoolean("removed")) " (removed)" else "", true
        )
      }
      fact("Compacts at", r.str("context_cap"))
      fact("Subagents", r.str("subagents"))
      val chs = JsonReader(r).strList("channels")
      if (chs.isNotEmpty()) fact("Channels", chs.joinToString(", ") { "#$it" }, true)
      val peers = JsonReader(r).strList("can_message")
      if (peers.isNotEmpty()) fact("Linked peers", "${peers.size} linked")
      r.context()?.let { fact("Context", "$it% used") }
      val time =
        atTime(r.optDouble(if (isWorker) "created" else "active"))
          .let { if (it.startsWith("at ")) "today $it" else it }
          .cap()
      fact(if (isWorker) "Started" else "Last active", time)
      if (isWorker) pg.metrics?.let { mt ->
        for ((k, v) in metricFacts(mt, vm.brand)) if (k !in setOf("Cost", "Tokens", "Time")) fact(k, v)
      }
    }
  SheetScaffold(
    onDismiss = { pg.details = false },
    header = {
      SheetHero({ AgentTile(a) }, r.str("name").ifEmpty { a.name }, a.context) {
        InfoPill(statusWord, statusBg, statusFg)
        if (harnessDisplay.isNotEmpty()) InfoPill(harnessDisplay, Colors.primaryContainer, Colors.onPrimaryContainer)
      }
    },
    footer = {
      Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        actionError?.let { Text(it, style = Type.bodySmall, color = Colors.error) }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
          if (canLaptop)
            FilledTonalButton(
              onClick = {
                if (state in ACTIVE && !armed) {
                  armed = true
                  return@FilledTonalButton
                }
                sending = true
                scope.launch {
                  actionError = vm.workerLaptop(pg.id)?.let { "Couldn't open ${r.str("name")} on the server: $it" }
                  sending = false
                  armed = false
                }
              },
              enabled = !sending,
              modifier = Modifier.weight(1f).heightIn(min = 48.dp)
            ) {
              Icon(Icons.laptop, null, Modifier.size(18.dp))
              Spacer(Modifier.width(8.dp))
              Text(if (armed) "Confirm terminal" else "Terminal", maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
          if (stoppable)
            Button(
              onClick = {
                pg.stopping = true
                vm.workerStop(pg.id, pg.kind) { pg.stopping = false }
                pg.details = false
              },
              enabled = !pg.stopping,
              modifier = Modifier.weight(1f).heightIn(min = 48.dp),
              colors = ButtonDefaults.buttonColors(containerColor = Colors.errorContainer,
                contentColor = Colors.onErrorContainer
              )
            ) {
              Box(Modifier.size(12.dp).clip(RoundedCornerShape(3.dp)).background(Colors.onErrorContainer))
              Spacer(Modifier.width(8.dp))
              Text("Stop")
            }
          else if (isWorker && state == "failed")
            FilledTonalButton(
              onClick = {
                pg.details = false
                vm.workerRetry(pg.id)
              },
              modifier = Modifier.weight(1f).heightIn(min = 48.dp)
            ) {
              Text("Retry")
            }
          else if (!isWorker || state == "laptop" || state == "released" || a.state == "done")
            FilledTonalButton(
              onClick = {
                pg.details = false
                vm.setArchived(a, !a.archived)
              },
              modifier = Modifier.weight(1f).heightIn(min = 48.dp)
            ) {
              Icon(Icons.shelf, null, Modifier.size(18.dp))
              Spacer(Modifier.width(8.dp))
              Text(if (a.archived) "Unarchive" else "Archive")
            }
        }
      }
    }
  ) {
    if (isWorker && r.str("card").isNotEmpty())
      ListRow(RoundedCornerShape(16.dp), bg = Tk.warnContainer,
        padding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
        leading = { Icon(Icons.lock, null, Modifier.size(18.dp), tint = Tk.onWarnContainer) }
      ) {
        Text("Needs you: ${r.str("card").removePrefix("wants to ").substringBefore(':')}", style = Type.bodyMedium,
          fontWeight = FontWeight.Medium, color = Tk.onWarnContainer
        )
      }
    SheetStatTrio(costVal, "Session total", tokensVal, tokensSub, timeVal, timeSub)
    if (isWorker && (r.str("task").isNotEmpty() || r.optJSONObject("now") != null))
      TaskRow(r.str("task"), r.optJSONObject("now"))
    if (tunable) {
      GroupTitle("Controls", Palette.text2, start = 4.dp, top = 4.dp, bottom = 2.dp)
      GroupedColumn(
        buildList {
          add(
            GroupRow("harness-model") { s ->
              val modelRow = listOf(harnessDisplay, r.str("model").ifEmpty { "default" }, effortText)
                .filter { it.isNotEmpty() }.joinToString(", ")
              SheetItem("Harness and model", modelRow, s, onClick = if (hasModel || hasEffort) ({ changing = true }) else null)
            }
          )
          add(
            GroupRow("permissions") { s ->
              SheetItem("Permissions", MODE_LABEL[r.str("mode")] ?: r.str("mode"), s) { changing = true }
            }
          )
          add(
            GroupRow("wakeups") { s ->
              SheetItem("Wakeups", if (r.optBoolean("quiet")) "Muted" else "Notify on asks and finish", s,
                trailing = {
                  Switch(checked = !r.optBoolean("quiet"), onCheckedChange = { toggleQuiet() }, enabled = !muting)
                }
              )
            }
          )
        }
      )
    }
    Spacer(Modifier.height(2.dp))
    SheetToggleHeader("Details and environment", showDetails) { showDetails = !showDetails }
    if (showDetails) {
      Spacer(Modifier.height(4.dp))
      GroupedColumn(
        buildList {
          val cwd = home(r.str("cwd"))
          if (r.str("cwd").isNotEmpty())
            add(
              GroupRow("folder") { s ->
                SheetItem("Folder", cwd, s, mono = true,
                  trailing = {
                    TextButton({
                      scope.launch {
                        clip.setClipEntry(
                          androidx.compose.ui.platform.ClipEntry(
                            android.content.ClipData.newPlainText("folder", cwd)
                          )
                        )
                      }
                      vm.snack = "Copied"
                    }) { Text("Copy") }
                  }
                )
              }
            )
          for ((k, v, mono) in facts) add(GroupRow(k) { s -> SheetItem(k, v, s, mono = mono) })
        }
      )
    }
    if (pg.kind == "session")
      Text(
        if (pg.via == "seimei") "Relayed via ${vm.brand} (terminal is read-only)."
        else if (pg.via == "job") "Messages go to its background job as your replies."
        else pg.reach ?: "Typed into its terminal on the server",
        style = Type.bodySmall,
        color = Palette.text3
      )
  }
}

@Composable
fun TaskRow(text: String, now: JSONObject? = null) {
  var open by remember(text) { mutableStateOf(false) }
  val head = now?.let { "Now on ${it.str("id")}" } ?: "Task"
  val preview = now?.str("title") ?: text
  val full = if (now != null) "${now.str("title")}\n\nFirst task: $text" else text
  Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Colors.surfaceContainerHigh)) {
    ListRow(
      RoundedCornerShape(16.dp),
      bg = Color.Transparent,
      onClick = { open = !open },
      minHeight = 72.dp,
      padding = PaddingValues(start = 12.dp, end = 16.dp, top = 8.dp, bottom = 8.dp),
      leading = {
        Box(Modifier.size(32.dp).clip(RoundedCornerShape(8.dp)).background(Colors.secondaryContainer),
          contentAlignment = Alignment.Center
        ) {
          Icon(Icons.list, null, Modifier.size(18.dp), tint = Colors.onSecondaryContainer)
        }
      },
      trailing = {
        Icon(Icons.chev, null, Modifier.size(20.dp).then(if (open) Modifier.rotate(90f) else Modifier),
          tint = Palette.text3
        )
      }
    ) {
      Text(head, style = Type.bodyMedium, fontWeight = FontWeight.Medium)
      if (!open)
        Text(mdInline(preview), style = Type.bodySmall, color = Palette.text3, maxLines = 1,
          overflow = TextOverflow.Ellipsis
        )
    }
    if (open)
      Box(
        Modifier.heightIn(max = 260.dp)
          .verticalScroll(rememberScrollState())
          .padding(start = 16.dp, end = 16.dp, bottom = 14.dp)
      ) {
        Md(full, 14, Palette.text2)
      }
  }
}
