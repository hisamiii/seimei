package com.hisamiowo.seimei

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

private const val RECENT_THREADS = 3
private const val RECENT_AGENTS = 4

fun drawerNewsCount(vm: Seimei): Int {
    val agents =
        (vm.workers.map(::fromWorker) + vm.sessions.map { fromSession(it, vm.seen) }).filter {
            !it.archived
        }
    return agents.count { it.state == "ask" || it.bad } +
        vm.items.count { it is Item.Approval && it.outcome == null }
}

private fun recentAgents(vm: Seimei): List<Agent> {
    val items =
        (vm.workers.filter { it.str("state") != "released" }.map(::fromWorker) +
                vm.sessions.map { fromSession(it, vm.seen) })
            .filter { !it.archived }
    val named = items.filter { !it.untitled }
    val pool = if (named.isNotEmpty()) named else items
    val rank = mapOf("ask" to 0, "work" to 1)
    return pool
        .sortedWith(compareBy<Agent> { rank[it.state] ?: 2 }.thenByDescending { it.since })
        .take(RECENT_AGENTS)
}

@Composable private fun Ico(v: ImageVector) = Icon(v, null, Modifier.size(22.dp))

@Composable
private fun DrawerBadge(
    text: String,
    color: Color = LocalExtra.current.text3,
    bold: Boolean = false,
) {
    Text(
        text,
        style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
        fontWeight = if (bold) FontWeight.SemiBold else FontWeight.Normal,
        color = color,
    )
}

