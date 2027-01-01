package com.hisamiowo.seimei

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.*
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.layout.*
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import java.time.LocalDate
import kotlin.math.abs
import kotlinx.coroutines.*
import org.json.JSONObject

fun drawerNewsCount(vm: Seimei): Int {
  val agents = (vm.workers.map(::fromWorker) + vm.sessions.map { fromSession(it, vm.seen) }).filter { !it.archived }
  return agents.count { it.state == "ask" || it.bad } + vm.items.count { it is Item.Approval && it.outcome == null }
}

@Composable private fun Ico(v: ImageVector) = Icon(v, null, Modifier.size(22.dp))

@Composable
private fun DrawerBadge(text: String, color: Color = Palette.text3, bold: Boolean = false) {
  Text(text, style = Type.labelMedium.copy(fontFeatureSettings = "tnum"),
    fontWeight = if (bold) FontWeight.SemiBold else FontWeight.Normal, color = color
  )
}

@Composable
private fun DrawerItem(label: String, icon: @Composable () -> Unit, selected: Boolean = false, sub: String = "",
  trail: (@Composable () -> Unit)? = null, onClick: () -> Unit
) {
  val colorSpec = if (reducedMotion()) snap<Color>() else ExpressiveMotion.fastEffects()
  val bg by animateColorAsState(if (selected) Colors.primaryContainer else Color.Transparent, colorSpec, label = "dBg")
  val fg by animateColorAsState(if (selected) Colors.onPrimaryContainer else Colors.onSurface, colorSpec, label = "dFg")
  ListRow(RoundedCornerShape(24.dp), Modifier.padding(horizontal = 12.dp), bg = bg, onClick = onClick,
    minHeight = 56.dp, padding = PaddingValues(horizontal = 16.dp, vertical = 8.dp), selected = selected,
    pressCorner = 14.dp, leading = icon, trailing = trail?.let { { it() } }
  ) {
    Text(label, style = Type.labelLarge, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
      color = fg, maxLines = 1, overflow = TextOverflow.Ellipsis
    )
    if (sub.isNotEmpty())
      Text(sub, style = Type.bodySmall, color = Palette.text3, maxLines = 1, overflow = TextOverflow.Ellipsis)
  }
}

@Composable
private fun DrawerSubItem(label: String, icon: ImageVector, tint: Color = Palette.text3,
  selected: Boolean = false, onClick: () -> Unit
) {
  val colorSpec = if (reducedMotion()) snap<Color>() else ExpressiveMotion.fastEffects()
  val bg by animateColorAsState(if (selected) Colors.primaryContainer else Color.Transparent, colorSpec, label = "dsBg")
  val fg by animateColorAsState(if (selected) Colors.onPrimaryContainer else Palette.text2, colorSpec, label = "dsFg")
  Row(
    Modifier.fillMaxWidth()
      .padding(start = 24.dp, end = 12.dp)
      .height(36.dp)
      .clip(RoundedCornerShape(18.dp))
      .background(bg)
      .clickable(onClick = onClick)
      .padding(horizontal = 16.dp),
    verticalAlignment = Alignment.CenterVertically,
    horizontalArrangement = Arrangement.spacedBy(8.dp)
  ) {
    Icon(icon, null, Modifier.size(15.dp), tint = if (selected) fg else tint)
    Text(label, style = Type.labelMedium, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
      color = fg, maxLines = 1, overflow = TextOverflow.Ellipsis
    )
  }
}

