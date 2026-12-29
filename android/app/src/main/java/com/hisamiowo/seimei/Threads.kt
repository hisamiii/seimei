package com.hisamiowo.seimei

import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.text.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.input.*
import androidx.compose.ui.unit.*
import kotlinx.coroutines.launch
import org.json.JSONObject

@Composable
fun ThreadsTab(vm: Seimei) {
  if (vm.threadArchOpen) return ThreadArchive(vm)
  val (open, work, idle) =
    remember(vm.threads) {
      val list = vm.threads.map(::fromThread)
      Triple(list, list.filter { it.state == "work" }, list.filter { it.state != "work" })
    }
  if (open.isEmpty() && vm.threadsArchived == 0) {
    EmptyState(Icons.thread, "No workspaces yet", "Start one here, use /fork in chat, or hold a message.",
      "Fork chat" to { vm.forkWorkspace() }
    )
    return
  }
  val list = rememberLazyListState()
  LaunchedEffect(list) { snapshotFlow { list.canScrollBackward }.collect { vm.lifted = it } }
  LazyColumn(Modifier.fillMaxSize(), state = list,
    contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp)
  ) {
    item("ws-actions") {
      val still = reducedMotion()
      val cornerSpec = if (still) snap<Dp>() else ExpressiveMotion.fastSpatial()
      val newSrc = remember { MutableInteractionSource() }
      val forkSrc = remember { MutableInteractionSource() }
      val newDown by newSrc.collectIsPressedAsState()
      val forkDown by forkSrc.collectIsPressedAsState()
      val newInner by animateDpAsState(if (newDown) 4.dp else 8.dp, cornerSpec, label = "wsNewR")
      val forkInner by animateDpAsState(if (forkDown) 4.dp else 8.dp, cornerSpec, label = "wsForkR")
      Row(Modifier.fillMaxWidth().padding(vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        Button(
          onClick = { vm.openDraft() },
          modifier = Modifier.weight(1f).heightIn(min = 48.dp),
          shape = RoundedCornerShape(24.dp, newInner, newInner, 24.dp),
          interactionSource = newSrc
        ) {
          Icon(Icons.compose, null, Modifier.size(18.dp))
          Spacer(Modifier.width(8.dp))
          Text("New workspace")
        }
        FilledTonalButton(
          onClick = { vm.forkWorkspace() },
          modifier = Modifier.weight(1f).heightIn(min = 48.dp),
          shape = RoundedCornerShape(forkInner, 24.dp, 24.dp, forkInner),
          interactionSource = forkSrc
        ) {
          Icon(Icons.thread, null, Modifier.size(18.dp))
          Spacer(Modifier.width(8.dp))
          Text("Fork chat")
        }
      }
    }
    for ((title, color, rows) in listOf(Triple("Working", 0, work), Triple("Idle", 1, idle))) {
      if (rows.isEmpty()) continue
      item("h-$title") { GroupTitle(title, if (color == 0) MAUVE else Palette.text3) }
      grouped(
        "t$title",
        rows.map { a ->
          GroupRow(a.id) { s ->
            if (a.state == "idle") SwipeToArchive(a, vm, s) { AgentRow(a, shape = s, gap = false) { vm.open(a) } }
            else AgentRow(a, shape = s) { vm.open(a) }
          }
        },
        gap = 0.dp
      )
    }
    if (vm.threadsArchived > 0)
      item("archived") {
        ArchivedRow(vm.threadsArchived, "${vm.threadsArchived} workspace${if (vm.threadsArchived == 1) "" else "s"}") {
          vm.threadArchOpen = true
          vm.loadThreads()
        }
      }
  }
}

@Composable
private fun ThreadArchive(vm: Seimei) {
  val close = {
    vm.threadArchOpen = false
    vm.threadArchQuery = ""
  }
  val all =
    remember(vm.allThreads) { (vm.allThreads ?: emptyList()).filter { it.optBoolean("archived") }.map(::fromThread) }
  val q = vm.threadArchQuery.trim().lowercase()
  val hits =
    remember(all, q) { if (q.isEmpty()) all else all.filter { a -> a.find.any { it.lowercase().contains(q) } } }
  ArchiveScreen("Archived", vm.threadArchQuery, { vm.threadArchQuery = it },
    if (q.isEmpty()) "${all.size}" else "${hits.size} of ${all.size}",
    if (q.isEmpty()) "Nothing archived. Quiet ones move here after a day." else "No matches", close
  ) {
    grouped(
      "ta",
      hits.map { a ->
        GroupRow(a.id) { s -> SwipeToArchive(a, vm, s) { AgentRow(a, q, shape = s, gap = false) { vm.open(a) } } }
      },
      gap = 0.dp
    )
  }
}

