package com.hisamiowo.seimei

import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.draw.shadow
import androidx.compose.runtime.DisposableEffect
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.animation.core.animate
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.offset
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.foundation.combinedClickable
import androidx.compose.ui.unit.IntOffset
import kotlin.math.roundToInt
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.ui.graphics.Brush
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.ButtonDefaults
import androidx.compose.ui.graphics.Shape
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.gestures.detectTapGestures
import kotlinx.coroutines.launch
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.snapshotFlow
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import java.time.LocalDate
import java.time.format.DateTimeFormatter
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import org.json.JSONObject
import androidx.compose.ui.text.TextStyle
import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.view.Window
import android.view.WindowManager
import java.util.WeakHashMap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation

// ---------- the chat list ----------

@Composable
fun ChatTab(vm: Seimei, lane: String) {
    // Newest at the bottom: a reversed list keeps the reader pinned to the end while things arrive.
    val state = rememberLazyListState()
    var zoom by remember { mutableStateOf<String?>(null) }
    val traj = lane == "t"
    val rows = remember(vm.items, vm.trail, traj) { (if (traj) vm.trail else compactChatItems(vm.items)).asReversed() }
    val scope = rememberCoroutineScope()
    // Rows added below keep the first visible row in place, so after a burst the first visible index says nothing about the reader.
    // Whether they follow the end is judged only while the list scrolls (their finger, or a jump to the end).
    var follow by remember { mutableStateOf(true) }
    LaunchedEffect(state) {
        snapshotFlow { Triple(state.isScrollInProgress, state.firstVisibleItemIndex, state.firstVisibleItemScrollOffset) }
            .collect { (moving, i, off) -> if (moving || (i == 0 && off == 0)) follow = i == 0 && off < 160 }
    }
    val newest = rows.firstOrNull()
    val liveHere by remember(lane) { derivedStateOf { vm.live.isNotEmpty() && vm.liveLane == lane } }
    val liveSplit = if (liveHere && !traj && vm.liveRe > 0L) {
        val uIdx = rows.indexOfLast { it is Item.Msg && it.role == "user" && eventIdOf(it) > vm.liveRe }
        when {
            uIdx >= 0 -> (uIdx + 1).coerceIn(0, rows.size)
            vm.pending.isNotEmpty() -> 0
            else -> -1
        }
    } else -1
    LaunchedEffect(rows.size, newest?.key, liveHere, vm.busy) {
        if (vm.focus != null) return@LaunchedEffect
        // A card waiting for the user's OK always comes into view.
        if (follow || (newest is Item.Approval && newest.outcome == null)) {
            state.scrollToItem(0)
            follow = true
        }
    }
    // Sending always jumps to the end, even from far up.
    LaunchedEffect(vm.sent) {
        if (vm.sent > 0) {
            follow = true
            state.scrollToItem(0)
        }
    }
    // Rows sit after the away card and the live or working row, when those show.
    val baseLead = listOf(
        !vm.online && vm.awaySince != null,
        (liveHere && liveSplit < 0) || (!liveHere && vm.online && vm.busy && vm.waiting == 0),
    ).count { it } + if (traj) 0 else vm.pending.size
    fun rowIndex(i: Int) = baseLead + i + if (liveSplit in 0..i) 1 else 0
    // A tapped notification names an event; it may sit in either lane.
    LaunchedEffect(vm.focus, rows.size) {
        if (lane != vm.lane) return@LaunchedEffect
        val id = vm.focus ?: return@LaunchedEffect
        val i = rows.indexOfFirst { it.key == "e$id" }
        if (i >= 0) {
            state.scrollToItem(rowIndex(i))
            vm.focus = null
        } else if ((if (traj) vm.items else vm.trail).any { it.key == "e$id" }) vm.showLane(if (traj) "c" else "t")
    }
    // A fold line or an anchor was tapped: go to the row it names and flash it.
    var flashing by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(vm.goto) {
        // Only the lane on screen takes it (the one sliding out doesn't)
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
    // Each lane comes back where it was left; at its newest row if the reader was following then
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
    // Going away brings the reader to the end, where the away block says so (as the web does)
    val away = !vm.online && vm.awaySince != null
    LaunchedEffect(away) { if (away) state.animateScrollToItem(0) }
    DisposableEffect(Unit) { onDispose { vm.laneSpot[lane] = Triple(state.firstVisibleItemIndex, state.firstVisibleItemScrollOffset, follow) } }
    LaunchedEffect(state) { snapshotFlow { state.canScrollBackward }.collect { vm.lifted = it } }
    // Rows that came in since the reader left the end (including hoisted late replies): the jump button counts them
    var leftMaxId by remember { mutableStateOf<Long?>(null) }
    LaunchedEffect(follow) { leftMaxId = if (follow) null else maxEventId(rows) }
    val missed = leftMaxId?.let { missedSince(rows, it) } ?: 0
    Box(Modifier.fillMaxSize()) {
    LazyColumn(
        Modifier.fillMaxSize(),
        state = state,
        reverseLayout = true,
        contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (!vm.online && vm.awaySince != null) item(key = "away") { Away(vm) }
        if (liveHere && liveSplit < 0) item(key = "live") { Md(vm.live) }
        else if (!liveHere && vm.online && vm.busy && vm.waiting == 0) item(key = "working") { Working() }
        if (!traj) items(vm.pending.asReversed(), key = { "p" + it.cid }) { PendingMsg(it, vm) }
        if (liveSplit >= 0) {
            items(rows.subList(0, liveSplit), key = { it.key }, contentType = { it::class }) { row ->
                Box(if (row.key == flashing) Modifier.border(2.dp, MaterialTheme.colorScheme.primary, RoundedCornerShape(16.dp)) else Modifier) {
                    val quote = row.quote(if (traj) "t" else "c")
                    if (quote != null) SwipeReply({ vm.replyIn(quote) }) { Row(row, vm, chat = !traj) { zoom = it } }
                    else Row(row, vm, chat = !traj) { zoom = it }
                }
            }
            item(key = "live") { Md(vm.live) }
            items(rows.subList(liveSplit, rows.size), key = { it.key }, contentType = { it::class }) { row ->
                Box(if (row.key == flashing) Modifier.border(2.dp, MaterialTheme.colorScheme.primary, RoundedCornerShape(16.dp)) else Modifier) {
                    val quote = row.quote(if (traj) "t" else "c")
                    if (quote != null) SwipeReply({ vm.replyIn(quote) }) { Row(row, vm, chat = !traj) { zoom = it } }
                    else Row(row, vm, chat = !traj) { zoom = it }
                }
            }
        } else {
            items(rows, key = { it.key }, contentType = { it::class }) { row ->
                Box(if (row.key == flashing) Modifier.border(2.dp, MaterialTheme.colorScheme.primary, RoundedCornerShape(16.dp)) else Modifier) {
                    val quote = row.quote(if (traj) "t" else "c")
                    if (quote != null) SwipeReply({ vm.replyIn(quote) }) { Row(row, vm, chat = !traj) { zoom = it } }
                    else Row(row, vm, chat = !traj) { zoom = it }
                }
            }
        }
        if (vm.hasOlder) item(key = "older") {
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                TextButton({ vm.loadOlder() }, enabled = !vm.loadingOlder) { Text("Load earlier") }
            }
        }
    }
    // An empty chat greets instead of showing a blank sheet; an empty trajectory says what will show.
    if (traj && vm.trail.isEmpty() && !vm.hasOlder) {
        Text("Nothing yet", Modifier.align(Alignment.Center).padding(horizontal = 48.dp),
            style = MaterialTheme.typography.bodyMedium, color = LocalExtra.current.text3, textAlign = TextAlign.Center)
    } else if (!traj && vm.items.isEmpty() && vm.pending.isEmpty() && !vm.hasOlder && vm.online) {
        Column(
            Modifier.align(Alignment.Center).padding(horizontal = 40.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Mark(64)
            Text(vm.brand, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Medium)
            Text("Ask anything, or share a photo or file.", style = MaterialTheme.typography.bodyMedium,
                color = LocalExtra.current.text3, textAlign = TextAlign.Center)
        }
    }
    // Scrolled up: a way back, with how many rows came in below. An unanswered card above the view comes first.
    if (!follow) {
        val cs = MaterialTheme.colorScheme
        Row(
            Modifier.align(Alignment.BottomEnd).padding(16.dp).height(48.dp).shadow(3.dp, RoundedCornerShape(16.dp)).clip(RoundedCornerShape(16.dp))
                .background(cs.secondaryContainer)
                .clickable {
                    scope.launch {
                        val open = rows.indexOfFirst { (it is Item.Approval && it.outcome == null) || (it is Item.Worker && it.event == "asking" && it.settled == null) }
                        val last = state.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
                        if (open >= 0 && rowIndex(open) > last) state.animateScrollToItem(rowIndex(open))
                        else {
                            state.animateScrollToItem(0)
                            follow = true
                        }
                    }
                }
                .semantics(mergeDescendants = true) { contentDescription = if (missed > 0) "Jump to latest, $missed new" else "Jump to latest" }
                .padding(start = 14.dp, end = 18.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(Icons.down, null, Modifier.size(20.dp), tint = cs.onSecondaryContainer)
            Text("Latest", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = cs.onSecondaryContainer)
            if (missed > 0) Box(Modifier.heightIn(min = 20.dp).clip(CircleShape).background(cs.primary).padding(horizontal = 6.dp), contentAlignment = Alignment.Center) {
                Text("$missed", style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"), fontWeight = FontWeight.SemiBold, color = cs.onPrimary)
            }
        }
    }
    }
    zoom?.let { Zoom(vm, it) { zoom = null } }
}

/** A chip quoting the message this one answers; a tap goes to it. */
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
                .background(if (onUser) cs.onPrimaryContainer.copy(alpha = .12f) else cs.surfaceContainer)
                .padding(start = 8.dp, end = 10.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Icons.reply, null, Modifier.size(14.dp), tint = fg.copy(alpha = .8f))
            Spacer(Modifier.width(6.dp))
            Text(a.text, style = MaterialTheme.typography.labelMedium, color = fg, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** Swipe left to reply: the row follows the finger, the reply icon shows behind it, and past the mark it replies. */
@Composable
fun SwipeReply(onReply: () -> Unit, content: @Composable () -> Unit) {
    var dx by remember { mutableFloatStateOf(0f) }
    val mark = with(LocalDensity.current) { 64.dp.toPx() }
    val haptic = LocalHapticFeedback.current
    val still = reducedMotion()
    val snapBack = if (still) snap<Float>() else ExpressiveMotion.fastSpatial()
    Box(Modifier.fillMaxWidth().draggable(
        rememberDraggableState { d ->
            val was = dx
            dx = (dx - d).coerceIn(0f, mark * 1.3f)
            if (was < mark && dx >= mark) haptic.performHapticFeedback(HapticFeedbackType.GestureThresholdActivate)
        },
        Orientation.Horizontal,
        onDragStopped = {
            if (dx >= mark) onReply()
            animate(dx, 0f, animationSpec = snapBack) { v, _ -> dx = v }
        },
    )) {
        Icon(Icons.reply, "Reply", Modifier.align(Alignment.CenterEnd).padding(end = 4.dp).size(22.dp)
            .graphicsLayer { alpha = (dx / mark).coerceIn(0f, 1f) }, tint = MaterialTheme.colorScheme.primary)
        // The swipe has a spoken twin for TalkBack
        Box(Modifier.offset { IntOffset(-dx.roundToInt(), 0) }.semantics {
            customActions = listOf(CustomAccessibilityAction("Reply") { onReply(); true })
        }) { content() }
    }
}

/** A run of trajectory events, as one line in the chat. */
@Composable
fun FoldPill(f: Item.Fold, vm: Seimei) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(28.dp)).background(MaterialTheme.colorScheme.surfaceContainer)
            .clickable { vm.showLane("t", f.goto) }.padding(horizontal = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(f.text, Modifier.weight(1f), fontSize = 14.sp, lineHeight = 20.sp, color = LocalExtra.current.text3,
            maxLines = 1, overflow = TextOverflow.Ellipsis)
        Spacer(Modifier.width(12.dp))
        Text("Trajectory", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.primary)
    }
}

@Composable
fun TrigRow(t: Item.Trig) {
    // The line alone, no dot
    Text(t.text, Modifier.padding(top = 8.dp), fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium, color = LocalExtra.current.text3)
}

@Composable
fun Row(item: Item, vm: Seimei, live: JSONObject? = null, chat: Boolean = false, onPicture: (String) -> Unit) {
    when (item) {
        is Item.Day -> NotePill(dayLabel(item.t), "")
        is Item.Msg -> if (item.role == "user" && item.fromWorker.isNotEmpty()) PeerMsg(item, vm)
            else if (item.role == "user") UserMsg(item, vm, onPicture)
            else AssistantMsg(item, vm, chat)
        is Item.Fold -> FoldPill(item, vm)
        is Item.Trig -> TrigRow(item)
        is Item.Note -> NotePill(item.text + if (item.n > 1) "  ×${item.n}" else "", item.level)
        is Item.Activity -> ActivityChip(item, vm, live)
        is Item.Hop -> HopCard(item)
        is Item.Worker -> WorkerCard(item, vm)
        is Item.Approval -> item.secret.let { s -> if (s != null) SecretCard(item, s, vm) else ApprovalCard(item, vm) }
        is Item.Sent -> Column(Modifier.fillMaxWidth()) {
            Sharer(item.from, item.worker, "sent you a file", vm)
            FileChip(vm, item.file, Modifier.widthIn(max = 320.dp), expired = expired(item.t))
            if (item.caption.isNotEmpty()) Text(item.caption, fontSize = 13.sp, color = LocalExtra.current.text3, modifier = Modifier.padding(top = 6.dp))
        }
        is Item.Artifact -> Column(Modifier.fillMaxWidth()) {
            Sharer(item.from, item.worker, "showed you an artifact", vm)
            ArtifactCard(item.artifact, Modifier.widthIn(max = 320.dp)) { vm.openArtifact = item.artifact }
        }
        is Item.Shown -> Column(Modifier.fillMaxWidth()) {
            // Never more than twice its own size (a 16 px icon stays small, at least 48dp) and at most 480dp tall.
            val density = LocalDensity.current.density
            val maxW = if (item.w > 0) maxOf(48f, 2f * item.w / density).dp else Dp.Infinity
            Sharer(item.from, item.worker, "showed you an image", vm)
            Picture(vm, item.file, Modifier.widthIn(max = maxW).heightIn(max = 480.dp).clip(RoundedCornerShape(16.dp)).clickable { onPicture(item.file) },
                ratio = if (item.w > 0 && item.h > 0) item.w.toFloat() / item.h else null)
            if (item.caption.isNotEmpty()) Text(item.caption, fontSize = 13.sp, color = LocalExtra.current.text3, modifier = Modifier.padding(top = 6.dp))
        }
    }
}

private val FMT_DAY = DateTimeFormatter.ofPattern("EEEE, d MMMM")

fun dayLabel(t: Double): String {
    val d = dayOf(t)
    val today = LocalDate.now()
    return when (d) {
        today -> "Today"
        today.minusDays(1) -> "Yesterday"
        else -> d.format(FMT_DAY)
    }
}

@Composable
fun NotePill(text: String, level: String) {
    // A note is a centred line, no pill; a usage warning reads in text-2, an error in the error colour
    val color = when (level) {
        "error" -> MaterialTheme.colorScheme.error
        "warn" -> LocalExtra.current.text2
        else -> LocalExtra.current.text3
    }
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        Text(
            text, style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"), color = color, textAlign = TextAlign.Center,
            modifier = Modifier.widthIn(max = 340.dp).padding(horizontal = 12.dp, vertical = 4.dp),
        )
    }
}

/** Incoming peer-to-peer agent message rendered distinctly from human user turns. */
@Composable
fun PeerMsg(m: Item.Msg, vm: Seimei) {
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    val who = m.fromName.ifEmpty { m.fromWorker }
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterStart) {
        Column(
            Modifier
                .fillMaxWidth(.92f)
                .clip(RoundedCornerShape(20.dp, 20.dp, 20.dp, 4.dp))
                .background(cs.surfaceContainerHigh)
                .padding(horizontal = 14.dp, vertical = 11.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).clickable { vm.openWorker(m.fromWorker) },
                verticalAlignment = Alignment.CenterVertically,
            ) {
                ShapeTile(who, 22.dp, cs.secondaryContainer, false) {
                    Icon(Icons.spark, null, Modifier.size(12.dp), tint = cs.onSecondaryContainer)
                }
                Spacer(Modifier.width(8.dp))
                Text(
                    who,
                    Modifier.weight(1f, fill = false),
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = cs.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (m.peerCap > 0 && m.peerHop > 0) {
                    Spacer(Modifier.width(8.dp))
                    Text(
                        "Hop ${m.peerHop}/${m.peerCap}",
                        Modifier.clip(CircleShape).background(cs.secondaryContainer).padding(horizontal = 8.dp, vertical = 2.dp),
                        style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"),
                        color = cs.onSecondaryContainer,
                    )
                }
                Spacer(Modifier.width(4.dp))
                Icon(Icons.chev, null, Modifier.size(14.dp), tint = x.text3)
            }
            if (m.text.isNotEmpty()) SelectionContainer {
                Md(m.text, 15, cs.onSurface)
            }
        }
    }
}