@Composable
fun DrawerSheet(vm: Seimei, pick: (() -> Unit) -> Unit) {
  val page = vm.page
  val pageKind = page?.kind
  val tab = if (page == null) vm.tab else ""
  val t = Tk
  val liveThreads = vm.threads.filter { !it.optBoolean("archived") }
  val projUnread = liveThreads.sumOf { maxOf(0, it.optInt("unread")) }
  val topProjects =
    liveThreads
      .sortedWith(
        compareByDescending<JSONObject> { it.optInt("unread") > 0 }
          .thenByDescending { maxOf(it.optDouble("updated", 0.0), it.optDouble("since", 0.0)) }
      )
      .take(3)
  val topProjIds = topProjects.map { it.str("id") }.toSet()
  val liveAgents =
    (vm.workers.filter { it.str("state") != "released" }.map(::fromWorker) +
        vm.sessions.map { fromSession(it, vm.seen) })
      .filter { !it.archived }
  val activeAgents =
    liveAgents
      .filter { it.state == "ask" || it.state == "work" }
      .sortedWith(compareByDescending<Agent> { it.state == "ask" }.thenByDescending { it.since })
  val agentsAsking = activeAgents.count { it.state == "ask" }
  val agentsActive = activeAgents.size
  val topAgents = activeAgents.take(3)
  val topAgentKeys = topAgents.map { "${it.kind}:${it.id}" }.toSet()
  val openKey = page?.let { "${it.kind}:${it.id}" } ?: ""
  ModalDrawerSheet(drawerContainerColor = Colors.surface,
    drawerShape = RoundedCornerShape(topEnd = 16.dp, bottomEnd = 16.dp)
  ) {
    Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(top = 12.dp),
      verticalArrangement = Arrangement.spacedBy(2.dp)
    ) {
      val n = vm.unread
      DrawerItem(
        vm.brand,
        {
          Box(Modifier.size(24.dp).clip(CircleShape).background(Colors.primaryContainer),
            contentAlignment = Alignment.Center
          ) {
            Glyph(16.dp)
          }
        },
        selected = tab == "chat",
        trail = if (n > 0) ({ DrawerBadge(if (n > 99) "99+" else "$n", Colors.error, bold = true) }) else null
      ) {
        pick { vm.show("chat") }
      }
      DrawerItem("Projects", { Ico(Icons.thread) },
        selected = tab == "threads" || (pageKind == "thread" && page.id !in topProjIds),
        trail =
          when {
            projUnread > 0 -> ({ DrawerBadge(if (projUnread > 99) "99+" else "$projUnread", Colors.error, bold = true) })
            liveThreads.isNotEmpty() -> ({ DrawerBadge("${liveThreads.size}") })
            else -> null
          }
      ) {
        pick { vm.show("threads") }
      }
      for (th in topProjects) {
        val id = th.str("id")
        val unread = th.optInt("unread") > 0
        DrawerSubItem(th.str("name").ifEmpty { id }, Icons.thread, if (unread) Palette.text2 else Palette.text3,
          selected = pageKind == "thread" && page.id == id
        ) {
          pick { vm.openThread(id) }
        }
      }
      DrawerItem("Agents", { Ico(Icons.agents) },
        selected = tab == "agents" || ((pageKind == "worker" || pageKind == "session") && openKey !in topAgentKeys),
        trail =
          when {
            agentsAsking > 0 -> ({ DrawerBadge("$agentsAsking", t.warn, bold = true) })
            agentsActive > 0 -> ({ DrawerBadge("$agentsActive") })
            else -> null
          }
      ) {
        pick { vm.show("agents") }
      }
      for (a in topAgents) {
        DrawerSubItem(a.name, if (a.state == "ask") Icons.question else if (a.kind == "session") Icons.bash else Icons.agents,
          if (a.state == "ask") t.warn else Colors.primary,
          selected = openKey == "${a.kind}:${a.id}"
        ) {
          pick { if (a.kind == "worker") vm.openWorker(a.id) else a.id.toLongOrNull()?.let(vm::openSession) }
        }
      }
      val taskNeeds = remember(vm.board) { vm.board?.let(::board)?.let(::now)?.needs ?: 0 }
      DrawerItem("Tasks", { Ico(Icons.list) }, selected = tab == "tasks",
        trail = if (taskNeeds > 0) ({ DrawerBadge("$taskNeeds", t.warn, bold = true) }) else null
      ) {
        pick { vm.show("tasks") }
      }
      DrawerItem("Trajectory", { Ico(Icons.clock) }, selected = tab == "trajectory") { pick { vm.show("trajectory") } }
      DrawerItem("Search", { Ico(Icons.search) }, selected = tab == "search") { pick { vm.show("search") } }
    }
    Column(Modifier.navigationBarsPadding().padding(bottom = 12.dp),
      verticalArrangement = Arrangement.spacedBy(2.dp)
    ) {
      Spacer(Modifier.height(4.dp))
      val w = primaryUsageWindow(vm.usage)
      DrawerItem("Usage", { UsageRing(vm) }, selected = tab == "usage",
        trail = w?.let { { DrawerBadge(pct(it.optDouble("utilization"))) } }
      ) {
        pick { vm.show("usage") }
      }
      DrawerItem("Settings", { Ico(Icons.tune) }, selected = tab == "settings",
        trail = if (vm.release != null) ({ DrawerBadge("Update", Colors.primary, bold = true) }) else null
      ) {
        pick { vm.show("settings") }
      }
    }
  }
}