@Composable
private fun SheetButtons(ok: String, enabled: Boolean, cancel: () -> Unit, run: () -> Unit) =
  Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
    TextButton(cancel) { Text("Cancel") }
    Spacer(Modifier.width(8.dp))
    Button(run, enabled = enabled) { Text(ok) }
  }

@Composable private fun Label(text: String) = Text(text, fontSize = 13.sp, color = Palette.text3)

@Composable
fun SendSheet(vm: Seimei, pg: Page, done: () -> Unit) {
  var text by remember { mutableStateOf("") }
  var ready by remember { mutableStateOf(false) }
  var busy by remember { mutableStateOf(false) }
  var error by remember { mutableStateOf<String?>(null) }
  val scope = rememberCoroutineScope()
  LaunchedEffect(pg.id) {
    vm
      .threadSummary(pg.id)
      .onSuccess { text = it }
      .onFailure { error = "Couldn't generate summary (${it.message}). Enter one below." }
    ready = true
  }
  SheetScaffold(done, "Send to ${vm.brand}") {
    TextField(text, { text = it }, Modifier.fillMaxWidth().heightIn(min = 140.dp), enabled = ready,
      placeholder = { Text(if (ready) "What ${vm.brand} should know" else "Writing a summary…") },
      textStyle = Type.bodyLarge, shape = RoundedCornerShape(16.dp), colors = fieldColors(),
      keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences)
    )
    error?.let { Text(it, fontSize = 13.sp, color = Colors.error) }
    SheetButtons("Send", ready && !busy && text.isNotBlank(), done) {
      busy = true
      scope.launch {
        error = vm.threadPost(pg.id, text.trim())
        busy = false
        if (error == null) done()
      }
    }
  }
}

@Composable
fun ThreadDetails(vm: Seimei, pg: Page) {
  var view by remember { mutableStateOf("details") }
  val r = pg.row
  val close = { pg.details = false }
  when (view) {
    "model" -> ModelSheet(vm, pg) { view = "details" }
    "agent" -> AgentSheet(vm, pg, back = { view = "details" }, done = close)
    else ->
      SheetScaffold(close, r.str("name")) {
        val forkedCount = r.optInt("forked_count")
        val subText = if (forkedCount > 0) "Workspace (forked from $forkedCount messages)" else "Workspace"
        Text(subText, fontSize = 13.sp, color = Palette.text3)
        val tunableModel = vm.modelsFor(r, thread = true).isNotEmpty()
        val children = remember(r) {
          val arr = r.optJSONArray("workers")
          List(arr?.length() ?: 0) { i -> arr!!.optJSONObject(i) }.filterNotNull()
        }
        val facts = buildList {
          if (!tunableModel && r.str("model").isNotEmpty()) add("Model" to r.str("model"))
          add("Agents" to if (children.isEmpty()) "Solo" else "${children.size} (${r.optInt("active_workers")} active)")
          r.context()?.let { add("Context" to "$it% used") }
          add("Started" to atTime(r.optDouble("created")).let { if (it.startsWith("at ")) "today $it" else it }.cap())
        }
        GroupedColumn(
          buildList {
            if (tunableModel) add(GroupRow("model") { s -> TuneFact("Model", r.str("model"), s) { view = "model" } })
            for ((k, v) in facts) add(GroupRow(k) { s -> Fact(k, v, shape = s) })
          }
        )
        if (children.isNotEmpty()) {
          Label("Child agents")
          GroupedColumn(
            children.map { cw ->
              val cid = cw.str("id")
              val st = listOf(cw.str("state"), cw.str("cohort").takeIf { it.isNotEmpty() }?.let { "cohort: $it" })
                .filterNotNull().filter { it.isNotEmpty() }.joinToString(", ")
              GroupRow("cw-$cid") { s ->
                TuneFact(cw.str("name").ifEmpty { cid }, st, s) {
                  close()
                  vm.openWorker(cid)
                }
              }
            }
          )
        }
        ActionButton(onClick = { view = "agent" }, icon = { Icon(Icons.agents, null, Modifier.size(18.dp)) },
          label = "Spawn agent"
        )
        val a = fromThread(r)
        ActionButton(
          onClick = {
            close()
            vm.setArchived(a, !a.archived)
          },
          icon = { Icon(Icons.shelf, null, Modifier.size(18.dp)) },
          label = if (a.archived) "Unarchive" else "Archive"
        )
      }
  }
}