@Composable
fun Working() {
    Row(Modifier.padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        Loader(40.dp)
        Spacer(Modifier.width(12.dp))
        Text("Working…", fontSize = 14.sp, fontWeight = FontWeight.Medium, color = LocalExtra.current.text2)
    }
}

@Composable
fun Away(vm: Seimei) {
    // Centred, the line at 22, when and what next at 16 in text-2, then Try now on tonal
    Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp), horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Text("Can't reach the server", fontSize = 22.sp, lineHeight = 34.sp, fontWeight = FontWeight.Medium, textAlign = TextAlign.Center)
        Text("Since ${clock(vm.awaySince!! / 1000.0)}. Reconnects on its own.",
            fontSize = 16.sp, lineHeight = 24.sp, color = LocalExtra.current.text2, textAlign = TextAlign.Center)
        Text("Try now", Modifier.heightIn(min = 48.dp).clip(CircleShape).background(LocalTokens.current.tonal).clickable { vm.retryNow() }
            .padding(horizontal = 24.dp, vertical = 14.dp), fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium,
            color = LocalTokens.current.onTonal)
    }
}

// ---------- messages ----------

@Composable
fun UserMsg(m: Item.Msg, vm: Seimei, onPicture: (String) -> Unit) {
    var time by remember { mutableStateOf(false) }
    val clip = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val haptic = LocalHapticFeedback.current
    val copyUser = {
        if (m.text.isNotEmpty()) {
            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
            scope.launch { clip.setClipEntry(ClipEntry(android.content.ClipData.newPlainText("message", m.text))) }
            vm.snack = "Copied"
        }
    }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End) {
    // Sent from a side thread: the thread's line above, one tap from it
    if (m.thread.isNotEmpty()) EvLine(m.threadName.ifEmpty { "Side thread" }, " (Side thread)", "", modifier = Modifier.padding(bottom = 6.dp)) {
        vm.openThread(m.thread)
    }
    // Not the user's own words: who wrote them ("seimei" in a thread)
    if (m.sender.isNotEmpty()) Text(m.sender, Modifier.padding(end = 4.dp, bottom = 4.dp), style = MaterialTheme.typography.labelMedium,
        fontWeight = FontWeight.Medium, color = LocalExtra.current.text3)
    // At most 88% of the lane, as the web's bubbles
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) { Box(Modifier.fillMaxWidth(.88f), contentAlignment = Alignment.CenterEnd) {
        Column(
            Modifier
                .clip(RoundedCornerShape(20.dp, 20.dp, 4.dp, 20.dp))
                .background(MaterialTheme.colorScheme.primaryContainer)
                .combinedClickable(onClick = { time = !time }, onLongClick = if (m.text.isNotEmpty()) copyUser else null, onLongClickLabel = "Copy")
                .padding(horizontal = 16.dp, vertical = 11.dp),
            horizontalAlignment = Alignment.End,
        ) {
            m.anchor?.let { AnchorChip(it, vm, onUser = true) }
            if (m.images.isNotEmpty()) {
                if (m.images.size == 1) {
                    Picture(vm, m.images[0], Modifier.widthIn(max = 200.dp).aspectRatio(1f).clip(RoundedCornerShape(12.dp))
                        .clickable { onPicture(m.images[0]) }, crop = true)
                } else {
                    val cols = if (m.images.size == 2 || m.images.size == 4) 2 else 3
                    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        for (row in m.images.take(Seimei.MAX_IMAGES).chunked(cols)) {
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                for (name in row) {
                                    Picture(vm, name, Modifier.weight(1f).aspectRatio(1f).clip(RoundedCornerShape(12.dp))
                                        .clickable { onPicture(name) }, crop = true)
                                }
                                repeat(cols - row.size) { Spacer(Modifier.weight(1f)) }
                            }
                        }
                    }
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
            if (m.text.isNotEmpty()) SelectionContainer {
                val cs = MaterialTheme.colorScheme
                val styled = mdInline(m.text, cs.onPrimaryContainer, cs.onPrimaryContainer.copy(alpha = 0.14f))
                Row {
                    // Said in a voice call: a small wave before the words.
                    if (m.voiced) {
                        Icon(Icons.wave, "Spoken", Modifier.padding(top = 4.dp).size(14.dp).alpha(.6f), tint = cs.onPrimaryContainer)
                        Spacer(Modifier.width(8.dp))
                    }
                    Text(styled, style = MaterialTheme.typography.bodyLarge, color = cs.onPrimaryContainer)
                }
            }
            if (time) Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(clock(m.t), style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                    color = MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = .7f))
                if (m.text.isNotEmpty()) IconButton(copyUser, Modifier.size(48.dp)) {
                    Icon(Icons.copy, "Copy", Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = .8f))
                }
            }
        }
    } }
    }
}

