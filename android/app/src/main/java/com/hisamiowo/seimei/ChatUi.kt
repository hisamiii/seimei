package com.hisamiowo.seimei

import android.app.Activity
import android.content.*
import android.net.Uri
import android.view.*
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.*
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.*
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
import androidx.lifecycle.*
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.net.URLEncoder
import java.util.WeakHashMap
import kotlinx.coroutines.*
import org.json.JSONObject

@Composable
private fun IconTile(icon: ImageVector, bg: Color, fg: Color, size: Dp = 40.dp, corner: Dp = 8.dp, iconSize: Dp = 20.dp
) {
  Box(Modifier.size(size).clip(RoundedCornerShape(corner)).background(bg), contentAlignment = Alignment.Center) {
    Icon(icon, null, Modifier.size(iconSize), tint = fg)
  }
}

@Composable
private fun FileRow(icon: ImageVector, title: String, sub: String, modifier: Modifier = Modifier,
  bg: Color = Colors.surfaceContainerHigh, fg: Color = Colors.onSurface, subColor: Color = Palette.text3,
  onClick: (() -> Unit)? = null, trailing: (@Composable RowScope.() -> Unit)? = null
) {
  ListRow(RoundedCornerShape(16.dp), modifier, bg = bg, onClick = onClick,
    leading = { IconTile(icon, Colors.secondaryContainer, Colors.onSecondaryContainer) }, trailing = trailing
  ) {
    Text(title, color = fg, style = Type.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 1,
      overflow = TextOverflow.Ellipsis
    )
    Text(sub, color = subColor, style = Type.labelMedium)
  }
}

@Composable
private fun UserBubble(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
  Column(
    modifier
      .clip(RoundedCornerShape(20.dp, 20.dp, 4.dp, 20.dp))
      .background(Colors.primaryContainer)
      .padding(horizontal = 16.dp, vertical = 11.dp),
    horizontalAlignment = Alignment.End, content = content
  )
}

@Composable
private fun TimeRow(t: Double, color: Color, modifier: Modifier = Modifier, copyText: String? = null,
  copyTint: Color = color, onCopied: () -> Unit = {}
) {
  val clip = LocalClipboard.current
  val scope = rememberCoroutineScope()
  val view = LocalView.current
  Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
    Text(clock(t), style = Type.labelMedium.copy(fontFeatureSettings = "tnum"), color = color)
    if (copyText != null)
      IconButton(
        {
          scope.launch { clip.setClipEntry(ClipEntry(ClipData.newPlainText("message", copyText))) }
          Haptics.clock(view)
          onCopied()
        },
        Modifier.size(48.dp)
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
      EvLine(s.worker.name, if (s.worker.event == "done") " finished" else "", modelLine(s.worker),
        modifier = Modifier.fillMaxWidth(), fill = true
      ) {
        vm.openWorker(s.worker.worker)
      }
    is ActivityStep.HopNote -> HopCard(s.hop)
  }
}

@Composable
private fun Chevron(open: Boolean, size: Dp = 20.dp, tint: Color = Palette.text3) {
  val deg by
    animateFloatAsState(if (open) 90f else 0f, if (reducedMotion()) snap() else ExpressiveMotion.fastSpatial(),
      label = "chev"
    )
  Icon(Icons.chev, null, Modifier.size(size).rotate(deg), tint = tint)
}

@Composable
private fun PendingButtons(p: Pending, vm: Seimei, retry: Boolean) {
  Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
    if (retry) TextButton({ vm.retry(p) }, Modifier.heightIn(min = 48.dp)) { Text("Retry") }
    TextButton({ vm.editPending(p) }, Modifier.heightIn(min = 48.dp)) { Text("Edit") }
    TextButton({ vm.dropPending(p) }, Modifier.heightIn(min = 48.dp)) {
      Text("Delete", color = Colors.error)
    }
  }
}

@Composable
private fun Caption(text: String) {
  Text(text, fontSize = 13.sp, color = Palette.text3, modifier = Modifier.padding(top = 6.dp))
}

