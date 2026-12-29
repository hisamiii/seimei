package com.hisamiowo.seimei

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.indication
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.wear.compose.foundation.pager.HorizontalPager
import androidx.wear.compose.foundation.pager.rememberPagerState
import androidx.wear.compose.material3.CircularProgressIndicator
import androidx.wear.compose.material3.HorizontalPageIndicator
import androidx.wear.compose.material3.HorizontalPagerScaffold
import androidx.wear.compose.material3.MaterialTheme
import androidx.wear.compose.material3.ScreenScaffold
import androidx.wear.compose.material3.ScrollIndicator
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

// Layout constants sized relative to round watch screens while keeping composer and rim text clear.
val PILL_BOTTOM = 38.dp
val LOG_TOP = 31.dp

/** The chat (page 0) and the trajectory (page 1), side by side on Wear M3E HorizontalPagerScaffold. */
@Composable
fun Home(vm: Model) {
    val pager = rememberPagerState(initialPage = vm.homePage) { 2 }
    val scope = rememberCoroutineScope()
    var goto by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(pager) { snapshotFlow { pager.currentPage }.collect { vm.pageShown(it) } }
    LaunchedEffect(vm.homePage) { if (pager.currentPage != vm.homePage) pager.animateScrollToPage(vm.homePage) }
    HorizontalPagerScaffold(
        pagerState = pager,
        pageIndicator = {
            // Sits above the bottom rim usage arc with clean clearance below the composer.
            HorizontalPageIndicator(
                pagerState = pager,
                modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 22.dp),
            )
        },
    ) {
        HorizontalPager(state = pager, modifier = Modifier.fillMaxSize(), beyondViewportPageCount = 0) { p ->
            if (p == 0) ChatPage(vm, pager.currentPage == 0) { key ->
                goto = key
                scope.launch { pager.animateScrollToPage(1) }
            } else TrajectoryPage(vm, pager.currentPage == 1, goto) { goto = null }
        }
    }
}

/** A header that scrolls away with the content and comes back as soon as the list moves back toward its start. */
class Lift(shown: Boolean, private val h: Float) : NestedScrollConnection {
    var offset by mutableFloatStateOf(if (shown) 0f else -h)

    override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
        offset = (offset + available.y).coerceIn(-h, 0f)
        return Offset.Zero
    }

    fun fraction() = 1f + offset / h
}

@Composable
fun rememberLift(shown: Boolean): Lift {
    val h = with(LocalDensity.current) { 40.dp.toPx() }
    return remember { Lift(shown, h) }
}

/** The header row: the menu (with a numeric badge when something waits), and the title. */
@Composable
fun BoxScope.Header(vm: Model, lift: Lift, title: @Composable () -> Unit) {
    val t = LocalT.current
    val visible by remember(lift) { derivedStateOf { lift.fraction() > 0f } }
    if (!visible) return
    val clickable by remember(lift) { derivedStateOf { lift.fraction() > .5f } }
    val fade = remember(t.surface) { Brush.verticalGradient(0f to t.surface, .8f to t.surface, 1f to t.surface.copy(alpha = 0f)) }
    Box(
        Modifier.align(Alignment.TopCenter).fillMaxWidth().height(LOG_TOP + 40.dp)
            .graphicsLayer { alpha = lift.fraction() }
            .background(fade),
    )
    val count = newsCount(vm)
    Row(
        Modifier.align(Alignment.TopCenter).padding(top = LOG_TOP - 6.dp)
            .graphicsLayer {
                val f = lift.fraction()
                alpha = f
                translationY = (-12).dp.toPx() * (1f - f)
            }
            .heightIn(min = 48.dp)
            .clip(CircleShape).clickable(enabled = clickable) { vm.push(Screen.Drawer) }.padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ico(Icons.menu, 18.dp, if (count > 0) t.primary else t.text, desc = if (count > 0) "Menu, $count waiting" else "Menu")
        title()
        if (count > 0) CountBadge(count)
    }
}

/** Total waiting items shown on the menu badge: unread threads and agents asking. */
fun newsCount(vm: Model): Int = vm.threads.sumOf { maxOf(0, it.optInt("unread")) } + vm.agents().count { it.state == "ask" }