@Composable
private fun DrawerItem(
    label: String,
    icon: @Composable () -> Unit,
    selected: Boolean = false,
    sub: String = "",
    trail: (@Composable () -> Unit)? = null,
    onClick: () -> Unit,
) {
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    ListRow(
        RoundedCornerShape(24.dp),
        Modifier.padding(horizontal = 12.dp),
        bg = if (selected) cs.primaryContainer else cs.surfaceContainer,
        onClick = onClick,
        minHeight = 56.dp,
        padding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
        leading = icon,
        trailing = trail?.let { { it() } },
    ) {
        Text(
            label,
            style = MaterialTheme.typography.labelLarge,
            color = if (selected) cs.onPrimaryContainer else cs.onSurface,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (sub.isNotEmpty())
            Text(
                sub,
                style = MaterialTheme.typography.bodySmall,
                color = x.text3,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
    }
}

@Composable
private fun DrawerHead(label: String, on: Boolean, onClick: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    ListRow(
        RoundedCornerShape(24.dp),
        Modifier.padding(horizontal = 12.dp).semantics { heading() },
        bg = if (on) cs.primaryContainer else cs.surfaceContainer,
        onClick = onClick,
        minHeight = 48.dp,
        padding = PaddingValues(start = 16.dp, end = 12.dp),
        trailing = {
            Icon(
                Icons.chev,
                null,
                Modifier.size(18.dp),
                tint = if (on) cs.onPrimaryContainer else x.text3,
            )
        },
    ) {
        Text(
            label,
            style = MaterialTheme.typography.labelLarge,
            fontWeight = FontWeight.SemiBold,
            color = if (on) cs.onPrimaryContainer else x.text2,
        )
    }
}

@Composable
fun DrawerSheet(vm: Seimei, pick: (() -> Unit) -> Unit) {
    val cs = MaterialTheme.colorScheme
    val tab = if (vm.page == null) vm.tab else ""
    ModalDrawerSheet(
        drawerContainerColor = cs.surfaceContainerLow,
        drawerShape = RoundedCornerShape(topEnd = 16.dp, bottomEnd = 16.dp),
    ) {
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(top = 12.dp)) {
            val n = vm.unread
            DrawerItem(
                vm.brand,
                {
                    Box(
                        Modifier.size(24.dp).clip(CircleShape).background(cs.primaryContainer),
                        contentAlignment = Alignment.Center,
                    ) {
                        Glyph(16.dp)
                    }
                },
                selected = tab == "chat",
                trail =
                    if (n > 0) ({ DrawerBadge(if (n > 99) "99+" else "$n", bold = true) })
                    else null,
            ) {
                pick { vm.show("chat") }
            }
            val taskNeeds = remember(vm.board) { vm.board?.let(::board)?.let(::now)?.needs ?: 0 }
            DrawerItem("Trajectory", { Ico(Icons.clock) }, selected = tab == "trajectory") {
                pick { vm.show("trajectory") }
            }
            DrawerItem(
                "Tasks",
                { Ico(Icons.list) },
                selected = tab == "tasks",
                trail = if (taskNeeds > 0) ({ DrawerBadge("$taskNeeds", bold = true) }) else null,
            ) {
                pick { vm.show("tasks") }
            }
            DrawerItem("Search", { Ico(Icons.search) }, selected = tab == "search") {
                pick { vm.show("search") }
            }
            Spacer(Modifier.height(8.dp))
            DrawerHead("Side threads", tab == "threads") { pick { vm.show("threads") } }
            for (t in vm.threads.take(RECENT_THREADS)) {
                val tid = t.str("id")
                val u = t.optInt("unread")
                DrawerItem(
                    t.str("name"),
                    { Ico(Icons.thread) },
                    selected = vm.page?.kind == "thread" && vm.page?.id == tid,
                    trail =
                        if (u > 0) ({ DrawerBadge(if (u > 99) "99+" else "$u", bold = true) })
                        else null,
                ) {
                    pick { vm.openThread(tid) }
                }
            }
            if (vm.threadsArchived > 0)
                DrawerItem("Archived", { Ico(Icons.shelf) }) {
                    pick {
                        vm.show("threads")
                        vm.threadArchOpen = true
                        vm.loadThreads()
                    }
                }
            Spacer(Modifier.height(8.dp))
            DrawerHead("Agents", tab == "agents") { pick { vm.show("agents") } }
            for (a in recentAgents(vm)) {
                DrawerItem(
                    a.name,
                    { MiniTile(a) },
                    selected = vm.page?.kind == a.kind && vm.page?.id == a.id,
                    sub = if (a.project.isNotEmpty() && a.project != a.name) a.project else "",
                    trail = {
                        DrawerBadge(if (a.state == "done") whenText(a.since) else short(a.since))
                    },
                ) {
                    pick { vm.open(a) }
                }
            }
            Spacer(Modifier.height(8.dp))
            val watchPanel = vm.panels.firstOrNull { it.id == "watches" }
            val watchBadge =
                watchPanel?.badge?.ifEmpty { null } ?: vm.watches.size.takeIf { it > 0 }?.toString()
            DrawerItem(
                "Watches",
                { Ico(Icons.watch.getValue("time")) },
                selected = tab == "watches",
                trail = watchBadge?.let { { DrawerBadge(it) } },
            ) {
                pick { vm.show("watches") }
            }
            DrawerItem("Files", { Ico(Icons.files) }, selected = tab == "files") {
                pick { vm.show("files") }
            }
        }
        Column(Modifier.navigationBarsPadding().padding(bottom = 12.dp)) {
            Spacer(Modifier.height(8.dp))
            val w = primaryUsageWindow(vm.usage)
            DrawerItem(
                "Usage",
                { UsageRing(vm) },
                selected = tab == "usage",
                trail = w?.let { { DrawerBadge(pct(it.optDouble("utilization"))) } },
            ) {
                pick { vm.show("usage") }
            }
            DrawerItem(
                "Settings",
                { Ico(Icons.tune) },
                selected = tab == "settings",
                trail =
                    if (vm.release != null) ({ DrawerBadge("Update", cs.primary, bold = true) })
                    else null,
            ) {
                pick { vm.show("settings") }
            }
        }
    }
}

@Composable
private fun MiniTile(a: Agent) {
    val t = LocalTokens.current
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    val (bg, fg) =
        when (a.state) {
            "ask" -> t.warn to t.onWarn
            "work" -> cs.primary to cs.onPrimary
            "idle" -> t.containerHighest to x.text2
            else -> cs.surfaceContainerHigh to if (a.bad) cs.error else x.text2
        }
    val glyph =
        when (a.state) {
            "ask" -> Icons.question
            "work" -> a.icon ?: if (a.kind == "session") Icons.bash else Icons.pulse
            "idle" -> a.icon ?: Icons.clock
            else ->
                when {
                    a.bad -> Icons.alert
                    a.end == "stopped" -> Icons.stopped
                    a.end == "interrupted" -> Icons.restarted
                    else -> Icons.check
                }
        }
    if (a.state == "done")
        Box(
            Modifier.size(24.dp).clip(CircleShape).background(bg),
            contentAlignment = Alignment.Center,
        ) {
            Icon(glyph, null, Modifier.size(14.dp), tint = fg)
        }
    else
        ShapeTile(a.name, 24.dp, bg, working = false) {
            Icon(glyph, null, Modifier.size(14.dp), tint = fg)
        }
}

fun due(t: Double): String {
    if (t <= 0 || t.isNaN()) return ""
    if (dayOf(t) == LocalDate.now()) return clock(t)
    return dayOf(t)
        .dayOfWeek
        .getDisplayName(java.time.format.TextStyle.SHORT, java.util.Locale.getDefault()) +
        " " +
        clock(t)
}

private fun ahead(t: Double): String {
    val s = t - System.currentTimeMillis() / 1000.0
    if (s <= 0) return "due"
    return "in " +
        when {
            s < 3600 -> "${maxOf(1, Math.round(s / 60))}m"
            s < 86400 -> "${Math.round(s / 3600)}h"
            else -> "${Math.round(s / 86400)}d"
        }
}

private val WATCH_GROUPS =
    listOf(
        "time" to "Timers",
        "exits" to "When it exits",
        "reboot" to "After reboot",
        "ping" to "Pings",
    )

@Composable
fun WatchesTab(vm: Seimei) {
    var menu by remember { mutableStateOf<JSONObject?>(null) }
    val scroll = rememberScrollState()
    LaunchedEffect(scroll) { snapshotFlow { scroll.value > 0 }.collect { vm.lifted = it } }
    if (vm.watches.isEmpty())
        return EmptyState(
            Icons.watch.getValue("time"),
            "No watches",
            "Timers and active triggers appear here.",
        )
    Column(
        Modifier.fillMaxSize()
            .verticalScroll(scroll)
            .padding(start = 12.dp, end = 12.dp, bottom = 24.dp)
    ) {
        for ((g, title) in WATCH_GROUPS) {
            val rows = vm.watches.filter { it.str("group") == g }
            if (rows.isEmpty()) continue
            GroupTitle(title, LocalExtra.current.text3)
            for ((i, w) in rows.withIndex()) WatchRow(w, i, rows.size) { menu = w }
        }
    }
    menu?.let { w ->
        Sheet({ menu = null }, w.str("title")) {
            ListRow(
                RoundedCornerShape(16.dp),
                bg = Color.Transparent,
                minHeight = 56.dp,
                padding = PaddingValues(horizontal = 8.dp),
                onClick = {
                    menu = null
                    vm.removeWatch(w.str("id"))
                },
                leading = {
                    Icon(Icons.trash, null, Modifier.size(22.dp), tint = LocalExtra.current.text2)
                },
            ) {
                Text("Remove", style = MaterialTheme.typography.bodyLarge)
                Text(
                    "${vm.brand} will be notified.",
                    style = MaterialTheme.typography.bodySmall,
                    color = LocalExtra.current.text3,
                )
            }
        }
    }
}

@Composable
private fun WatchRow(w: JSONObject, i: Int, n: Int, onClick: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    val g = w.str("group")
    val at = w.optDouble("at", 0.0).let { if (it.isNaN()) 0.0 else it }
    val running = w.optBoolean("running")
    val glyph = Icons.watch[g] ?: Icons.watch.getValue("ping")
    ListRow(
        segment(i, n),
        Modifier.padding(bottom = 2.dp),
        bg = cs.surfaceContainer,
        onClick = onClick,
        minHeight = 64.dp,
        padding = PaddingValues(start = 10.dp, end = 16.dp, top = 10.dp, bottom = 10.dp),
        leading = {
            if (running)
                ShapeTile("watch-" + w.str("id"), 44.dp, cs.primary, true) {
                    Icon(glyph, null, Modifier.size(20.dp), tint = cs.onPrimary)
                }
            else
                Box(
                    Modifier.size(44.dp).clip(CircleShape).background(cs.surfaceContainerHigh),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(glyph, null, Modifier.size(20.dp), tint = x.text2)
                }
        },
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                w.str("title"),
                Modifier.weight(1f),
                style = MaterialTheme.typography.bodyLarge,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            val time = if (g == "time") due(at) else if (at > 0 && g != "ping") short(at) else ""
            if (time.isNotEmpty())
                Text(
                    time,
                    Modifier.padding(start = 8.dp),
                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                    color = x.text3,
                )
        }
        val sub =
            if (g == "time")
                listOf(
                        w.str("sub"),
                        if (at > 0) ahead(at) else "",
                        w.str("every").let { if (it.isEmpty()) "" else "every $it" },
                    )
                    .filter { it.isNotEmpty() }
                    .joinToString(", ")
            else w.str("sub")
        if (sub.isNotEmpty())
            Text(
                sub,
                style = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = "tnum"),
                color = x.text3,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
    }
}