/** A sent message the server has not echoed yet: dimmed, or outlined with retry, edit, and delete when it failed. */
@Composable
fun PendingMsg(p: Pending, vm: Seimei) {
    val cs = MaterialTheme.colorScheme
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) { Box(Modifier.fillMaxWidth(.88f), contentAlignment = Alignment.CenterEnd) {
        Column(
            Modifier.alpha(if (p.failed) 1f else .6f)
                .clip(RoundedCornerShape(20.dp, 20.dp, 4.dp, 20.dp))
                .background(cs.primaryContainer)
                .then(if (p.failed) Modifier.border(1.5.dp, cs.error, RoundedCornerShape(20.dp, 20.dp, 4.dp, 20.dp)) else Modifier)
                .padding(horizontal = 16.dp, vertical = 11.dp),
            horizontalAlignment = Alignment.End,
        ) {
            p.reply?.let { AnchorChip(Anchor(anchorText(it.text), "e${it.id}", it.lane), vm, onUser = true) }
            val thumbs = p.sending.mapNotNull {
                when (it) {
                    is Attachment.Photo -> it.preview to it.gif
                    is Attachment.Doc -> it.preview?.let { pv -> pv to it.gif }
                }
            }
            if (thumbs.isNotEmpty()) {
                if (thumbs.size == 1) {
                    val (pv, isGif) = thumbs[0]
                    Box(Modifier.widthIn(max = 200.dp).aspectRatio(1f).clip(RoundedCornerShape(12.dp))) {
                        Image(pv, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
                        if (isGif) GifBadge(Modifier.align(Alignment.BottomStart).padding(6.dp))
                    }
                } else {
                    val cols = if (thumbs.size == 2 || thumbs.size == 4) 2 else 3
                    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        for (row in thumbs.take(Seimei.MAX_IMAGES).chunked(cols)) {
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                for ((pv, isGif) in row) Box(Modifier.weight(1f).aspectRatio(1f).clip(RoundedCornerShape(12.dp))) {
                                    Image(pv, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
                                    if (isGif) GifBadge(Modifier.align(Alignment.BottomStart).padding(6.dp))
                                }
                                repeat(cols - row.size) { Spacer(Modifier.weight(1f)) }
                            }
                        }
                    }
                }
                if (p.text.isNotEmpty()) Spacer(Modifier.size(8.dp))
            }
            for (d in p.sending.filterIsInstance<Attachment.Doc>().filter { it.preview == null }) {
                Text(d.name, style = MaterialTheme.typography.bodySmall, color = cs.onPrimaryContainer, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Spacer(Modifier.size(6.dp))
            }
            if (p.text.isNotEmpty()) Text(p.text, style = MaterialTheme.typography.bodyLarge, color = cs.onPrimaryContainer)
            if (p.failed) {
                Text("Failed to send.", style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.Medium, color = cs.error,
                    modifier = Modifier.padding(top = 6.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                    TextButton({ vm.retry(p) }, Modifier.heightIn(min = 48.dp)) { Text("Retry") }
                    TextButton({ vm.editPending(p) }, Modifier.heightIn(min = 48.dp)) { Text("Edit") }
                    TextButton({ vm.dropPending(p) }, Modifier.heightIn(min = 48.dp)) { Text("Delete", color = cs.error) }
                }
            } else if (p.queued) {
                Text("Queued. Sends when online.", style = MaterialTheme.typography.labelMedium, color = cs.onPrimaryContainer.copy(alpha = .75f),
                    modifier = Modifier.padding(top = 6.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                    TextButton({ vm.editPending(p) }, Modifier.heightIn(min = 48.dp)) { Text("Edit") }
                    TextButton({ vm.dropPending(p) }, Modifier.heightIn(min = 48.dp)) { Text("Delete", color = cs.error) }
                }
            }
        }
    } }
}

val KIND_LABEL = mapOf("pdf" to "PDF", "archive" to "Zip", "audio" to "Audio", "video" to "Video", "image" to "Image",
    "code" to "Code", "text" to "Text")

fun kindIcon(kind: String) = when (kind) {
    "archive" -> Icons.archive
    "audio" -> Icons.audio
    "video" -> Icons.video
    "image" -> Icons.photo
    "code" -> Icons.code
    else -> Icons.doc
}

/** A server file: first tap saves it to Downloads, then a tap opens it. */
@Composable
fun FileChip(vm: Seimei, f: FileRef, modifier: Modifier = Modifier, onUser: Boolean = false, expired: Boolean = false) {
    val cs = MaterialTheme.colorScheme
    val fg = if (onUser) cs.onPrimaryContainer else cs.onSurface
    val sub = if (onUser) cs.onPrimaryContainer.copy(alpha = .75f) else LocalExtra.current.text3
    val saving = f.id in vm.saving
    val saved = f.id in vm.savedIds
    // A copy already in Downloads still opens after the server deleted its file.
    val gone = expired && !saved
    Row(
        modifier.clip(RoundedCornerShape(16.dp))
            .background(if (onUser) cs.onPrimaryContainer.copy(alpha = .1f) else cs.surfaceContainerHigh)
            .alpha(if (gone) .6f else 1f)
            .clickable(enabled = !gone) { vm.fileTap(f) }
            .padding(start = 10.dp, end = 14.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(40.dp).clip(RoundedCornerShape(8.dp)).background(cs.secondaryContainer), contentAlignment = Alignment.Center) {
            Icon(kindIcon(f.kind), null, Modifier.size(20.dp), tint = cs.onSecondaryContainer)
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(f.name, color = fg, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(when {
                gone -> "Expired"
                saving -> "Saving to Downloads…"
                saved -> "In Downloads, tap to open"
                else -> "${sizeText(f.size)}, ${KIND_LABEL[f.kind] ?: "File"}"
            }, color = sub, style = MaterialTheme.typography.labelMedium)
        }
        Spacer(Modifier.width(8.dp))
        if (gone) Unit
        else if (saving) Loader(20.dp, contained = false, color = sub)
        else Icon(if (saved) Icons.open else Icons.download, if (saved) "Open" else "Download", Modifier.size(18.dp), tint = sub)
    }
}

/** Lightweight static preview card for an HTML or SVG artifact; never mounts a WebView inside the chat list. */
@Composable
fun ArtifactCard(a: ArtifactRef, modifier: Modifier = Modifier, onOpen: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val sub = LocalExtra.current.text3
    val badge = if (a.kind == "svg") "SVG" else "HTML"
    val sz = if (a.size < 1024) "${a.size} B" else sizeText(a.size)
    Row(
        modifier.clip(RoundedCornerShape(16.dp))
            .background(cs.surfaceContainerHigh)
            .clickable(onClick = onOpen)
            .padding(start = 10.dp, end = 14.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(40.dp).clip(RoundedCornerShape(8.dp)).background(cs.secondaryContainer), contentAlignment = Alignment.Center) {
            Icon(Icons.code, null, Modifier.size(20.dp), tint = cs.onSecondaryContainer)
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(a.title.ifEmpty { "Artifact" }, color = cs.onSurface, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(badge, color = cs.onSecondaryContainer, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.clip(RoundedCornerShape(8.dp)).background(cs.secondaryContainer).padding(horizontal = 6.dp, vertical = 1.dp))
                Text(sz, color = sub, style = MaterialTheme.typography.labelMedium)
            }
        }
        Spacer(Modifier.width(8.dp))
        Icon(Icons.open, "Open", Modifier.size(18.dp), tint = sub)
    }
}

/** A file a session's prompt attached from the host, in the user's bubble: a tap previews or downloads it through api/local. */
@Composable
fun LocalChip(vm: Seimei, f: LocalRef, modifier: Modifier = Modifier) {
    val cs = MaterialTheme.colorScheme
    val sub = cs.onPrimaryContainer.copy(alpha = .75f)
    val open = f.path.isNotEmpty()
    Row(
        modifier.clip(RoundedCornerShape(16.dp))
            .background(cs.onPrimaryContainer.copy(alpha = .1f))
            .alpha(if (open) 1f else .6f)
            // Encoded, so a '#', '%' or '+' in the name survives parseFileUri.
            .clickable(enabled = open) { vm.openLocalFile("file://" + java.net.URLEncoder.encode(f.path, "UTF-8").replace("+", "%20")) }
            .padding(start = 10.dp, end = 14.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(40.dp).clip(RoundedCornerShape(8.dp)).background(cs.secondaryContainer), contentAlignment = Alignment.Center) {
            Icon(kindIcon(f.kind), null, Modifier.size(20.dp), tint = cs.onSecondaryContainer)
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(f.name.ifEmpty { "file" }, color = cs.onPrimaryContainer, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            val label = KIND_LABEL[f.kind] ?: "File"
            Text(when {
                !open -> "Denied path"
                f.size < 0 -> "$label, Missing"
                else -> "${sizeText(f.size)}, $label"
            }, color = sub, style = MaterialTheme.typography.labelMedium)
        }
    }
}

/** A message of seimei's. In the chat ([chat]) a long press opens Reply, Ask on the side and Copy, and an offer adds Ask on the side under it. */
@Composable
fun AssistantMsg(m: Item.Msg, vm: Seimei, chat: Boolean = false) {
    var time by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    val id = m.key.removePrefix("e").toLongOrNull() ?: 0
    val haptic = LocalHapticFeedback.current
    Column(Modifier.fillMaxWidth().then(
        if (chat && id > 0) Modifier.combinedClickable(indication = null, interactionSource = null, onLongClickLabel = "Message options",
            onLongClick = {
                haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                menu = true
            }) { time = !time }
        else Modifier.clickable(indication = null, interactionSource = null) { time = !time })) {
        m.anchor?.let { AnchorChip(it, vm) }
        // Spoken in a voice call: a small wave over the reply.
        if (m.voiced) Icon(Icons.wave, "Spoken", Modifier.padding(bottom = 2.dp).size(14.dp).alpha(.5f), tint = LocalExtra.current.text3)
        // The long press is the menu's here; Copy takes the whole text
        Md(m.text, select = !chat)
        if (time) {
            val clip = LocalClipboard.current
            val scope = rememberCoroutineScope()
            Row(Modifier.padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(clock(m.t), style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"), color = LocalExtra.current.text3)
                if (!chat && m.text.isNotEmpty()) IconButton({
                    scope.launch { clip.setClipEntry(ClipEntry(android.content.ClipData.newPlainText("message", m.text))) }
                    vm.snack = "Copied"
                }, Modifier.size(48.dp)) {
                    Icon(Icons.copy, "Copy", Modifier.size(16.dp), tint = LocalExtra.current.text3)
                }
            }
        }
        if (m.reply > 0) TonalPill("Reply in chat") { vm.replyIn(ReplyTo(m.reply, m.text, "t")) }
        if (m.offer && chat) TonalPill("Ask on the side") { vm.openDraft(ReplyTo(id, m.text, "c")) }
    }
    if (menu) MsgMenu(vm, m, id) { menu = false }
}

private val WHITESPACE_RE = Regex("\\s+")
private val SENTENCE_SPLIT_RE = Regex("(?<=[.!?])\\s")
private val CMD_WORD_RE = Regex("[\\s'\"=]+")

/** Reply, Ask on the side, Copy: a message of seimei's, held. */
@Composable
fun MsgMenu(vm: Seimei, m: Item.Msg, id: Long, done: () -> Unit) {
    val clip = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val flat = m.text.replace(WHITESPACE_RE, " ").trim()
    val preview = if (flat.length > 90) flat.take(90) + "…" else flat
    Sheet(done, preview, titleAnnotated = mdInline(preview)) {
        @Composable
        fun Opt(icon: androidx.compose.ui.graphics.vector.ImageVector, label: String, run: () -> Unit) = androidx.compose.foundation.layout.Row(
            Modifier.fillMaxWidth().heightIn(min = 56.dp).clip(RoundedCornerShape(16.dp)).clickable { done(); run() }.padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(icon, null, Modifier.size(22.dp), tint = LocalExtra.current.text2)
            Spacer(Modifier.width(16.dp))
            Text(label, fontSize = 16.sp)
        }
        Column {
            Opt(Icons.reply, "Reply") { vm.replyIn(ReplyTo(id, m.text, "c")) }
            Opt(Icons.thread, "Ask on the side") { vm.openDraft(ReplyTo(id, m.text, "c")) }
            Opt(Icons.copy, "Copy") {
                scope.launch { clip.setClipEntry(ClipEntry(android.content.ClipData.newPlainText("message", m.text))) }
                vm.snack = "Copied"
            }
        }
    }
}

// ---------- markdown ----------

/** Renders inline Markdown formatting (bold, italic, code, links, math) into an AnnotatedString. */
@Composable
fun mdInline(
    src: String,
    linkColor: Color = MaterialTheme.colorScheme.primary,
    codeBg: Color = MaterialTheme.colorScheme.surfaceContainerHigh,
): androidx.compose.ui.text.AnnotatedString {
    val colors = remember(linkColor, codeBg) { MdColors(linkColor, codeBg) }
    val parser = remember(colors) { Markdown(colors) }
    return remember(src, parser) { parser.inline(src) }
}

@Composable
fun Md(src: String, size: Int = 16, color: Color = MaterialTheme.colorScheme.onSurface, select: Boolean = true) {
    val colors = MdColors(MaterialTheme.colorScheme.primary, MaterialTheme.colorScheme.surfaceContainerHigh)
    val stream = remember(colors) { MdStream(Markdown(colors)) }
    val blocks = remember(src, stream) { stream.parse(src) }
    if (select) SelectionContainer { Blocks(blocks, size, color) } else Blocks(blocks, size, color)
}

@Composable
fun Blocks(blocks: List<Block>, size: Int, color: Color) {
    Column(verticalArrangement = Arrangement.spacedBy((size * 0.6f).dp)) {
        for (b in blocks) when (b) {
            is Block.Para -> Text(b.text, fontSize = size.sp, lineHeight = (size * 1.5f).sp, color = color)
            // ### and below at the text's own size ("Plan" at 16 / 600 / 24)
            is Block.Heading -> Text(b.text, fontSize = (when (b.level) { 1 -> size + 4; 2 -> size + 2; else -> size }).sp,
                lineHeight = (size * 1.5f).sp, fontWeight = FontWeight.SemiBold, color = color, modifier = Modifier.padding(top = 6.dp))
            is Block.Code -> {
                val clip = LocalClipboard.current
                val scope = rememberCoroutineScope()
                val vm = LocalSeimei.current
                Box(Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(MaterialTheme.colorScheme.surfaceContainerLowest)) {
                    Text(
                        b.text, fontFamily = FontFamily.Monospace, fontSize = (size - 2).sp, lineHeight = ((size - 2) * 1.55f).sp,
                        color = color, softWrap = false,
                        modifier = Modifier.fillMaxWidth().sideScroll(rememberScrollState())
                            .padding(start = 12.dp, end = 48.dp, top = 10.dp, bottom = 10.dp),
                    )
                    Box(Modifier.align(Alignment.TopEnd).padding(4.dp).clip(CircleShape)
                        .background(MaterialTheme.colorScheme.surfaceContainerLowest.copy(alpha = 0.92f))) {
                        IconButton({
                            scope.launch { clip.setClipEntry(ClipEntry(android.content.ClipData.newPlainText("code", b.text))) }
                            vm?.snack = "Copied code"
                        }, Modifier.size(40.dp)) {
                            Icon(Icons.copy, "Copy code", Modifier.size(16.dp), tint = LocalExtra.current.text3)
                        }
                    }
                }
            }
            is Block.Math -> {
                val formatted = remember(b.tex) { formatMath(b.tex) }
                Box(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp))
                        .background(MaterialTheme.colorScheme.surfaceContainerLowest),
                ) {
                    Text(
                        formatted,
                        fontFamily = FontFamily.Monospace,
                        fontSize = (size - 1).sp,
                        lineHeight = ((size - 1) * 1.55f).sp,
                        color = color,
                        softWrap = false,
                        modifier = Modifier.fillMaxWidth().sideScroll(rememberScrollState())
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                    )
                }
            }
            is Block.LocalImage -> LocalInlineImage(b.path, b.alt)
            is Block.Quote -> Row(Modifier.padding(start = 2.dp).height(IntrinsicSize.Min)) {
                Box(Modifier.width(2.dp).fillMaxHeight().background(MaterialTheme.colorScheme.outline))
                Spacer(Modifier.width(12.dp))
                Box(Modifier.weight(1f)) { Blocks(b.blocks, size, LocalExtra.current.text2) }
            }
            is Block.Bullets -> Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                b.items.forEachIndexed { i, it ->
                    // The web's outside markers: a 1.4 em indent, the marker right-aligned in it
                    Row(Modifier.fillMaxWidth()) {
                        Text(if (b.ordered) "${b.start + i}." else "•", fontSize = size.sp, lineHeight = (size * 1.5f).sp, color = color,
                            textAlign = TextAlign.End, modifier = Modifier.width((size * 1.4f).dp).padding(end = 5.dp))
                        Box(Modifier.weight(1f)) { Blocks(it, size, color) }
                    }
                }
            }
            Block.Rule -> Box(Modifier.fillMaxWidth().padding(vertical = 4.dp).size(1.dp).background(MaterialTheme.colorScheme.surfaceContainerHigh))
            is Block.Table -> androidx.compose.foundation.layout.BoxWithConstraints(Modifier.fillMaxWidth()) {
                val scroll = rememberScrollState()
                // At least the width of the text: the columns share it, 140dp each at the least
                val cols = maxOf(1, b.head.size, b.rows.maxOfOrNull { it.size } ?: 0)
                val cell = maxOf(140.dp, maxWidth / cols)
                // A shade at an edge with more columns beyond it, so a cut on a column edge does not look complete.
                Box(Modifier.clip(RoundedCornerShape(16.dp)).background(MaterialTheme.colorScheme.surfaceContainer).height(IntrinsicSize.Min)) {
                    Box(Modifier.sideScroll(scroll)) {
                        // Max intrinsic width, so the row dividers span the whole table.
                        Column(Modifier.width(IntrinsicSize.Max)) {
                            TableRow(b.head, head = true, size, cell)
                            for (r in b.rows) {
                                Box(Modifier.fillMaxWidth().size(1.dp).background(MaterialTheme.colorScheme.surfaceContainerHighest))
                                TableRow(r, head = false, size, cell)
                            }
                        }
                    }
                    val shade = MaterialTheme.colorScheme.surfaceContainer.copy(alpha = .85f)
                    val endFade = remember(shade) { Brush.horizontalGradient(listOf(Color.Transparent, shade)) }
                    val startFade = remember(shade) { Brush.horizontalGradient(listOf(shade, Color.Transparent)) }
                    if (scroll.canScrollForward) Box(Modifier.align(Alignment.CenterEnd).fillMaxHeight().width(16.dp).background(endFade))
                    if (scroll.canScrollBackward) Box(Modifier.align(Alignment.CenterStart).fillMaxHeight().width(16.dp).background(startFade))
                }
            }
        }
    }
}

@Composable
fun TableRow(cells: List<androidx.compose.ui.text.AnnotatedString>, head: Boolean, size: Int, cell: androidx.compose.ui.unit.Dp = 140.dp) {
    Row {
        for (c in cells) Text(
            c, fontSize = (size - 2).sp, lineHeight = 20.sp, fontWeight = if (head) FontWeight.SemiBold else null,
            color = if (head) LocalExtra.current.text2 else MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.width(cell).padding(horizontal = 12.dp, vertical = 10.dp),
        )
    }
}

// ---------- tool activity ----------

fun iconFor(name: String) = when {
    name == "Bash" -> Icons.bash
    name == "Read" -> Icons.read
    name in setOf("Edit", "Write", "MultiEdit", "NotebookEdit") -> Icons.edit
    name in setOf("Grep", "Glob") -> Icons.search
    name.startsWith("Web") -> Icons.web
    else -> Icons.tool
}

@Composable
fun ActivityChip(a: Item.Activity, vm: Seimei, live: JSONObject? = null) {
    var open by rememberSaveable(a.key) { mutableStateOf(false) }
    val calls = a.calls
    val thoughtOnly = calls.isEmpty() && a.steps.none { it is ActivityStep.WorkerNote }
    val running = calls.any { it.running }
    val id = live?.str("tool_id")
    if (id != null && calls.any { it.id == id && it.running }) return LivePill(a, vm, live, open) { open = !open }
    // A failure shows on the collapsed chip too, not only in its row.
    val failed = calls.count { it.error }
    val err = MaterialTheme.colorScheme.error
    val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
    Column(Modifier.animateContentSize(sizeSpec), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        // A 48 chip with 12 corners, the tool's icon (the loader while it runs), 14sp, a 20 chevron
        Row(
            Modifier.heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp))
                .background(if (failed > 0) err.copy(alpha = .14f).compositeOver(MaterialTheme.colorScheme.surfaceContainer) else MaterialTheme.colorScheme.surfaceContainer)
                .clickable { open = !open }
                .padding(start = if (running) 8.dp else 12.dp, end = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val leadIcon = when {
                calls.isNotEmpty() -> iconFor(calls.first().name)
                thoughtOnly -> Icons.think
                else -> Icons.agents
            }
            if (running) Loader(32.dp, contained = false)
            else Icon(leadIcon, null, Modifier.size(16.dp), tint = if (failed > 0) err else LocalExtra.current.text2)
            Spacer(Modifier.width(8.dp))
            Text(activityStepsLabel(a.steps) + if (failed > 0) ", $failed failed" else "", fontSize = 14.sp, lineHeight = 20.sp,
                color = if (failed > 0) err else LocalExtra.current.text2, modifier = Modifier.weight(1f, fill = false),
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.width(8.dp))
            Icon(Icons.chev, null, Modifier.size(20.dp).then(if (open) Modifier.rotate(90f) else Modifier), tint = LocalExtra.current.text3)
        }
        if (open) Column(Modifier.padding(start = 4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            for (s in a.steps) when (s) {
                is ActivityStep.Tool -> CallRow(s.call)
                is ActivityStep.Thought -> ThoughtRow(s.text, thoughtOnly)
                is ActivityStep.WorkerNote -> EvLine(
                    s.worker.name,
                    if (s.worker.event == "done") " finished" else "",
                    modelLine(s.worker),
                    modifier = Modifier.fillMaxWidth(),
                    fill = true,
                ) { vm.openWorker(s.worker.worker) }
            }
        }
    }
}

/** One thinking or update block interleaved inside an expanded activity group. */
@Composable
fun ThoughtRow(text: String, expandedByDefault: Boolean = false) {
    var open by remember { mutableStateOf(false) }
    val showFull = open || expandedByDefault
    Row(
        Modifier.fillMaxWidth().then(if (!expandedByDefault) Modifier.heightIn(min = 48.dp) else Modifier)
            .clip(RoundedCornerShape(8.dp))
            .clickable(enabled = !expandedByDefault) { open = !open }
            .padding(vertical = 8.dp, horizontal = 6.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Icon(Icons.think, null, Modifier.padding(top = 2.dp).size(15.dp), tint = LocalExtra.current.text3)
        Spacer(Modifier.width(8.dp))
        val body: @Composable () -> Unit = {
            Text(
                text, fontSize = 13.sp, lineHeight = 19.sp,
                color = if (showFull) LocalExtra.current.text2 else LocalExtra.current.text3,
                maxLines = if (showFull) Int.MAX_VALUE else 2, overflow = TextOverflow.Ellipsis,
            )
        }
        if (showFull) SelectionContainer { body() } else body()
    }
}

/** Elapsed time for a running tool, isolated so the tick only recomposes this text. */
@Composable
private fun ElapsedText(since: Double) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val now by produceState(System.currentTimeMillis(), since, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                val t = System.currentTimeMillis()
                value = t
                val s = maxOf(0L, (t / 1000.0 - since).toLong())
                delay(when {
                    s < 60L -> 1000L
                    s < 3600L -> 15_000L
                    else -> 60_000L
                })
            }
        }
    }
    Text(elapsed(since, now), fontSize = 13.sp, color = LocalExtra.current.text2, style = TNUM)
}