/** A log that ends at the bottom (the newest last), cut and faded under the clock; [room] keeps its oldest row clear of the header. */
@Composable
fun Log(
    state: LazyListState, lift: Lift, modifier: Modifier = Modifier, room: Dp = 12.dp, bottom: Dp = 8.dp, active: Boolean = true,
    content: androidx.compose.foundation.lazy.LazyListScope.() -> Unit,
) {
    LazyColumn(
        modifier.padding(top = LOG_TOP).fillMaxWidth(0.84f).fillMaxHeight().nestedScroll(lift).fadeEdges(17.dp).crown(state, reverse = true, active = active),
        state = state, reverseLayout = true, verticalArrangement = Arrangement.spacedBy(6.dp),
        contentPadding = PaddingValues(top = room, bottom = bottom), content = content,
    )
}

@Composable
fun ChatPage(vm: Model, active: Boolean, onFold: (String) -> Unit) {
    val t = LocalT.current
    val list = rememberLazyListState()
    val lift = rememberLift(false)
    val rows = remember(vm.items) { compactChatItems(vm.items).asReversed() }
    val liveHere by remember { derivedStateOf { vm.live.isNotEmpty() && vm.liveLane == "c" } }
    val liveSplit = if (liveHere && vm.liveRe > 0L) {
        val uIdx = rows.indexOfLast { it is Item.Msg && it.role == "user" && eventIdOf(it) > vm.liveRe }
        when {
            uIdx >= 0 -> (uIdx + 1).coerceIn(0, rows.size)
            vm.pending.isNotEmpty() -> 0
            else -> -1
        }
    } else -1
    val baseLead = (if (liveHere && liveSplit < 0) 1 else 0) + vm.pending.size
    val newest = rows.firstOrNull()
    val follow = rememberFollow(list, if (liveHere) "live" else vm.pending.lastOrNull()?.cid ?: newest?.key, vm.sent,
        force = newest is Item.Approval && newest.outcome == null)
    val open = openCard(rows)
    val openIdx = if (open >= 0) baseLead + open + (if (liveSplit in 0..open) 1 else 0) else -1
    ScreenScaffold(scrollState = list, scrollIndicator = { ScrollIndicator(list, Modifier.align(Alignment.CenterEnd)) }) { _ ->
        Box(Modifier.fillMaxSize()) {
            Column(Modifier.fillMaxSize().padding(bottom = PILL_BOTTOM), horizontalAlignment = Alignment.CenterHorizontally) {
                Box(Modifier.weight(1f), contentAlignment = Alignment.Center) {
                    Log(list, lift, active = active) {
                        if (liveHere && liveSplit < 0) item("live") { Md(vm.live) }
                        items(vm.pending.reversed(), key = { "p" + it.cid }) { p ->
                            Bubble(p.text, dim = !p.failed, failed = p.failed, onClick = if (p.failed) ({ vm.retrySend(p) }) else null)
                        }
                        if (liveSplit >= 0) {
                            items(rows.subList(0, liveSplit), key = { it.key }, contentType = { it::class }) { ItemRow(it, vm, "c", onFold) }
                            item("live") { Md(vm.live) }
                            items(rows.subList(liveSplit, rows.size), key = { it.key }, contentType = { it::class }) { ItemRow(it, vm, "c", onFold) }
                        } else {
                            items(rows, key = { it.key }, contentType = { it::class }) { ItemRow(it, vm, "c", onFold) }
                        }
                    }
                    JumpDown(list, follow, openIdx)
                }
                Gap(4.dp)
                val call = CallService.call
                if (call != null) CallBar(call, vm)
                else Composer(vm.draft, vm::edit, "Message ${vm.brand}", "chat", vm, onSend = vm::send, autoDictate = vm.dictateNow, talk = true, autoCall = vm.callNow)
            }
            Header(vm, lift) { T(vm.brand, size = TITLE, weight = FontWeight.Medium, lines = 1) }
            if (!vm.online && vm.items.isEmpty()) T("Connecting…", Modifier.align(Alignment.Center), SMALL, t.text3)
        }
    }
}