private sealed interface FileRow {
    val key: String

    data class Day(val label: String, override val key: String) : FileRow

    data class Pics(val names: List<String>, override val key: String) : FileRow

    data class Doc(val item: JSONObject, override val key: String) : FileRow
}

@Composable
fun FilesTab(vm: Seimei) {
    var zoom by remember { mutableStateOf<String?>(null) }
    val list = rememberLazyListState()
    LaunchedEffect(list) {
        snapshotFlow { list.firstVisibleItemIndex > 0 || list.firstVisibleItemScrollOffset > 0 }
            .collect { vm.lifted = it }
    }
    val items = vm.gallery
    if (items == null) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { Loader(40.dp) }
        return
    }
    if (items.isEmpty())
        return EmptyState(
            Icons.files,
            "No files yet",
            "Images and files shared in chat appear here.",
        )
    val rows =
        remember(items) {
            buildList {
                for ((dayKey, day) in items.groupBy { dayOf(it.optDouble("t")) }) {
                    add(FileRow.Day(dayLabel(day.first().optDouble("t")), "day:$dayKey"))
                    val (images, files) = day.partition { it.str("type") == "image" }
                    images.chunked(3).forEachIndexed { idx, row ->
                        add(FileRow.Pics(row.map { it.str("file") }, "pics:$dayKey:$idx"))
                    }
                    files.forEachIndexed { idx, f ->
                        add(
                            FileRow.Doc(
                                f,
                                "doc:$dayKey:$idx:${f.str("file")}:${f.optDouble("t")}",
                            )
                        )
                    }
                }
            }
        }
    LazyColumn(
        Modifier.fillMaxSize(),
        state = list,
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        items(rows, key = { it.key }) { entry ->
            when (entry) {
                is FileRow.Day ->
                    Text(
                        entry.label,
                        Modifier.padding(top = 16.dp, bottom = 4.dp),
                        fontSize = 14.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = LocalExtra.current.text2,
                    )
                is FileRow.Pics ->
                    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        for (name in entry.names) Box(
                            Modifier.weight(1f)
                                .aspectRatio(1f)
                                .clip(RoundedCornerShape(12.dp))
                                .clickable { zoom = name }
                        ) {
                            Picture(vm, name, Modifier.fillMaxSize(), crop = true)
                        }
                        repeat(3 - entry.names.size) { Spacer(Modifier.weight(1f)) }
                    }
                is FileRow.Doc -> {
                    val f = entry.item
                    Column {
                        FileChip(
                            vm,
                            FileRef(
                                f.str("file"),
                                f.str("name"),
                                f.optLong("bytes"),
                                f.str("kind"),
                            ),
                            Modifier.fillMaxWidth(),
                            expired = expired(f.optDouble("t")),
                        )
                        val from = f.str("from")
                        if (from.isNotEmpty())
                            Text(
                                from,
                                Modifier.padding(start = 12.dp, top = 2.dp),
                                style = MaterialTheme.typography.bodySmall,
                                color = LocalExtra.current.text3,
                            )
                    }
                }
            }
        }
    }
    zoom?.let { Zoom(vm, it) { zoom = null } }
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
    val x = LocalTokens.current
    val cs = MaterialTheme.colorScheme
    val r = vm.release
    val sections =
        listOf(
            "Appearance" to listOf(SettingItem("Theme", Icons.palette) { themes = true }),
            "Server" to
                listOf(
                    SettingItem("Server config", Icons.server) { serverConfig = true },
                    SettingItem("Activity log", Icons.shield) { audit = true },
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
                        SettingItem(
                            if (r != null) "Update to ${r.version}" else "About ${vm.brand}",
                            Icons.info,
                            badge = if (r != null) "Update available" else null,
                        ) {
                            vm.about = true
                            vm.checkUpdate()
                        }
                    )
                },
            "Security" to listOf(SettingItem("Secrets", Icons.key) { secrets = true }),
        )
    Column(
        Modifier.fillMaxSize()
            .verticalScroll(scroll)
            .padding(start = 12.dp, end = 12.dp, bottom = 24.dp)
    ) {
        for ((title, rows) in sections) {
            GroupTitle(title, x.text3)
            GroupedColumn(
                rows.map { row ->
                    GroupRow(row.label) { s -> SettingRow(row, s) }
                }
            )
        }
        Spacer(Modifier.height(20.dp))
        ListRow(
            RoundedCornerShape(16.dp),
            bg = cs.surfaceContainer,
            onClick = { confirmLogout = true },
            minHeight = 56.dp,
            padding = PaddingValues(horizontal = 16.dp),
            leading = { Icon(Icons.logout, null, Modifier.size(22.dp), tint = cs.error) },
        ) {
            Text(
                "Log out",
                style = MaterialTheme.typography.bodyLarge,
                fontWeight = FontWeight.Medium,
                color = cs.error,
            )
        }
    }
    if (confirmLogout)
        AlertDialog(
            onDismissRequest = { confirmLogout = false },
            title = { Text("Log out?") },
            text = {
                Text(
                    "Locks this session on this device. You can sign back in with your device key or password."
                )
            },
            confirmButton = {
                TextButton({
                    confirmLogout = false
                    vm.logOut()
                }) {
                    Text("Log out", color = cs.error)
                }
            },
            dismissButton = { TextButton({ confirmLogout = false }) { Text("Cancel") } },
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
        settling = scope.launch {
            animate(progress, if (open) 1f else 0f, velocity, spec) { v, _ -> progress = v }
        }
    }

    internal var widthPx = 1f

    fun follow(x: Float) = drag(x / widthPx)

    fun drag(to: Float) {
        settling?.cancel()
        progress = to.coerceIn(0f, 1f)
    }
}

