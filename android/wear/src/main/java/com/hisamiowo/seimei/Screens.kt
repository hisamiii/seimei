package com.hisamiowo.seimei

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.geometry.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.*
import androidx.lifecycle.*
import androidx.lifecycle.compose.*
import androidx.wear.compose.foundation.lazy.*
import androidx.wear.compose.material3.*
import androidx.wear.compose.material3.lazy.*
import com.hisamiowo.seimei.shared.R
import com.hisamiowo.seimei.wear.BuildConfig
import java.time.LocalDate
import kotlinx.coroutines.delay
import org.json.JSONObject

@Composable
fun Screen(state: TransformingLazyColumnState = rememberTransformingLazyColumnState(), top: Dp? = null,
  bottom: Dp? = null, spacing: Dp = 4.dp, edgeButton: (@Composable BoxScope.() -> Unit)? = null,
  content: TransformingLazyColumnScope.(TransformationSpec) -> Unit
) {
  val spec = rememberTransformationSpec()
  val hInset = bezelHorizontalInset()
  val basePad =
    PaddingValues(start = hInset, end = hInset, top = top ?: bezelTopInset(),
      bottom = bottom ?: bezelBottomInset(edgeButton != null)
    )
  val indicator: @Composable BoxScope.() -> Unit = { ScrollIndicator(state, Modifier.align(Alignment.CenterEnd)) }
  val body: @Composable (PaddingValues) -> Unit = { pad ->
    TransformingLazyColumn(state = state, contentPadding = pad, verticalArrangement = Arrangement.spacedBy(spacing),
      modifier = Modifier.fillMaxSize()
    ) {
      content(spec)
    }
  }
  if (edgeButton != null)
    ScreenScaffold(scrollState = state, contentPadding = basePad, scrollIndicator = indicator, edgeButton = edgeButton
    ) {
      body(it)
    }
  else ScreenScaffold(scrollState = state, contentPadding = basePad, scrollIndicator = indicator) { body(it) }
}