/** A group whose last call still runs: what it does and for how long, the command, and its last output lines. */
@Composable
fun LivePill(a: Item.Activity, vm: Seimei, live: JSONObject, open: Boolean, toggle: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val id = live.str("tool_id")
    val out = live.optJSONArray("output")?.let { o -> List(o.length()) { o.getString(it) } }.orEmpty()
    val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(cs.surfaceContainer).animateContentSize(sizeSpec)) {
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(onClick = toggle).padding(start = 6.dp, end = 12.dp, top = 4.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Loader(32.dp, contained = false)
            Spacer(Modifier.width(8.dp))
            Text(activityStepsLabel(a.steps, id), style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
            val since = live.optDouble("since", 0.0)
            if (since > 0) ElapsedText(since)
            Spacer(Modifier.width(6.dp))
            Icon(Icons.chev, null, Modifier.size(14.dp).then(if (open) Modifier.rotate(90f) else Modifier), tint = LocalExtra.current.text3)
        }
        Text(live.str("what"), style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
            modifier = Modifier.padding(start = 14.dp, end = 14.dp, bottom = 8.dp))
        if (out.isNotEmpty()) Text(out.joinToString("\n"), fontFamily = FontFamily.Monospace, fontSize = 11.sp, lineHeight = 16.sp,
            color = LocalExtra.current.text3, maxLines = 6, softWrap = false,
            modifier = Modifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, bottom = 8.dp).clip(RoundedCornerShape(12.dp))
                .background(cs.surface).sideScroll(rememberScrollState()).padding(horizontal = 10.dp, vertical = 7.dp))
        if (open) Column(Modifier.padding(start = 8.dp, end = 8.dp, bottom = 8.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            for (s in a.steps) when (s) {
                is ActivityStep.Tool -> CallRow(s.call)
                is ActivityStep.Thought -> ThoughtRow(s.text)
                is ActivityStep.WorkerNote -> EvLine(
                    s.worker.name,
                    if (s.worker.event == "done") " finished" else "",
                    modelLine(s.worker),
                    modifier = Modifier.fillMaxWidth(),
                    fill = true,
                ) { vm.openWorker(s.worker.worker) }
            }
        }
    }
}