@Composable
fun ChatTab(vm: Seimei, lane: String) {
  val state = rememberLazyListState()
  var zoom by remember { mutableStateOf<String?>(null) }
  val traj = lane == "t"
  val rows = remember(vm.items, vm.trail, traj) { (if (traj) vm.trail else compactChatItems(vm.items)).asReversed() }
  val scope = rememberCoroutineScope()
  val newest = rows.firstOrNull()
  val liveHere by remember(lane) { derivedStateOf { vm.live.isNotEmpty() && vm.liveLane == lane } }
  val liveSplit = if (liveHere && !traj) liveSplit(rows, vm.liveRe, vm.pending.isNotEmpty()) else -1
  val followState =
    rememberFollow(state, if (liveHere) "live" else "${rows.size}:${newest?.key}:${vm.busy}", vm.sent,
      force = newest is Item.Approval && newest.outcome == null, enabled = vm.focus == null
    )
  val baseLead =
    listOf(!vm.online && vm.awaySince != null,
      (liveHere && liveSplit < 0) || (!liveHere && vm.online && vm.busy && vm.waiting == 0)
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
    } else if ((if (traj) vm.items else vm.trail).any { it.key == "e$id" }) vm.showLane(if (traj) "c" else "t")
  }
  var flashing by remember { mutableStateOf<String?>(null) }
  LaunchedEffect(vm.goto) {
    if (lane != vm.lane) return@LaunchedEffect
    val key = vm.goto ?: return@LaunchedEffect
    vm.goto = null
    val i = rows.indexOfFirst { it.key == key }
    if (i < 0) return@LaunchedEffect
    followState.on = false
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
      followState.on = true
    } else {
      state.scrollToItem(spot.first, spot.second)
      followState.on = false
    }
  }
  val away = !vm.online && vm.awaySince != null
  LaunchedEffect(away) { if (away) state.animateScrollToItem(0) }
  DisposableEffect(Unit) {
    onDispose {
      vm.laneSpot[lane] = Triple(state.firstVisibleItemIndex, state.firstVisibleItemScrollOffset, followState.on)
    }
  }
  LaunchedEffect(state) { snapshotFlow { state.canScrollBackward }.collect { vm.lifted = it } }
  var leftMaxId by remember { mutableStateOf<Long?>(null) }
  LaunchedEffect(followState.on) { leftMaxId = if (followState.on) null else maxEventId(rows) }
  val missed = leftMaxId?.let { missedSince(rows, it) } ?: 0
  Box(Modifier.fillMaxSize()) {
    LazyColumn(Modifier.fillMaxSize(), state = state, reverseLayout = true,
      contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
      verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
      if (!vm.online && vm.awaySince != null) item(key = "away") { Away(vm) }
      if (liveHere && liveSplit < 0) item(key = "live") { Md(vm.live) }
      else if (!liveHere && vm.online && vm.busy && vm.waiting == 0) item(key = "working") { Working() }
      if (!traj) items(vm.pending.asReversed(), key = { "p" + it.cid }) { PendingMsg(it, vm) }
      fun LazyListScope.render(list: List<Item>) =
        items(list, key = { it.key }, contentType = { it::class }) { row ->
          Box(
            if (row.key == flashing) Modifier.border(2.dp, Colors.primary, RoundedCornerShape(16.dp))
            else Modifier
          ) {
            val quote = row.quote(if (traj) "t" else "c")
            val body: @Composable () -> Unit = { Row(row, vm, chat = !traj) { zoom = it } }
            if (quote != null)
              SwipeAction({ vm.replyIn(quote) }, "Reply", Icons.reply, RoundedCornerShape(16.dp)) { body() }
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
            TextButton({ vm.loadOlder() }, enabled = !vm.loadingOlder) { Text("Load earlier") }
          }
        }
    }
    if (traj && vm.trail.isEmpty() && !vm.hasOlder)
      Text("No activity yet.", Modifier.align(Alignment.Center).padding(horizontal = 48.dp), style = Type.bodyMedium,
        color = Palette.text3, textAlign = TextAlign.Center
      )
    else if (!traj && vm.items.isEmpty() && vm.pending.isEmpty() && !vm.hasOlder && vm.online)
      Column(Modifier.align(Alignment.Center).padding(horizontal = 40.dp),
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)
      ) {
        Mark(64)
        Text(vm.brand, style = Type.headlineSmall, fontWeight = FontWeight.Medium)
        Text("Ask anything, or share a photo or file.", style = Type.bodyMedium, color = Palette.text3,
          textAlign = TextAlign.Center
        )
      }
    val stillJump = reducedMotion()
    AnimatedVisibility(
      visible = !followState.on,
      modifier = Modifier.align(Alignment.BottomEnd).padding(16.dp),
      enter =
        if (stillJump) EnterTransition.None
        else scaleIn(ExpressiveMotion.fastSpatial(), initialScale = 0.85f) + fadeIn(ExpressiveMotion.fastEffects()),
      exit =
        if (stillJump) ExitTransition.None
        else scaleOut(ExpressiveMotion.fastSpatial(), targetScale = 0.85f) + fadeOut(ExpressiveMotion.fastEffects())
    ) {
          FilledTonalButton(
            onClick = {
              scope.launch {
                val open = openCard(rows)
                val last = state.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
                if (open >= 0 && rowIndex(open) > last) state.animateScrollToItem(rowIndex(open))
                else {
                  state.animateScrollToItem(0)
                  followState.on = true
                }
              }
            },
            modifier =
              Modifier.height(48.dp)
                .shadow(3.dp, RoundedCornerShape(16.dp))
                .semantics(mergeDescendants = true) {
                  contentDescription = if (missed > 0) "Jump to latest, $missed new" else "Jump to latest"
                },
            shape = RoundedCornerShape(16.dp), contentPadding = PaddingValues(start = 14.dp, end = 18.dp)
          ) {
        Icon(Icons.down, null, Modifier.size(20.dp))
        Spacer(Modifier.width(8.dp))
        Text("Latest", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium)
        if (missed > 0) {
          Spacer(Modifier.width(8.dp))
          Box(Modifier.heightIn(min = 20.dp).clip(CircleShape).background(Colors.primary).padding(horizontal = 6.dp),
            contentAlignment = Alignment.Center
          ) {
            Text("$missed", style = Type.labelMedium.copy(fontFeatureSettings = "tnum"),
              fontWeight = FontWeight.SemiBold, color = Colors.onPrimary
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
  val fg = if (onUser) Colors.onPrimaryContainer else Palette.text3
  Box(Modifier.heightIn(min = 48.dp).clickable { vm.showLane(a.lane, a.goto) }, contentAlignment = Alignment.CenterStart
  ) {
    Row(
      Modifier.clip(RoundedCornerShape(8.dp))
        .background(if (onUser) Colors.onPrimaryContainer.copy(alpha = .12f) else Colors.surfaceContainer)
        .padding(start = 8.dp, end = 10.dp, top = 6.dp, bottom = 6.dp),
      verticalAlignment = Alignment.CenterVertically
    ) {
      Icon(Icons.reply, null, Modifier.size(14.dp), tint = fg.copy(alpha = .8f))
      Spacer(Modifier.width(6.dp))
      Text(a.text, style = Type.labelMedium, color = fg, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
  }
}

@Composable
fun FoldPill(f: Item.Fold, vm: Seimei) {
  ListRow(RoundedCornerShape(28.dp), onClick = { vm.showLane("t", f.goto) }, minHeight = 48.dp,
    padding = PaddingValues(horizontal = 20.dp),
    trailing = {
      Text("Trajectory", style = Type.labelLarge, color = Colors.primary)
    }
  ) {
    Text(f.text, style = Type.bodyMedium, color = Palette.text3, maxLines = 1,
      overflow = TextOverflow.Ellipsis
    )
  }
}

@Composable
fun TrigRow(t: Item.Trig) =
  Text(t.text, Modifier.padding(top = 8.dp), fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium,
    color = Palette.text3
  )

@Composable
fun Row(item: Item, vm: Seimei, live: JSONObject? = null, chat: Boolean = false, onPicture: (String) -> Unit) {
  when (item) {
    is Item.Day -> NotePill(dayLabel(item.t), "")
    is Item.Msg ->
      if (item.role == "user" && item.fromWorker.isNotEmpty()) PeerMsg(item, vm)
      else if (item.role == "user") UserMsg(item, vm, onPicture) else AssistantMsg(item, vm, chat)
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
        ArtifactCard(item.artifact, Modifier.widthIn(max = 320.dp)) { vm.openArtifact = item.artifact }
      }
    is Item.Shown ->
      Column(Modifier.fillMaxWidth()) {
        val density = LocalDensity.current.density
        val maxW = if (item.w > 0) maxOf(48f, 2f * item.w / density).dp else Dp.Infinity
        Sharer(item.from, item.worker, "showed you an image", vm)
        Picture(vm, item.file,
          Modifier.widthIn(max = maxW).heightIn(max = 480.dp).clip(RoundedCornerShape(16.dp)).clickable {
            onPicture(item.file)
          },
          ratio = if (item.w > 0 && item.h > 0) item.w.toFloat() / item.h else null
        )
        if (item.caption.isNotEmpty()) Caption(item.caption)
      }
  }
}

@Composable
fun NotePill(text: String, level: String) {
  val color =
    when (level) {
      "error" -> Colors.error
      "warn" -> Palette.text2
      else -> Palette.text3
    }
  Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
    Text(text, style = Type.labelMedium.copy(fontFeatureSettings = "tnum"), color = color, textAlign = TextAlign.Center,
      modifier = Modifier.widthIn(max = 340.dp).padding(horizontal = 12.dp, vertical = 4.dp)
    )
  }
}

@Composable
fun PeerMsg(m: Item.Msg, vm: Seimei) {
  val who = m.fromName.ifEmpty { m.fromWorker }
  Column(
    Modifier.fillMaxWidth(.92f)
      .clip(RoundedCornerShape(20.dp, 20.dp, 20.dp, 4.dp))
      .background(Colors.surfaceContainerHigh)
      .padding(horizontal = 14.dp, vertical = 11.dp),
    verticalArrangement = Arrangement.spacedBy(8.dp)
  ) {
    ListRow(
      RoundedCornerShape(12.dp),
      bg = Color.Transparent,
      onClick = { vm.openWorker(m.fromWorker) },
      minHeight = 0.dp,
      padding = PaddingValues(0.dp),
      leading = {
        ShapeTile(who, 22.dp, Colors.secondaryContainer) {
          Icon(Icons.pulse, null, Modifier.size(12.dp), tint = Colors.onSecondaryContainer)
        }
      },
      trailing = {
        if (m.peerCap > 0 && m.peerHop > 0) {
          Text(
            "Hop ${m.peerHop}/${m.peerCap}",
            Modifier.clip(CircleShape).background(Colors.secondaryContainer)
              .padding(horizontal = 8.dp, vertical = 2.dp),
            style = Type.labelSmall.copy(fontFeatureSettings = "tnum"),
            color = Colors.onSecondaryContainer
          )
          Spacer(Modifier.width(4.dp))
        }
        Icon(Icons.chev, null, Modifier.size(14.dp), tint = Palette.text3)
      }
    ) {
      Text(who, style = Type.labelLarge, fontWeight = FontWeight.SemiBold, color = Colors.onSurface, maxLines = 1,
        overflow = TextOverflow.Ellipsis
      )
    }
    if (m.text.isNotEmpty()) SelectionContainer { Md(m.text, 15, Colors.onSurface) }
  }
}

@Composable
fun Working() {
  Row(Modifier.padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
    Loader(40.dp)
    Spacer(Modifier.width(12.dp))
    Text("Working…", style = Type.labelLarge, color = Palette.text2)
  }
}

@Composable
fun Away(vm: Seimei) {
  Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
    horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(14.dp)
  ) {
    Text("Can't reach the server", style = Type.titleLarge, fontWeight = FontWeight.Medium, textAlign = TextAlign.Center)
    Text("Since ${clock(vm.awaySince!! / 1000.0)}. Reconnects on its own.", style = Type.bodyLarge,
      color = Palette.text2, textAlign = TextAlign.Center
    )
    PressButton(onClick = { vm.retryNow() }) { Text("Try now") }
  }
}

@Composable
fun UserMsg(m: Item.Msg, vm: Seimei, onPicture: (String) -> Unit) {
  var time by remember { mutableStateOf(false) }
  val clip = LocalClipboard.current
  val scope = rememberCoroutineScope()
  val view = LocalView.current
  val copyUser = {
    if (m.text.isNotEmpty()) {
      Haptics.clock(view)
      scope.launch { clip.setClipEntry(ClipEntry(ClipData.newPlainText("message", m.text))) }
      vm.snack = "Copied"
    }
  }
  Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End) {
    if (m.thread.isNotEmpty())
      EvLine(m.threadName.ifEmpty { "Project" }, " (Project)", "", modifier = Modifier.padding(bottom = 6.dp)) {
        vm.openThread(m.thread)
      }
    if (m.sender.isNotEmpty())
      Text(m.sender, Modifier.padding(end = 4.dp, bottom = 4.dp), style = Type.labelMedium,
        fontWeight = FontWeight.Medium, color = Palette.text3
      )
    UserBubble(
      Modifier.fillMaxWidth(.88f)
        .combinedClickable(onClick = { time = !time }, onLongClick = if (m.text.isNotEmpty()) copyUser else null,
          onLongClickLabel = "Copy"
        )
    ) {
      m.anchor?.let { AnchorChip(it, vm, onUser = true) }
      if (m.images.isNotEmpty()) {
        ImageGrid(m.images, Seimei.MAX_IMAGES) { name ->
          val single = m.images.size == 1
          Picture(vm, name,
            (if (single) Modifier.widthIn(max = 200.dp) else Modifier.fillMaxWidth())
              .aspectRatio(1f)
              .clip(RoundedCornerShape(12.dp))
              .clickable { onPicture(name) },
            crop = true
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
                  val styled =
                    mdInline(m.text, Colors.onPrimaryContainer, Colors.onPrimaryContainer.copy(alpha = 0.14f))
          Row {
            if (m.voiced) {
              Icon(Icons.wave, "Spoken", Modifier.padding(top = 4.dp).size(14.dp).alpha(.6f),
                tint = Colors.onPrimaryContainer
              )
              Spacer(Modifier.width(8.dp))
            }
            Text(styled, style = Type.bodyLarge, color = Colors.onPrimaryContainer)
          }
        }
      if (time)
        TimeRow(m.t, Colors.onPrimaryContainer.copy(alpha = .7f), copyText = m.text.takeIf { it.isNotEmpty() },
          copyTint = Colors.onPrimaryContainer.copy(alpha = .8f)
        ) {
          vm.snack = "Copied"
        }
    }
  }
}

@Composable
fun PendingMsg(p: Pending, vm: Seimei) {
  Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
    UserBubble(Modifier.fillMaxWidth(.88f).alpha(if (p.failed) 1f else .6f)) {
      p.reply?.let { AnchorChip(Anchor(anchorText(it.text), "e${it.id}", it.lane), vm, onUser = true) }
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
        Text(d.name, style = Type.bodySmall, color = Colors.onPrimaryContainer, maxLines = 1,
          overflow = TextOverflow.Ellipsis
        )
        Spacer(Modifier.size(6.dp))
      }
      if (p.text.isNotEmpty()) Text(p.text, style = Type.bodyLarge, color = Colors.onPrimaryContainer)
      if (p.failed) {
        Text("Failed to send.", style = Type.labelMedium, fontWeight = FontWeight.Medium, color = Colors.error,
          modifier = Modifier.padding(top = 6.dp)
        )
        PendingButtons(p, vm, retry = true)
      } else if (p.queued) {
        Text("Queued. Sends when online.", style = Type.labelMedium,
          color = Colors.onPrimaryContainer.copy(alpha = .75f), modifier = Modifier.padding(top = 6.dp)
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
    "text" to "Text"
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
fun FileChip(vm: Seimei, f: FileRef, modifier: Modifier = Modifier, onUser: Boolean = false, expired: Boolean = false) {
  val fg = if (onUser) Colors.onPrimaryContainer else Colors.onSurface
  val sub = if (onUser) Colors.onPrimaryContainer.copy(alpha = .75f) else Palette.text3
  val saving = f.id in vm.saving
  val saved = f.id in vm.savedIds
  val gone = expired && !saved
  FileRow(kindIcon(f.kind), f.name,
    when {
      gone -> "Expired"
      saving -> "Saving to Downloads…"
      saved -> "In Downloads, tap to open"
      else -> "${sizeText(f.size)}, ${KIND_LABEL[f.kind] ?: "File"}"
    },
    modifier.alpha(if (gone) .6f else 1f),
    bg = if (onUser) Colors.onPrimaryContainer.copy(alpha = .1f) else Colors.surfaceContainerHigh, fg = fg,
    subColor = sub, onClick = if (gone) null else ({ vm.fileTap(f) }),
    trailing = {
      if (!gone) {
        if (saving) Loader(20.dp, contained = false, color = sub)
        else
          Icon(if (saved) Icons.open else Icons.download, if (saved) "Open" else "Download", Modifier.size(18.dp),
            tint = sub
          )
      }
    }
  )
}

@Composable
fun ArtifactCard(a: ArtifactRef, modifier: Modifier = Modifier, onOpen: () -> Unit) {
  val sub = Palette.text3
  val badge = if (a.kind == "svg") "SVG" else "HTML"
  val sz = if (a.size < 1024) "${a.size} B" else sizeText(a.size)
  ListRow(RoundedCornerShape(16.dp), modifier, bg = Colors.surfaceContainerHigh, onClick = onOpen,
    leading = { IconTile(Icons.code, Colors.secondaryContainer, Colors.onSecondaryContainer) },
    trailing = { Icon(Icons.open, "Open", Modifier.size(18.dp), tint = sub) }
  ) {
    Text(a.title.ifEmpty { "Artifact" }, color = Colors.onSurface, style = Type.bodyMedium,
      fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis
    )
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
      Text(badge, color = Colors.onSecondaryContainer, style = Type.labelSmall, fontWeight = FontWeight.SemiBold,
        modifier =
          Modifier.clip(RoundedCornerShape(8.dp))
            .background(Colors.secondaryContainer)
            .padding(horizontal = 6.dp, vertical = 1.dp)
      )
      Text(sz, color = sub, style = Type.labelMedium)
    }
  }
}

@Composable
fun LocalChip(vm: Seimei, f: LocalRef, modifier: Modifier = Modifier) {
  val sub = Colors.onPrimaryContainer.copy(alpha = .75f)
  val open = f.path.isNotEmpty()
  val label = KIND_LABEL[f.kind] ?: "File"
  FileRow(
    kindIcon(f.kind),
    f.name.ifEmpty { "file" },
    when {
      !open -> "Denied by policy"
      f.size < 0 -> "$label, Missing"
      else -> "${sizeText(f.size)}, $label"
    },
    modifier.alpha(if (open) 1f else .6f),
    bg = Colors.onPrimaryContainer.copy(alpha = .1f),
    fg = Colors.onPrimaryContainer,
    subColor = sub,
    onClick =
      if (open) ({ vm.openLocalFile("file://" + URLEncoder.encode(f.path, "UTF-8").replace("+", "%20")) }) else null
  )
}

@Composable
fun AssistantMsg(m: Item.Msg, vm: Seimei, chat: Boolean = false) {
  var time by remember { mutableStateOf(false) }
  var menu by remember { mutableStateOf(false) }
  val id = m.key.removePrefix("e").toLongOrNull() ?: 0
  val haptic = LocalHapticFeedback.current
  Column(
    Modifier.fillMaxWidth()
      .then(
        if (chat && id > 0)
          Modifier.combinedClickable(indication = null, interactionSource = null, onLongClickLabel = "Message options",
            onLongClick = {
              haptic.performHapticFeedback(HapticFeedbackType.LongPress)
              menu = true
            }
          ) {
            time = !time
          }
        else Modifier.clickable(indication = null, interactionSource = null) { time = !time }
      )
  ) {
    m.anchor?.let { AnchorChip(it, vm) }
    if (m.voiced) Icon(Icons.wave, "Spoken", Modifier.padding(bottom = 2.dp).size(14.dp).alpha(.5f), tint = Palette.text3)
    Md(m.text, select = !chat)
    if (time)
      TimeRow(m.t, Palette.text3, Modifier.padding(top = 4.dp),
        copyText = if (!chat && m.text.isNotEmpty()) m.text else null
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
  val view = LocalView.current
  val flat = m.text.replace(WHITESPACE_RE, " ").trim()
  val preview = if (flat.length > 90) flat.take(90) + "…" else flat
  SheetScaffold(done, preview, titleAnnotated = mdInline(preview)) {
    @Composable
    fun Opt(icon: ImageVector, label: String, run: () -> Unit) =
      ListRow(RoundedCornerShape(16.dp), bg = Color.Transparent, minHeight = 56.dp,
        padding = PaddingValues(horizontal = 8.dp),
        onClick = {
          done()
          run()
        },
        leading = { Icon(icon, null, Modifier.size(22.dp), tint = Palette.text2) }
      ) {
        Text(label, fontSize = 16.sp)
      }
    Column {
      Opt(Icons.reply, "Reply") { vm.replyIn(ReplyTo(id, m.text, "c")) }
      Opt(Icons.thread, "Ask on the side") { vm.openDraft(ReplyTo(id, m.text, "c")) }
      Opt(Icons.copy, "Copy") {
        scope.launch { clip.setClipEntry(ClipEntry(ClipData.newPlainText("message", m.text))) }
        Haptics.clock(view)
        vm.snack = "Copied"
      }
    }
  }
}

@Composable
fun Md(src: String, size: Int = 16, color: Color = Colors.onSurface, select: Boolean = true) {
  val vm = LocalSeimei.current
  val colors = MdColors(Colors.primary, Colors.surfaceContainerHigh)
  val stream = remember(colors) { MdStream(Markdown(colors)) }
  val blocks = remember(src, stream) { stream.parse(src) }
  MarkdownView(blocks, size, color, select, onCopy = { vm?.snack = it },
    onLocalImage = { path, alt -> LocalInlineImage(path, alt) }
  )
}

fun iconFor(name: String) = toolIcon(name)

@Composable
fun ActivityChip(a: Item.Activity, vm: Seimei, live: JSONObject? = null) {
  var open by rememberSaveable(a.key) { mutableStateOf(false) }
  val calls = a.calls
  val thoughtOnly = calls.isEmpty() && a.steps.none { it is ActivityStep.WorkerNote || it is ActivityStep.HopNote }
  val running = calls.any { it.running }
  val id = live?.str("tool_id")
  if (id != null && calls.any { it.id == id && it.running }) return LivePill(a, vm, live, open) { open = !open }
  val failed = calls.count { it.error }
  val err = Colors.error
  val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
  Column(Modifier.animateContentSize(sizeSpec), verticalArrangement = Arrangement.spacedBy(8.dp)) {
    Row(
      Modifier.heightIn(min = 48.dp)
        .clip(CircleShape)
        .background(if (failed > 0) err.copy(alpha = .14f).compositeOver(Colors.surfaceContainer) else Colors.surfaceContainer)
        .clickable { open = !open }
        .padding(start = if (running) 8.dp else 12.dp, end = 8.dp),
      verticalAlignment = Alignment.CenterVertically
    ) {
      val leadIcon =
        when {
          calls.isNotEmpty() -> iconFor(calls.first().name)
          thoughtOnly -> Icons.think
          else -> Icons.agents
        }
      if (running) Loader(32.dp, contained = false)
      else Icon(leadIcon, null, Modifier.size(16.dp), tint = if (failed > 0) err else Palette.text2)
      Spacer(Modifier.width(8.dp))
      Text(
        activityStepsLabel(a.steps) + if (failed > 0) ", $failed failed" else "",
        fontSize = 14.sp,
        lineHeight = 20.sp,
        color = if (failed > 0) err else Palette.text2,
        modifier = Modifier.weight(1f, fill = false),
        maxLines = 1,
        overflow = TextOverflow.Ellipsis
      )
      Spacer(Modifier.width(8.dp))
      Chevron(open, 20.dp, Palette.text3)
    }
    if (open)
      Column(Modifier.padding(start = 4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        StepList(a.steps, vm, thoughtOnly)
      }
  }
}

@Composable
fun ThoughtRow(text: String, expandedByDefault: Boolean = false) {
  var open by remember { mutableStateOf(false) }
  val showFull = open || expandedByDefault
  val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
  Row(
    Modifier.fillMaxWidth()
      .heightIn(min = if (expandedByDefault) 0.dp else 48.dp)
      .clip(RoundedCornerShape(8.dp))
      .animateContentSize(sizeSpec)
      .clickable(enabled = !expandedByDefault) { open = !open }
      .padding(vertical = 8.dp, horizontal = 6.dp),
    verticalAlignment = Alignment.Top
  ) {
    Icon(Icons.think, null, Modifier.padding(top = 2.dp).size(15.dp), tint = Palette.text3)
    Spacer(Modifier.width(8.dp))
    val body: @Composable () -> Unit = {
      Text(text, fontSize = 13.sp, lineHeight = 19.sp, color = if (showFull) Palette.text2 else Palette.text3,
        maxLines = if (showFull) Int.MAX_VALUE else 2, overflow = TextOverflow.Ellipsis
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
  Text(elapsed(since, now), fontSize = 13.sp, color = Palette.text2, style = TNUM)
}

@Composable
fun LivePill(a: Item.Activity, vm: Seimei, live: JSONObject, open: Boolean, toggle: () -> Unit) {
  val id = live.str("tool_id")
  val out = live.arr("output").let { o -> List(o.length()) { o.optString(it) } }
  val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
  Column(
    Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Colors.surfaceContainer).animateContentSize(sizeSpec)
  ) {
    ListRow(RoundedCornerShape(0.dp), bg = Color.Transparent, onClick = toggle, minHeight = 48.dp,
      padding = PaddingValues(start = 6.dp, end = 12.dp, top = 4.dp), leading = { Loader(32.dp, contained = false) },
      trailing = {
        val since = live.optDouble("since", 0.0)
        if (since > 0) ElapsedText(since)
        Spacer(Modifier.width(6.dp))
        Chevron(open, 14.dp, Palette.text3)
      }
    ) {
      Text(activityStepsLabel(a.steps, id), style = Type.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
    Text(live.str("what"), style = Type.labelMedium.copy(fontFamily = FontFamily.Monospace),
      modifier = Modifier.padding(start = 14.dp, end = 14.dp, bottom = 8.dp)
    )
    if (out.isNotEmpty())
      Text(out.joinToString("\n"), fontFamily = FontFamily.Monospace, fontSize = 11.sp, lineHeight = 16.sp,
        color = Palette.text3, maxLines = 6, softWrap = false,
        modifier =
          Modifier.fillMaxWidth()
            .padding(start = 8.dp, end = 8.dp, bottom = 8.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(Colors.surfaceContainerLowest)
            .sideScroll(rememberScrollState())
            .padding(horizontal = 10.dp, vertical = 7.dp)
      )
    if (open)
      Column(Modifier.padding(start = 8.dp, end = 8.dp, bottom = 8.dp), verticalArrangement = Arrangement.spacedBy(2.dp)
      ) {
        StepList(a.steps, vm)
      }
  }
}

@Composable
fun CallRow(c: Call) {
  var open by remember { mutableStateOf(false) }
  val expandable = c.command.isNotEmpty() || (!c.running && c.out.isNotEmpty())
  val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
  Column(Modifier.animateContentSize(sizeSpec)) {
    ListRow(RoundedCornerShape(8.dp), bg = Color.Transparent, onClick = if (expandable) ({ open = !open }) else null,
      minHeight = if (expandable) 48.dp else 0.dp, padding = PaddingValues(horizontal = 6.dp, vertical = 8.dp)
    ) {
      Row(verticalAlignment = Alignment.CenterVertically) {
        Text(if (c.name.startsWith("mcp__")) c.name.split("__").last() else c.name, fontWeight = FontWeight.SemiBold,
          fontSize = 13.sp, color = if (c.error) Colors.error else Colors.onSurface
        )
        Spacer(Modifier.width(8.dp))
        Text(c.summary, fontFamily = FontFamily.Monospace, fontSize = 12.sp, color = Palette.text3, maxLines = 1,
          overflow = TextOverflow.Ellipsis
        )
      }
    }
    if (open && (c.command.isNotEmpty() || c.out.isNotEmpty()))
      Column(Modifier.fillMaxWidth().padding(bottom = 4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (c.command.isNotEmpty())
          SelectionContainer {
            Text("$ ${c.command}", fontFamily = FontFamily.Monospace, fontSize = 12.sp, color = Colors.onSurface,
              modifier =
                Modifier.fillMaxWidth()
                  .heightIn(max = 280.dp)
                  .clip(RoundedCornerShape(10.dp))
                  .background(Colors.surfaceContainer)
                  .verticalScroll(rememberScrollState())
                  .padding(10.dp)
            )
          }
        if (c.out.isNotEmpty())
          SelectionContainer {
            Text(c.out.take(4000), fontFamily = FontFamily.Monospace, fontSize = 12.sp, color = Palette.text2,
              modifier =
                Modifier.fillMaxWidth()
                  .heightIn(max = 280.dp)
                  .clip(RoundedCornerShape(10.dp))
                  .background(Colors.surfaceContainerLowest)
                  .verticalScroll(rememberScrollState())
                  .padding(10.dp)
            )
          }
      }
  }
}

@Composable
fun Card(highlight: Boolean = false, corner: Dp = 16.dp, pad: Dp = 16.dp, bg: Color? = null,
  onClick: (() -> Unit)? = null, content: @Composable () -> Unit
) {
  Column(
    Modifier.fillMaxWidth()
      .clip(RoundedCornerShape(corner))
      .background(bg ?: if (highlight) Colors.surfaceContainerHigh else Colors.surfaceContainer)
      .let { if (onClick != null) it.clickable(onClick = onClick) else it }
      .padding(pad),
    verticalArrangement = Arrangement.spacedBy(12.dp)
  ) {
    content()
  }
}

@Composable
fun CardHead(icon: ImageVector, bg: Color, fg: Color, title: String, sub: String?, mono: Boolean = false,
  big: Boolean = false
) {
  ListRow(RoundedCornerShape(0.dp), bg = Color.Transparent, minHeight = 0.dp, padding = PaddingValues(0.dp),
    leading = {
      IconTile(icon, bg, fg, size = if (big) 40.dp else 30.dp, corner = if (big) 12.dp else 10.dp,
        iconSize = if (big) 20.dp else 18.dp
      )
    }
  ) {
    Text(
      title,
      Modifier.semantics { heading() },
      fontWeight = FontWeight.SemiBold,
      fontSize = if (big) 16.sp else 14.sp,
      lineHeight = if (big) 21.sp else 18.sp
    )
    if (!sub.isNullOrEmpty())
      Text(sub, fontSize = 12.sp, color = Palette.text3, maxLines = 1, overflow = TextOverflow.Ellipsis,
        fontFamily = if (mono) FontFamily.Monospace else null
      )
  }
}

val BAD_BG: Color
  @Composable get() = Tk.errorContainer
val OK_BG: Color
  @Composable get() = Tk.okContainer

@Composable
fun Sharer(from: String, worker: String, what: String, vm: Seimei) {
  if (from.isEmpty()) return
  if (worker.isNotEmpty())
    EvLine(from, " $what", "", modifier = Modifier.padding(bottom = 6.dp)) { vm.openWorker(worker) }
  else
    Text("$from $what", fontSize = 13.sp, color = Palette.text3, modifier = Modifier.padding(bottom = 6.dp))
}

@Composable
fun EvLine(name: String, rest: String, small: String, failed: Boolean = false, shape: Shape = RoundedCornerShape(12.dp),
  modifier: Modifier = Modifier, fill: Boolean = failed, open: () -> Unit
) {
  val fg = if (failed) Colors.onErrorContainer else Palette.text2
  Row(
    modifier
      .heightIn(min = 48.dp)
      .clip(shape)
      .background(if (failed) Colors.errorContainer else Colors.surfaceContainer)
      .clickable(onClick = open)
      .padding(start = if (failed) 20.dp else 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
    verticalAlignment = Alignment.CenterVertically
  ) {
    val line = buildAnnotatedString {
      withStyle(SpanStyle(color = if (failed) Colors.onErrorContainer else Colors.onSurface, fontWeight = FontWeight.Medium)) {
        append(name)
      }
      append(rest)
      if (small.isNotEmpty() && !failed) withStyle(SpanStyle(fontSize = 12.sp, color = Palette.text3)) { append("  $small") }
    }
    Column(Modifier.weight(1f, fill = fill)) {
      Text(line, fontSize = 14.sp, lineHeight = 20.sp, color = fg)
      if (failed && small.isNotEmpty())
        Text(small, fontSize = 12.sp, lineHeight = 16.sp, color = fg.copy(alpha = .85f),
          modifier = Modifier.padding(top = 2.dp)
        )
    }
    Spacer(Modifier.width(8.dp))
    Chevron(false, 20.dp, if (failed) Colors.onErrorContainer else Palette.text3)
  }
}

fun modelLine(w: Item.Worker) =
  listOf(w.model.replaceFirstChar { it.uppercase() }, w.effort).filter { it.isNotEmpty() }.joinToString(" ")

fun firstSentence(t: String) =
  t.lineSequence().firstOrNull { it.isNotBlank() }.orEmpty().trim().split(SENTENCE_SPLIT_RE).first().removeSuffix(".")

@Composable
fun HopCard(h: Item.Hop) {
  var open by rememberSaveable(h.key) { mutableStateOf(false) }
  val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
  val preview = remember(h.text) { h.text.lineSequence().firstOrNull { it.isNotBlank() }.orEmpty().trim() }
  Column(
    Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Colors.surfaceContainer).animateContentSize(sizeSpec)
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
            .background(if (h.isChannel) Colors.primaryContainer else Colors.surfaceContainerHigh),
          contentAlignment = Alignment.Center
        ) {
          Icon(if (h.isChannel) Icons.channel else Icons.peer, null, Modifier.size(16.dp),
            tint = if (h.isChannel) Colors.onPrimaryContainer else Colors.primary
          )
        }
      },
      trailing = {
        if (h.rotated) {
          Spacer(Modifier.width(6.dp))
          Text(
            "rotated",
            Modifier.clip(CircleShape).background(Colors.surfaceContainerHigh).padding(horizontal = 8.dp, vertical = 2.dp),
            fontSize = 11.sp,
            fontFamily = FontFamily.Monospace,
            color = Palette.text2
          )
        }
        if (h.hop > 0 && h.cap > 0) {
          Spacer(Modifier.width(8.dp))
          Text("${h.hop}/${h.cap}", fontSize = 12.sp, color = Palette.text3,
            style =
              Type.labelSmall.copy(fontFamily = FontFamily.Monospace, fontFeatureSettings = "tnum")
          )
        }
        Spacer(Modifier.width(6.dp))
        val deg by
          animateFloatAsState(if (open) 180f else 0f, if (reducedMotion()) snap() else ExpressiveMotion.fastSpatial(),
            label = "hopChev"
          )
        Icon(Icons.expand, null, Modifier.size(18.dp).rotate(deg), tint = Palette.text3)
      }
    ) {
      Text(
        buildAnnotatedString {
          withStyle(SpanStyle(fontWeight = FontWeight.SemiBold, color = Colors.onSurface)) { append(h.from) }
          withStyle(SpanStyle(color = Palette.text3)) { append(" -> ") }
          withStyle(
            SpanStyle(fontWeight = FontWeight.SemiBold, color = if (h.isChannel) Colors.primary else Colors.onSurface)
          ) {
            append(h.to)
          }
        },
        fontSize = 13.sp, lineHeight = 18.sp, maxLines = 1, overflow = TextOverflow.Ellipsis
      )
    }
    if (!open && preview.isNotEmpty())
      Text(preview, Modifier.padding(start = 52.dp, end = 14.dp, bottom = 10.dp), fontSize = 13.sp, lineHeight = 18.sp,
        color = Palette.text3, maxLines = 1, overflow = TextOverflow.Ellipsis
      )
    if (open)
      Column(Modifier.padding(start = 52.dp, end = 14.dp, bottom = 12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp)
      ) {
        if (h.isChannel && h.recipients.isNotEmpty())
          Text("To: ${h.recipients.joinToString(", ")}", fontSize = 12.sp, fontFamily = FontFamily.Monospace,
            color = Palette.text3
          )
        else if (!h.isChannel && h.channel.isNotEmpty())
          Text("via #${h.channel}", fontSize = 12.sp, fontFamily = FontFamily.Monospace, color = Palette.text3)
        if (h.text.isNotEmpty()) Md(h.text, 14, Palette.text2)
      }
  }
}

@Composable
fun WorkerCard(w: Item.Worker, vm: Seimei) {
  val open = { vm.openWorker(w.worker) }
  when (w.event) {
    "summoned" -> EvLine(w.name, "", modelLine(w), open = open)
    "failed" ->
      EvLine(w.name, " failed", firstSentence(w.text), failed = true, shape = RoundedCornerShape(16.dp),
        modifier = Modifier.fillMaxWidth(), open = open
      )
    "done" ->
      Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        EvLine(w.name, " finished", "", shape = RoundedCornerShape(16.dp), modifier = Modifier.fillMaxWidth(),
          fill = true, open = open
        )
        if (w.text.isNotEmpty())
          Clipped(w.key, RoundedCornerShape(16.dp), Colors.surfaceContainer) { Md(w.text, 14, Colors.onSurface) }
      }
    else -> QuestionCard(w, open)
  }
}

@Composable
fun Clipped(key: String, shape: Shape, bg: Color, content: @Composable () -> Unit) {
  var open by rememberSaveable(key) { mutableStateOf(false) }
  var full by remember { mutableIntStateOf(0) }
  var shown by remember { mutableIntStateOf(0) }
  val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.fastSpatial()
  Column(
    Modifier.fillMaxWidth().clip(shape).background(bg).padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 14.dp)
  ) {
    Box(
      Modifier.animateContentSize(sizeSpec)
        .heightIn(max = if (open) 10_000.dp else 200.dp)
        .clipToBounds()
        .onSizeChanged { shown = it.height }
    ) {
      Box(Modifier.wrapContentHeight(Alignment.Top, unbounded = true).onSizeChanged { full = it.height }) { content() }
      if (!open && full > shown) {
        val fade = remember(bg) { Brush.verticalGradient(listOf(Color.Transparent, bg)) }
        Box(Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(28.dp).background(fade))
      }
    }
    if (open || full > shown)
      Text(if (open) "Show less" else "Show more", color = Colors.primary, fontSize = 14.sp,
        fontWeight = FontWeight.Medium,
        modifier =
          Modifier.heightIn(min = 48.dp)
            .clip(RoundedCornerShape(8.dp))
            .clickable { open = !open }
            .padding(vertical = 14.dp, horizontal = 4.dp)
      )
  }
}

@Composable
fun QuestionCard(w: Item.Worker, open: () -> Unit) {
  val t = Tk
  val asked = w.settled != null
  Card(bg = if (asked) Colors.surfaceContainer else t.warnContainer) {
    Row(verticalAlignment = Alignment.CenterVertically) {
      ShapeTile(w.name, 40.dp, if (asked) Colors.surfaceContainerHighest else t.warn) {
        Icon(Icons.question, null, Modifier.size(22.dp), tint = if (asked) Palette.text3 else t.onWarn)
      }
      Spacer(Modifier.width(12.dp))
      Text(w.name, fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold,
        color = if (asked) Colors.onSurface else t.onWarnContainer, modifier = Modifier.weight(1f)
      )
      val settled = w.settled
      if (settled != null) Text(settled, style = Type.labelMedium, color = Palette.text3)
    }
    if (w.text.isNotEmpty()) {
      if (asked) Box(Modifier.heightIn(max = 60.dp).clipToBounds()) { Md(w.text, 14, Palette.text3) }
      else Md(w.text, 14, t.onWarnContainer)
    }
    if (w.settled == null)
      Button(open, Modifier.fillMaxWidth().heightIn(min = 48.dp),
        colors = ButtonDefaults.buttonColors(containerColor = t.warn, contentColor = t.onWarn)
      ) {
        Text("Answer", style = Type.labelLarge, fontWeight = FontWeight.SemiBold)
      }
  }
}

val OUTCOME =
  mapOf("approved" to "Allowed", "denied" to "Denied", "expired" to "Timed out (denied)",
    "restart" to "Canceled (server restarted)", "cancelled" to "Canceled"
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
        d.chosen.startsWith("Always allow") -> "Always allowed" + d.chosen.removePrefix("Always allow")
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
  val ex = Palette
  val code =
    SpanStyle(fontFamily = FontFamily.Monospace,
      background =
        if (o.broad) Tk.warn.copy(alpha = .2f).compositeOver(Tk.warnContainer)
        else Colors.surfaceContainerHighest
    )
  val small = SpanStyle(color = if (o.broad) Tk.onWarnContainer.copy(alpha = .85f) else ex.text3, fontSize = 12.sp)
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
        withStyle(small.copy(color = Tk.onWarnContainer, fontWeight = FontWeight.SemiBold)) {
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
  val ex = Palette
  val err = Colors.error
  val lines = detail.split('\n')
  val rest = lines.drop(1).let { if (it.firstOrNull() == "") it.drop(1) else it }
  return buildAnnotatedString {
    withStyle(SpanStyle(color = ex.text3)) { append(home(lines[0])) }
    for (l in rest) {
      append("\n")
      when {
        l.startsWith("-") -> withStyle(SpanStyle(color = err, background = BAD_BG)) { append(l) }
        l.startsWith("+") -> withStyle(SpanStyle(color = ex.ok, background = OK_BG)) { append(l) }
        else -> append(l)
      }
    }
  }
}

val PEN = icon("M4 20h4L19 9l-4-4L4 16zM13.5 6.5l4 4")
val PLAN = icon("M8 6h12M8 12h12M8 18h12M4 6h.01M4 12h.01M4 18h.01")

@Composable
private fun decisionColors(outcome: String?): Pair<Color, Color> {
  return when (outcome) {
    null -> Colors.primaryContainer to Colors.onPrimaryContainer
    "approved" -> OK_BG to Palette.ok
    "denied", "expired" -> BAD_BG to Colors.error
    else -> Colors.surfaceContainerHigh to Palette.text3
  }
}

@Composable
private fun outcomeColor(outcome: String?): Color =
  when (outcome) {
    "approved" -> Palette.ok
    "denied", "expired" -> Colors.error
    else -> Palette.text3
  }

private fun actorName(who: String, brand: String) = who.let { if (it.isEmpty() || it == "seimei") brand else it }

private fun approvalSub(a: Item.Approval, vm: Seimei): String? =
  when {
    a.options.isNotEmpty() ->
      a.sub.ifEmpty { if (a.action == "edit") home(a.detail.substringBefore('\n')).substringAfterLast('/') else "" }
    a.action == "edit" -> home(a.detail.substringBefore('\n'))
    a.action == "command" ->
      a.detail.split(CMD_WORD_RE).toSet().let { words ->
        vm.sessions
          .firstOrNull { it.str("name").isNotEmpty() && it.str("name") in words }
          ?.let { s -> "session ${s.str("name")}" + s.str("project").let { if (it.isEmpty()) "" else ", $it" } }
      }
    a.action == "browser" -> "Browser action"
    a.action == "desktop" -> "Desktop action"
    else -> null
  }

@Composable
private fun decisionSpecs(denyLabel: String, allowLabel: String, allowIcon: ImageVector?, sent: Boolean, tapped: String,
  slow: Boolean, allowKey: String, allowEnabled: Boolean = true, onDeny: () -> Unit, onAllow: (() -> Unit)?
): List<PressSpec> =
  listOfNotNull(
    PressSpec(denyLabel, onDeny, weight = 1f, pressedWeight = 1.3f, otherPressedWeight = .8f,
      busy = slow && tapped == "deny", alpha = if (sent && tapped != "deny") .38f else 1f
    ),
    onAllow?.let {
      PressSpec(allowLabel, it, icon = allowIcon, weight = 1.4f, pressedWeight = 1.9f, otherPressedWeight = 1.1f,
        tonal = false, enabled = allowEnabled, busy = slow && tapped == allowKey,
        alpha = if (sent && tapped != allowKey) .38f else 1f
      )
    }
  )

@Composable
fun ApprovalCard(a: Item.Approval, vm: Seimei) {
  var sent by remember(a.aid) { mutableStateOf(false) }
  var noting by remember(a.aid) { mutableStateOf(false) }
  var note by remember(a.aid) { mutableStateOf("") }
  val question = a.action == "question"
  val perm = a.options.isNotEmpty()
  val sub = approvalSub(a, vm)
  val (bg, fg) = decisionColors(a.outcome)
  var tapped by remember(a.aid) { mutableStateOf("") }
  val slow by
    produceState(false, sent) {
      value = false
      if (sent) {
        delay(200)
        value = true
      }
    }
  val view = LocalView.current
  fun answer(approve: Boolean, option: String?, note: String? = null, key: String = option ?: "") {
    if (sent) return
    sent = true
    tapped = key
    vm.decide(a.aid, approve, option, note,
      landed = { ok -> if (ok) Haptics.confirm(view) else Haptics.reject(view) }
    ) {
      sent = false
    }
  }
  fun held(key: String) = Modifier.alpha(if (sent && tapped != key) .38f else 1f)
  val actor = actorName(a.who, vm.brand)
  val who = if (a.subagent) "$actor's subagent" else actor
  val brief = question && a.outcome != null
  Card(highlight = a.outcome == null) {
    if (!brief)
      CardHead(if (a.action == "plan") PLAN else if (question) Icons.question else Icons.lock, bg, fg,
        if (question) "$who asked a question" else "$who wants to ${a.target}", sub, big = true
      )
    val box = Modifier.fillMaxWidth().heightIn(max = if (a.outcome == null) 220.dp else 80.dp)
    if (perm && a.action == "plan")
      Box(box.verticalScroll(rememberScrollState())) { Md(a.detail, 14, if (a.outcome == null) Colors.onSurface else Palette.text2) }
    else if (brief) Text(mdInline(a.detail), style = Type.bodyMedium, color = Palette.text2)
    else {
      val mono = !question
      val isDiff = perm && a.action == "edit"
      val text =
        when {
          isDiff -> diffText(a.detail)
          question -> mdInline(a.detail)
          else -> AnnotatedString(a.detail)
        }
      Text(text, style = Type.bodySmall.copy(fontFamily = if (mono) FontFamily.Monospace else null),
        color = if (a.outcome == null) Colors.onSurface else Palette.text2, softWrap = !isDiff,
        maxLines = if (a.outcome == null) Int.MAX_VALUE else 3, overflow = TextOverflow.Ellipsis,
        modifier =
          box
            .clip(RoundedCornerShape(12.dp))
            .background(Colors.surfaceContainerLowest)
            .padding(horizontal = 10.dp, vertical = 8.dp)
            .verticalScroll(rememberScrollState())
            .then(if (isDiff) Modifier.sideScroll(rememberScrollState()) else Modifier)
      )
    }
    val once = a.options.firstOrNull { it.id == "once" }
    val deny = a.options.firstOrNull { it.id == "deny" }
    val extra = a.options.filter { it.id != "once" && it.id != "deny" && it.kind != "deny" }
    if (a.outcome == null && extra.isNotEmpty() && !noting) {
      val t = Tk
      GroupedColumn(
        extra.map { o ->
          GroupRow(o.id) { shape ->
            ListRow(shape, held(o.id), bg = if (o.broad) t.warnContainer else Colors.surfaceContainerHigh,
              onClick = { answer(true, o.id) }, minHeight = 48.dp,
              padding = PaddingValues(horizontal = 16.dp, vertical = 13.dp),
              leading =
                if (o.broad) {
                  { Icon(Icons.fail, "Warning", Modifier.size(18.dp), tint = t.onWarnContainer) }
                } else null
            ) {
              Text(optionText(o), style = Type.bodyMedium, color = if (o.broad) t.onWarnContainer else Colors.onSurface)
            }
          }
        },
        outer = 12.dp
      )
    }
    if (a.outcome == null && noting) {
      val focus = remember { FocusRequester() }
      LaunchedEffect(Unit) { focus.requestFocus() }
      TextField(note, { note = it }, Modifier.fillMaxWidth().focusRequester(focus),
        placeholder = { Text(if (question) "Answer ${a.who}" else "Note for ${a.who}") }, minLines = 2, maxLines = 5,
        shape = RoundedCornerShape(12.dp), colors = fieldColors()
      )
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
      if (a.outcome != null)
        Text(settledText(a), style = if (brief) Type.bodyMedium else Type.labelMedium, fontWeight = FontWeight.Medium,
          color = outcomeColor(a.outcome), modifier = Modifier.weight(1f).padding(vertical = if (brief) 0.dp else 10.dp)
        )
      else if (noting) {
        Spacer(Modifier.weight(1f))
        TextButton({ noting = false }, enabled = !sent) { Text("Cancel") }
        Spacer(Modifier.width(4.dp))
        Button(
          { if (question) answer(true, "other", note.trim(), "note") else answer(false, "deny", note.trim(), "note") },
          enabled = !sent
        ) {
          BusyLabel(if (question) "Answer" else if (a.action == "plan") "Keep planning" else "Deny with note",
            slow && tapped == "note"
          )
        }
      } else {
        if (perm)
          FilledTonalIconButton({ if (!sent) noting = true }, Modifier.size(52.dp).then(held("pen"))) {
            Icon(PEN, if (question) "Write an answer" else "Add a note", Modifier.size(20.dp))
          }
        if (perm) Spacer(Modifier.width(8.dp))
        PressButtonGroup(
          decisionSpecs(
            deny?.label ?: "Deny",
            once?.label ?: "Allow",
            if (question) null else Icons.check,
            sent,
            tapped,
            slow,
            "once",
            onDeny = { answer(false, if (perm) "deny" else null, key = "deny") },
            onAllow = if (question) null else ({ answer(true, if (perm) "once" else null, key = "once") })
          ),
          Modifier.fillMaxWidth()
        )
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
  val ex = Palette
  var value by remember(a.aid) { mutableStateOf("") }
  var sent by remember(a.aid) { mutableStateOf("") }
  var error by remember(a.aid) { mutableStateOf("") }
  val view = LocalView.current
  LaunchedEffect(a.outcome) { if (a.outcome != null) value = "" }
  SecureWhile(a.outcome == null)
  val (bg, fg) = decisionColors(a.outcome)
  fun landed(err: String?) {
    sent = ""
    if (err == null) value = "" else error = err
    if (err == null) Haptics.confirm(view) else Haptics.reject(view)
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
    vm.decide(a.aid, false,
      landed = { ok -> if (ok) Haptics.confirm(view) else Haptics.reject(view) }
    ) {
      sent = ""
    }
  }
  val actor = actorName(a.who, vm.brand)
  Card(highlight = a.outcome == null) {
    CardHead(Icons.key, bg, fg, "$actor requested a secret", "Saved as ${s.name}", big = true)
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
      Text(mdInline(s.label), style = Type.bodyMedium, fontWeight = FontWeight.Medium,
        color = if (a.outcome == null) Colors.onSurface else ex.text2
      )
      if (a.outcome == null) {
        Text(mdInline(s.reason), style = Type.bodySmall, color = ex.text2)
        if (s.replaces)
          Text("Replaces the existing secret saved as ${s.name}.", style = Type.labelMedium, color = Tk.onWarnContainer,
            modifier =
              Modifier.fillMaxWidth()
                .clip(RoundedCornerShape(12.dp))
                .background(Tk.warnContainer)
                .padding(horizontal = 12.dp, vertical = 8.dp)
          )
      }
    }
    if (a.outcome == null) {
      Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        TextField(value,
          {
            value = it
            error = ""
          },
          Modifier.fillMaxWidth(), placeholder = { Text(if (s.multiline) "Paste secret" else "Enter or paste secret") },
          singleLine = !s.multiline, minLines = if (s.multiline) 3 else 1, maxLines = if (s.multiline) 6 else 1,
          textStyle = Type.bodyMedium.copy(fontFamily = FontFamily.Monospace),
          visualTransformation = if (s.multiline) VisualTransformation.None else PasswordVisualTransformation(),
          keyboardOptions =
            KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false,
              imeAction = if (s.multiline) ImeAction.Default else ImeAction.Done
            ),
          keyboardActions = KeyboardActions(onDone = { give() }), shape = RoundedCornerShape(12.dp),
          colors = fieldColors()
        )
        Text(error.ifEmpty { "Stored in a private file on the server and never posted to chat." },
          style = Type.labelMedium, color = if (error.isEmpty()) ex.text3 else Colors.error,
          modifier = Modifier.padding(horizontal = 4.dp)
        )
      }
      PressButtonGroup(
        decisionSpecs("Refuse", "Save", Icons.check, sent.isNotEmpty(), sent, sent == "give", "give",
          allowEnabled = value.isNotBlank() || sent == "give", onDeny = ::refuse, onAllow = ::give
        ),
        Modifier.fillMaxWidth()
      )
    } else
      Text(settledText(a), style = Type.labelMedium, fontWeight = FontWeight.Medium,
        color = if (a.outcome == "approved") ex.ok else Colors.error, modifier = Modifier.padding(vertical = 10.dp)
      )
  }
}

@Composable
fun GifBadge(modifier: Modifier = Modifier) {
  Text("GIF", color = Color.White, fontSize = 10.sp, fontWeight = FontWeight.SemiBold,
    modifier =
      modifier
        .clip(RoundedCornerShape(6.dp))
        .background(Color.Black.copy(alpha = .65f))
        .padding(horizontal = 5.dp, vertical = 1.dp)
  )
}

@Composable
fun Picture(vm: Seimei, name: String, modifier: Modifier, crop: Boolean = false, ratio: Float? = null) {
  val bmp by produceState<ImageBitmap?>(null, name) { value = vm.image(name) }
  val b = bmp
  val gif = name.endsWith(".gif", ignoreCase = true)
  val r = if (b != null && b.height > 0) b.width.toFloat() / b.height else (ratio ?: (4f / 3f))
  val fitRatio = if (crop) Modifier else Modifier.aspectRatio(r, matchHeightConstraintsFirst = r < 1f)
  if (b == null) Box(modifier.then(fitRatio).background(Colors.surfaceContainerHigh))
  else
    Box(modifier.then(fitRatio)) {
      Image(b, "Image, tap to open", Modifier.fillMaxSize(),
        contentScale = if (crop) ContentScale.Crop else ContentScale.Fit
      )
      if (gif) GifBadge(Modifier.align(Alignment.BottomStart).padding(6.dp))
    }
}

@Composable
fun Zoom(vm: Seimei, name: String, close: () -> Unit) {
  val thumb by produceState<ImageBitmap?>(null, name) { value = vm.image(name) }
  val full by produceState<ImageBitmap?>(null, name) { value = vm.image(name, full = true) }
  Lightbox(full ?: thumb, close, onSave = { vm.savePicture(name) }, saved = name in vm.picturesSaved,
    saving = name in vm.picturesSaving
  )
}

@Composable
fun ComposerBar(vm: Seimei, draft: String, onDraft: (String) -> Unit, hint: String, target: String, asrChat: String,
  attachments: List<Attachment>, onDetach: (Attachment) -> Unit, onPickPhotos: () -> Unit, onPickFiles: () -> Unit,
  onReceiveContent: (List<Uri>, String?, Any?) -> Unit, onSend: () -> Unit, running: Boolean, stopping: Boolean,
  onStop: () -> Unit, enabled: Boolean = true, maxLines: Int = 7, focus: FocusRequester? = null,
  modifier: Modifier = Modifier, topSlot: (@Composable () -> Unit)? = null
) {
  var menu by remember { mutableStateOf(false) }
  val view = LocalView.current
  val d = vm.dictation
  val typing = draft.isNotBlank() || attachments.isNotEmpty()
  Column(modifier.fillMaxWidth()) {
    topSlot?.invoke()
    if (enabled && target == "chat")
      SlashPicker(vm, draft) { text, submit ->
        onDraft(text)
        if (submit) onSend()
        runCatching { focus?.requestFocus() }
      }
    if (attachments.isNotEmpty())
      Row(Modifier.padding(bottom = 8.dp).sideScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp)
      ) {
        for (a in attachments) Box(Modifier.clip(RoundedCornerShape(12.dp))) {
          val doc = a as? Attachment.Doc
          val preview = doc?.preview ?: (a as? Attachment.Photo)?.preview
          val gif = doc?.gif ?: (a as? Attachment.Photo)?.gif ?: false
          if (preview != null) {
            Box(Modifier.size(64.dp), contentAlignment = Alignment.Center) {
              Image(preview, doc?.name, Modifier.fillMaxSize().alpha(if (doc?.uploading == true) .55f else 1f),
                contentScale = ContentScale.Crop
              )
              if (doc?.uploading == true) Loader(20.dp, contained = false)
              if (gif) GifBadge(Modifier.align(Alignment.BottomStart).padding(4.dp))
            }
          } else if (doc != null) {
            Row(
              Modifier.height(64.dp)
                .widthIn(max = 200.dp)
                .background(Colors.surfaceContainerHigh)
                .padding(start = 12.dp, end = 30.dp),
              verticalAlignment = Alignment.CenterVertically
            ) {
              if (doc.uploading) Loader(20.dp, contained = false)
              else Icon(Icons.doc, null, Modifier.size(20.dp), tint = Palette.text2)
              Spacer(Modifier.width(8.dp))
              Text(doc.name, style = Type.bodySmall, color = Palette.text2, maxLines = 2,
                overflow = TextOverflow.Ellipsis
              )
            }
          }
          Box(
            Modifier.align(Alignment.TopEnd)
              .size(48.dp)
              .clip(RoundedCornerShape(topEnd = 12.dp, bottomStart = 12.dp))
              .clickable { onDetach(a) },
            contentAlignment = Alignment.TopEnd
          ) {
            Box(Modifier.padding(2.dp).size(22.dp).clip(CircleShape).background(Color.Black.copy(alpha = .6f)),
              contentAlignment = Alignment.Center
            ) {
              Icon(Icons.close, "Remove", Modifier.size(12.dp), tint = Color.White)
            }
          }
        }
      }
    Row(verticalAlignment = Alignment.Bottom) {
      if (d.state == Dictation.State.RECORDING && d.target == target) RecordingBar(d, draft, Modifier.weight(1f))
      else
        Row(
          Modifier.weight(1f).heightIn(min = 52.dp).clip(RoundedCornerShape(26.dp)).background(Colors.surfaceContainerHigh),
          verticalAlignment = Alignment.Bottom
        ) {
          Box(Modifier.padding(start = 4.dp, bottom = 2.dp)) {
            IconButton({ menu = true }, Modifier.size(48.dp), enabled = enabled) {
              Icon(Icons.attach, "Attach", Modifier.size(22.dp), tint = Palette.text3)
            }
            DropdownMenu(menu, { menu = false }) {
              DropdownMenuItem({ Text("Photos") },
                {
                  menu = false
                  onPickPhotos()
                },
                leadingIcon = { Icon(Icons.photo, null) }
              )
              DropdownMenuItem({ Text("Files") },
                {
                  menu = false
                  onPickFiles()
                },
                leadingIcon = { Icon(Icons.doc, null) }
              )
            }
          }
          DraftField(draft, onDraft, hint, target, d,
            Modifier.weight(1f).padding(start = 8.dp, end = if (vm.asrOn) 0.dp else 16.dp, top = 15.dp, bottom = 15.dp),
            maxLines = maxLines, enabled = enabled, focus = focus, onReceiveContent = onReceiveContent
          )
          if (vm.asrOn) MicSlot(d, target, enabled = enabled) { vm.asrHint(asrChat, draft) }
        }
      Spacer(Modifier.width(8.dp))
      val stillBtn = reducedMotion()
      AnimatedContent(
        targetState = running && !typing,
        transitionSpec = {
          if (stillBtn) EnterTransition.None togetherWith ExitTransition.None
          else
            (scaleIn(ExpressiveMotion.fastSpatial(), initialScale = 0.8f) + fadeIn(ExpressiveMotion.fastEffects()))
              .togetherWith(
                scaleOut(ExpressiveMotion.fastSpatial(), targetScale = 0.8f) + fadeOut(ExpressiveMotion.fastEffects())
              )
        },
        label = "sendOrStop"
      ) { showStop ->
        val src = remember { MutableInteractionSource() }
        val pressed by src.collectIsPressedAsState()
        val cornerSpec = if (stillBtn) snap<Dp>() else ExpressiveMotion.fastSpatial()
        if (showStop) {
          val stopR by animateDpAsState(if (pressed) 10.dp else 16.dp, cornerSpec, label = "stopR")
          Box(
            Modifier.size(52.dp)
              .clip(RoundedCornerShape(stopR))
              .background(if (stopping) Colors.onSurface.copy(alpha = .12f) else Colors.primaryContainer)
              .clickable(interactionSource = src, indication = LocalIndication.current, enabled = !stopping,
                onClickLabel = if (stopping) "Stopping" else "Stop", onClick = {
                  Haptics.reject(view)
                  onStop()
                }
              )
              .semantics { contentDescription = if (stopping) "Stopping" else "Stop" },
            contentAlignment = Alignment.Center
          ) {
            Box(
              Modifier.size(16.dp)
                .clip(RoundedCornerShape(4.dp))
                .background(if (stopping) Colors.onSurface.copy(alpha = .38f) else Colors.onPrimaryContainer)
            )
          }
        } else {
          val sendR by animateDpAsState(if (pressed) 14.dp else 26.dp, cornerSpec, label = "sendR")
          val active = typing && enabled
          val bg = if (active) Colors.primary else Colors.onSurface.copy(alpha = 0.12f)
          val fg = if (active) Colors.onPrimary else Colors.onSurface.copy(alpha = 0.38f)
          Box(
            Modifier.size(52.dp)
              .clip(RoundedCornerShape(sendR))
              .background(bg)
              .clickable(interactionSource = src, indication = LocalIndication.current, enabled = active,
                onClickLabel = "Send", onClick = {
                  Haptics.clock(view)
                  onSend()
                }
              )
              .semantics { contentDescription = "Send" },
            contentAlignment = Alignment.Center
          ) {
            Icon(Icons.send, null, Modifier.size(20.dp), tint = fg)
          }
        }
      }
    }
  }
}

@Composable
private fun SlashPicker(vm: Seimei, draft: String, onPick: (String, Boolean) -> Unit) {
  val trimmed = draft.trimStart()
  if (!trimmed.startsWith("/") || trimmed.any { it.isWhitespace() }) return
  val query = trimmed.drop(1).lowercase()
  val list = vm.commands.filter { it.str("name").lowercase().startsWith(query) }.take(12)
  if (list.isEmpty()) return
  Column(
    Modifier.fillMaxWidth()
      .padding(bottom = 8.dp)
      .clip(RoundedCornerShape(16.dp))
      .background(Colors.surfaceContainerHigh)
      .heightIn(max = 280.dp)
      .verticalScroll(rememberScrollState())
      .padding(6.dp),
    verticalArrangement = Arrangement.spacedBy(2.dp)
  ) {
    for (c in list) {
      val name = c.str("name")
      val args = c.str("args")
      val summary = c.str("summary")
      val skill = c.str("kind") == "skill"
      Column(
        Modifier.fillMaxWidth()
          .clip(RoundedCornerShape(12.dp))
          .clickable { onPick(if (args.isNotEmpty()) "/$name " else "/$name", args.isEmpty()) }
          .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp)
      ) {
        Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
          Text("/$name", fontFamily = FontFamily.Monospace, fontWeight = FontWeight.SemiBold, fontSize = 14.sp,
            color = Colors.onSurface, maxLines = 1)
          if (args.isNotEmpty())
            Text(args, fontFamily = FontFamily.Monospace, fontSize = 12.sp, color = Palette.text3, maxLines = 1)
          if (skill)
            Text("SKILL", style = Type.labelSmall, color = Palette.text3,
              modifier = Modifier.clip(RoundedCornerShape(4.dp)).background(Colors.surfaceContainerHighest)
                .padding(horizontal = 4.dp, vertical = 1.dp))
        }
        if (summary.isNotEmpty()) Text(summary, style = Type.labelMedium, color = Palette.text2)
      }
    }
  }
}

@Composable
fun Composer(vm: Seimei) {
  val pick =
    rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(Seimei.MAX_IMAGES)) {
      vm.attach(it)
    }
  val pickFiles =
    rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { vm.attachFiles(it) }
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
    onPickPhotos = { pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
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
              .background(Colors.surfaceContainerHigh)
              .padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically
          ) {
            Icon(Icons.reply, null, Modifier.size(16.dp), tint = Palette.text2)
            Spacer(Modifier.width(8.dp))
            Text("Replying to: ${text.replace(WHITESPACE_RE, " ").trim()}", Modifier.weight(1f), style = Type.bodySmall,
              color = Palette.text2, maxLines = 1, overflow = TextOverflow.Ellipsis
            )
            IconButton(vm::cancelReply, Modifier.size(48.dp)) {
              Icon(Icons.close, "Cancel reply", Modifier.size(16.dp))
            }
          }
        }
      }
  )
}