@Composable
private fun CountdownText(targetSec: Double, color: Color, size: androidx.compose.ui.unit.TextUnit = SMALL0,
  align: TextAlign? = null, render: (Double) -> String
) {
  val amb = ambient()
  val lifecycle = LocalLifecycleOwner.current.lifecycle
  val label by
    produceState(render(targetSec), targetSec, amb, lifecycle) {
      if (amb) return@produceState
      lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
        while (true) {
          value = render(targetSec)
          val remS = (targetSec - System.currentTimeMillis() / 1000.0).toLong()
          val wait =
            when {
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

@Composable
fun Drawer(vm: Model) {
  val t = LocalT.current
  val edgeSize = if (isLargeWatch()) EdgeButtonSize.Medium else EdgeButtonSize.Small
  val agents = vm.agents()
  val asking = agents.count { it.state == "ask" }
  val working = agents.count { it.state == "work" }
  val openTasks = vm.tasks.filter { it.str("state") != "done" }
  val taskAsks = openTasks.count {
    it.str("state") in setOf("asks", "review") || (it.str("owner") == "you" && it.str("state") == "open")
  }
  val taskRunning = openTasks.count { it.str("state") == "running" }
  val five = vm.usage?.optJSONObject("windows")?.optJSONObject("five_hour")
  val usageUtil = five?.optDouble("utilization", 0.0) ?: 0.0
  var wakeups by remember { mutableStateOf(vm.prefs.wakeups) }
  val rowColors = ButtonDefaults.buttonColors(containerColor = t.container, contentColor = t.text)
  Screen(
    spacing = 2.dp,
    edgeButton = {
      EdgeButton(onClick = { vm.go(Screen.Home) }, buttonSize = edgeSize) {
        T("Chat", size = SMALL1, color = t.onPrimary, weight = FontWeight.SemiBold, lines = 1)
      }
    }
  ) { spec ->
    item("head") {
      Row(
        transformMod(spec).fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically
      ) {
        T(vm.brand, Modifier.weight(1f), TITLE, t.text, FontWeight.Medium, 1)
        IconButton({ vm.go(Screen.Settings) }, Modifier.size(48.dp)) {
          Ico(Icons.tune, 18.dp, t.text2, desc = "Settings")
        }
      }
    }
    item("agents") {
      Button(
        onClick = { vm.go(Screen.Agents) },
        modifier = transformMod(spec).fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = rowColors,
        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
        transformation = SurfaceTransformation(spec)
      ) {
        Ico(Icons.agents, 18.dp, if (asking > 0) t.warn else t.text2)
        Spacer(Modifier.width(8.dp))
        T("Agents", Modifier.weight(1f), BODY, t.text, FontWeight.Medium, 1)
        when {
          asking > 0 -> T("$asking ask", size = SMALL0, color = t.warn, weight = FontWeight.SemiBold, lines = 1)
          working > 0 -> T("$working", size = SMALL0, color = t.text3, lines = 1, tnum = true)
        }
      }
    }
    item("wakeups") {
      SplitSwitchButton(
        checked = wakeups,
        onCheckedChange = {
          wakeups = it
          vm.prefs.wakeups = it
        },
        toggleContentDescription = "Wakeups",
        onContainerClick = {
          wakeups = !wakeups
          vm.prefs.wakeups = wakeups
        },
        modifier = transformMod(spec).fillMaxWidth(),
        transformation = SurfaceTransformation(spec),
        label = { T("Wakeups", size = BODY, color = t.text, weight = FontWeight.Medium, lines = 1) }
      )
    }
    item("tasks") {
      Button(
        onClick = { vm.go(Screen.Tasks) },
        modifier = transformMod(spec).fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = rowColors,
        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
        transformation = SurfaceTransformation(spec)
      ) {
        Ico(Icons.list, 18.dp, if (taskAsks > 0) t.warn else t.text2)
        Spacer(Modifier.width(8.dp))
        T("Tasks", Modifier.weight(1f), BODY, t.text, FontWeight.Medium, 1)
        when {
          taskAsks > 0 -> T("$taskAsks ask", size = SMALL0, color = t.warn, weight = FontWeight.SemiBold, lines = 1)
          taskRunning > 0 -> T("$taskRunning run", size = SMALL0, color = t.text3, lines = 1, tnum = true)
        }
      }
    }
    item("usage") {
      Button(
        onClick = { vm.go(Screen.Usage) },
        modifier = transformMod(spec).fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = rowColors,
        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
        transformation = SurfaceTransformation(spec)
      ) {
        UsageRing(usageUtil, 18.dp)
        Spacer(Modifier.width(8.dp))
        T("Usage", Modifier.weight(1f), BODY, t.text, FontWeight.Medium, 1)
        T(pct(usageUtil), size = SMALL0, color = t.text3, weight = FontWeight.SemiBold, lines = 1, tnum = true)
      }
    }
  }
}

@Composable
fun Tasks(vm: Model) {
  val t = LocalT.current
  val open = vm.tasks.filter { it.str("state") != "done" }
  Screen(spacing = 2.dp) { spec ->
    item("h") { Label("Tasks") }
    if (open.isEmpty())
      item("none") {
        Box(Modifier.fillMaxWidth().height(170.dp)) { EmptyState(Icons.list, "No open tasks") }
      }
    else
      itemsIndexed(open, key = { _, task -> "t" + task.str("id") }) { i, task ->
        val worker = task.str("worker")
        val state = task.str("state")
        val owner = task.str("owner")
        val title = task.str("title").ifEmpty { task.str("id") }
        val sub = listOfNotNull(owner.takeIf { it.isNotEmpty() && it != "you" }, state.takeIf { it.isNotEmpty() }).joinToString(", ")
        val warm = state == "asks" || state == "review"
        val src = remember { MutableInteractionSource() }
        val pressed by src.collectIsPressedAsState()
        val shape = segmentShape(i, open.size, pressed)
        Row(
          transformMod(spec).fillMaxWidth().heightIn(min = 52.dp).clip(shape)
            .background(if (warm) t.warnContainer else t.container)
            .let {
              if (worker.isNotEmpty())
                it.clickable(interactionSource = src, indication = LocalIndication.current) {
                  vm.push(Screen.Agent("worker", worker))
                }
              else it
            }
            .padding(horizontal = 12.dp, vertical = 8.dp),
          verticalAlignment = Alignment.CenterVertically,
          horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
          T(title, Modifier.weight(1f), BODY, if (warm) t.onWarnContainer else t.text, FontWeight.Medium, 2)
          if (sub.isNotEmpty())
            T(sub, size = LABEL, color = if (warm) t.onWarnContainer.copy(alpha = .85f) else t.text3, lines = 1)
        }
      }
  }
}

@Composable
fun Glyph(size: Dp) {
  val t = LocalT.current
  Box(Modifier.size(size).clip(CircleShape).background(t.primaryContainer), contentAlignment = Alignment.Center) {
    Icon(painterResource(R.drawable.ic_seimei_monochrome), null, Modifier.requiredSize(size * 1.2f),
      tint = t.onPrimaryContainer
    )
  }
}

@Composable
fun UsageRing(util: Double, size: Dp) {
  val t = LocalT.current
  Canvas(Modifier.size(size)) {
    val w = this.size.minDimension * 3f / 24f
    val inset = this.size.minDimension * 3.5f / 24f
    val s = Size(this.size.width - 2 * inset, this.size.height - 2 * inset)
    drawArc(t.containerHighest, 0f, 360f, false, Offset(inset, inset), s, style = Stroke(w))
    drawArc(if (util >= .9) t.error else t.text2, -90f, 360f * util.toFloat().coerceIn(0f, 1f), false,
      Offset(inset, inset), s, style = Stroke(w, cap = StrokeCap.Round)
    )
  }
}

@Composable
fun Agents(vm: Model) {
  val all = vm.agents()
  fun by(st: String) = all.filter { it.state == st }.sortedByDescending { it.since }
  val groups =
    listOf("Needs you" to by("ask"), "Working" to by("work"), "Idle" to by("idle"))
  Screen(top = 36.dp, spacing = 2.dp) { spec ->
    if (all.isEmpty())
      item("none") { Box(Modifier.fillMaxWidth().height(180.dp)) { EmptyState(Icons.agents, "No agents yet") } }
    for ((title, list) in groups) {
      if (list.isEmpty()) continue
      item("h$title") { Label(title) }
      itemsIndexed(list, key = { _, a -> a.kind + a.id }) { i, a ->
        AgentRow(a, spec, i, list.size) { vm.open(a) }
      }
      item("g$title") { Gap(2.dp) }
    }
  }
}

@Composable
fun TransformingLazyColumnItemScope.AgentRow(a: Agent, spec: TransformationSpec, index: Int, count: Int,
  onClick: () -> Unit
) {
  val t = LocalT.current
  val ask = a.state == "ask"
  val large = isLargeWatch()
  val src = remember { MutableInteractionSource() }
  val pressed by src.collectIsPressedAsState()
  val shape = segmentShape(index, count, pressed)
  Row(
    transformMod(spec)
      .fillMaxWidth()
      .heightIn(min = if (ask) 52.dp else 48.dp)
      .clip(shape)
      .background(if (ask) t.warnContainer else t.container)
      .clickable(interactionSource = src, indication = LocalIndication.current, onClick = onClick)
      .padding(horizontal = 10.dp, vertical = 6.dp),
    verticalAlignment = Alignment.CenterVertically,
    horizontalArrangement = Arrangement.spacedBy(8.dp)
  ) {
    Tile(a, 24.dp)
    if (ask)
      Column(Modifier.weight(1f)) {
        T(a.name, size = BODY, color = t.onWarnContainer, weight = FontWeight.Bold, lines = 2)
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
          T(a.line, Modifier.weight(1f), SMALL, t.onWarnContainer, lines = 1)
          RelativeTimeText(a.since, a.state == "done", Type.labelSmall, t.onWarnContainer.copy(alpha = .8f))
        }
      }
    else if (large && a.line.isNotEmpty()) {
      Column(Modifier.weight(1f)) {
        T(a.name, size = BODY, color = t.text, weight = FontWeight.Medium, lines = 2)
        T(a.line, size = SMALL0, color = t.text3, lines = 1)
      }
      RelativeTimeText(a.since, a.state == "done", Type.labelSmall, t.text3)
    } else {
      T(a.name, Modifier.weight(1f), BODY, t.text, FontWeight.Medium, 2)
      RelativeTimeText(a.since, a.state == "done", Type.labelSmall, t.text3)
    }
  }
}

@Composable
fun AgentPage(vm: Model, pg: Page) {
  val t = LocalT.current
  val a =
    when (pg.kind) {
      "worker" -> fromWorker(pg.row)
      "thread" -> fromThread(pg.row)
      else -> fromSession(pg.row, vm.seen)
    }
  val list = rememberTransformingLazyColumnState()
  val lift = rememberLift(true)
  val runs =
    when (pg.kind) {
      "thread" -> pg.row.str("state") in setOf("running", "starting")
      "worker" -> pg.row.str("state") in ACTIVE && pg.row.str("state") != "asking"
      else -> false
    }
  val follow =
    rememberWearFollow(list, Triple(pg.items.lastOrNull()?.key, pg.ask?.str("tool_id"), pg.row.str("question")),
      pg.sent.size, force = pg.ask != null
    )
  ScreenScaffold(scrollState = list, scrollIndicator = { ScrollIndicator(list, Modifier.align(Alignment.CenterEnd)) }
  ) { _ ->
    Box(Modifier.fillMaxSize()) {
      Column(Modifier.fillMaxSize().padding(bottom = PILL_BOTTOM), horizontalAlignment = Alignment.CenterHorizontally) {
        Box(Modifier.weight(1f), contentAlignment = Alignment.Center) {
          Log(list, lift) { spec ->
            pg.note?.let { n -> item("note") { Box(transformMod(spec)) { T(n, size = SMALL, color = t.warn) } } }
            val q = pg.row.str("question")
            if (pg.kind == "worker" && pg.row.str("state") == "asking" && q.isNotEmpty())
              item("wask") {
                Box(transformMod(spec)) {
                  Column(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(t.warnContainer).padding(10.dp)
                  ) {
                    Md(q, t.onWarnContainer)
                  }
                }
              }
            pg.ask?.let { ask -> item("ask") { Box(transformMod(spec)) { Question(vm, ask) } } }
            items(pg.sent.reversed(), key = { "p" + it.cid }) {
              Box(transformMod(spec)) { Bubble(it.text, dim = true) }
            }
            items(pg.items.asReversed(), key = { it.key }, contentType = { it::class }) {
              Box(transformMod(spec)) { ItemRow(it, vm, "p") }
            }
          }
          JumpDown(list, follow)
        }
        Gap(4.dp)
        Composer(pg.draft, { pg.draft = it }, "Message ${a.name.ifEmpty { "agent" }}", pg.chatKey, vm,
          onSend = vm::pageSend, stop = if (runs) ({ vm.workerStop(pg) }) else null
        )
      }
      PageHeader(lift, a)
    }
  }
}

@Composable
private fun BoxScope.PageHeader(lift: Lift, a: Agent) {
  val t = LocalT.current
  val visible by remember(lift) { derivedStateOf { lift.fraction() > 0f } }
  if (!visible) return
  val word =
    when (a.state) {
      "ask" -> "Needs you"
      "work" -> "Working"
      "done" -> "Finished"
      else -> "Idle"
    }
  val fade = remember {
    Brush.verticalGradient(0f to Color.Black, .86f to Color.Black, 1f to Color.Black.copy(alpha = 0f))
  }
  Box(Modifier.align(Alignment.TopCenter).fillMaxWidth().height(LOG_TOP + 50.dp).background(fade))
  Row(
    Modifier.align(Alignment.TopCenter).padding(top = LOG_TOP, start = 24.dp, end = 24.dp).graphicsLayer {
      translationY = (-12).dp.toPx() * (1f - lift.fraction())
    },
    verticalAlignment = Alignment.CenterVertically,
    horizontalArrangement = Arrangement.spacedBy(6.dp)
  ) {
    T(a.name, Modifier.weight(1f, fill = false), BODY_H, t.text, FontWeight.Medium, 2)
    val color =
      when (a.state) {
        "ask" -> t.warn
        "work" -> t.primary
        else -> t.text3
      }
    T(word, size = LABEL, lines = 1, color = color)
    if (a.state != "done") RelativeTimeText(a.since, false, Type.labelSmall, color)
  }
}

@Composable
private fun Question(vm: Model, ask: JSONObject) {
  val t = LocalT.current
  val q = ask.optJSONArray("questions")?.optJSONObject(0)
  var picked by rememberSaveable(ask.str("tool_id")) { mutableStateOf(0) }
  Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
    Column(
      Modifier.fillMaxWidth()
        .clip(RoundedCornerShape(16.dp, 16.dp, 4.dp, 4.dp))
        .background(t.warnContainer)
        .padding(8.dp)
    ) {
      Md(q?.str("question") ?: ask.str("text").ifEmpty { "A question" }, t.onWarnContainer)
    }
    val opts = q?.optJSONArray("options").objects()
    val stillQ = reducedMotion()
    val qColorSpec = if (stillQ) snap<Color>() else ExpressiveMotion.fastEffects()
    val qCornerSpec = if (stillQ) snap<Dp>() else ExpressiveMotion.fastSpatial()
    for ((i, o) in opts.withIndex()) {
      val n = i + 1
      val src = remember { MutableInteractionSource() }
      val pressed by src.collectIsPressedAsState()
      val isFirst = i == 0
      val isLast = i == opts.lastIndex
      val topR by animateDpAsState(
        if (picked == n || isFirst) 16.dp else if (pressed) 12.dp else 4.dp, qCornerSpec, label = "qTop"
      )
      val botR by animateDpAsState(
        if (picked == n || isLast) 16.dp else if (pressed) 12.dp else 4.dp, qCornerSpec, label = "qBot"
      )
      val bg by animateColorAsState(if (picked == n) t.primaryContainer else t.container, qColorSpec, label = "qBg")
      Box(
        Modifier.fillMaxWidth()
          .heightIn(min = 48.dp)
          .clip(RoundedCornerShape(topR, topR, botR, botR))
          .background(bg)
          .clickable(interactionSource = src, indication = LocalIndication.current,
            enabled = picked == 0 && ask.optBoolean("answerable", true)
          ) {
            picked = n
            vm.pageAnswer(n) { ok -> if (!ok) picked = 0 }
          }
          .padding(horizontal = 10.dp, vertical = 10.dp),
        contentAlignment = Alignment.CenterStart
      ) {
        T(o.str("label"), size = BODY, color = if (picked == n) t.onPrimaryContainer else t.text, lines = 3)
      }
    }
  }
}

@Composable
fun Usage(vm: Model) {
  val t = LocalT.current
  val u = vm.usage
  val today = u?.optJSONObject("today")?.optJSONObject("sessions")
  Screen(top = 36.dp, spacing = 2.dp) { spec ->
    val windows = usageWindows(u)
    val active = u?.str("harness")?.ifEmpty { null } ?: u?.str("source").orEmpty()
    if (u == null && vm.cost == null)
      item("loading") {
        Box(Modifier.fillMaxWidth().height(180.dp), contentAlignment = Alignment.Center) {
          Loader(28.dp, contained = false)
        }
      }
    for ((rowIdx, pair) in windows.chunked(2).withIndex()) {
      item("rings-$rowIdx") {
        Row(transformMod(spec).fillMaxWidth().padding(top = if (rowIdx == 0) 4.dp else 2.dp),
          horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally)
        ) {
          for ((_, label, w) in pair) Gauge(w.optDouble("utilization", 0.0), label, w.optDouble("resets_at", 0.0),
            Modifier.weight(1f)
          )
        }
      }
    }
    if (today != null && today.length() > 0) {
      item("h-today") { Label("Agents & sessions") }
      val rows =
        today
          .keys()
          .asSequence()
          .map { it to today.getJSONObject(it) }
          .sortedByDescending { it.second.optLong("output") }
          .toList()
      itemsIndexed(rows, key = { _, r -> "s" + r.first }) { i, (name, s) ->
        val turns = s.optInt("turns")
        val input = s.optLong("input") + s.optLong("cache_read") + s.optLong("cache_write")
        UsageRow(name.removePrefix("shikigami "), "${tokens(s.optLong("output"))} out, ${tokens(input)} in", spec,
          segment(i, rows.size)
        ) {
          T("$turns ${if (turns == 1) "turn" else "turns"}", size = SMALL0, color = t.text3, lines = 1, tnum = true)
        }
      }
    }
    val cost =
      vm.cost?.let { c ->
        if (active.isEmpty()) c
        else c.optJSONObject("by_harness")?.optJSONObject(active) ?: c.takeIf { it.str("harness") == active }
      }
    if (cost != null) {
      item("h-cost") { Label("Estimated cost") }
      val wkStart = cost.optDouble("week_start", 0.0)
      val since = if (wkStart > 0.0) sinceDayLabel(wkStart) else ""
      val rows =
        listOf(Triple("day", "Today", ""), Triple("week", "This week", since), Triple("all", "All time", "")).filter {
          cost.optJSONObject(it.first) != null
        }
      itemsIndexed(rows, key = { _, r -> "c" + r.first }) { i, (key, label, sub) ->
        val p = cost.getJSONObject(key)
        UsageRow(
          label,
          listOf(sub, "%,d calls".format(java.util.Locale.US, p.optLong("messages")))
            .filter { it.isNotEmpty() }
            .joinToString(", "),
          spec,
          segment(i, rows.size)
        ) {
          T(usd(p.optDouble("usd")), size = BODY1, weight = FontWeight.SemiBold, lines = 1, tnum = true)
        }
      }
    }
  }
}

@Composable
private fun TransformingLazyColumnItemScope.UsageRow(title: String, sub: String, spec: TransformationSpec, shape: Shape,
  trail: @Composable () -> Unit
) {
  val t = LocalT.current
  Row(
    transformMod(spec)
      .fillMaxWidth()
      .heightIn(min = 48.dp)
      .clip(shape)
      .background(t.container)
      .padding(horizontal = 10.dp, vertical = 6.dp),
    verticalAlignment = Alignment.CenterVertically,
    horizontalArrangement = Arrangement.spacedBy(6.dp)
  ) {
    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
      T(title, size = BODY, weight = FontWeight.Medium, lines = 2)
      T(sub, size = LABEL, color = t.text3, lines = 2, tnum = true)
    }
    trail()
  }
}