@Composable
fun CallRow(c: Call) {
    var open by remember { mutableStateOf(false) }
    val expandable = c.command.isNotEmpty() || (!c.running && c.out.isNotEmpty())
    Column {
        Row(
            Modifier.fillMaxWidth().then(if (expandable) Modifier.heightIn(min = 48.dp) else Modifier)
                .clip(RoundedCornerShape(8.dp)).clickable(enabled = expandable) { open = !open }
                .padding(vertical = 8.dp, horizontal = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(if (c.name.startsWith("mcp__")) c.name.split("__").last() else c.name, fontWeight = FontWeight.SemiBold, fontSize = 13.sp,
                color = if (c.error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface)
            Spacer(Modifier.width(8.dp))
            Text(c.summary, fontFamily = FontFamily.Monospace, fontSize = 12.sp, color = LocalExtra.current.text3, maxLines = 1,
                overflow = TextOverflow.Ellipsis)
        }
        if (open && (c.command.isNotEmpty() || c.out.isNotEmpty())) Column(
            Modifier.fillMaxWidth().padding(bottom = 4.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            if (c.command.isNotEmpty()) SelectionContainer {
                Text("$ ${c.command}", fontFamily = FontFamily.Monospace, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.fillMaxWidth().heightIn(max = 280.dp).clip(RoundedCornerShape(10.dp))
                        .background(MaterialTheme.colorScheme.surfaceContainer)
                        .border(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.35f), RoundedCornerShape(10.dp))
                        .verticalScroll(rememberScrollState()).padding(10.dp))
            }
            if (c.out.isNotEmpty()) SelectionContainer {
                Text(c.out.take(4000), fontFamily = FontFamily.Monospace, fontSize = 12.sp, color = LocalExtra.current.text2,
                    modifier = Modifier.fillMaxWidth().heightIn(max = 280.dp).clip(RoundedCornerShape(10.dp))
                        .background(MaterialTheme.colorScheme.surfaceContainerLowest).verticalScroll(rememberScrollState()).padding(10.dp))
            }
        }
    }
}

// ---------- cards ----------

@Composable
fun Card(highlight: Boolean = false, corner: Dp = 28.dp, pad: Dp = 16.dp, content: @Composable () -> Unit) {
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(corner)).background(MaterialTheme.colorScheme.surfaceContainer)
            .then(if (highlight) Modifier.border(1.5.dp, MaterialTheme.colorScheme.primary, RoundedCornerShape(corner)) else Modifier)
            .padding(pad),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) { content() }
}

@Composable
fun CardHead(icon: androidx.compose.ui.graphics.vector.ImageVector, bg: Color, fg: Color, title: String, sub: String?, mono: Boolean = false, big: Boolean = false) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(if (big) 40.dp else 30.dp).clip(RoundedCornerShape(if (big) 12.dp else 10.dp)).background(bg), contentAlignment = Alignment.Center) {
            Icon(icon, null, Modifier.size(if (big) 20.dp else 18.dp), tint = fg)
        }
        Spacer(Modifier.width(if (big) 12.dp else 10.dp))
        Column(Modifier.weight(1f)) {
            // A heading, so TalkBack can jump from card to card.
            Text(title, Modifier.semantics { heading() }, fontWeight = FontWeight.SemiBold, fontSize = if (big) 16.sp else 14.sp,
                lineHeight = if (big) 21.sp else 18.sp)
            if (!sub.isNullOrEmpty()) Text(sub, fontSize = 12.sp, color = LocalExtra.current.text3, maxLines = 1, overflow = TextOverflow.Ellipsis,
                fontFamily = if (mono) FontFamily.Monospace else null)
        }
    }
}

val BAD_BG: Color @Composable get() = LocalTokens.current.errorContainer
val OK_BG: Color @Composable get() = LocalTokens.current.okContainer

/** Whose picture or file it is when not seimei's: a shikigami's line opens its page, a session's only names it. */
@Composable
fun Sharer(from: String, worker: String, what: String, vm: Seimei) {
    if (from.isEmpty()) return
    if (worker.isNotEmpty()) EvLine(from, " $what", "", modifier = Modifier.padding(bottom = 6.dp)) { vm.openWorker(worker) }
    else Text("$from $what", fontSize = 13.sp, color = LocalExtra.current.text3, modifier = Modifier.padding(bottom = 6.dp))
}

/** A quiet line naming a shikigami, one tap from its page: what seimei's own sentence above didn't say. */
@Composable
fun EvLine(name: String, rest: String, small: String, failed: Boolean = false, shape: Shape = RoundedCornerShape(12.dp),
    modifier: Modifier = Modifier, fill: Boolean = failed, open: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val fg = if (failed) cs.onErrorContainer else LocalExtra.current.text2
    Row(
        modifier.heightIn(min = 48.dp).clip(shape).background(if (failed) cs.errorContainer else cs.surfaceContainer).clickable(onClick = open)
            .padding(start = if (failed) 20.dp else 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val line = androidx.compose.ui.text.buildAnnotatedString {
            pushStyle(androidx.compose.ui.text.SpanStyle(color = if (failed) cs.onErrorContainer else cs.onSurface, fontWeight = FontWeight.Medium))
            append(name); pop()
            append(rest)
            if (small.isNotEmpty() && !failed) {
                pushStyle(androidx.compose.ui.text.SpanStyle(fontSize = 12.sp, color = LocalExtra.current.text3)); append("  $small"); pop()
            }
        }
        // A full-width line (a finished or failed shikigami) keeps its chevron at the end
        Column(if (fill) Modifier.weight(1f) else Modifier.weight(1f, fill = false)) {
            Text(line, fontSize = 14.sp, lineHeight = 20.sp, color = fg)
            if (failed && small.isNotEmpty()) Text(small, fontSize = 12.sp, lineHeight = 16.sp, color = fg.copy(alpha = .85f), modifier = Modifier.padding(top = 2.dp))
        }
        Spacer(Modifier.width(8.dp))
        Icon(Icons.chev, null, Modifier.size(20.dp), tint = if (failed) cs.onErrorContainer else LocalExtra.current.text3)
    }
}

/** The model as its product name ("opus" as "Opus"), then the effort. */
fun modelLine(w: Item.Worker) = listOf(w.model.replaceFirstChar { it.uppercase() }, w.effort).filter { it.isNotEmpty() }.joinToString(" ")

/** The first sentence of a failure, without its period. */
fun firstSentence(t: String) = t.lineSequence().firstOrNull { it.isNotBlank() }.orEmpty().trim().split(SENTENCE_SPLIT_RE).first().removeSuffix(".")

@Composable
fun HopCard(h: Item.Hop) {
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    var open by rememberSaveable(h.key) { mutableStateOf(false) }
    val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
    val preview = remember(h.text) { h.text.lineSequence().firstOrNull { it.isNotBlank() }.orEmpty().trim() }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(if (open) 20.dp else 24.dp)).background(cs.surfaceContainer)
            .animateContentSize(sizeSpec),
    ) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable { open = !open }.padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier.size(28.dp).clip(CircleShape)
                    .background(if (h.isChannel) cs.primaryContainer else cs.surfaceContainerHigh),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    if (h.isChannel) Icons.channel else Icons.peer,
                    null,
                    Modifier.size(16.dp),
                    tint = if (h.isChannel) cs.onPrimaryContainer else cs.primary,
                )
            }
            Spacer(Modifier.width(10.dp))
            Text(
                androidx.compose.ui.text.buildAnnotatedString {
                    pushStyle(androidx.compose.ui.text.SpanStyle(fontWeight = FontWeight.SemiBold, color = cs.onSurface)); append(h.from); pop()
                    pushStyle(androidx.compose.ui.text.SpanStyle(color = x.text3)); append(" → "); pop()
                    pushStyle(androidx.compose.ui.text.SpanStyle(fontWeight = FontWeight.SemiBold, color = if (h.isChannel) cs.primary else cs.onSurface)); append(h.to); pop()
                },
                Modifier.weight(1f),
                fontSize = 13.sp,
                lineHeight = 18.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (h.rotated) {
                Spacer(Modifier.width(6.dp))
                Text(
                    "rotated",
                    Modifier.clip(CircleShape).background(cs.surfaceContainerHigh).padding(horizontal = 8.dp, vertical = 2.dp),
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
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace, fontFeatureSettings = "tnum"),
                )
            }
            Spacer(Modifier.width(6.dp))
            Icon(Icons.expand, null, Modifier.size(18.dp).rotate(if (open) 180f else 0f), tint = x.text3)
        }
        if (!open && preview.isNotEmpty()) {
            Text(
                preview,
                Modifier.padding(start = 52.dp, end = 14.dp, bottom = 10.dp),
                fontSize = 13.sp,
                lineHeight = 18.sp,
                color = x.text3,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (open) {
            Column(Modifier.padding(start = 52.dp, end = 14.dp, bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (h.isChannel && h.recipients.isNotEmpty()) {
                    Text("To: ${h.recipients.joinToString(", ")}", fontSize = 12.sp, fontFamily = FontFamily.Monospace, color = x.text3)
                } else if (!h.isChannel && h.channel.isNotEmpty()) {
                    Text("via #${h.channel}", fontSize = 12.sp, fontFamily = FontFamily.Monospace, color = x.text3)
                }
                if (h.text.isNotEmpty()) Md(h.text, 14, x.text2)
            }
        }
    }
}

@Composable
fun WorkerCard(w: Item.Worker, vm: Seimei) {
    val open = { vm.openWorker(w.worker) }
    when (w.event) {
        "summoned" -> EvLine(w.name, "", modelLine(w), open = open)
        "failed" -> EvLine(w.name, " failed", firstSentence(w.text), failed = true, shape = RoundedCornerShape(28.dp), modifier = Modifier.fillMaxWidth(), open = open)
        "done" -> Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            EvLine(w.name, " finished", "", shape = RoundedCornerShape(28.dp, 28.dp, 4.dp, 4.dp), modifier = Modifier.fillMaxWidth(), fill = true, open = open)
            if (w.text.isNotEmpty()) Clipped(w.key, RoundedCornerShape(4.dp, 4.dp, 28.dp, 28.dp), MaterialTheme.colorScheme.surfaceContainer) {
                Md(w.text, 14, MaterialTheme.colorScheme.onSurface)
            }
        }
        else -> QuestionCard(w, open) { vm.workerSettle(w.worker) }
    }
}