@Composable
fun TrajectoryPage(vm: Model, active: Boolean, goto: String?, done: () -> Unit) {
    val list = rememberLazyListState()
    val lift = rememberLift(true)
    val rows = vm.trail.asReversed()
    LaunchedEffect(goto, rows.size) {
        if (goto == null) return@LaunchedEffect
        val i = rows.indexOfFirst { it.key == goto || it.key == "g$goto" }
        if (i >= 0) list.scrollToItem(i)
        done()
    }
    val liveHere by remember { derivedStateOf { vm.live.isNotEmpty() && vm.liveLane == "t" } }
    val follow = rememberFollow(list, if (liveHere) "live" else rows.firstOrNull()?.key, 0)
    ScreenScaffold(scrollState = list, scrollIndicator = { ScrollIndicator(list, Modifier.align(Alignment.CenterEnd)) }) { _ ->
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
            Box(Modifier.padding(bottom = PILL_BOTTOM + 4.dp), contentAlignment = Alignment.Center) {
                Log(list, lift, room = 30.dp, active = active) {
                    if (liveHere) item("live") { Md(vm.live) }
                    items(rows, key = { it.key }, contentType = { it::class }) { ItemRow(it, vm, "t") }
                }
                JumpDown(list, follow)
            }
            Header(vm, lift) {
                Ico(Icons.list, 16.dp, LocalT.current.text)
                T("Trajectory", size = TITLE, weight = FontWeight.Medium, lines = 1)
            }
        }
    }
}

// ---------- following the newest row ----------

/** Whether a newest-at-the-bottom list keeps to its end as rows come in, as the phone's chat does. */
class Follow {
    var on by mutableStateOf(true)
}

/**
 * Keeps [state] at its end while the reader is there: a new newest row ([newest]) brings the list down.
 * Text streaming into the newest row grows in place at the bottom. Sending ([sent] going up) always jumps to the end; [force] (an open card) always shows.
 * Rows added below keep the first visible row in place, so whether the reader follows is judged only while the list moves.
 */
@Composable
fun rememberFollow(state: LazyListState, newest: Any?, sent: Int, force: Boolean = false): Follow {
    val f = remember { Follow() }
    val near = with(LocalDensity.current) { 48.dp.toPx() }
    LaunchedEffect(state) {
        snapshotFlow { Triple(state.isScrollInProgress, state.firstVisibleItemIndex, state.firstVisibleItemScrollOffset) }
            .collect { (moving, i, off) -> if (moving) f.on = i == 0 && off < near }
    }
    LaunchedEffect(newest) {
        if (f.on || force) {
            state.scrollToItem(0)
            f.on = true
        }
    }
    var seen by remember { mutableStateOf(sent) }
    LaunchedEffect(sent) {
        if (sent > seen) {
            f.on = true
            state.scrollToItem(0)
        }
        seen = sent
    }
    return f
}

/** Scrolled up: a small round way back down. An open card above the view comes first, as on the phone. */
@Composable
fun BoxScope.JumpDown(state: LazyListState, f: Follow, open: Int = -1) {
    if (f.on) return
    val t = LocalT.current
    val scope = rememberCoroutineScope()
    // A 32dp circle in a 48dp touch area.
    Box(
        Modifier.align(Alignment.BottomCenter).size(48.dp).clip(CircleShape)
            .clickable {
                scope.launch {
                    val last = state.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
                    if (open > last) state.animateScrollToItem(open)
                    else {
                        state.animateScrollToItem(0)
                        f.on = true
                    }
                }
            }
            .semantics { contentDescription = "Jump to latest" },
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(32.dp).clip(CircleShape).background(t.containerHighest), contentAlignment = Alignment.Center) { Ico(Icons.down, 16.dp, t.text) }
    }
}

/** Where an unanswered card sits among [rows] (newest first), or -1. */
fun openCard(rows: List<Item>) = rows.indexOfFirst { (it is Item.Approval && it.outcome == null) || (it is Item.Worker && it.event == "asking" && it.settled == null) }

// ---------- the composer ----------