@Composable
private fun Gauge(util: Double, label: String, resets: Double, modifier: Modifier = Modifier) {
  val t = LocalT.current
  val tone = if (util >= .9) t.error else t.text2
  val gaugeSize = if (isLargeWatch()) 72.dp else 64.dp
  Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
    Box(Modifier.size(gaugeSize), contentAlignment = Alignment.Center) {
      Canvas(Modifier.fillMaxSize()) {
        val w = 4.5.dp.toPx()
        val r = (size.minDimension - w) / 2f
        val tl = Offset(center.x - r, center.y - r)
        val s = Size(2 * r, 2 * r)
        val fill = 240f * util.toFloat().coerceIn(0f, 1f)
        if (fill < 233f)
          drawArc(t.containerHighest, 150f + fill + 7f, 240f - fill - 7f, false, tl, s,
            style = Stroke(w, cap = StrokeCap.Round)
          )
        if (fill > 0f) drawArc(tone, 150f, fill, false, tl, s, style = Stroke(w, cap = StrokeCap.Round))
      }
      T(pct(util), size = SMALL1, color = tone, weight = FontWeight.SemiBold, lines = 1, tnum = true)
    }
    T(label, size = SMALL, weight = FontWeight.SemiBold, lines = 2, align = TextAlign.Center)
    if (resets > 0)
      CountdownText(resets, t.text2, size = LABEL, align = TextAlign.Center) { resetText(it).substringAfter(", ") }
  }
}