/** A long body clips with a fade and "Show more": measured, since large text clips far below 400 characters. */
@Composable
fun Clipped(key: String, shape: Shape, bg: Color, content: @Composable () -> Unit) {
    val cs = MaterialTheme.colorScheme
    var open by rememberSaveable(key) { mutableStateOf(false) }
    var full by remember { mutableIntStateOf(0) }
    var shown by remember { mutableIntStateOf(0) }
    val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
    Column(Modifier.fillMaxWidth().clip(shape).background(bg).padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 14.dp)) {
        Box(Modifier.animateContentSize(sizeSpec).heightIn(max = if (open) 10_000.dp else 200.dp).clipToBounds().onSizeChanged { shown = it.height }) {
            Box(Modifier.wrapContentHeight(Alignment.Top, unbounded = true).onSizeChanged { full = it.height }) { content() }
            if (!open && full > shown) {
                val fade = remember(bg) { Brush.verticalGradient(listOf(Color.Transparent, bg)) }
                Box(Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(28.dp).background(fade))
            }
        }
        if (open || full > shown) {
            Text(if (open) "Show less" else "Show more", color = cs.primary, fontSize = 14.sp, fontWeight = FontWeight.Medium,
                modifier = Modifier.heightIn(min = 48.dp).clip(RoundedCornerShape(8.dp)).clickable { open = !open }.padding(vertical = 14.dp, horizontal = 4.dp))
        }
    }
}

/** A question: a decision, so the warm card, the asker's name as its title, the answer one tap away.
 * The check in its corner marks a stale one done; once settled, it folds to a few quiet lines. */
@Composable
fun QuestionCard(w: Item.Worker, open: () -> Unit, settle: () -> Unit) {
    val t = LocalTokens.current
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    val asked = w.settled != null
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(28.dp)).background(if (asked) cs.surfaceContainer else t.warnContainer)
            .clickable(onClick = open).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            ShapeTile(w.name, 40.dp, if (asked) cs.surfaceContainerHighest else t.warn) {
                Icon(Icons.question, null, Modifier.size(22.dp), tint = if (asked) x.text3 else t.onWarn)
            }
            Spacer(Modifier.width(12.dp))
            Text(w.name, fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold, color = if (asked) cs.onSurface else t.onWarnContainer,
                modifier = Modifier.weight(1f))
            val settled = w.settled
            if (settled != null) Text(settled, style = MaterialTheme.typography.labelMedium, color = x.text3)
            else IconButton(settle, Modifier.size(48.dp).offset(x = 8.dp)) {
                Icon(Icons.check, "Mark done", Modifier.size(20.dp), tint = t.onWarnContainer.copy(alpha = .7f))
            }
        }
        if (w.text.isNotEmpty()) {
            if (asked) Box(Modifier.heightIn(max = 60.dp).clipToBounds()) { Md(w.text, 14, x.text3) }
            else Md(w.text, 14, t.onWarnContainer)
        }
        if (w.settled == null) Button(
            open,
            Modifier.fillMaxWidth().heightIn(min = 48.dp),
            colors = ButtonDefaults.buttonColors(containerColor = t.warn, contentColor = t.onWarn),
        ) {
            Text("Answer", style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
        }
    }
}

val OUTCOME = mapOf("approved" to "Allowed", "denied" to "Denied", "expired" to "Timed out (denied)",
    "restart" to "Canceled (server restarted)", "cancelled" to "Canceled")

/** What a settled card says: the rule it allowed, the note sent with a deny, or that a chat message settled it. */
fun settledText(a: Item.Approval): String {
    val d = a.done
    val o = a.outcome ?: return ""
    val secret = a.secret
    if (secret != null) return when (o) {
        "approved" -> "Saved as ${secret.name}"
        "denied" -> "Refused"
        "expired" -> "Timed out"
        else -> OUTCOME[o] ?: o
    }
    // seimei's AskUserQuestion: what was answered, or that it was left
    if (a.action == "question") return when (o) {
        "approved" -> "Answered: " + (d?.chosen?.ifEmpty { null } ?: "“${d?.note.orEmpty()}”")
        "expired" -> "Timed out"
        "denied" -> if (d?.by == "chat") "Answered in chat" else "Skipped"
        else -> OUTCOME[o] ?: o
    }
    return when {
        o == "expired" && a.expires == 0.0 -> "Timed out (denied)"
        o == "approved" && d?.chosen == "Allow" -> "Allowed once"
        o == "approved" && d != null && d.chosen.isNotEmpty() -> when {
            d.chosen.startsWith("Always allow") -> "Always allowed" + d.chosen.removePrefix("Always allow")
            d.chosen.startsWith("Allow ") -> "Allowed " + d.chosen.removePrefix("Allow ")
            else -> d.chosen
        }
        o == "approved" && a.action == "plan" -> "Approved"
        o == "denied" && d?.by == "chat" -> "Denied (replied in chat)"
        o == "denied" && !d?.note.isNullOrEmpty() -> "Denied: “${d.note}”"
        else -> OUTCOME[o] ?: o
    }
}

/** A rule option: "Always allow `rule` in this project", marked when the rule lets it run anything. */
@Composable
fun optionText(o: Opt): androidx.compose.ui.text.AnnotatedString {
    val ex = LocalExtra.current
    val tk = LocalTokens.current
    val code = androidx.compose.ui.text.SpanStyle(fontFamily = FontFamily.Monospace,
        background = if (o.broad) tk.warn.copy(alpha = .2f).compositeOver(tk.warnContainer) else MaterialTheme.colorScheme.surfaceContainerHighest)
    val small = androidx.compose.ui.text.SpanStyle(color = if (o.broad) tk.onWarnContainer.copy(alpha = .85f) else ex.text3, fontSize = 12.sp)
    return androidx.compose.ui.text.buildAnnotatedString {
        if (o.kind == "rule" && o.rule.isNotEmpty()) {
            append(if (o.label.startsWith("Always")) "Always allow " else "Allow ")
            pushStyle(code); append(o.rule); pop()
            if (o.where.isNotEmpty()) { append(" "); pushStyle(small); append(o.where); pop() }
            if (o.broad) { append("  "); pushStyle(small.copy(color = tk.onWarnContainer, fontWeight = FontWeight.SemiBold)); append("Allows arbitrary commands"); pop() }
        } else if (o.where.isNotEmpty() && o.label.endsWith(o.where)) {
            append(o.label.dropLast(o.where.length).trim()); append(" ")
            pushStyle(small); append(o.where); pop()
        } else {
            append(o.label)
            // A question's option may explain itself
            if (o.kind == "choice" && o.where.isNotEmpty()) { append(" "); pushStyle(small); append(o.where); pop() }
        }
    }
}