private data class SettingItem(
    val label: String,
    val icon: ImageVector,
    val badge: String? = null,
    val run: () -> Unit,
)

@Composable
private fun SettingRow(row: SettingItem, shape: Shape) {
    val x = LocalTokens.current
    val cs = MaterialTheme.colorScheme
    val accent = row.badge != null
    ListRow(
        shape,
        bg = cs.surfaceContainer,
        onClick = row.run,
        minHeight = 56.dp,
        padding = PaddingValues(horizontal = 16.dp),
        leading = {
            Icon(
                row.icon,
                null,
                Modifier.size(22.dp),
                tint = if (accent) cs.primary else x.text3,
            )
        },
        trailing = {
            if (row.badge != null) {
                Text(
                    row.badge,
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium,
                    color = cs.primary,
                )
                Spacer(Modifier.width(6.dp))
            }
            Icon(Icons.chev, null, Modifier.size(18.dp), tint = x.text3)
        },
    ) {
        Text(
            row.label,
            style = MaterialTheme.typography.bodyLarge,
            color = if (accent) cs.primary else x.text,
        )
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
fun Modifier.sideScroll(state: ScrollState): Modifier = ownSwipe { right ->
    if (right) state.canScrollBackward else state.canScrollForward
}
    .horizontalScroll(state)

@Composable
fun SwipeDrawer(state: SideDrawer, sheet: @Composable () -> Unit, content: @Composable () -> Unit) {
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val width = minOf(360.dp, maxWidth - 56.dp)
        val px = with(LocalDensity.current) { width.toPx() }
        state.widthPx = px
        var here by remember { mutableStateOf<LayoutCoordinates?>(null) }
        Box(
            Modifier.fillMaxSize()
                .onGloballyPositioned { here = it }
                .pointerInput(state, px) { swipes(state, px) { here } }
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

private suspend fun PointerInputScope.swipes(
    state: SideDrawer,
    px: Float,
    here: () -> LayoutCoordinates?,
) {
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
            if (ev.changes.size > 1 || ch == null || !ch.pressed || ch.isConsumed)
                return@awaitEachGesture
            moved += ch.positionChange()
            tracker.addPosition(ch.uptimeMillis, ch.position)
            if (moved.getDistance() < viewConfiguration.touchSlop) continue
            val right = moved.x > 0
            if (abs(moved.x) <= abs(moved.y) || right != opening) return@awaitEachGesture
            if (ch.uptimeMillis - down.uptimeMillis > viewConfiguration.longPressTimeoutMillis)
                return@awaitEachGesture
            val at = here()?.takeIf { it.isAttached }?.localToWindow(down.position)
            if (
                opening &&
                    at != null &&
                    state.takers.any { t ->
                        t.at?.takeIf { it.isAttached }?.boundsInWindow()?.contains(at) == true &&
                            t.takes(right)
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