@Composable
fun SettingsTab(vm: Seimei) {
  val scroll = rememberScrollState()
  LaunchedEffect(scroll) { snapshotFlow { scroll.value > 0 }.collect { vm.lifted = it } }
  var themes by remember { mutableStateOf(false) }
  if (themes) ThemeSheet(vm) { themes = false }
  var audit by remember { mutableStateOf(false) }
  if (audit) ActivitySheet(vm) { audit = false }
  var notifications by remember { mutableStateOf(false) }
  if (notifications) NotificationsSheet(vm) { notifications = false }
  var secrets by remember { mutableStateOf(false) }
  if (secrets) SecretsSheet(vm) { secrets = false }
  var serverConfig by remember { mutableStateOf(false) }
  if (serverConfig) ServerConfigSheet(vm) { serverConfig = false }
  var confirmLogout by remember { mutableStateOf(false) }
  val r = vm.release
  val sections =
    listOf(
      "Appearance" to listOf(SettingItem("Theme", Icons.palette) { themes = true }),
      "Server" to
        listOf(SettingItem("Server config", Icons.server) { serverConfig = true },
          SettingItem("Activity log", Icons.shield) { audit = true }
        ),
      "Device" to
        buildList {
          if (Delivery.available)
            add(
              SettingItem("Notifications", Icons.bell) {
                vm.pushTest = null
                notifications = true
              }
            )
          add(
            SettingItem(if (r != null) "Update to ${r.version}" else "About ${vm.brand}", Icons.info,
              badge = if (r != null) "Update available" else null
            ) {
              vm.about = true
              vm.checkUpdate()
            }
          )
        },
      "Security" to listOf(SettingItem("Secrets", Icons.key) { secrets = true })
    )
  Column(Modifier.fillMaxSize().verticalScroll(scroll).padding(start = 12.dp, end = 12.dp, bottom = 24.dp)) {
    for ((title, rows) in sections) {
      GroupTitle(title, Palette.text2)
      GroupedColumn(rows.map { row -> GroupRow(row.label) { s -> SettingRow(row, s) } })
    }
    Spacer(Modifier.height(20.dp))
    ListRow(RoundedCornerShape(16.dp), bg = Colors.surfaceContainer, onClick = { confirmLogout = true },
      minHeight = 56.dp, padding = PaddingValues(horizontal = 16.dp),
      leading = { Icon(Icons.logout, null, Modifier.size(22.dp), tint = Colors.error) }
    ) {
      Text("Log out", style = Type.bodyLarge, fontWeight = FontWeight.Medium, color = Colors.error)
    }
  }
  if (confirmLogout)
    AlertDialog(
      onDismissRequest = { confirmLogout = false },
      title = { Text("Log out?") },
      text = { Text("Locks this session on this device. Sign back in with your device key or password.") },
      confirmButton = {
        TextButton({
          confirmLogout = false
          vm.logOut()
        }) {
          Text("Log out", color = Colors.error)
        }
      },
      dismissButton = { TextButton({ confirmLogout = false }) { Text("Cancel") } }
    )
}

@Stable
class SideDrawer(private val scope: CoroutineScope, private val spec: AnimationSpec<Float>) {
  var progress by mutableFloatStateOf(0f)
    private set

  var isOpen by mutableStateOf(false)
    private set

  private var settling: Job? = null
  internal val takers = ArrayList<Taker>()

  fun open() = settle(true)

  fun close() = settle(false)

  fun settle(open: Boolean, velocity: Float = 0f) {
    isOpen = open
    settling?.cancel()
    settling = scope.launch { animate(progress, if (open) 1f else 0f, velocity, spec) { v, _ -> progress = v } }
  }

  internal var widthPx = 1f

  fun follow(x: Float) = drag(x / widthPx)

  fun drag(to: Float) {
    settling?.cancel()
    progress = to.coerceIn(0f, 1f)
  }
}

private data class SettingItem(val label: String, val icon: ImageVector, val badge: String? = null, val run: () -> Unit)

@Composable
private fun SettingRow(row: SettingItem, shape: Shape) {
  val accent = row.badge != null
  ListRow(
    shape,
    bg = Colors.surfaceContainer,
    onClick = row.run,
    minHeight = 56.dp,
    padding = PaddingValues(horizontal = 16.dp),
    leading = { Icon(row.icon, null, Modifier.size(22.dp), tint = if (accent) Colors.primary else Tk.text3) },
    trailing = {
      if (row.badge != null) {
        Text(row.badge, style = Type.labelMedium, fontWeight = FontWeight.Medium, color = Colors.primary)
        Spacer(Modifier.width(6.dp))
      }
      Icon(Icons.chev, null, Modifier.size(18.dp), tint = Tk.text3)
    }
  ) {
    Text(row.label, style = Type.bodyLarge, color = if (accent) Colors.primary else Tk.text)
  }
}