/**
 * The composer: accessible 48dp action targets with text input, dictation, send/stop, and confirmed voice call trigger.
 * Typing goes through the system keyboard; Done sends when non-empty.
 */
@Composable
fun Composer(
    text: String, onChange: (String) -> Unit, hint: String, target: String, vm: Model, onSend: () -> Unit,
    stop: (() -> Unit)? = null, autoDictate: Boolean = false, talk: Boolean = false, autoCall: Boolean = false,
) {
    val t = LocalT.current
    val d = vm.dictation
    val ctx = LocalContext.current
    val focus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    var confirmCall by remember { mutableStateOf(false) }
    fun hintNow() = vm.asrHint(target, text)
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) d.start(target, hintNow()) else vm.snack = "Allow microphone to dictate."
    }
    val askCall = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) vm.startCall() else vm.snack = "Allow microphone to start a call."
    }
    val startCallNow = {
        if (ContextCompat.checkSelfPermission(ctx, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) vm.startCall()
        else askCall.launch(Manifest.permission.RECORD_AUDIO)
    }
    val call = if (!talk || !vm.voiceOn) null else ({ confirmCall = true })
    val mic = {
        if (ContextCompat.checkSelfPermission(ctx, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) d.start(target, hintNow())
        else ask.launch(Manifest.permission.RECORD_AUDIO)
    }
    // Dictated phrases land at the draft's end, in the order they were said.
    LaunchedEffect(d.results.size, d.target) {
        if (d.target != target || d.results.isEmpty()) return@LaunchedEffect
        val add = d.results.joinToString(" ")
        d.results.clear()
        onChange(if (text.isEmpty() || text.last().isWhitespace()) text + add else "$text $add")
    }
    LaunchedEffect(autoCall) {
        if (!autoCall) return@LaunchedEffect
        val on = vm.voiceOn || withTimeoutOrNull(5000) { snapshotFlow { vm.voiceOn }.first { it } } == true
        vm.callNow = false
        if (!on) vm.snack = "Voice calls are off."
        else startCallNow()
    }
    LaunchedEffect(autoDictate) {
        if (!autoDictate) return@LaunchedEffect
        val on = vm.asrOn || withTimeoutOrNull(1500) { snapshotFlow { vm.asrOn }.first { it } } == true
        vm.dictateNow = false
        if (!on) runCatching { focus.requestFocus() }
        else if (d.state == Dictation.State.IDLE) mic()
    }
    val recording = d.state == Dictation.State.RECORDING && d.target == target
    val grown = text.isNotEmpty() || recording
    val shape = RoundedCornerShape(24.dp)
    if (confirmCall) {
        Row(
            Modifier.fillMaxWidth(0.86f).heightIn(min = 48.dp).clip(shape).background(t.containerHigh).padding(horizontal = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Pill("Cancel", t.tonal, t.onTonal, Modifier.weight(1f), minHeight = 48.dp) { confirmCall = false }
            Pill("Call", t.primary, t.onPrimary, Modifier.weight(1f), Icons.wave, minHeight = 48.dp) {
                confirmCall = false
                startCallNow()
            }
        }
        return
    }
    Column(
        Modifier.fillMaxWidth(0.86f).heightIn(min = 48.dp).clip(shape).background(t.containerHigh)
            .let { if (recording) it.border(1.5.dp, t.primary, shape) else it },
    ) {
        if (recording && d.results.isNotEmpty()) {
            // Live dictation preview sits cleanly above the field instead of overlapping existing text.
            T(
                d.results.joinToString(" "),
                Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 6.dp),
                size = SMALL,
                color = t.primary,
                lines = 2,
            )
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            BasicTextField(
                text, onChange,
                Modifier.weight(1f).focusRequester(focus)
                    .let {
                        if (!grown) it.heightIn(min = 48.dp).padding(start = 12.dp, top = 14.dp, bottom = 14.dp)
                        else it.padding(start = 12.dp, end = 12.dp, top = 8.dp)
                    },
                textStyle = MaterialTheme.typography.bodyMedium.copy(color = t.text),
                cursorBrush = SolidColor(t.primary),
                maxLines = if (grown) 4 else 1,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = {
                    focusManager.clearFocus()
                    if (text.isNotBlank()) onSend()
                }),
                decorationBox = { field ->
                    Box {
                        if (text.isEmpty() && !recording) T(hint, size = SMALL1, color = t.text3, lines = 1)
                        field()
                    }
                },
            )
            if (!grown) Buttons(vm, text, target, mic, onSend, stop, call)
        }
        if (recording) RecordingRow(d)
        else if (grown) Row(Modifier.fillMaxWidth().padding(end = 2.dp, bottom = 2.dp), horizontalArrangement = Arrangement.End) {
            Buttons(vm, text, target, mic, onSend, stop, call)
        }
    }
}