@Composable
fun Threads(vm: Model) {
  val all = vm.allThreads ?: vm.threads
  val (archived, open) = all.partition { it.optBoolean("archived") }
  Screen(spacing = 2.dp) { spec ->
    item("h") { Label("Projects") }
    if (all.isEmpty())
      item("none") { Box(Modifier.fillMaxWidth().height(180.dp)) { EmptyState(Icons.thread, "No projects yet") } }
    itemsIndexed(open, key = { _, th -> "o" + th.str("id") }) { i, th -> ThreadRow(vm, th, spec, i, open.size) }
    if (archived.isNotEmpty()) item("ha") { Label("Archived") }
    itemsIndexed(archived, key = { _, th -> "a" + th.str("id") }) { i, th ->
      ThreadRow(vm, th, spec, i, archived.size)
    }
  }
}

@Composable
private fun TransformingLazyColumnItemScope.ThreadRow(vm: Model, th: JSONObject, spec: TransformationSpec,
  index: Int, count: Int
) {
  val u = th.optInt("unread")
  WearRow(th.str("name"), spec, segment = index to count, lead = { Ico(Icons.thread, 18.dp) },
    trail = if (u > 0) ({ Meta("$u") }) else null
  ) {
    vm.push(Screen.Agent("thread", th.str("id")))
  }
}