@Composable
private fun ModelSheet(vm: Seimei, pg: Page, back: () -> Unit) {
  val models = vm.modelsFor(pg.row, thread = true)
  var model by remember { mutableStateOf(pg.row.str("model").ifEmpty { models.firstOrNull() ?: "opus" }) }
  var busy by remember { mutableStateOf(false) }
  var error by remember { mutableStateOf<String?>(null) }
  val scope = rememberCoroutineScope()
  SheetScaffold(back, "Change ${pg.row.str("name")}") {
    Label("Model")
    Pills(models, model) { model = it }
    Text("From its next message. A new model rebuilds the cache once.", fontSize = 13.sp, lineHeight = 18.sp,
      color = Palette.text3
    )
    error?.let { Text(it, fontSize = 13.sp, color = Colors.error) }
    SheetButtons("Apply", !busy, back) {
      if (model == pg.row.str("model")) return@SheetButtons back()
      busy = true
      scope.launch {
        error = vm.threadTune(pg.id, model)
        busy = false
        if (error == null) back()
      }
    }
  }
}

@Composable
private fun AgentSheet(vm: Seimei, pg: Page, back: () -> Unit, done: () -> Unit) {
  LaunchedEffect(Unit) { if (vm.lastCwd.isEmpty()) vm.loadThreads() }
  val harnessList =
    remember(vm.harnesses) { vm.harnesses.entries.map { (id, caps) -> id to caps.label.ifEmpty { id.cap() } } }
  var harness by remember {
    mutableStateOf(
      pg.row
        .str("harness")
        .removePrefix("acp:")
        .ifEmpty { vm.defaultHarness }
        .ifEmpty { harnessList.firstOrNull()?.first.orEmpty() }
    )
  }
  val probeRow =
    remember(pg.row, harness) { if (harness.isNotEmpty()) pg.row.copyWith("harness" to harness) else pg.row }
  val models = vm.modelsFor(probeRow)
  val efforts = vm.effortsFor(probeRow)
  var name by remember { mutableStateOf(pg.row.str("name")) }
  var folder by remember { mutableStateOf<String?>(null) }
  var model by remember { mutableStateOf(pg.row.str("model").ifEmpty { models.firstOrNull() ?: "opus" }) }
  var effort by remember { mutableStateOf("high") }
  var task by remember { mutableStateOf("") }
  var busy by remember { mutableStateOf(false) }
  var error by remember { mutableStateOf<String?>(null) }
  val scope = rememberCoroutineScope()
  val cwd = folder ?: home(vm.lastCwd).ifEmpty { "~" }
  LaunchedEffect(models, efforts) {
    if (models.isNotEmpty() && model !in models) model = models.first()
    if (efforts.isNotEmpty() && effort !in efforts) effort = efforts.first()
  }
  SheetScaffold(back, "Spawn workspace agent") {
    FormField("Name", name, { name = it })
    FormField("Folder", cwd, { folder = it }, mono = true)
    if (harnessList.size > 1) {
      Label("Harness")
      ConnectedButtonGroup(harnessList, harness, { harness = it })
    }
    if (models.isNotEmpty()) {
      Label("Model")
      Pills(models, model) { model = it }
    }
    if (efforts.isNotEmpty()) {
      Label("Effort")
      Pills(efforts, effort) { effort = it }
    }
    FormField("Task", task, { task = it }, placeholder = "What it should do", lines = 3)
    error?.let { Text(it, fontSize = 13.sp, color = Colors.error) }
    SheetButtons("Start", !busy && task.isNotBlank(), back) {
      busy = true
      val body =
        JSONObject().put("name", name.trim()).put("cwd", cwd.trim()).put("model", model).put("task", task.trim())
      if (harness.isNotEmpty()) body.put("harness", harness)
      if (efforts.isNotEmpty()) body.put("effort", effort)
      scope.launch {
        error = vm.threadShikigami(pg.id, body)
        busy = false
        if (error == null) done()
      }
    }
  }
}

@Composable
fun TonalPill(text: String, onClick: () -> Unit) {
  val t = Tk
  val src = remember { MutableInteractionSource() }
  val pressed by src.collectIsPressedAsState()
  val r by
    animateDpAsState(if (pressed) 12.dp else 24.dp, if (reducedMotion()) snap() else ExpressiveMotion.fastSpatial(),
      label = "pillR"
    )
  Text(
    text,
    Modifier.padding(top = 11.dp)
      .heightIn(min = 48.dp)
      .clip(RoundedCornerShape(r))
      .background(t.tonal)
      .clickable(interactionSource = src, indication = LocalIndication.current, onClick = onClick)
      .padding(horizontal = 16.dp, vertical = 14.dp),
    fontSize = 14.sp,
    lineHeight = 20.sp,
    fontWeight = FontWeight.Medium,
    color = t.onTonal
  )
}