@Composable
private fun PillAction(
    desc: String,
    enabled: Boolean = true,
    shape: Shape = CircleShape,
    bg: Color = Color.Unspecified,
    onClick: () -> Unit,
    content: @Composable BoxScope.() -> Unit,
) {
    val src = remember { MutableInteractionSource() }
    Box(
        Modifier.size(48.dp)
            .clickable(interactionSource = src, indication = null, enabled = enabled, onClick = onClick)
            .semantics { contentDescription = desc },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier.size(36.dp).clip(shape)
                .let { if (bg != Color.Unspecified) it.background(bg) else it }
                .indication(src, LocalIndication.current),
            contentAlignment = Alignment.Center,
            content = content,
        )
    }
}

@Composable
private fun Buttons(
    vm: Model, text: String, target: String, mic: () -> Unit, onSend: () -> Unit,
    stop: (() -> Unit)?, call: (() -> Unit)?,
) {
    val t = LocalT.current
    val d = vm.dictation
    Row(verticalAlignment = Alignment.CenterVertically) {
        if (vm.asrOn) {
            if (d.state == Dictation.State.TRANSCRIBING && d.target == target && !ambient()) {
                Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                }
            } else {
                PillAction("Dictate", enabled = d.state == Dictation.State.IDLE, onClick = mic) {
                    Ico(Icons.mic, 20.dp, t.text3)
                }
            }
        }
        when {
            text.isNotBlank() -> PillAction("Send", bg = t.primary, onClick = onSend) { Ico(Icons.send, 18.dp, t.onPrimary) }
            stop != null -> PillAction("Stop", shape = RoundedCornerShape(12.dp), bg = t.primaryContainer, onClick = stop) {
                Box(Modifier.size(12.dp).clip(RoundedCornerShape(4.dp)).background(t.onPrimaryContainer))
            }
            call != null -> PillAction("Start voice call", bg = t.primary, onClick = call) { Ico(Icons.wave, 18.dp, t.onPrimary) }
            else -> Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) { Ico(Icons.send, 18.dp, mix(t.text3, t.containerHigh, .45f)) }
        }
    }
}

/** While recording: discard, waveform level, elapsed time, and stop with 48dp touch targets. */
@Composable
private fun RecordingRow(d: Dictation) {
    val t = LocalT.current
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(2.dp),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 2.dp, vertical = 2.dp),
    ) {
        PillAction("Discard recording", onClick = { d.drop() }) { Ico(Icons.close, 18.dp, t.text3) }
        Canvas(Modifier.weight(1f).height(20.dp)) {
            val ls = d.levels
            if (ls.isEmpty()) return@Canvas
            val start = (ls.size - 12).coerceAtLeast(0)
            val barW = 2.dp.toPx()
            val gap = 2.dp.toPx()
            val rad = CornerRadius(1.dp.toPx())
            for (i in start until ls.size) {
                val left = (i - start) * (barW + gap)
                if (left > size.width) break
                val h = size.height * (.15f + .85f * ls[i])
                drawRoundRect(t.primary, Offset(left, (size.height - h) / 2f), Size(barW, h), rad)
            }
        }
        T("%d:%02d".format(d.seconds / 60, d.seconds % 60), size = SMALL0, color = t.text2, lines = 1, tnum = true)
        PillAction("Stop dictating", shape = RoundedCornerShape(12.dp), bg = t.primary, onClick = { d.stop() }) {
            Box(Modifier.size(12.dp).clip(RoundedCornerShape(4.dp)).background(t.onPrimary))
        }
    }
}