/** An edit's detail: the path, a blank line, then a diff (- and + lines) or the new file. */
@Composable
fun diffText(detail: String): androidx.compose.ui.text.AnnotatedString {
    val ex = LocalExtra.current
    val err = MaterialTheme.colorScheme.error
    val lines = detail.split('\n')
    val rest = lines.drop(1).let { if (it.firstOrNull() == "") it.drop(1) else it }
    return androidx.compose.ui.text.buildAnnotatedString {
        pushStyle(androidx.compose.ui.text.SpanStyle(color = ex.text3)); append(home(lines[0])); pop()
        for (l in rest) {
            append("\n")
            when {
                l.startsWith("-") -> { pushStyle(androidx.compose.ui.text.SpanStyle(color = err, background = BAD_BG)); append(l); pop() }
                l.startsWith("+") -> { pushStyle(androidx.compose.ui.text.SpanStyle(color = ex.ok, background = OK_BG)); append(l); pop() }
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
    var sent by remember(a.aid) { mutableStateOf(false) }
    var noting by remember(a.aid) { mutableStateOf(false) }
    var note by remember(a.aid) { mutableStateOf("") }
    // seimei's AskUserQuestion: the options are the answers, the note writes one, Skip leaves it
    val question = a.action == "question"
    // A permission card carries the agent's choices; a card of seimei's own tools is Approve/Deny.
    val perm = a.options.isNotEmpty()
    // The subtitle names what it touches, not the title again: the session a command names, the file an edit writes.
    val sub = when {
        perm -> a.sub.ifEmpty { if (a.action == "edit") home(a.detail.substringBefore('\n')).substringAfterLast('/') else "" }
        a.action == "edit" -> home(a.detail.substringBefore('\n'))
        a.action == "command" -> a.detail.split(CMD_WORD_RE).toSet().let { words ->
            vm.sessions.firstOrNull { it.str("name").isNotEmpty() && it.str("name") in words }
                ?.let { s -> "session ${s.str("name")}" + s.str("project").let { if (it.isEmpty()) "" else ", $it" } }
        }
        a.action == "browser" -> "Browser action"
        a.action == "desktop" -> "Desktop action"
        else -> null
    }
    val (bg, fg) = when (a.outcome) {
        null -> cs.primaryContainer to cs.onPrimaryContainer
        "approved" -> OK_BG to LocalExtra.current.ok
        "denied", "expired" -> BAD_BG to cs.error
        else -> cs.surfaceContainerHigh to LocalExtra.current.text3
    }
    // Which button was tapped, and whether the answer took over 200 ms: that button then shows it is on its way.
    var tapped by remember(a.aid) { mutableStateOf("") }
    val slow by produceState(false, sent) {
        value = false
        if (sent) {
            delay(200)
            value = true
        }
    }
    val haptic = LocalHapticFeedback.current
    fun answer(approve: Boolean, option: String?, note: String? = null, key: String = option ?: "") {
        if (sent) return
        sent = true
        tapped = key
        // Confirm once the server took the answer, Reject when it didn't go through; nothing on the tap
        vm.decide(a.aid, approve, option, note, landed = { ok ->
            haptic.performHapticFeedback(if (ok) HapticFeedbackType.Confirm else HapticFeedbackType.Reject)
        }) { sent = false }
    }
    @Composable
    fun Label(key: String, text: String) = BusyLabel(text, slow && tapped == key)
    // While an answer is on its way the tapped control keeps its colours and the rest are held at .38
    fun held(key: String) = Modifier.alpha(if (sent && tapped != key) .38f else 1f)
    val actor = a.who.let { if (it.isEmpty() || it == "seimei") vm.brand else it }
    val who = if (a.subagent) "$actor's subagent" else actor
    // An answered question keeps only the question and the answer.
    val brief = question && a.outcome != null
    Card(highlight = a.outcome == null, corner = 28.dp, pad = 16.dp) {
        if (!brief) CardHead(if (a.action == "plan") PLAN else if (question) Icons.question else Icons.lock, bg, fg,
            if (question) "$who asked a question" else "$who wants to ${a.target}", sub, big = true)
        val box = Modifier.fillMaxWidth().heightIn(max = if (a.outcome == null) 220.dp else 80.dp)
        if (perm && a.action == "plan") {
            Box(box.verticalScroll(rememberScrollState())) { Md(a.detail, 14, if (a.outcome == null) cs.onSurface else LocalExtra.current.text2) }
        } else if (brief) {
            Text(mdInline(a.detail), style = MaterialTheme.typography.bodyMedium, color = LocalExtra.current.text2)
        } else {
            val mono = !question
            val isDiff = perm && a.action == "edit"
            val text = when {
                isDiff -> diffText(a.detail)
                question -> mdInline(a.detail)
                else -> androidx.compose.ui.text.AnnotatedString(a.detail)
            }
            Text(
                text, style = MaterialTheme.typography.bodySmall.copy(fontFamily = if (mono) FontFamily.Monospace else null),
                color = if (a.outcome == null) cs.onSurface else LocalExtra.current.text2,
                softWrap = !isDiff,
                maxLines = if (a.outcome == null) Int.MAX_VALUE else 3, overflow = TextOverflow.Ellipsis,
                modifier = box
                    .clip(RoundedCornerShape(12.dp)).background(cs.surface).padding(horizontal = 10.dp, vertical = 8.dp)
                    .verticalScroll(rememberScrollState())
                    .then(if (isDiff) Modifier.sideScroll(rememberScrollState()) else Modifier),
            )
        }
        val once = a.options.firstOrNull { it.id == "once" }
        val deny = a.options.firstOrNull { it.id == "deny" }
        val extra = a.options.filter { it.id != "once" && it.id != "deny" }
        if (a.outcome == null && extra.isNotEmpty() && !noting) {
            // Optical inner corners inside 28dp card with 16dp pad: 12dp outer, 4dp inner.
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                for ((n, o) in extra.withIndex()) {
                    val top = if (n == 0) 12.dp else 4.dp
                    val bottom = if (n == extra.lastIndex) 12.dp else 4.dp
                    val t = LocalTokens.current
                    Row(
                        held(o.id).fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(top, top, bottom, bottom))
                            .background(if (o.broad) t.warnContainer else cs.surfaceContainerHigh)
                            .clickable { answer(true, o.id) }.padding(horizontal = 16.dp, vertical = 13.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        if (o.broad) {
                            Icon(Icons.fail, "Warning", Modifier.size(18.dp), tint = t.onWarnContainer)
                            Spacer(Modifier.width(10.dp))
                        }
                        Text(optionText(o), style = MaterialTheme.typography.bodyMedium, color = if (o.broad) t.onWarnContainer else cs.onSurface)
                    }
                }
            }
        }
        if (a.outcome == null && noting) {
            // The note goes to the agent with a deny, like the note the agent's own terminal prompt takes.
            val focus = remember { FocusRequester() }
            LaunchedEffect(Unit) { focus.requestFocus() }
            TextField(note, { note = it }, Modifier.fillMaxWidth().focusRequester(focus), placeholder = { Text(if (question) "Answer ${a.who}" else "Note for ${a.who}") }, minLines = 2, maxLines = 5,
                shape = RoundedCornerShape(12.dp), colors = fieldColors())
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (a.outcome != null) {
                val outcomeColor = when (a.outcome) {
                    "approved" -> LocalExtra.current.ok
                    "denied", "expired" -> cs.error
                    else -> LocalExtra.current.text3
                }
                Text(settledText(a), style = if (brief) MaterialTheme.typography.bodyMedium else MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium, color = outcomeColor,
                    modifier = Modifier.weight(1f).padding(vertical = if (brief) 0.dp else 10.dp))
            } else if (noting) {
                Spacer(Modifier.weight(1f))
                TextButton({ noting = false }, enabled = !sent) { Text("Cancel") }
                Spacer(Modifier.width(4.dp))
                Button({ if (question) answer(true, "other", note.trim(), "note") else answer(false, "deny", note.trim(), "note") }, enabled = !sent) {
                    Label("note", if (question) "Answer" else if (a.action == "plan") "Keep planning" else "Deny with note")
                }
            } else {
                // The auto-deny line is hidden while the card waits: the buttons say it waits
                // A full-width group: the main action largest and on the thumb side
                if (perm) FilledTonalIconButton({ if (!sent) noting = true }, Modifier.size(52.dp).then(held("pen"))) {
                    Icon(PEN, if (question) "Write an answer" else "Add a note", Modifier.size(20.dp))
                }
                if (perm) Spacer(Modifier.width(8.dp))
                // Under the finger a button takes 12 corners and widens while the other gives way (final.css, the fast spring)
                val denyPress = remember { MutableInteractionSource() }
                val allowPress = remember { MutableInteractionSource() }
                val denyDown by denyPress.collectIsPressedAsState()
                val allowDown by allowPress.collectIsPressedAsState()
                val still = reducedMotion()
                val fast = if (still) snap<Float>() else ExpressiveMotion.fastSpatial()
                val cornerSpec = if (still) snap<Dp>() else ExpressiveMotion.fastSpatial()
                val denyW by animateFloatAsState(if (allowDown) .8f else if (denyDown) 1.3f else 1f, fast, label = "denyW")
                val allowW by animateFloatAsState(if (allowDown) 1.9f else if (denyDown) 1.1f else 1.4f, fast, label = "allowW")
                val denyR by animateDpAsState(if (denyDown) 12.dp else 26.dp, cornerSpec, label = "denyR")
                val allowR by animateDpAsState(if (allowDown) 12.dp else 26.dp, cornerSpec, label = "allowR")
                FilledTonalButton({ answer(false, if (perm) "deny" else null, key = "deny") }, Modifier.weight(denyW).heightIn(min = 52.dp).then(held("deny")),
                    shape = RoundedCornerShape(denyR), interactionSource = denyPress) {
                    Label("deny", deny?.label ?: "Deny")
                }
                if (!question) {
                    Spacer(Modifier.width(8.dp))
                    Button({ answer(true, if (perm) "once" else null, key = "once") }, Modifier.weight(allowW).heightIn(min = 52.dp).then(held("once")),
                        shape = RoundedCornerShape(allowR), interactionSource = allowPress) {
                        Icon(Icons.check, null, Modifier.size(20.dp).alpha(if (slow && tapped == "once") 0f else 1f))
                        Spacer(Modifier.width(8.dp))
                        Label("once", once?.label ?: "Allow")
                    }
                }
            }
        }
    }
}

/** Secret cards waiting on each window: while at least one is open, FLAG_SECURE keeps clear values out of screenshots and recents. */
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
                } else {
                    secureCards[window] = next
                }
            }
        }
    }
}

private tailrec fun Context.activity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.activity()
    else -> null
}

/** A secret card: the value is typed here and goes in its own POST, never into the chat; Refuse denies the card. */
@Composable
fun SecretCard(a: Item.Approval, s: Secret, vm: Seimei) {
    val cs = MaterialTheme.colorScheme
    val ex = LocalExtra.current
    val tk = LocalTokens.current
    var value by remember(a.aid) { mutableStateOf("") }
    var sent by remember(a.aid) { mutableStateOf("") }
    var error by remember(a.aid) { mutableStateOf("") }
    val haptic = LocalHapticFeedback.current
    // Settled anywhere, the card lets go of what was typed
    LaunchedEffect(a.outcome) { if (a.outcome != null) value = "" }
    SecureWhile(a.outcome == null)
    val (bg, fg) = when (a.outcome) {
        null -> cs.primaryContainer to cs.onPrimaryContainer
        "approved" -> OK_BG to ex.ok
        else -> BAD_BG to cs.error
    }
    // The server's reason when it refused the value (empty, too long, a line break in one line); the card stays open.
    fun landed(err: String?) {
        sent = ""
        if (err == null) value = "" else error = err
        haptic.performHapticFeedback(if (err == null) HapticFeedbackType.Confirm else HapticFeedbackType.Reject)
    }
    fun give() {
        if (sent.isNotEmpty() || value.isBlank()) return
        sent = "give"
        error = ""
        vm.giveSecret(a.aid, value, ::landed)
    }
    val actor = a.who.let { if (it.isEmpty() || it == "seimei") vm.brand else it }
    Card(highlight = a.outcome == null, corner = 28.dp, pad = 16.dp) {
        CardHead(Icons.key, bg, fg, "$actor requested a secret", "saved as ${s.name}", big = true)
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(mdInline(s.label), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = if (a.outcome == null) cs.onSurface else ex.text2)
            if (a.outcome == null) {
                Text(mdInline(s.reason), style = MaterialTheme.typography.bodySmall, color = ex.text2)
                if (s.replaces) Text(
                    "Replaces the existing secret saved as ${s.name}.",
                    style = MaterialTheme.typography.labelMedium,
                    color = tk.onWarnContainer,
                    modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(tk.warnContainer)
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                )
            }
        }
        if (a.outcome == null) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                // A password field, or a box of many lines for a key; the keyboard learns nothing and suggests nothing.
                TextField(value, { value = it; error = "" }, Modifier.fillMaxWidth(),
                    placeholder = { Text(if (s.multiline) "Paste secret" else "Enter or paste secret") },
                    singleLine = !s.multiline, minLines = if (s.multiline) 3 else 1, maxLines = if (s.multiline) 6 else 1,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    visualTransformation = if (s.multiline) VisualTransformation.None else PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false,
                        imeAction = if (s.multiline) ImeAction.Default else ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { give() }),
                    shape = RoundedCornerShape(12.dp), colors = fieldColors())
                Text(error.ifEmpty { "Stored in a private file on the server and never posted to chat." }, style = MaterialTheme.typography.labelMedium,
                    color = if (error.isEmpty()) ex.text3 else cs.error, modifier = Modifier.padding(horizontal = 4.dp))
            }
            val refPress = remember { MutableInteractionSource() }
            val givePress = remember { MutableInteractionSource() }
            val refDown by refPress.collectIsPressedAsState()
            val giveDown by givePress.collectIsPressedAsState()
            val cornerSpec = if (reducedMotion()) snap<Dp>() else ExpressiveMotion.fastSpatial()
            val refR by animateDpAsState(if (refDown) 12.dp else 26.dp, cornerSpec, label = "refR")
            val giveR by animateDpAsState(if (giveDown) 12.dp else 26.dp, cornerSpec, label = "giveR")
            Row(verticalAlignment = Alignment.CenterVertically) {
                FilledTonalButton({
                    if (sent.isEmpty()) {
                        sent = "refuse"
                        vm.decide(a.aid, false, landed = { ok -> haptic.performHapticFeedback(if (ok) HapticFeedbackType.Confirm else HapticFeedbackType.Reject) }) { sent = "" }
                    }
                }, Modifier.weight(1f).heightIn(min = 52.dp).alpha(if (sent == "give") .38f else 1f),
                    shape = RoundedCornerShape(refR), interactionSource = refPress) {
                    BusyLabel("Refuse", sent == "refuse")
                }
                Spacer(Modifier.width(8.dp))
                Button(::give, Modifier.weight(1.4f).heightIn(min = 52.dp).alpha(if (sent == "refuse") .38f else 1f),
                    enabled = value.isNotBlank() || sent == "give",
                    shape = RoundedCornerShape(giveR), interactionSource = givePress) {
                    Icon(Icons.check, null, Modifier.size(20.dp).alpha(if (sent == "give") 0f else 1f))
                    Spacer(Modifier.width(8.dp))
                    BusyLabel("Save", sent == "give")
                }
            }
        } else {
            Text(settledText(a), style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.Medium,
                color = if (a.outcome == "approved") ex.ok else cs.error, modifier = Modifier.padding(vertical = 10.dp))
        }
    }
}