@Composable
fun Watches(vm: Model) {
  val t = LocalT.current
  Screen(spacing = 2.dp) { spec ->
    if (vm.watches.isEmpty())
      item("none") {
        Box(Modifier.fillMaxWidth().height(180.dp)) { EmptyState(Icons.watch.getValue("time"), "No watches yet") }
      }
    for ((g, title) in WATCH_GROUPS) {
      val rows = vm.watches.filter { it.str("group") == g }
      if (rows.isEmpty()) continue
      item("h$g") { Label(title) }
      itemsIndexed(rows, key = { _, w -> "w" + w.str("id") }) { i, w ->
        WearRow(w.str("title"), spec, segment = i to rows.size,
          lead = { Ico(Icons.watch[g] ?: Icons.watch.getValue("ping"), 18.dp) },
          trail = if (g == "time") ({ CountdownText(w.optDouble("at"), t.text3, render = ::due) }) else null
        )
      }
    }
  }
}

@Composable
fun Files(vm: Model) {
  val t = LocalT.current
  val files = vm.gallery
  Screen(spacing = 2.dp) { spec ->
    item("h") { Label("Files") }
    when (files) {
      null ->
        item("loading") {
          Box(Modifier.fillMaxWidth().height(180.dp), contentAlignment = Alignment.Center) {
            Loader(28.dp, contained = false)
          }
        }
      else ->
        if (files.isEmpty())
          item("none") { Box(Modifier.fillMaxWidth().height(180.dp)) { EmptyState(Icons.files, "No files yet") } }
        else
          items(files.take(40), key = { "f" + it.str("file") }) { f ->
          Box(transformMod(spec).fillMaxWidth()) {
            if (f.str("type") == "image") Picture(f.str("file"), "", vm)
            else
              Row(
                Modifier.fillMaxWidth()
                  .clip(RoundedCornerShape(16.dp))
                  .background(t.container)
                  .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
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
}

@Composable
fun SettingsScreen(vm: Model) {
  val t = LocalT.current
  val ctx = LocalContext.current
  val themes = availableThemes(vm.customTheme)
  Screen(spacing = 2.dp) { spec ->
    item("h") { Label("Theme") }
    itemsIndexed(themes, key = { _, name -> name }) { i, name ->
      val picked = vm.theme == name
      val label =
        if (name == CUSTOM_THEME) vm.customTheme?.optString("name")?.ifEmpty { null } ?: "Custom"
        else themeDisplayName(ctx, name)
      WearRow(label, spec, segment = i to themes.size, selected = picked,
        bg = if (picked) t.primaryContainer else t.container,
        color = if (picked) t.onPrimaryContainer else t.text,
        lead = { if (picked) Ico(Icons.check, 18.dp, t.onPrimaryContainer) }
      ) {
        vm.pickTheme(name)
      }
    }
    item("server") {
      T(
        vm.prefs.server.substringAfter("://").trimEnd('/'),
        Modifier.fillMaxWidth().padding(top = 10.dp, start = 16.dp, end = 16.dp),
        SMALL,
        t.text3,
        lines = 2,
        align = TextAlign.Center
      )
    }
    item("version") {
      T("${vm.brand} ${BuildConfig.VERSION_NAME}", Modifier.fillMaxWidth(), size = LABEL, color = t.text3, lines = 1,
        align = TextAlign.Center, tnum = true
      )
    }
  }
}

@Composable
fun PairScreen(vm: Model) {
  val t = LocalT.current
  var server by rememberSaveable { mutableStateOf(vm.prefs.server) }
  var code by rememberSaveable { mutableStateOf("") }
  var editServer by rememberSaveable { mutableStateOf(vm.prefs.server.isEmpty()) }
  val pairEdge = if (isLargeWatch()) EdgeButtonSize.Medium else EdgeButtonSize.Small
  Screen(
    edgeButton = {
      EdgeButton(onClick = { vm.pair(server, code) }, buttonSize = pairEdge, enabled = !vm.pairBusy) {
        T(if (vm.pairBusy) "Pairing…" else "Pair", size = SMALL1, color = t.onPrimary, weight = FontWeight.SemiBold,
          lines = 1
        )
      }
    }
  ) { spec ->
    item("mark") { Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { Glyph(30.dp) } }
    item("g1") { Gap(4.dp) }
    if (editServer)
      item("server") {
        Box(transformMod(spec)) {
          FormField("Server address", server, { server = it },
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri)
          )
        }
      }
    else
      item("server") {
        Box(
          transformMod(spec)
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(CircleShape)
            .clickable(onClickLabel = "Edit server address") { editServer = true }
            .padding(horizontal = 14.dp),
          contentAlignment = Alignment.Center
        ) {
          T(server.substringAfter("://").trimEnd('/'), size = SMALL, color = t.text2, lines = 2,
            align = TextAlign.Center
          )
        }
      }
    item("code") {
      Box(transformMod(spec)) {
        FormField("Pairing code", code, { code = it },
          keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password)
        )
      }
    }
    vm.pairError?.let { e ->
      item("err") {
        T(e, Modifier.fillMaxWidth().padding(top = 4.dp, start = 12.dp, end = 12.dp), SMALL, t.error,
          align = TextAlign.Center
        )
      }
    }
  }
}