@Composable
fun rememberSideDrawer(): SideDrawer {
  val scope = rememberCoroutineScope()
  val spec = if (reducedMotion()) snap<Float>() else ExpressiveMotion.defaultSpatial()
  return remember(spec) { SideDrawer(scope, spec) }
}

internal class Taker(val takes: (rightward: Boolean) -> Boolean) {
  var at: LayoutCoordinates? = null
}

private val LocalSideDrawer = staticCompositionLocalOf<SideDrawer?> { null }

@Composable
fun Modifier.ownSwipe(takes: (rightward: Boolean) -> Boolean): Modifier {
  val drawer = LocalSideDrawer.current ?: return this
  val now by rememberUpdatedState(takes)
  val taker = remember { Taker { now(it) } }
  DisposableEffect(drawer, taker) {
    drawer.takers += taker
    onDispose { drawer.takers -= taker }
  }
  return onGloballyPositioned { taker.at = it }
}

@Composable
fun Modifier.sideScroll(state: ScrollState): Modifier =
  ownSwipe { right -> if (right) state.canScrollBackward else state.canScrollForward }.horizontalScroll(state)

@Composable
fun SwipeDrawer(state: SideDrawer, sheet: @Composable () -> Unit, content: @Composable () -> Unit) {
  BoxWithConstraints(Modifier.fillMaxSize()) {
    val width = minOf(360.dp, maxWidth - 56.dp)
    val px = with(LocalDensity.current) { width.toPx() }
    state.widthPx = px
    var here by remember { mutableStateOf<LayoutCoordinates?>(null) }
    Box(Modifier.fillMaxSize().onGloballyPositioned { here = it }.pointerInput(state, px) { swipes(state, px) { here } }
    ) {
      CompositionLocalProvider(LocalSideDrawer provides state) { content() }
      val shown by remember(state) { derivedStateOf { state.progress > 0f } }
      if (shown) {
        val scrim = DrawerDefaults.scrimColor
        Box(
          Modifier.fillMaxSize()
            .graphicsLayer { alpha = state.progress }
            .background(scrim)
            .pointerInput(state) { detectTapGestures { state.close() } }
            .semantics {
              contentDescription = "Close menu"
              onClick {
                state.close()
                true
              }
            }
        )
        Box(
          Modifier.width(width)
            .fillMaxHeight()
            .graphicsLayer { translationX = (state.progress - 1f) * px }
            .semantics { paneTitle = "Menu" }
        ) {
          sheet()
        }
      }
    }
  }
}

private suspend fun PointerInputScope.swipes(state: SideDrawer, px: Float, here: () -> LayoutCoordinates?) {
  val fling = 400.dp.toPx()
  awaitEachGesture {
    val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
    val opening = !state.isOpen
    val tracker = VelocityTracker()
    tracker.addPosition(down.uptimeMillis, down.position)
    var moved = Offset.Zero
    while (true) {
      val ev = awaitPointerEvent(PointerEventPass.Initial)
      val ch = ev.changes.firstOrNull { it.id == down.id }
      if (ev.changes.size > 1 || ch == null || !ch.pressed || ch.isConsumed) return@awaitEachGesture
      moved += ch.positionChange()
      tracker.addPosition(ch.uptimeMillis, ch.position)
      if (moved.getDistance() < viewConfiguration.touchSlop) continue
      val right = moved.x > 0
      if (abs(moved.x) <= abs(moved.y) || right != opening) return@awaitEachGesture
      if (ch.uptimeMillis - down.uptimeMillis > viewConfiguration.longPressTimeoutMillis) return@awaitEachGesture
      val at = here()?.takeIf { it.isAttached }?.localToWindow(down.position)
      if (
        opening &&
          at != null &&
          state.takers.any { t ->
            t.at?.takeIf { it.isAttached }?.boundsInWindow()?.contains(at) == true && t.takes(right)
          }
      )
        return@awaitEachGesture
      ch.consume()
      break
    }
    var p = state.progress
    while (true) {
      val ev = awaitPointerEvent(PointerEventPass.Initial)
      val ch = ev.changes.firstOrNull { it.id == down.id } ?: break
      tracker.addPosition(ch.uptimeMillis, ch.position)
      if (!ch.pressed) {
        ch.consume()
        break
      }
      p += ch.positionChange().x / px
      ch.consume()
      state.drag(p)
    }
    val v = tracker.calculateVelocity().x
    val open =
      when {
        v > fling -> true
        v < -fling -> false
        opening -> state.progress > 1f / 3
        else -> state.progress > 2f / 3
      }
    state.settle(open, v / px)
  }
}
