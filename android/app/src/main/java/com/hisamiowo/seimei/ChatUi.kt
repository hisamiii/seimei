package com.hisamiowo.seimei

import android.app.Activity
import android.content.ClipData
import android.content.Context
import android.content.ContextWrapper
import android.net.Uri
import android.view.Window
import android.view.WindowManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.*
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.text.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.focus.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.*
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.input.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import java.net.URLEncoder
import java.util.WeakHashMap
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject

@Composable
private fun IconTile(
    icon: ImageVector,
    bg: Color,
    fg: Color,
    size: Dp = 40.dp,
    corner: Dp = 8.dp,
    iconSize: Dp = 20.dp,
) {
    Box(
        Modifier.size(size).clip(RoundedCornerShape(corner)).background(bg),
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, null, Modifier.size(iconSize), tint = fg)
    }
}

@Composable
private fun FileRow(
    icon: ImageVector,
    title: String,
    sub: String,
    modifier: Modifier = Modifier,
    bg: Color = MaterialTheme.colorScheme.surfaceContainerHigh,
    fg: Color = MaterialTheme.colorScheme.onSurface,
    subColor: Color = LocalExtra.current.text3,
    onClick: (() -> Unit)? = null,
    trailing: (@Composable RowScope.() -> Unit)? = null,
) {
    val cs = MaterialTheme.colorScheme
    ListRow(
        RoundedCornerShape(16.dp),
        modifier,
        bg = bg,
        onClick = onClick,
        leading = { IconTile(icon, cs.secondaryContainer, cs.onSecondaryContainer) },
        trailing = trailing,
    ) {
        Text(
            title,
            color = fg,
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = FontWeight.Medium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(sub, color = subColor, style = MaterialTheme.typography.labelMedium)
    }
}

@Composable
private fun UserBubble(
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(
        modifier
            .clip(RoundedCornerShape(20.dp, 20.dp, 4.dp, 20.dp))
            .background(MaterialTheme.colorScheme.primaryContainer)
            .padding(horizontal = 16.dp, vertical = 11.dp),
        horizontalAlignment = Alignment.End,
        content = content,
    )
}

@Composable
private fun TimeRow(
    t: Double,
    color: Color,
    modifier: Modifier = Modifier,
    copyText: String? = null,
    copyTint: Color = color,
    onCopied: () -> Unit = {},
) {
    val clip = LocalClipboard.current
    val scope = rememberCoroutineScope()
    Row(
        modifier,
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            clock(t),
            style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
            color = color,
        )
        if (copyText != null)
            IconButton(
                {
                    scope.launch {
                        clip.setClipEntry(ClipEntry(ClipData.newPlainText("message", copyText)))
                    }
                    onCopied()
                },
                Modifier.size(48.dp),
            ) {
                Icon(Icons.copy, "Copy", Modifier.size(16.dp), tint = copyTint)
            }
    }
}

@Composable
private fun StepList(steps: List<ActivityStep>, vm: Seimei, thoughtOnly: Boolean = false) {
    for (s in steps) when (s) {
        is ActivityStep.Tool -> CallRow(s.call)
        is ActivityStep.Thought -> ThoughtRow(s.text, thoughtOnly)
        is ActivityStep.WorkerNote ->
            EvLine(
                s.worker.name,
                if (s.worker.event == "done") " finished" else "",
                modelLine(s.worker),
                modifier = Modifier.fillMaxWidth(),
                fill = true,
            ) {
                vm.openWorker(s.worker.worker)
            }
        is ActivityStep.HopNote -> HopCard(s.hop)
    }
}

@Composable
private fun Chevron(open: Boolean, size: Dp = 20.dp, tint: Color = LocalExtra.current.text3) {
    Icon(
        Icons.chev,
        null,
        Modifier.size(size).rotate(if (open) 90f else 0f),
        tint = tint,
    )
}

@Composable
private fun PendingButtons(p: Pending, vm: Seimei, retry: Boolean) {
    Row(
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (retry) TextButton({ vm.retry(p) }, Modifier.heightIn(min = 48.dp)) { Text("Retry") }
        TextButton({ vm.editPending(p) }, Modifier.heightIn(min = 48.dp)) { Text("Edit") }
        TextButton({ vm.dropPending(p) }, Modifier.heightIn(min = 48.dp)) {
            Text("Delete", color = MaterialTheme.colorScheme.error)
        }
    }
}

@Composable
private fun Caption(text: String) {
    Text(
        text,
        fontSize = 13.sp,
        color = LocalExtra.current.text3,
        modifier = Modifier.padding(top = 6.dp),
    )
}

@Composable
fun ChatTab(vm: Seimei, lane: String) {
    val state = rememberLazyListState()
    var zoom by remember { mutableStateOf<String?>(null) }
    val traj = lane == "t"
    val rows =
        remember(vm.items, vm.trail, traj) {
            (if (traj) vm.trail else compactChatItems(vm.items)).asReversed()
        }
    val scope = rememberCoroutineScope()
    var follow by remember { mutableStateOf(true) }
    LaunchedEffect(state) {
        snapshotFlow {
            Triple(
                state.isScrollInProgress,
                state.firstVisibleItemIndex,
                state.firstVisibleItemScrollOffset,
            )
        }
            .collect { (moving, i, off) ->
                if (moving || (i == 0 && off == 0)) follow = i == 0 && off < 160
            }
    }
    val newest = rows.firstOrNull()
    val liveHere by
        remember(lane) { derivedStateOf { vm.live.isNotEmpty() && vm.liveLane == lane } }
    val liveSplit =
        if (liveHere && !traj && vm.liveRe > 0L) {
            val uIdx = rows.indexOfLast {
                it is Item.Msg && it.role == "user" && eventIdOf(it) > vm.liveRe
            }
            when {
                uIdx >= 0 -> (uIdx + 1).coerceIn(0, rows.size)
                vm.pending.isNotEmpty() -> 0
                else -> -1
            }
        } else -1
    LaunchedEffect(rows.size, newest?.key, liveHere, vm.busy) {
        if (vm.focus == null && (follow || (newest is Item.Approval && newest.outcome == null))) {
            state.scrollToItem(0)
            follow = true
        }
    }
    LaunchedEffect(vm.sent) {
        if (vm.sent > 0) {
            follow = true
            state.scrollToItem(0)
        }
    }
    val baseLead =
        listOf(
                !vm.online && vm.awaySince != null,
                (liveHere && liveSplit < 0) ||
                    (!liveHere && vm.online && vm.busy && vm.waiting == 0),
            )
            .count { it } + if (traj) 0 else vm.pending.size
    fun rowIndex(i: Int) = baseLead + i + if (liveSplit in 0..i) 1 else 0
    LaunchedEffect(vm.focus, rows.size) {
        if (lane != vm.lane) return@LaunchedEffect
        val id = vm.focus ?: return@LaunchedEffect
        val i = rows.indexOfFirst { it.key == "e$id" }
        if (i >= 0) {
            state.scrollToItem(rowIndex(i))
            vm.focus = null
        } else if ((if (traj) vm.items else vm.trail).any { it.key == "e$id" })
            vm.showLane(if (traj) "c" else "t")
    }
    var flashing by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(vm.goto) {
        if (lane != vm.lane) return@LaunchedEffect
        val key = vm.goto ?: return@LaunchedEffect
        vm.goto = null
        val i = rows.indexOfFirst { it.key == key }
        if (i < 0) return@LaunchedEffect
        follow = false
        state.scrollToItem(rowIndex(i), -200)
        flashing = key
        delay(1400)
        flashing = null
    }
    LaunchedEffect(Unit) {
        if (vm.goto != null) return@LaunchedEffect
        val spot = vm.laneSpot[lane]
        if (spot == null || spot.third) {
            state.scrollToItem(0)
            follow = true
        } else {
            state.scrollToItem(spot.first, spot.second)
            follow = false
        }
    }
    val away = !vm.online && vm.awaySince != null
    LaunchedEffect(away) { if (away) state.animateScrollToItem(0) }
    DisposableEffect(Unit) {
        onDispose {
            vm.laneSpot[lane] =
                Triple(state.firstVisibleItemIndex, state.firstVisibleItemScrollOffset, follow)
        }
    }
    LaunchedEffect(state) { snapshotFlow { state.canScrollBackward }.collect { vm.lifted = it } }
    var leftMaxId by remember { mutableStateOf<Long?>(null) }
    LaunchedEffect(follow) { leftMaxId = if (follow) null else maxEventId(rows) }
    val missed = leftMaxId?.let { missedSince(rows, it) } ?: 0
    Box(Modifier.fillMaxSize()) {
        LazyColumn(
            Modifier.fillMaxSize(),
            state = state,
            reverseLayout = true,
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (!vm.online && vm.awaySince != null) item(key = "away") { Away(vm) }
            if (liveHere && liveSplit < 0) item(key = "live") { Md(vm.live) }
            else if (!liveHere && vm.online && vm.busy && vm.waiting == 0)
                item(key = "working") { Working() }
            if (!traj) items(vm.pending.asReversed(), key = { "p" + it.cid }) { PendingMsg(it, vm) }
            fun LazyListScope.render(list: List<Item>) =
                items(list, key = { it.key }, contentType = { it::class }) { row ->
                    Box(
                        if (row.key == flashing)
                            Modifier.border(
                                2.dp,
                                MaterialTheme.colorScheme.primary,
                                RoundedCornerShape(16.dp),
                            )
                        else Modifier
                    ) {
                        val quote = row.quote(if (traj) "t" else "c")
                        val body: @Composable () -> Unit = {
                            Row(row, vm, chat = !traj) { zoom = it }
                        }
                        if (quote != null)
                            SwipeAction(
                                { vm.replyIn(quote) },
                                "Reply",
                                Icons.reply,
                                RoundedCornerShape(16.dp),
                            ) {
                                body()
                            }
                        else body()
                    }
                }
            if (liveSplit >= 0) {
                render(rows.subList(0, liveSplit))
                item(key = "live") { Md(vm.live) }
                render(rows.subList(liveSplit, rows.size))
            } else render(rows)
            if (vm.hasOlder)
                item(key = "older") {
                    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                        TextButton({ vm.loadOlder() }, enabled = !vm.loadingOlder) {
                            Text("Load earlier")
                        }
                    }
                }
        }
        if (traj && vm.trail.isEmpty() && !vm.hasOlder)
            Text(
                "Nothing yet",
                Modifier.align(Alignment.Center).padding(horizontal = 48.dp),
                style = MaterialTheme.typography.bodyMedium,
                color = LocalExtra.current.text3,
                textAlign = TextAlign.Center,
            )
        else if (!traj && vm.items.isEmpty() && vm.pending.isEmpty() && !vm.hasOlder && vm.online)
            Column(
                Modifier.align(Alignment.Center).padding(horizontal = 40.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Mark(64)
                Text(
                    vm.brand,
                    style = MaterialTheme.typography.headlineSmall,
                    fontWeight = FontWeight.Medium,
                )
                Text(
                    "Ask anything, or share a photo or file.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = LocalExtra.current.text3,
                    textAlign = TextAlign.Center,
                )
            }
        if (!follow) {
            val cs = MaterialTheme.colorScheme
            FilledTonalButton(
                onClick = {
                    scope.launch {
                        val open = rows.indexOfFirst {
                            (it is Item.Approval && it.outcome == null) ||
                                (it is Item.Worker && it.event == "asking" && it.settled == null)
                        }
                        val last = state.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
                        if (open >= 0 && rowIndex(open) > last)
                            state.animateScrollToItem(rowIndex(open))
                        else {
                            state.animateScrollToItem(0)
                            follow = true
                        }
                    }
                },
                modifier =
                    Modifier.align(Alignment.BottomEnd)
                        .padding(16.dp)
                        .height(48.dp)
                        .shadow(3.dp, RoundedCornerShape(16.dp))
                        .semantics(mergeDescendants = true) {
                            contentDescription =
                                if (missed > 0) "Jump to latest, $missed new" else "Jump to latest"
                        },
                shape = RoundedCornerShape(16.dp),
                contentPadding = PaddingValues(start = 14.dp, end = 18.dp),
            ) {
                Icon(Icons.down, null, Modifier.size(20.dp))
                Spacer(Modifier.width(8.dp))
                Text("Latest", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium)
                if (missed > 0) {
                    Spacer(Modifier.width(8.dp))
                    Box(
                        Modifier.heightIn(min = 20.dp)
                            .clip(CircleShape)
                            .background(cs.primary)
                            .padding(horizontal = 6.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            "$missed",
                            style =
                                MaterialTheme.typography.labelMedium.copy(
                                    fontFeatureSettings = "tnum"
                                ),
                            fontWeight = FontWeight.SemiBold,
                            color = cs.onPrimary,
                        )
                    }
                }
            }
        }
    }
    zoom?.let { Zoom(vm, it) { zoom = null } }
}