// ---------- pictures ----------

@Composable
fun GifBadge(modifier: Modifier = Modifier) {
    Text(
        "GIF",
        color = Color.White,
        fontSize = 10.sp,
        fontWeight = FontWeight.SemiBold,
        modifier = modifier.clip(RoundedCornerShape(6.dp)).background(Color.Black.copy(alpha = .65f))
            .padding(horizontal = 5.dp, vertical = 1.dp),
    )
}

@Composable
fun Picture(vm: Seimei, name: String, modifier: Modifier, crop: Boolean = false, ratio: Float? = null) {
    val bmp by produceState<ImageBitmap?>(null, name) { value = vm.image(name) }
    val b = bmp
    val gif = name.endsWith(".gif", ignoreCase = true)
    val r = if (b != null && b.height > 0) b.width.toFloat() / b.height else (ratio ?: (4f / 3f))
    val fitRatio = if (crop) Modifier else Modifier.aspectRatio(r, matchHeightConstraintsFirst = r < 1f)
    if (b == null) Box(modifier.then(fitRatio).background(MaterialTheme.colorScheme.surfaceContainerHigh))
    else Box(modifier.then(fitRatio)) {
        Image(b, "Image, tap to open", Modifier.fillMaxSize(), contentScale = if (crop) ContentScale.Crop else ContentScale.Fit)
        if (gif) GifBadge(Modifier.align(Alignment.BottomStart).padding(6.dp))
    }
}

/** A picture full screen: the thumbnail at once, the original once loaded; Save puts the original in Pictures/seimei.
 * Pinch or double-tap to zoom, drag to look around, tap to close when not zoomed. */
@Composable
fun Zoom(vm: Seimei, name: String, close: () -> Unit) {
    val thumb by produceState<ImageBitmap?>(null, name) { value = vm.image(name) }
    val full by produceState<ImageBitmap?>(null, name) { value = vm.image(name, full = true) }
    val b = full ?: thumb
    var scale by remember { mutableFloatStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }
    var size by remember { mutableStateOf(IntSize.Zero) }
    // Keeps the zoomed picture over the screen: no dragging it off into the black.
    fun clamp(o: Offset, s: Float) = Offset(
        o.x.coerceIn(-size.width * (s - 1) / 2, size.width * (s - 1) / 2),
        o.y.coerceIn(-size.height * (s - 1) / 2, size.height * (s - 1) / 2),
    )
    Dialog(close, DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Box(
            Modifier.fillMaxSize().background(Color.Black).onSizeChanged { size = it }
                .pointerInput(Unit) {
                    detectTapGestures(onTap = { if (scale == 1f) close() }, onDoubleTap = { p ->
                        if (scale > 1f) {
                            scale = 1f
                            offset = Offset.Zero
                        } else {
                            scale = 2.5f
                            offset = clamp((Offset(size.width / 2f, size.height / 2f) - p) * 1.5f, 2.5f)
                        }
                    })
                }
                .pointerInput(Unit) {
                    detectTransformGestures { _, pan, zoom, _ ->
                        scale = (scale * zoom).coerceIn(1f, 8f)
                        offset = if (scale == 1f) Offset.Zero else clamp(offset + pan, scale)
                    }
                },
            contentAlignment = Alignment.Center,
        ) {
            if (b == null) Loader(40.dp, contained = false, color = Color.White)
            else Image(b, null, Modifier.fillMaxSize().graphicsLayer {
                scaleX = scale
                scaleY = scale
                translationX = offset.x
                translationY = offset.y
            }, contentScale = ContentScale.Fit)
            Row(Modifier.align(Alignment.TopEnd).statusBarsPadding().padding(8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val saving = name in vm.picturesSaving
                val saved = name in vm.picturesSaved
                FilledTonalIconButton({ vm.savePicture(name) }, enabled = !saving && !saved) {
                    when {
                        saving -> Loader(20.dp, contained = false, color = MaterialTheme.colorScheme.onSecondaryContainer)
                        saved -> Icon(Icons.check, "Saved to Pictures/seimei", Modifier.size(20.dp))
                        else -> Icon(Icons.download, "Download original", Modifier.size(20.dp))
                    }
                }
                FilledTonalIconButton(close) { Icon(Icons.close, "Close", Modifier.size(20.dp)) }
            }
        }
    }
}

// ---------- unified composer bar (shared by Chat and Agent/Thread pages) ----------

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
    onReceiveContent: (List<android.net.Uri>, String?, Any?) -> Unit,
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
        if (attachments.isNotEmpty()) Row(Modifier.padding(bottom = 8.dp).sideScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (a in attachments) Box(Modifier.clip(RoundedCornerShape(12.dp))) {
                when (a) {
                    is Attachment.Photo -> Box(Modifier.size(64.dp)) {
                        Image(a.preview, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
                        if (a.gif) GifBadge(Modifier.align(Alignment.BottomStart).padding(4.dp))
                    }
                    is Attachment.Doc -> {
                        val preview = a.preview
                        if (preview != null) Box(Modifier.size(64.dp), contentAlignment = Alignment.Center) {
                            Image(preview, a.name, Modifier.fillMaxSize().alpha(if (a.uploading) .55f else 1f), contentScale = ContentScale.Crop)
                            if (a.uploading) Loader(20.dp, contained = false)
                            if (a.gif) GifBadge(Modifier.align(Alignment.BottomStart).padding(4.dp))
                        } else Row(
                            Modifier.height(64.dp).widthIn(max = 200.dp).background(cs.surfaceContainerHigh).padding(start = 12.dp, end = 30.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            if (a.uploading) Loader(20.dp, contained = false)
                            else Icon(Icons.doc, null, Modifier.size(20.dp), tint = LocalExtra.current.text2)
                            Spacer(Modifier.width(8.dp))
                            Text(a.name, style = MaterialTheme.typography.bodySmall, color = LocalExtra.current.text2, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        }
                    }
                }
                Box(Modifier.align(Alignment.TopEnd).size(48.dp).clip(RoundedCornerShape(topEnd = 12.dp, bottomStart = 12.dp))
                    .clickable { onDetach(a) }, contentAlignment = Alignment.TopEnd) {
                    Box(Modifier.padding(2.dp).size(22.dp).clip(CircleShape).background(Color.Black.copy(alpha = .6f)), contentAlignment = Alignment.Center) {
                        Icon(Icons.close, "Remove", Modifier.size(12.dp), tint = Color.White)
                    }
                }
            }
        }
        Row(verticalAlignment = Alignment.Bottom) {
            if (d.state == Dictation.State.RECORDING && d.target == target) RecordingBar(d, draft, Modifier.weight(1f))
            else Row(Modifier.weight(1f).heightIn(min = 52.dp).clip(RoundedCornerShape(26.dp)).background(cs.surfaceContainerHigh),
                verticalAlignment = Alignment.Bottom) {
                Box(Modifier.padding(start = 4.dp, bottom = 2.dp)) {
                    IconButton({ menu = true }, Modifier.size(48.dp), enabled = enabled) { Icon(Icons.attach, "Attach", Modifier.size(22.dp), tint = x.text3) }
                    DropdownMenu(menu, { menu = false }) {
                        DropdownMenuItem({ Text("Photos") }, { menu = false; onPickPhotos() }, leadingIcon = { Icon(Icons.photo, null) })
                        DropdownMenuItem({ Text("Files") }, { menu = false; onPickFiles() }, leadingIcon = { Icon(Icons.doc, null) })
                    }
                }
                DraftField(draft, onDraft, hint, target, d,
                    Modifier.weight(1f).padding(start = 8.dp, end = if (vm.asrOn) 0.dp else 16.dp, top = 15.dp, bottom = 15.dp),
                    maxLines = maxLines, enabled = enabled, focus = focus, onReceiveContent = onReceiveContent)
                if (vm.asrOn) MicSlot(d, target, enabled = enabled) { vm.asrHint(asrChat, draft) }
            }
            Spacer(Modifier.width(8.dp))
            if (running && !typing) {
                Box(Modifier.size(52.dp).clip(RoundedCornerShape(16.dp))
                    .background(if (stopping) cs.onSurface.copy(alpha = .12f) else cs.primaryContainer)
                    .clickable(enabled = !stopping, onClickLabel = if (stopping) "Stopping" else "Stop", onClick = onStop)
                    .semantics { contentDescription = if (stopping) "Stopping" else "Stop" },
                    contentAlignment = Alignment.Center) {
                    Box(Modifier.size(16.dp).clip(RoundedCornerShape(4.dp))
                        .background(if (stopping) cs.onSurface.copy(alpha = .38f) else cs.onPrimaryContainer))
                }
            } else {
                FilledIconButton(onSend, Modifier.size(52.dp), enabled = typing && enabled, colors = IconButtonDefaults.filledIconButtonColors()) {
                    Icon(Icons.send, "Send", Modifier.size(20.dp))
                }
            }
        }
    }
}

@Composable
fun Composer(vm: Seimei) {
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(Seimei.MAX_IMAGES)) { vm.attach(it) }
    val pickFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { vm.attachFiles(it) }
    val cs = MaterialTheme.colorScheme
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    var stopping by remember { mutableStateOf(false) }
    LaunchedEffect(vm.busy) { if (!vm.busy) stopping = false }
    LaunchedEffect(stopping) { if (stopping) { delay(3000); stopping = false } }
    LaunchedEffect(vm.focusComposer) {
        if (vm.focusComposer) {
            vm.focusComposer = false
            focus.requestFocus()
            keyboard?.show()
        }
    }
    ComposerBar(
        vm = vm, draft = vm.draft, onDraft = vm::edit, hint = "Message ${vm.brand}", target = "chat", asrChat = "seimei",
        attachments = vm.attachments, onDetach = vm::detach,
        onPickPhotos = { pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
        onPickFiles = { pickFiles.launch(arrayOf("*/*")) },
        onReceiveContent = vm::attachFromKeyboard, onSend = vm::send,
        running = vm.busy, stopping = stopping,
        onStop = { stopping = true; vm.interrupt { stopping = false } },
        focus = focus,
        modifier = Modifier.padding(start = 12.dp, end = 12.dp, top = 10.dp, bottom = 2.dp),
        topSlot = vm.replyTo?.let { (_, text) ->
            {
                Row(
                    Modifier.fillMaxWidth().padding(bottom = 8.dp).clip(RoundedCornerShape(16.dp)).background(cs.surfaceContainerHigh)
                        .padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.reply, null, Modifier.size(16.dp), tint = LocalExtra.current.text2)
                    Spacer(Modifier.width(8.dp))
                    Text("Replying to: ${text.replace(WHITESPACE_RE, " ").trim()}", Modifier.weight(1f), style = MaterialTheme.typography.bodySmall,
                        color = LocalExtra.current.text2, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    IconButton(vm::cancelReply, Modifier.size(48.dp)) { Icon(Icons.close, "Cancel reply", Modifier.size(16.dp)) }
                }
            }
        },
    )
}