@Composable
fun AnchorChip(a: Anchor, vm: Seimei, onUser: Boolean = false) {
    val cs = MaterialTheme.colorScheme
    val fg = if (onUser) cs.onPrimaryContainer else LocalExtra.current.text3
    Box(
        Modifier.heightIn(min = 48.dp).clickable { vm.showLane(a.lane, a.goto) },
        contentAlignment = Alignment.CenterStart,
    ) {
        Row(
            Modifier.clip(RoundedCornerShape(8.dp))
                .background(
                    if (onUser) cs.onPrimaryContainer.copy(alpha = .12f) else cs.surfaceContainer
                )
                .padding(start = 8.dp, end = 10.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Icons.reply, null, Modifier.size(14.dp), tint = fg.copy(alpha = .8f))
            Spacer(Modifier.width(6.dp))
            Text(
                a.text,
                style = MaterialTheme.typography.labelMedium,
                color = fg,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
fun FoldPill(f: Item.Fold, vm: Seimei) {
    ListRow(
        RoundedCornerShape(28.dp),
        onClick = { vm.showLane("t", f.goto) },
        minHeight = 48.dp,
        padding = PaddingValues(horizontal = 20.dp),
        trailing = {
            Text(
                "Trajectory",
                fontSize = 14.sp,
                lineHeight = 20.sp,
                fontWeight = FontWeight.Medium,
                color = MaterialTheme.colorScheme.primary,
            )
        },
    ) {
        Text(
            f.text,
            fontSize = 14.sp,
            lineHeight = 20.sp,
            color = LocalExtra.current.text3,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
fun TrigRow(t: Item.Trig) =
    Text(
        t.text,
        Modifier.padding(top = 8.dp),
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Medium,
        color = LocalExtra.current.text3,
    )

@Composable
fun Row(
    item: Item,
    vm: Seimei,
    live: JSONObject? = null,
    chat: Boolean = false,
    onPicture: (String) -> Unit,
) {
    when (item) {
        is Item.Day -> NotePill(dayLabel(item.t), "")
        is Item.Msg ->
            if (item.role == "user" && item.fromWorker.isNotEmpty()) PeerMsg(item, vm)
            else if (item.role == "user") UserMsg(item, vm, onPicture)
            else AssistantMsg(item, vm, chat)
        is Item.Fold -> FoldPill(item, vm)
        is Item.Trig -> TrigRow(item)
        is Item.Note -> NotePill(item.text + if (item.n > 1) "  x${item.n}" else "", item.level)
        is Item.Activity -> ActivityChip(item, vm, live)
        is Item.Hop -> HopCard(item)
        is Item.Worker -> WorkerCard(item, vm)
        is Item.Approval -> {
            val secret = item.secret
            if (secret != null) SecretCard(item, secret, vm) else ApprovalCard(item, vm)
        }
        is Item.Sent ->
            Column(Modifier.fillMaxWidth()) {
                Sharer(item.from, item.worker, "sent you a file", vm)
                FileChip(vm, item.file, Modifier.widthIn(max = 320.dp), expired = expired(item.t))
                if (item.caption.isNotEmpty()) Caption(item.caption)
            }
        is Item.Artifact ->
            Column(Modifier.fillMaxWidth()) {
                Sharer(item.from, item.worker, "showed you an artifact", vm)
                ArtifactCard(item.artifact, Modifier.widthIn(max = 320.dp)) {
                    vm.openArtifact = item.artifact
                }
            }
        is Item.Shown ->
            Column(Modifier.fillMaxWidth()) {
                val density = LocalDensity.current.density
                val maxW = if (item.w > 0) maxOf(48f, 2f * item.w / density).dp else Dp.Infinity
                Sharer(item.from, item.worker, "showed you an image", vm)
                Picture(
                    vm,
                    item.file,
                    Modifier.widthIn(max = maxW)
                        .heightIn(max = 480.dp)
                        .clip(RoundedCornerShape(16.dp))
                        .clickable { onPicture(item.file) },
                    ratio = if (item.w > 0 && item.h > 0) item.w.toFloat() / item.h else null,
                )
                if (item.caption.isNotEmpty()) Caption(item.caption)
            }
    }
}

@Composable
fun NotePill(text: String, level: String) {
    val x = LocalExtra.current
    val color =
        when (level) {
            "error" -> MaterialTheme.colorScheme.error
            "warn" -> x.text2
            else -> x.text3
        }
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        Text(
            text,
            style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
            color = color,
            textAlign = TextAlign.Center,
            modifier = Modifier.widthIn(max = 340.dp).padding(horizontal = 12.dp, vertical = 4.dp),
        )
    }
}

@Composable
fun PeerMsg(m: Item.Msg, vm: Seimei) {
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    val who = m.fromName.ifEmpty { m.fromWorker }
    Column(
        Modifier.fillMaxWidth(.92f)
            .clip(RoundedCornerShape(20.dp, 20.dp, 20.dp, 4.dp))
            .background(cs.surfaceContainerHigh)
            .padding(horizontal = 14.dp, vertical = 11.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        ListRow(
            RoundedCornerShape(12.dp),
            bg = Color.Transparent,
            onClick = { vm.openWorker(m.fromWorker) },
            minHeight = 0.dp,
            padding = PaddingValues(0.dp),
            leading = {
                ShapeTile(who, 22.dp, cs.secondaryContainer, false) {
                    Icon(Icons.pulse, null, Modifier.size(12.dp), tint = cs.onSecondaryContainer)
                }
            },
            trailing = {
                if (m.peerCap > 0 && m.peerHop > 0) {
                    Text(
                        "Hop ${m.peerHop}/${m.peerCap}",
                        Modifier.clip(CircleShape)
                            .background(cs.secondaryContainer)
                            .padding(horizontal = 8.dp, vertical = 2.dp),
                        style =
                            MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"),
                        color = cs.onSecondaryContainer,
                    )
                    Spacer(Modifier.width(4.dp))
                }
                Icon(Icons.chev, null, Modifier.size(14.dp), tint = x.text3)
            },
        ) {
            Text(
                who,
                style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.SemiBold,
                color = cs.onSurface,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (m.text.isNotEmpty()) SelectionContainer { Md(m.text, 15, cs.onSurface) }
    }
}

@Composable
fun Working() {
    Row(Modifier.padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        Loader(40.dp)
        Spacer(Modifier.width(12.dp))
        Text(
            "Working...",
            fontSize = 14.sp,
            fontWeight = FontWeight.Medium,
            color = LocalExtra.current.text2,
        )
    }
}

@Composable
fun Away(vm: Seimei) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Text(
            "Can't reach the server",
            fontSize = 22.sp,
            lineHeight = 34.sp,
            fontWeight = FontWeight.Medium,
            textAlign = TextAlign.Center,
        )
        Text(
            "Since ${clock(vm.awaySince!! / 1000.0)}. Reconnects on its own.",
            fontSize = 16.sp,
            lineHeight = 24.sp,
            color = LocalExtra.current.text2,
            textAlign = TextAlign.Center,
        )
        PressButton(onClick = { vm.retryNow() }) { Text("Try now") }
    }
}

@Composable
fun UserMsg(m: Item.Msg, vm: Seimei, onPicture: (String) -> Unit) {
    var time by remember { mutableStateOf(false) }
    val clip = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val haptic = LocalHapticFeedback.current
    val copyUser = {
        if (m.text.isNotEmpty()) {
            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
            scope.launch {
                clip.setClipEntry(ClipEntry(ClipData.newPlainText("message", m.text)))
            }
            vm.snack = "Copied"
        }
    }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End) {
        if (m.thread.isNotEmpty())
            EvLine(
                m.threadName.ifEmpty { "Side thread" },
                " (Side thread)",
                "",
                modifier = Modifier.padding(bottom = 6.dp),
            ) {
                vm.openThread(m.thread)
            }
        if (m.sender.isNotEmpty())
            Text(
                m.sender,
                Modifier.padding(end = 4.dp, bottom = 4.dp),
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.Medium,
                color = LocalExtra.current.text3,
            )
        UserBubble(
            Modifier.fillMaxWidth(.88f)
                .combinedClickable(
                    onClick = { time = !time },
                    onLongClick = if (m.text.isNotEmpty()) copyUser else null,
                    onLongClickLabel = "Copy",
                )
        ) {
            m.anchor?.let { AnchorChip(it, vm, onUser = true) }
            if (m.images.isNotEmpty()) {
                ImageGrid(m.images, Seimei.MAX_IMAGES) { name ->
                    val single = m.images.size == 1
                    Picture(
                        vm,
                        name,
                        (if (single) Modifier.widthIn(max = 200.dp) else Modifier.fillMaxWidth())
                            .aspectRatio(1f)
                            .clip(RoundedCornerShape(12.dp))
                            .clickable { onPicture(name) },
                        crop = true,
                    )
                }
                if (m.text.isNotEmpty() || m.files.isNotEmpty()) Spacer(Modifier.size(8.dp))
            }
            for (f in m.files) {
                FileChip(vm, f, Modifier.fillMaxWidth(), onUser = true, expired = expired(m.t))
                Spacer(Modifier.size(6.dp))
            }
            for (f in m.local) {
                if (f.kind == "image" && f.path.isNotEmpty()) LocalInlineImage(f.path, f.name)
                else LocalChip(vm, f, Modifier.fillMaxWidth())
                Spacer(Modifier.size(6.dp))
            }
            if (m.text.isNotEmpty())
                SelectionContainer {
                    val cs = MaterialTheme.colorScheme
                    val styled =
                        mdInline(
                            m.text,
                            cs.onPrimaryContainer,
                            cs.onPrimaryContainer.copy(alpha = 0.14f),
                        )
                    Row {
                        if (m.voiced) {
                            Icon(
                                Icons.wave,
                                "Spoken",
                                Modifier.padding(top = 4.dp).size(14.dp).alpha(.6f),
                                tint = cs.onPrimaryContainer,
                            )
                            Spacer(Modifier.width(8.dp))
                        }
                        Text(
                            styled,
                            style = MaterialTheme.typography.bodyLarge,
                            color = cs.onPrimaryContainer,
                        )
                    }
                }
            if (time)
                TimeRow(
                    m.t,
                    MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = .7f),
                    copyText = m.text.takeIf { it.isNotEmpty() },
                    copyTint = MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = .8f),
                ) {
                    haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                    vm.snack = "Copied"
                }
        }
    }
}

@Composable
fun PendingMsg(p: Pending, vm: Seimei) {
    val cs = MaterialTheme.colorScheme
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
        UserBubble(Modifier.fillMaxWidth(.88f).alpha(if (p.failed) 1f else .6f)) {
            p.reply?.let {
                AnchorChip(Anchor(anchorText(it.text), "e${it.id}", it.lane), vm, onUser = true)
            }
            val thumbs =
                p.sending.mapNotNull {
                    when (it) {
                        is Attachment.Photo -> it.preview to it.gif
                        is Attachment.Doc -> it.preview?.let { pv -> pv to it.gif }
                    }
                }
            if (thumbs.isNotEmpty()) {
                ImageGrid(thumbs.indices.map { "$it" }, Seimei.MAX_IMAGES) { key ->
                    val (pv, isGif) = thumbs[key.toInt()]
                    val single = thumbs.size == 1
                    Box(
                        (if (single) Modifier.widthIn(max = 200.dp) else Modifier.fillMaxWidth())
                            .aspectRatio(1f)
                            .clip(RoundedCornerShape(12.dp))
                    ) {
                        Image(pv, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
                        if (isGif) GifBadge(Modifier.align(Alignment.BottomStart).padding(6.dp))
                    }
                }
                if (p.text.isNotEmpty()) Spacer(Modifier.size(8.dp))
            }
            for (d in p.sending.filterIsInstance<Attachment.Doc>().filter { it.preview == null }) {
                Text(
                    d.name,
                    style = MaterialTheme.typography.bodySmall,
                    color = cs.onPrimaryContainer,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Spacer(Modifier.size(6.dp))
            }
            if (p.text.isNotEmpty())
                Text(
                    p.text,
                    style = MaterialTheme.typography.bodyLarge,
                    color = cs.onPrimaryContainer,
                )
            if (p.failed) {
                Text(
                    "Failed to send.",
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium,
                    color = cs.error,
                    modifier = Modifier.padding(top = 6.dp),
                )
                PendingButtons(p, vm, retry = true)
            } else if (p.queued) {
                Text(
                    "Queued. Sends when online.",
                    style = MaterialTheme.typography.labelMedium,
                    color = cs.onPrimaryContainer.copy(alpha = .75f),
                    modifier = Modifier.padding(top = 6.dp),
                )
                PendingButtons(p, vm, retry = false)
            }
        }
    }
}

val KIND_LABEL =
    mapOf(
        "pdf" to "PDF",
        "archive" to "Zip",
        "audio" to "Audio",
        "video" to "Video",
        "image" to "Image",
        "code" to "Code",
        "text" to "Text",
    )

fun kindIcon(kind: String) =
    when (kind) {
        "archive" -> Icons.archive
        "audio" -> Icons.audio
        "video" -> Icons.video
        "image" -> Icons.photo
        "code" -> Icons.code
        else -> Icons.doc
    }

@Composable
fun FileChip(
    vm: Seimei,
    f: FileRef,
    modifier: Modifier = Modifier,
    onUser: Boolean = false,
    expired: Boolean = false,
) {
    val cs = MaterialTheme.colorScheme
    val fg = if (onUser) cs.onPrimaryContainer else cs.onSurface
    val sub = if (onUser) cs.onPrimaryContainer.copy(alpha = .75f) else LocalExtra.current.text3
    val saving = f.id in vm.saving
    val saved = f.id in vm.savedIds
    val gone = expired && !saved
    FileRow(
        kindIcon(f.kind),
        f.name,
        when {
            gone -> "Expired"
            saving -> "Saving to Downloads..."
            saved -> "In Downloads, tap to open"
            else -> "${sizeText(f.size)}, ${KIND_LABEL[f.kind] ?: "File"}"
        },
        modifier.alpha(if (gone) .6f else 1f),
        bg = if (onUser) cs.onPrimaryContainer.copy(alpha = .1f) else cs.surfaceContainerHigh,
        fg = fg,
        subColor = sub,
        onClick = if (gone) null else ({ vm.fileTap(f) }),
        trailing = {
            if (!gone) {
                if (saving) Loader(20.dp, contained = false, color = sub)
                else
                    Icon(
                        if (saved) Icons.open else Icons.download,
                        if (saved) "Open" else "Download",
                        Modifier.size(18.dp),
                        tint = sub,
                    )
            }
        },
    )
}

@Composable
fun ArtifactCard(a: ArtifactRef, modifier: Modifier = Modifier, onOpen: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val sub = LocalExtra.current.text3
    val badge = if (a.kind == "svg") "SVG" else "HTML"
    val sz = if (a.size < 1024) "${a.size} B" else sizeText(a.size)
    ListRow(
        RoundedCornerShape(16.dp),
        modifier,
        bg = cs.surfaceContainerHigh,
        onClick = onOpen,
        leading = { IconTile(Icons.code, cs.secondaryContainer, cs.onSecondaryContainer) },
        trailing = { Icon(Icons.open, "Open", Modifier.size(18.dp), tint = sub) },
    ) {
        Text(
            a.title.ifEmpty { "Artifact" },
            color = cs.onSurface,
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = FontWeight.Medium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                badge,
                color = cs.onSecondaryContainer,
                style = MaterialTheme.typography.labelSmall,
                fontWeight = FontWeight.SemiBold,
                modifier =
                    Modifier.clip(RoundedCornerShape(8.dp))
                        .background(cs.secondaryContainer)
                        .padding(horizontal = 6.dp, vertical = 1.dp),
            )
            Text(sz, color = sub, style = MaterialTheme.typography.labelMedium)
        }
    }
}

@Composable
fun LocalChip(vm: Seimei, f: LocalRef, modifier: Modifier = Modifier) {
    val cs = MaterialTheme.colorScheme
    val sub = cs.onPrimaryContainer.copy(alpha = .75f)
    val open = f.path.isNotEmpty()
    val label = KIND_LABEL[f.kind] ?: "File"
    FileRow(
        kindIcon(f.kind),
        f.name.ifEmpty { "file" },
        when {
            !open -> "Denied path"
            f.size < 0 -> "$label, Missing"
            else -> "${sizeText(f.size)}, $label"
        },
        modifier.alpha(if (open) 1f else .6f),
        bg = cs.onPrimaryContainer.copy(alpha = .1f),
        fg = cs.onPrimaryContainer,
        subColor = sub,
        onClick =
            if (open)
                ({
                    vm.openLocalFile(
                        "file://" + URLEncoder.encode(f.path, "UTF-8").replace("+", "%20")
                    )
                })
            else null,
    )
}

@Composable
fun AssistantMsg(m: Item.Msg, vm: Seimei, chat: Boolean = false) {
    var time by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    val id = m.key.removePrefix("e").toLongOrNull() ?: 0
    val haptic = LocalHapticFeedback.current
    val x = LocalExtra.current
    Column(
        Modifier.fillMaxWidth()
            .then(
                if (chat && id > 0)
                    Modifier.combinedClickable(
                        indication = null,
                        interactionSource = null,
                        onLongClickLabel = "Message options",
                        onLongClick = {
                            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                            menu = true
                        },
                    ) {
                        time = !time
                    }
                else
                    Modifier.clickable(indication = null, interactionSource = null) { time = !time }
            )
    ) {
        m.anchor?.let { AnchorChip(it, vm) }
        if (m.voiced)
            Icon(
                Icons.wave,
                "Spoken",
                Modifier.padding(bottom = 2.dp).size(14.dp).alpha(.5f),
                tint = x.text3,
            )
        Md(m.text, select = !chat)
        if (time)
            TimeRow(
                m.t,
                x.text3,
                Modifier.padding(top = 4.dp),
                copyText = if (!chat && m.text.isNotEmpty()) m.text else null,
            ) {
                vm.snack = "Copied"
            }
        if (m.reply > 0) TonalPill("Reply in chat") { vm.replyIn(ReplyTo(m.reply, m.text, "t")) }
        if (m.offer && chat) TonalPill("Ask on the side") { vm.openDraft(ReplyTo(id, m.text, "c")) }
    }
    if (menu) MsgMenu(vm, m, id) { menu = false }
}

private val WHITESPACE_RE = Regex("\\s+")
private val SENTENCE_SPLIT_RE = Regex("(?<=[.!?])\\s")
private val CMD_WORD_RE = Regex("[\\s'\"=]+")

@Composable
fun MsgMenu(vm: Seimei, m: Item.Msg, id: Long, done: () -> Unit) {
    val clip = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val flat = m.text.replace(WHITESPACE_RE, " ").trim()
    val preview = if (flat.length > 90) flat.take(90) + "..." else flat
    SheetScaffold(done, preview, titleAnnotated = mdInline(preview)) {
        @Composable
        fun Opt(icon: ImageVector, label: String, run: () -> Unit) =
            ListRow(
                RoundedCornerShape(16.dp),
                bg = Color.Transparent,
                minHeight = 56.dp,
                padding = PaddingValues(horizontal = 8.dp),
                onClick = {
                    done()
                    run()
                },
                leading = {
                    Icon(icon, null, Modifier.size(22.dp), tint = LocalExtra.current.text2)
                },
            ) {
                Text(label, fontSize = 16.sp)
            }
        Column {
            Opt(Icons.reply, "Reply") { vm.replyIn(ReplyTo(id, m.text, "c")) }
            Opt(Icons.thread, "Ask on the side") { vm.openDraft(ReplyTo(id, m.text, "c")) }
            Opt(Icons.copy, "Copy") {
                scope.launch {
                    clip.setClipEntry(ClipEntry(ClipData.newPlainText("message", m.text)))
                }
                vm.snack = "Copied"
            }
        }
    }
}

@Composable
fun Md(
    src: String,
    size: Int = 16,
    color: Color = MaterialTheme.colorScheme.onSurface,
    select: Boolean = true,
) {
    val vm = LocalSeimei.current
    val colors =
        MdColors(MaterialTheme.colorScheme.primary, MaterialTheme.colorScheme.surfaceContainerHigh)
    val stream = remember(colors) { MdStream(Markdown(colors)) }
    val blocks = remember(src, stream) { stream.parse(src) }
    MarkdownView(
        blocks,
        size,
        color,
        select,
        onCopy = { vm?.snack = it },
        onLocalImage = { path, alt -> LocalInlineImage(path, alt) },
    )
}

fun iconFor(name: String) = toolIcon(name)

@Composable
fun ActivityChip(a: Item.Activity, vm: Seimei, live: JSONObject? = null) {
    var open by rememberSaveable(a.key) { mutableStateOf(false) }
    val calls = a.calls
    val thoughtOnly =
        calls.isEmpty() &&
            a.steps.none { it is ActivityStep.WorkerNote || it is ActivityStep.HopNote }
    val running = calls.any { it.running }
    val id = live?.str("tool_id")
    if (id != null && calls.any { it.id == id && it.running })
        return LivePill(a, vm, live, open) { open = !open }
    val failed = calls.count { it.error }
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    val err = cs.error
    val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
    Column(
        Modifier.animateContentSize(sizeSpec),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            Modifier.heightIn(min = 48.dp)
                .clip(CircleShape)
                .background(
                    if (failed > 0) err.copy(alpha = .14f).compositeOver(cs.surfaceContainer)
                    else cs.surfaceContainer
                )
                .clickable { open = !open }
                .padding(start = if (running) 8.dp else 12.dp, end = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val leadIcon =
                when {
                    calls.isNotEmpty() -> iconFor(calls.first().name)
                    thoughtOnly -> Icons.think
                    else -> Icons.agents
                }
            if (running) Loader(32.dp, contained = false)
            else
                Icon(
                    leadIcon,
                    null,
                    Modifier.size(16.dp),
                    tint = if (failed > 0) err else x.text2,
                )
            Spacer(Modifier.width(8.dp))
            Text(
                activityStepsLabel(a.steps) + if (failed > 0) ", $failed failed" else "",
                fontSize = 14.sp,
                lineHeight = 20.sp,
                color = if (failed > 0) err else x.text2,
                modifier = Modifier.weight(1f, fill = false),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Spacer(Modifier.width(8.dp))
            Chevron(open, 20.dp, x.text3)
        }
        if (open)
            Column(
                Modifier.padding(start = 4.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                StepList(a.steps, vm, thoughtOnly)
            }
    }
}

@Composable
fun ThoughtRow(text: String, expandedByDefault: Boolean = false) {
    var open by remember { mutableStateOf(false) }
    val showFull = open || expandedByDefault
    val x = LocalExtra.current
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = if (expandedByDefault) 0.dp else 48.dp)
            .clip(RoundedCornerShape(8.dp))
            .clickable(enabled = !expandedByDefault) { open = !open }
            .padding(vertical = 8.dp, horizontal = 6.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Icon(
            Icons.think,
            null,
            Modifier.padding(top = 2.dp).size(15.dp),
            tint = x.text3,
        )
        Spacer(Modifier.width(8.dp))
        val body: @Composable () -> Unit = {
            Text(
                text,
                fontSize = 13.sp,
                lineHeight = 19.sp,
                color = if (showFull) x.text2 else x.text3,
                maxLines = if (showFull) Int.MAX_VALUE else 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (showFull) SelectionContainer { body() } else body()
    }
}

@Composable
private fun ElapsedText(since: Double) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val now by
        produceState(System.currentTimeMillis(), since, lifecycle) {
            lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
                while (true) {
                    val t = System.currentTimeMillis()
                    value = t
                    val s = maxOf(0L, (t / 1000.0 - since).toLong())
                    delay(
                        when {
                            s < 60L -> 1000L
                            s < 3600L -> 15_000L
                            else -> 60_000L
                        }
                    )
                }
            }
        }
    Text(elapsed(since, now), fontSize = 13.sp, color = LocalExtra.current.text2, style = TNUM)
}

@Composable
fun LivePill(a: Item.Activity, vm: Seimei, live: JSONObject, open: Boolean, toggle: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    val id = live.str("tool_id")
    val out = live.arr("output").let { o -> List(o.length()) { o.optString(it) } }
    val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
    Column(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .background(cs.surfaceContainer)
            .animateContentSize(sizeSpec)
    ) {
        ListRow(
            RoundedCornerShape(0.dp),
            bg = Color.Transparent,
            onClick = toggle,
            minHeight = 48.dp,
            padding = PaddingValues(start = 6.dp, end = 12.dp, top = 4.dp),
            leading = { Loader(32.dp, contained = false) },
            trailing = {
                val since = live.optDouble("since", 0.0)
                if (since > 0) ElapsedText(since)
                Spacer(Modifier.width(6.dp))
                Chevron(open, 14.dp, x.text3)
            },
        ) {
            Text(
                activityStepsLabel(a.steps, id),
                style = MaterialTheme.typography.bodyMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Text(
            live.str("what"),
            style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
            modifier = Modifier.padding(start = 14.dp, end = 14.dp, bottom = 8.dp),
        )
        if (out.isNotEmpty())
            Text(
                out.joinToString("\n"),
                fontFamily = FontFamily.Monospace,
                fontSize = 11.sp,
                lineHeight = 16.sp,
                color = x.text3,
                maxLines = 6,
                softWrap = false,
                modifier =
                    Modifier.fillMaxWidth()
                        .padding(start = 8.dp, end = 8.dp, bottom = 8.dp)
                        .clip(RoundedCornerShape(12.dp))
                        .background(cs.surface)
                        .sideScroll(rememberScrollState())
                        .padding(horizontal = 10.dp, vertical = 7.dp),
            )
        if (open)
            Column(
                Modifier.padding(start = 8.dp, end = 8.dp, bottom = 8.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                StepList(a.steps, vm)
            }
    }
}

@Composable
fun CallRow(c: Call) {
    var open by remember { mutableStateOf(false) }
    val expandable = c.command.isNotEmpty() || (!c.running && c.out.isNotEmpty())
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    Column {
        ListRow(
            RoundedCornerShape(8.dp),
            bg = Color.Transparent,
            onClick = if (expandable) ({ open = !open }) else null,
            minHeight = if (expandable) 48.dp else 0.dp,
            padding = PaddingValues(horizontal = 6.dp, vertical = 8.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    if (c.name.startsWith("mcp__")) c.name.split("__").last() else c.name,
                    fontWeight = FontWeight.SemiBold,
                    fontSize = 13.sp,
                    color = if (c.error) cs.error else cs.onSurface,
                )
                Spacer(Modifier.width(8.dp))
                Text(
                    c.summary,
                    fontFamily = FontFamily.Monospace,
                    fontSize = 12.sp,
                    color = x.text3,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (open && (c.command.isNotEmpty() || c.out.isNotEmpty()))
            Column(
                Modifier.fillMaxWidth().padding(bottom = 4.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (c.command.isNotEmpty())
                    SelectionContainer {
                        Text(
                            "$ ${c.command}",
                            fontFamily = FontFamily.Monospace,
                            fontSize = 12.sp,
                            color = cs.onSurface,
                            modifier =
                                Modifier.fillMaxWidth()
                                    .heightIn(max = 280.dp)
                                    .clip(RoundedCornerShape(10.dp))
                                    .background(cs.surfaceContainer)
                                    .verticalScroll(rememberScrollState())
                                    .padding(10.dp),
                        )
                    }
                if (c.out.isNotEmpty())
                    SelectionContainer {
                        Text(
                            c.out.take(4000),
                            fontFamily = FontFamily.Monospace,
                            fontSize = 12.sp,
                            color = x.text2,
                            modifier =
                                Modifier.fillMaxWidth()
                                    .heightIn(max = 280.dp)
                                    .clip(RoundedCornerShape(10.dp))
                                    .background(cs.surfaceContainerLowest)
                                    .verticalScroll(rememberScrollState())
                                    .padding(10.dp),
                        )
                    }
            }
    }
}

@Composable
fun Card(
    highlight: Boolean = false,
    corner: Dp = 16.dp,
    pad: Dp = 16.dp,
    bg: Color? = null,
    onClick: (() -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    val cs = MaterialTheme.colorScheme
    Column(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(corner))
            .background(bg ?: if (highlight) cs.surfaceContainerHigh else cs.surfaceContainer)
            .let { if (onClick != null) it.clickable(onClick = onClick) else it }
            .padding(pad),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        content()
    }
}

@Composable
fun CardHead(
    icon: ImageVector,
    bg: Color,
    fg: Color,
    title: String,
    sub: String?,
    mono: Boolean = false,
    big: Boolean = false,
) {
    ListRow(
        RoundedCornerShape(0.dp),
        bg = Color.Transparent,
        minHeight = 0.dp,
        padding = PaddingValues(0.dp),
        leading = {
            IconTile(
                icon,
                bg,
                fg,
                size = if (big) 40.dp else 30.dp,
                corner = if (big) 12.dp else 10.dp,
                iconSize = if (big) 20.dp else 18.dp,
            )
        },
    ) {
        Text(
            title,
            Modifier.semantics { heading() },
            fontWeight = FontWeight.SemiBold,
            fontSize = if (big) 16.sp else 14.sp,
            lineHeight = if (big) 21.sp else 18.sp,
        )
        if (!sub.isNullOrEmpty())
            Text(
                sub,
                fontSize = 12.sp,
                color = LocalExtra.current.text3,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                fontFamily = if (mono) FontFamily.Monospace else null,
            )
    }
}

val BAD_BG: Color
    @Composable get() = LocalTokens.current.errorContainer
val OK_BG: Color
    @Composable get() = LocalTokens.current.okContainer

@Composable
fun Sharer(from: String, worker: String, what: String, vm: Seimei) {
    if (from.isEmpty()) return
    if (worker.isNotEmpty())
        EvLine(from, " $what", "", modifier = Modifier.padding(bottom = 6.dp)) {
            vm.openWorker(worker)
        }
    else
        Text(
            "$from $what",
            fontSize = 13.sp,
            color = LocalExtra.current.text3,
            modifier = Modifier.padding(bottom = 6.dp),
        )
}

@Composable
fun EvLine(
    name: String,
    rest: String,
    small: String,
    failed: Boolean = false,
    shape: Shape = RoundedCornerShape(12.dp),
    modifier: Modifier = Modifier,
    fill: Boolean = failed,
    open: () -> Unit,
) {
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    val fg = if (failed) cs.onErrorContainer else x.text2
    Row(
        modifier
            .heightIn(min = 48.dp)
            .clip(shape)
            .background(if (failed) cs.errorContainer else cs.surfaceContainer)
            .clickable(onClick = open)
            .padding(start = if (failed) 20.dp else 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val line = buildAnnotatedString {
            withStyle(
                SpanStyle(
                    color = if (failed) cs.onErrorContainer else cs.onSurface,
                    fontWeight = FontWeight.Medium,
                )
            ) {
                append(name)
            }
            append(rest)
            if (small.isNotEmpty() && !failed)
                withStyle(SpanStyle(fontSize = 12.sp, color = x.text3)) {
                    append("  $small")
                }
        }
        Column(Modifier.weight(1f, fill = fill)) {
            Text(line, fontSize = 14.sp, lineHeight = 20.sp, color = fg)
            if (failed && small.isNotEmpty())
                Text(
                    small,
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    color = fg.copy(alpha = .85f),
                    modifier = Modifier.padding(top = 2.dp),
                )
        }
        Spacer(Modifier.width(8.dp))
        Chevron(false, 20.dp, if (failed) cs.onErrorContainer else x.text3)
    }
}

fun modelLine(w: Item.Worker) =
    listOf(w.model.replaceFirstChar { it.uppercase() }, w.effort)
        .filter { it.isNotEmpty() }
        .joinToString(" ")

fun firstSentence(t: String) =
    t.lineSequence()
        .firstOrNull { it.isNotBlank() }
        .orEmpty()
        .trim()
        .split(SENTENCE_SPLIT_RE)
        .first()
        .removeSuffix(".")

@Composable
fun HopCard(h: Item.Hop) {
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    var open by rememberSaveable(h.key) { mutableStateOf(false) }
    val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
    val preview =
        remember(h.text) { h.text.lineSequence().firstOrNull { it.isNotBlank() }.orEmpty().trim() }
    Column(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .background(cs.surfaceContainer)
            .animateContentSize(sizeSpec)
    ) {
        ListRow(
            RoundedCornerShape(0.dp),
            bg = Color.Transparent,
            onClick = { open = !open },
            minHeight = 48.dp,
            padding = PaddingValues(horizontal = 14.dp, vertical = 10.dp),
            leading = {
                Box(
                    Modifier.size(28.dp)
                        .clip(CircleShape)
                        .background(
                            if (h.isChannel) cs.primaryContainer else cs.surfaceContainerHigh
                        ),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        if (h.isChannel) Icons.channel else Icons.peer,
                        null,
                        Modifier.size(16.dp),
                        tint = if (h.isChannel) cs.onPrimaryContainer else cs.primary,
                    )
                }
            },
            trailing = {
                if (h.rotated) {
                    Spacer(Modifier.width(6.dp))
                    Text(
                        "rotated",
                        Modifier.clip(CircleShape)
                            .background(cs.surfaceContainerHigh)
                            .padding(horizontal = 8.dp, vertical = 2.dp),
                        fontSize = 11.sp,
                        fontFamily = FontFamily.Monospace,
                        color = x.text2,
                    )
                }
                if (h.hop > 0 && h.cap > 0) {
                    Spacer(Modifier.width(8.dp))
                    Text(
                        "${h.hop}/${h.cap}",
                        fontSize = 12.sp,
                        color = x.text3,
                        style =
                            MaterialTheme.typography.labelSmall.copy(
                                fontFamily = FontFamily.Monospace,
                                fontFeatureSettings = "tnum",
                            ),
                    )
                }
                Spacer(Modifier.width(6.dp))
                Icon(
                    Icons.expand,
                    null,
                    Modifier.size(18.dp).rotate(if (open) 180f else 0f),
                    tint = x.text3,
                )
            },
        ) {
            Text(
                buildAnnotatedString {
                    withStyle(SpanStyle(fontWeight = FontWeight.SemiBold, color = cs.onSurface)) {
                        append(h.from)
                    }
                    withStyle(SpanStyle(color = x.text3)) { append(" -> ") }
                    withStyle(
                        SpanStyle(
                            fontWeight = FontWeight.SemiBold,
                            color = if (h.isChannel) cs.primary else cs.onSurface,
                        )
                    ) {
                        append(h.to)
                    }
                },
                fontSize = 13.sp,
                lineHeight = 18.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (!open && preview.isNotEmpty())
            Text(
                preview,
                Modifier.padding(start = 52.dp, end = 14.dp, bottom = 10.dp),
                fontSize = 13.sp,
                lineHeight = 18.sp,
                color = x.text3,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        if (open)
            Column(
                Modifier.padding(start = 52.dp, end = 14.dp, bottom = 12.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (h.isChannel && h.recipients.isNotEmpty())
                    Text(
                        "To: ${h.recipients.joinToString(", ")}",
                        fontSize = 12.sp,
                        fontFamily = FontFamily.Monospace,
                        color = x.text3,
                    )
                else if (!h.isChannel && h.channel.isNotEmpty())
                    Text(
                        "via #${h.channel}",
                        fontSize = 12.sp,
                        fontFamily = FontFamily.Monospace,
                        color = x.text3,
                    )
                if (h.text.isNotEmpty()) Md(h.text, 14, x.text2)
            }
    }
}

@Composable
fun WorkerCard(w: Item.Worker, vm: Seimei) {
    val open = { vm.openWorker(w.worker) }
    val cs = MaterialTheme.colorScheme
    when (w.event) {
        "summoned" -> EvLine(w.name, "", modelLine(w), open = open)
        "failed" ->
            EvLine(
                w.name,
                " failed",
                firstSentence(w.text),
                failed = true,
                shape = RoundedCornerShape(16.dp),
                modifier = Modifier.fillMaxWidth(),
                open = open,
            )
        "done" ->
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                EvLine(
                    w.name,
                    " finished",
                    "",
                    shape = RoundedCornerShape(16.dp),
                    modifier = Modifier.fillMaxWidth(),
                    fill = true,
                    open = open,
                )
                if (w.text.isNotEmpty())
                    Clipped(w.key, RoundedCornerShape(16.dp), cs.surfaceContainer) {
                        Md(w.text, 14, cs.onSurface)
                    }
            }
        else -> QuestionCard(w, open) { vm.workerSettle(w.worker) }
    }
}

@Composable
fun Clipped(key: String, shape: Shape, bg: Color, content: @Composable () -> Unit) {
    val cs = MaterialTheme.colorScheme
    var open by rememberSaveable(key) { mutableStateOf(false) }
    var full by remember { mutableIntStateOf(0) }
    var shown by remember { mutableIntStateOf(0) }
    val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
    Column(
        Modifier.fillMaxWidth()
            .clip(shape)
            .background(bg)
            .padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 14.dp)
    ) {
        Box(
            Modifier.animateContentSize(sizeSpec)
                .heightIn(max = if (open) 10_000.dp else 200.dp)
                .clipToBounds()
                .onSizeChanged { shown = it.height }
        ) {
            Box(
                Modifier.wrapContentHeight(Alignment.Top, unbounded = true).onSizeChanged {
                    full = it.height
                }
            ) {
                content()
            }
            if (!open && full > shown) {
                val fade = remember(bg) { Brush.verticalGradient(listOf(Color.Transparent, bg)) }
                Box(
                    Modifier.align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .height(28.dp)
                        .background(fade)
                )
            }
        }
        if (open || full > shown)
            Text(
                if (open) "Show less" else "Show more",
                color = cs.primary,
                fontSize = 14.sp,
                fontWeight = FontWeight.Medium,
                modifier =
                    Modifier.heightIn(min = 48.dp)
                        .clip(RoundedCornerShape(8.dp))
                        .clickable { open = !open }
                        .padding(vertical = 14.dp, horizontal = 4.dp),
            )
    }
}

@Composable
fun QuestionCard(w: Item.Worker, open: () -> Unit, settle: () -> Unit) {
    val t = LocalTokens.current
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    val asked = w.settled != null
    Card(bg = if (asked) cs.surfaceContainer else t.warnContainer, onClick = open) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            ShapeTile(w.name, 40.dp, if (asked) cs.surfaceContainerHighest else t.warn) {
                Icon(
                    Icons.question,
                    null,
                    Modifier.size(22.dp),
                    tint = if (asked) x.text3 else t.onWarn,
                )
            }
            Spacer(Modifier.width(12.dp))
            Text(
                w.name,
                fontSize = 16.sp,
                lineHeight = 24.sp,
                fontWeight = FontWeight.SemiBold,
                color = if (asked) cs.onSurface else t.onWarnContainer,
                modifier = Modifier.weight(1f),
            )
            val settled = w.settled
            if (settled != null)
                Text(settled, style = MaterialTheme.typography.labelMedium, color = x.text3)
            else
                IconButton(settle, Modifier.size(48.dp).offset(x = 8.dp)) {
                    Icon(
                        Icons.check,
                        "Mark done",
                        Modifier.size(20.dp),
                        tint = t.onWarnContainer.copy(alpha = .7f),
                    )
                }
        }
        if (w.text.isNotEmpty()) {
            if (asked)
                Box(Modifier.heightIn(max = 60.dp).clipToBounds()) { Md(w.text, 14, x.text3) }
            else Md(w.text, 14, t.onWarnContainer)
        }
        if (w.settled == null)
            Button(
                open,
                Modifier.fillMaxWidth().heightIn(min = 48.dp),
                colors =
                    ButtonDefaults.buttonColors(containerColor = t.warn, contentColor = t.onWarn),
            ) {
                Text(
                    "Answer",
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                )
            }
    }
}

val OUTCOME =
    mapOf(
        "approved" to "Allowed",
        "denied" to "Denied",
        "expired" to "Timed out (denied)",
        "restart" to "Canceled (server restarted)",
        "cancelled" to "Canceled",
    )

fun settledText(a: Item.Approval): String {
    val d = a.done
    val o = a.outcome ?: return ""
    val secret = a.secret
    if (secret != null)
        return when (o) {
            "approved" -> "Saved as ${secret.name}"
            "denied" -> "Refused"
            "expired" -> "Timed out"
            else -> OUTCOME[o] ?: o
        }
    if (a.action == "question")
        return when (o) {
            "approved" -> "Answered: " + (d?.chosen?.ifEmpty { null } ?: "\"${d?.note.orEmpty()}\"")
            "expired" -> "Timed out"
            "denied" -> if (d?.by == "chat") "Answered in chat" else "Skipped"
            else -> OUTCOME[o] ?: o
        }
    return when {
        o == "expired" && a.expires == 0.0 -> "Timed out (denied)"
        o == "approved" && d?.chosen == "Allow" -> "Allowed once"
        o == "approved" && d != null && d.chosen.isNotEmpty() ->
            when {
                d.chosen.startsWith("Always allow") ->
                    "Always allowed" + d.chosen.removePrefix("Always allow")
                d.chosen.startsWith("Allow ") -> "Allowed " + d.chosen.removePrefix("Allow ")
                else -> d.chosen
            }
        o == "approved" && a.action == "plan" -> "Approved"
        o == "denied" && d?.by == "chat" -> "Denied (replied in chat)"
        o == "denied" && !d?.note.isNullOrEmpty() -> "Denied: \"${d.note}\""
        else -> OUTCOME[o] ?: o
    }
}

@Composable
fun optionText(o: Opt): AnnotatedString {
    val ex = LocalExtra.current
    val tk = LocalTokens.current
    val code =
        SpanStyle(
            fontFamily = FontFamily.Monospace,
            background =
                if (o.broad) tk.warn.copy(alpha = .2f).compositeOver(tk.warnContainer)
                else MaterialTheme.colorScheme.surfaceContainerHighest,
        )
    val small =
        SpanStyle(
            color = if (o.broad) tk.onWarnContainer.copy(alpha = .85f) else ex.text3,
            fontSize = 12.sp,
        )
    return buildAnnotatedString {
        if (o.kind == "rule" && o.rule.isNotEmpty()) {
            append(if (o.label.startsWith("Always")) "Always allow " else "Allow ")
            withStyle(code) { append(o.rule) }
            if (o.where.isNotEmpty()) {
                append(" ")
                withStyle(small) { append(o.where) }
            }
            if (o.broad) {
                append("  ")
                withStyle(
                    small.copy(color = tk.onWarnContainer, fontWeight = FontWeight.SemiBold)
                ) {
                    append("Allows arbitrary commands")
                }
            }
        } else if (o.where.isNotEmpty() && o.label.endsWith(o.where)) {
            append(o.label.dropLast(o.where.length).trim())
            append(" ")
            withStyle(small) { append(o.where) }
        } else {
            append(o.label)
            if (o.kind == "choice" && o.where.isNotEmpty()) {
                append(" ")
                withStyle(small) { append(o.where) }
            }
        }
    }
}

@Composable
fun diffText(detail: String): AnnotatedString {
    val ex = LocalExtra.current
    val err = MaterialTheme.colorScheme.error
    val lines = detail.split('\n')
    val rest = lines.drop(1).let { if (it.firstOrNull() == "") it.drop(1) else it }
    return buildAnnotatedString {
        withStyle(SpanStyle(color = ex.text3)) { append(home(lines[0])) }
        for (l in rest) {
            append("\n")
            when {
                l.startsWith("-") ->
                    withStyle(SpanStyle(color = err, background = BAD_BG)) { append(l) }
                l.startsWith("+") ->
                    withStyle(SpanStyle(color = ex.ok, background = OK_BG)) { append(l) }
                else -> append(l)
            }
        }
    }
}

val PEN = icon("M4 20h4L19 9l-4-4L4 16zM13.5 6.5l4 4")
val PLAN = icon("M8 6h12M8 12h12M8 18h12M4 6h.01M4 12h.01M4 18h.01")

@Composable
fun ApprovalCard(a: Item.Approval, vm: Seimei) {
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    var sent by remember(a.aid) { mutableStateOf(false) }
    var noting by remember(a.aid) { mutableStateOf(false) }
    var note by remember(a.aid) { mutableStateOf("") }
    val question = a.action == "question"
    val perm = a.options.isNotEmpty()
    val sub =
        when {
            perm ->
                a.sub.ifEmpty {
                    if (a.action == "edit")
                        home(a.detail.substringBefore('\n')).substringAfterLast('/')
                    else ""
                }
            a.action == "edit" -> home(a.detail.substringBefore('\n'))
            a.action == "command" ->
                a.detail.split(CMD_WORD_RE).toSet().let { words ->
                    vm.sessions
                        .firstOrNull { it.str("name").isNotEmpty() && it.str("name") in words }
                        ?.let { s ->
                            "session ${s.str("name")}" +
                                s.str("project").let { if (it.isEmpty()) "" else ", $it" }
                        }
                }
            a.action == "browser" -> "Browser action"
            a.action == "desktop" -> "Desktop action"
            else -> null
        }
    val (bg, fg) =
        when (a.outcome) {
            null -> cs.primaryContainer to cs.onPrimaryContainer
            "approved" -> OK_BG to x.ok
            "denied",
            "expired" -> BAD_BG to cs.error
            else -> cs.surfaceContainerHigh to x.text3
        }
    var tapped by remember(a.aid) { mutableStateOf("") }
    val slow by
        produceState(false, sent) {
            value = false
            if (sent) {
                delay(200)
                value = true
            }
        }
    val haptic = LocalHapticFeedback.current
    fun answer(
        approve: Boolean,
        option: String?,
        note: String? = null,
        key: String = option ?: "",
    ) {
        if (sent) return
        sent = true
        tapped = key
        vm.decide(
            a.aid,
            approve,
            option,
            note,
            landed = { ok ->
                haptic.performHapticFeedback(
                    if (ok) HapticFeedbackType.Confirm else HapticFeedbackType.Reject
                )
            },
        ) {
            sent = false
        }
    }
    fun held(key: String) = Modifier.alpha(if (sent && tapped != key) .38f else 1f)
    val actor = a.who.let { if (it.isEmpty() || it == "seimei") vm.brand else it }
    val who = if (a.subagent) "$actor's subagent" else actor
    val brief = question && a.outcome != null
    Card(highlight = a.outcome == null) {
        if (!brief)
            CardHead(
                if (a.action == "plan") PLAN else if (question) Icons.question else Icons.lock,
                bg,
                fg,
                if (question) "$who asked a question" else "$who wants to ${a.target}",
                sub,
                big = true,
            )
        val box = Modifier.fillMaxWidth().heightIn(max = if (a.outcome == null) 220.dp else 80.dp)
        if (perm && a.action == "plan")
            Box(box.verticalScroll(rememberScrollState())) {
                Md(a.detail, 14, if (a.outcome == null) cs.onSurface else x.text2)
            }
        else if (brief)
            Text(
                mdInline(a.detail),
                style = MaterialTheme.typography.bodyMedium,
                color = x.text2,
            )
        else {
            val mono = !question
            val isDiff = perm && a.action == "edit"
            val text =
                when {
                    isDiff -> diffText(a.detail)
                    question -> mdInline(a.detail)
                    else -> AnnotatedString(a.detail)
                }
            Text(
                text,
                style =
                    MaterialTheme.typography.bodySmall.copy(
                        fontFamily = if (mono) FontFamily.Monospace else null
                    ),
                color = if (a.outcome == null) cs.onSurface else x.text2,
                softWrap = !isDiff,
                maxLines = if (a.outcome == null) Int.MAX_VALUE else 3,
                overflow = TextOverflow.Ellipsis,
                modifier =
                    box.clip(RoundedCornerShape(12.dp))
                        .background(cs.surface)
                        .padding(horizontal = 10.dp, vertical = 8.dp)
                        .verticalScroll(rememberScrollState())
                        .then(if (isDiff) Modifier.sideScroll(rememberScrollState()) else Modifier),
            )
        }
        val once = a.options.firstOrNull { it.id == "once" }
        val deny = a.options.firstOrNull { it.id == "deny" }
        val extra = a.options.filter { it.id != "once" && it.id != "deny" }
        if (a.outcome == null && extra.isNotEmpty() && !noting) {
            val t = LocalTokens.current
            GroupedColumn(
                extra.map { o ->
                    GroupRow(o.id) { shape ->
                        ListRow(
                            shape,
                            held(o.id),
                            bg = if (o.broad) t.warnContainer else cs.surfaceContainerHigh,
                            onClick = { answer(true, o.id) },
                            minHeight = 48.dp,
                            padding = PaddingValues(horizontal = 16.dp, vertical = 13.dp),
                            leading =
                                if (o.broad) {
                                    {
                                        Icon(
                                            Icons.fail,
                                            "Warning",
                                            Modifier.size(18.dp),
                                            tint = t.onWarnContainer,
                                        )
                                    }
                                } else null,
                        ) {
                            Text(
                                optionText(o),
                                style = MaterialTheme.typography.bodyMedium,
                                color = if (o.broad) t.onWarnContainer else cs.onSurface,
                            )
                        }
                    }
                },
                outer = 12.dp,
            )
        }
        if (a.outcome == null && noting) {
            val focus = remember { FocusRequester() }
            LaunchedEffect(Unit) { focus.requestFocus() }
            TextField(
                note,
                { note = it },
                Modifier.fillMaxWidth().focusRequester(focus),
                placeholder = { Text(if (question) "Answer ${a.who}" else "Note for ${a.who}") },
                minLines = 2,
                maxLines = 5,
                shape = RoundedCornerShape(12.dp),
                colors = fieldColors(),
            )
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (a.outcome != null) {
                val outcomeColor =
                    when (a.outcome) {
                        "approved" -> x.ok
                        "denied",
                        "expired" -> cs.error
                        else -> x.text3
                    }
                Text(
                    settledText(a),
                    style =
                        if (brief) MaterialTheme.typography.bodyMedium
                        else MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium,
                    color = outcomeColor,
                    modifier = Modifier.weight(1f).padding(vertical = if (brief) 0.dp else 10.dp),
                )
            } else if (noting) {
                Spacer(Modifier.weight(1f))
                TextButton({ noting = false }, enabled = !sent) { Text("Cancel") }
                Spacer(Modifier.width(4.dp))
                Button(
                    {
                        if (question) answer(true, "other", note.trim(), "note")
                        else answer(false, "deny", note.trim(), "note")
                    },
                    enabled = !sent,
                ) {
                    BusyLabel(
                        if (question) "Answer"
                        else if (a.action == "plan") "Keep planning" else "Deny with note",
                        slow && tapped == "note",
                    )
                }
            } else {
                if (perm)
                    FilledTonalIconButton(
                        { if (!sent) noting = true },
                        Modifier.size(52.dp).then(held("pen")),
                    ) {
                        Icon(
                            PEN,
                            if (question) "Write an answer" else "Add a note",
                            Modifier.size(20.dp),
                        )
                    }
                if (perm) Spacer(Modifier.width(8.dp))
                val specs =
                    listOfNotNull(
                        PressSpec(
                            deny?.label ?: "Deny",
                            { answer(false, if (perm) "deny" else null, key = "deny") },
                            weight = 1f,
                            pressedWeight = 1.3f,
                            otherPressedWeight = .8f,
                            busy = slow && tapped == "deny",
                            alpha = if (sent && tapped != "deny") .38f else 1f,
                        ),
                        if (question) null
                        else
                            PressSpec(
                                once?.label ?: "Allow",
                                { answer(true, if (perm) "once" else null, key = "once") },
                                icon = Icons.check,
                                weight = 1.4f,
                                pressedWeight = 1.9f,
                                otherPressedWeight = 1.1f,
                                tonal = false,
                                busy = slow && tapped == "once",
                                alpha = if (sent && tapped != "once") .38f else 1f,
                            ),
                    )
                PressButtonGroup(specs, Modifier.fillMaxWidth())
            }
        }
    }
}

private val secureCards = WeakHashMap<Window, Int>()

@Composable
fun SecureWhile(on: Boolean) {
    val ctx = LocalContext.current
    DisposableEffect(on, ctx) {
        val window = if (on) ctx.activity()?.window else null
        if (window != null) {
            val prev = secureCards[window] ?: 0
            secureCards[window] = prev + 1
            if (prev == 0) window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        }
        onDispose {
            if (window != null) {
                val next = (secureCards[window] ?: 1) - 1
                if (next <= 0) {
                    secureCards.remove(window)
                    window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
                } else secureCards[window] = next
            }
        }
    }
}

private tailrec fun Context.activity(): Activity? =
    when (this) {
        is Activity -> this
        is ContextWrapper -> baseContext.activity()
        else -> null
    }

@Composable
fun SecretCard(a: Item.Approval, s: Secret, vm: Seimei) {
    val cs = MaterialTheme.colorScheme
    val ex = LocalExtra.current
    val tk = LocalTokens.current
    var value by remember(a.aid) { mutableStateOf("") }
    var sent by remember(a.aid) { mutableStateOf("") }
    var error by remember(a.aid) { mutableStateOf("") }
    val haptic = LocalHapticFeedback.current
    LaunchedEffect(a.outcome) { if (a.outcome != null) value = "" }
    SecureWhile(a.outcome == null)
    val (bg, fg) =
        when (a.outcome) {
            null -> cs.primaryContainer to cs.onPrimaryContainer
            "approved" -> OK_BG to ex.ok
            else -> BAD_BG to cs.error
        }
    fun landed(err: String?) {
        sent = ""
        if (err == null) value = "" else error = err
        haptic.performHapticFeedback(
            if (err == null) HapticFeedbackType.Confirm else HapticFeedbackType.Reject
        )
    }
    fun give() {
        if (sent.isNotEmpty() || value.isBlank()) return
        sent = "give"
        error = ""
        vm.giveSecret(a.aid, value, ::landed)
    }
    fun refuse() {
        if (sent.isNotEmpty()) return
        sent = "refuse"
        vm.decide(
            a.aid,
            false,
            landed = { ok ->
                haptic.performHapticFeedback(
                    if (ok) HapticFeedbackType.Confirm else HapticFeedbackType.Reject
                )
            },
        ) {
            sent = ""
        }
    }
    val actor = a.who.let { if (it.isEmpty() || it == "seimei") vm.brand else it }
    Card(highlight = a.outcome == null) {
        CardHead(Icons.key, bg, fg, "$actor requested a secret", "saved as ${s.name}", big = true)
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(
                mdInline(s.label),
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.Medium,
                color = if (a.outcome == null) cs.onSurface else ex.text2,
            )
            if (a.outcome == null) {
                Text(
                    mdInline(s.reason),
                    style = MaterialTheme.typography.bodySmall,
                    color = ex.text2,
                )
                if (s.replaces)
                    Text(
                        "Replaces the existing secret saved as ${s.name}.",
                        style = MaterialTheme.typography.labelMedium,
                        color = tk.onWarnContainer,
                        modifier =
                            Modifier.fillMaxWidth()
                                .clip(RoundedCornerShape(12.dp))
                                .background(tk.warnContainer)
                                .padding(horizontal = 12.dp, vertical = 8.dp),
                    )
            }
        }
        if (a.outcome == null) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                TextField(
                    value,
                    {
                        value = it
                        error = ""
                    },
                    Modifier.fillMaxWidth(),
                    placeholder = {
                        Text(if (s.multiline) "Paste secret" else "Enter or paste secret")
                    },
                    singleLine = !s.multiline,
                    minLines = if (s.multiline) 3 else 1,
                    maxLines = if (s.multiline) 6 else 1,
                    textStyle =
                        MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    visualTransformation =
                        if (s.multiline) VisualTransformation.None
                        else PasswordVisualTransformation(),
                    keyboardOptions =
                        KeyboardOptions(
                            keyboardType = KeyboardType.Password,
                            autoCorrectEnabled = false,
                            imeAction = if (s.multiline) ImeAction.Default else ImeAction.Done,
                        ),
                    keyboardActions = KeyboardActions(onDone = { give() }),
                    shape = RoundedCornerShape(12.dp),
                    colors = fieldColors(),
                )
                Text(
                    error.ifEmpty {
                        "Stored in a private file on the server and never posted to chat."
                    },
                    style = MaterialTheme.typography.labelMedium,
                    color = if (error.isEmpty()) ex.text3 else cs.error,
                    modifier = Modifier.padding(horizontal = 4.dp),
                )
            }
            PressButtonGroup(
                listOf(
                    PressSpec(
                        "Refuse",
                        ::refuse,
                        weight = 1f,
                        pressedWeight = 1.3f,
                        otherPressedWeight = .8f,
                        busy = sent == "refuse",
                        alpha = if (sent == "give") .38f else 1f,
                    ),
                    PressSpec(
                        "Save",
                        ::give,
                        icon = Icons.check,
                        weight = 1.4f,
                        pressedWeight = 1.9f,
                        otherPressedWeight = 1.1f,
                        tonal = false,
                        enabled = value.isNotBlank() || sent == "give",
                        busy = sent == "give",
                        alpha = if (sent == "refuse") .38f else 1f,
                    ),
                ),
                Modifier.fillMaxWidth(),
            )
        } else
            Text(
                settledText(a),
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.Medium,
                color = if (a.outcome == "approved") ex.ok else cs.error,
                modifier = Modifier.padding(vertical = 10.dp),
            )
    }
}

@Composable
fun GifBadge(modifier: Modifier = Modifier) {
    Text(
        "GIF",
        color = Color.White,
        fontSize = 10.sp,
        fontWeight = FontWeight.SemiBold,
        modifier =
            modifier
                .clip(RoundedCornerShape(6.dp))
                .background(Color.Black.copy(alpha = .65f))
                .padding(horizontal = 5.dp, vertical = 1.dp),
    )
}

@Composable
fun Picture(
    vm: Seimei,
    name: String,
    modifier: Modifier,
    crop: Boolean = false,
    ratio: Float? = null,
) {
    val bmp by produceState<ImageBitmap?>(null, name) { value = vm.image(name) }
    val b = bmp
    val gif = name.endsWith(".gif", ignoreCase = true)
    val r = if (b != null && b.height > 0) b.width.toFloat() / b.height else (ratio ?: (4f / 3f))
    val fitRatio =
        if (crop) Modifier else Modifier.aspectRatio(r, matchHeightConstraintsFirst = r < 1f)
    if (b == null)
        Box(modifier.then(fitRatio).background(MaterialTheme.colorScheme.surfaceContainerHigh))
    else
        Box(modifier.then(fitRatio)) {
            Image(
                b,
                "Image, tap to open",
                Modifier.fillMaxSize(),
                contentScale = if (crop) ContentScale.Crop else ContentScale.Fit,
            )
            if (gif) GifBadge(Modifier.align(Alignment.BottomStart).padding(6.dp))
        }
}

@Composable
fun Zoom(vm: Seimei, name: String, close: () -> Unit) {
    val thumb by produceState<ImageBitmap?>(null, name) { value = vm.image(name) }
    val full by produceState<ImageBitmap?>(null, name) { value = vm.image(name, full = true) }
    Lightbox(
        full ?: thumb,
        close,
        onSave = { vm.savePicture(name) },
        saved = name in vm.picturesSaved,
        saving = name in vm.picturesSaving,
    )
}

@Composable
fun ComposerBar(
    vm: Seimei,
    draft: String,
    onDraft: (String) -> Unit,
    hint: String,
    target: String,
    asrChat: String,
    attachments: List<Attachment>,
    onDetach: (Attachment) -> Unit,
    onPickPhotos: () -> Unit,
    onPickFiles: () -> Unit,
    onReceiveContent: (List<Uri>, String?, Any?) -> Unit,
    onSend: () -> Unit,
    running: Boolean,
    stopping: Boolean,
    onStop: () -> Unit,
    enabled: Boolean = true,
    maxLines: Int = 7,
    focus: FocusRequester? = null,
    modifier: Modifier = Modifier,
    topSlot: (@Composable () -> Unit)? = null,
) {
    var menu by remember { mutableStateOf(false) }
    val cs = MaterialTheme.colorScheme
    val x = LocalTokens.current
    val d = vm.dictation
    val typing = draft.isNotBlank() || attachments.isNotEmpty()
    Column(modifier.fillMaxWidth()) {
        topSlot?.invoke()
        if (attachments.isNotEmpty())
            Row(
                Modifier.padding(bottom = 8.dp).sideScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                for (a in attachments) Box(Modifier.clip(RoundedCornerShape(12.dp))) {
                    val doc = a as? Attachment.Doc
                    val preview = doc?.preview ?: (a as? Attachment.Photo)?.preview
                    val gif = doc?.gif ?: (a as? Attachment.Photo)?.gif ?: false
                    if (preview != null) {
                        Box(Modifier.size(64.dp), contentAlignment = Alignment.Center) {
                            Image(
                                preview,
                                doc?.name,
                                Modifier.fillMaxSize()
                                    .alpha(if (doc?.uploading == true) .55f else 1f),
                                contentScale = ContentScale.Crop,
                            )
                            if (doc?.uploading == true) Loader(20.dp, contained = false)
                            if (gif) GifBadge(Modifier.align(Alignment.BottomStart).padding(4.dp))
                        }
                    } else if (doc != null) {
                        Row(
                            Modifier.height(64.dp)
                                .widthIn(max = 200.dp)
                                .background(cs.surfaceContainerHigh)
                                .padding(start = 12.dp, end = 30.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            if (doc.uploading) Loader(20.dp, contained = false)
                            else
                                Icon(
                                    Icons.doc,
                                    null,
                                    Modifier.size(20.dp),
                                    tint = LocalExtra.current.text2,
                                )
                            Spacer(Modifier.width(8.dp))
                            Text(
                                doc.name,
                                style = MaterialTheme.typography.bodySmall,
                                color = LocalExtra.current.text2,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    Box(
                        Modifier.align(Alignment.TopEnd)
                            .size(48.dp)
                            .clip(RoundedCornerShape(topEnd = 12.dp, bottomStart = 12.dp))
                            .clickable { onDetach(a) },
                        contentAlignment = Alignment.TopEnd,
                    ) {
                        Box(
                            Modifier.padding(2.dp)
                                .size(22.dp)
                                .clip(CircleShape)
                                .background(Color.Black.copy(alpha = .6f)),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(Icons.close, "Remove", Modifier.size(12.dp), tint = Color.White)
                        }
                    }
                }
            }
        Row(verticalAlignment = Alignment.Bottom) {
            if (d.state == Dictation.State.RECORDING && d.target == target)
                RecordingBar(d, draft, Modifier.weight(1f))
            else
                Row(
                    Modifier.weight(1f)
                        .heightIn(min = 52.dp)
                        .clip(RoundedCornerShape(26.dp))
                        .background(cs.surfaceContainerHigh),
                    verticalAlignment = Alignment.Bottom,
                ) {
                    Box(Modifier.padding(start = 4.dp, bottom = 2.dp)) {
                        IconButton({ menu = true }, Modifier.size(48.dp), enabled = enabled) {
                            Icon(Icons.attach, "Attach", Modifier.size(22.dp), tint = x.text3)
                        }
                        DropdownMenu(menu, { menu = false }) {
                            DropdownMenuItem(
                                { Text("Photos") },
                                {
                                    menu = false
                                    onPickPhotos()
                                },
                                leadingIcon = { Icon(Icons.photo, null) },
                            )
                            DropdownMenuItem(
                                { Text("Files") },
                                {
                                    menu = false
                                    onPickFiles()
                                },
                                leadingIcon = { Icon(Icons.doc, null) },
                            )
                        }
                    }
                    DraftField(
                        draft,
                        onDraft,
                        hint,
                        target,
                        d,
                        Modifier.weight(1f)
                            .padding(
                                start = 8.dp,
                                end = if (vm.asrOn) 0.dp else 16.dp,
                                top = 15.dp,
                                bottom = 15.dp,
                            ),
                        maxLines = maxLines,
                        enabled = enabled,
                        focus = focus,
                        onReceiveContent = onReceiveContent,
                    )
                    if (vm.asrOn)
                        MicSlot(d, target, enabled = enabled) { vm.asrHint(asrChat, draft) }
                }
            Spacer(Modifier.width(8.dp))
            if (running && !typing)
                Box(
                    Modifier.size(52.dp)
                        .clip(RoundedCornerShape(16.dp))
                        .background(
                            if (stopping) cs.onSurface.copy(alpha = .12f) else cs.primaryContainer
                        )
                        .clickable(
                            enabled = !stopping,
                            onClickLabel = if (stopping) "Stopping" else "Stop",
                            onClick = onStop,
                        )
                        .semantics { contentDescription = if (stopping) "Stopping" else "Stop" },
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        Modifier.size(16.dp)
                            .clip(RoundedCornerShape(4.dp))
                            .background(
                                if (stopping) cs.onSurface.copy(alpha = .38f)
                                else cs.onPrimaryContainer
                            )
                    )
                }
            else
                FilledIconButton(
                    onSend,
                    Modifier.size(52.dp),
                    enabled = typing && enabled,
                    colors = IconButtonDefaults.filledIconButtonColors(),
                ) {
                    Icon(Icons.send, "Send", Modifier.size(20.dp))
                }
        }
    }
}

@Composable
fun Composer(vm: Seimei) {
    val pick =
        rememberLauncherForActivityResult(
            ActivityResultContracts.PickMultipleVisualMedia(Seimei.MAX_IMAGES)
        ) {
            vm.attach(it)
        }
    val pickFiles =
        rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) {
            vm.attachFiles(it)
        }
    val cs = MaterialTheme.colorScheme
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    var stopping by remember { mutableStateOf(false) }
    LaunchedEffect(vm.busy) { if (!vm.busy) stopping = false }
    LaunchedEffect(stopping) {
        if (stopping) {
            delay(3000)
            stopping = false
        }
    }
    LaunchedEffect(vm.focusComposer) {
        if (vm.focusComposer) {
            vm.focusComposer = false
            focus.requestFocus()
            keyboard?.show()
        }
    }
    ComposerBar(
        vm = vm,
        draft = vm.draft,
        onDraft = vm::edit,
        hint = "Message ${vm.brand}",
        target = "chat",
        asrChat = "seimei",
        attachments = vm.attachments,
        onDetach = vm::detach,
        onPickPhotos = {
            pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
        },
        onPickFiles = { pickFiles.launch(arrayOf("*/*")) },
        onReceiveContent = vm::attachFromKeyboard,
        onSend = vm::send,
        running = vm.busy,
        stopping = stopping,
        onStop = {
            stopping = true
            vm.interrupt { stopping = false }
        },
        focus = focus,
        modifier = Modifier.padding(start = 12.dp, end = 12.dp, top = 10.dp, bottom = 2.dp),
        topSlot =
            vm.replyTo?.let { (_, text) ->
                {
                    Row(
                        Modifier.fillMaxWidth()
                            .padding(bottom = 8.dp)
                            .clip(RoundedCornerShape(16.dp))
                            .background(cs.surfaceContainerHigh)
                            .padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            Icons.reply,
                            null,
                            Modifier.size(16.dp),
                            tint = LocalExtra.current.text2,
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(
                            "Replying to: ${text.replace(WHITESPACE_RE, " ").trim()}",
                            Modifier.weight(1f),
                            style = MaterialTheme.typography.bodySmall,
                            color = LocalExtra.current.text2,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        IconButton(vm::cancelReply, Modifier.size(48.dp)) {
                            Icon(Icons.close, "Cancel reply", Modifier.size(16.dp))
                        }
                    }
                }
            },
    )
}
