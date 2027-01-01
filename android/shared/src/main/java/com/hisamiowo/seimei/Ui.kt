package com.hisamiowo.seimei

import androidx.activity.BackEventCompat
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.interaction.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.selection.*
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.text.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.nestedscroll.*
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.*
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import androidx.compose.ui.window.*
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import androidx.lifecycle.repeatOnLifecycle
import com.hisamiowo.seimei.shared.R
import java.time.LocalDate
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

@OptIn(ExperimentalTextApi::class)
val Sans =
  FontFamily(
    listOf(400, 500, 600, 700).map { w ->
      Font(R.font.google_sans_flex, FontWeight(w), variationSettings = FontVariation.Settings(FontVariation.weight(w)))
    }
  )

val Colors: ColorScheme
  @Composable get() = MaterialTheme.colorScheme
val Type: Typography
  @Composable get() = MaterialTheme.typography
val Palette: Extra
  @Composable get() = LocalExtra.current
val Tk: Tokens
  @Composable get() = LocalTokens.current

/** Colors the Material roles do not name: good, warning, and the dimmer text tones. */
data class Extra(val ok: Color, val warn: Color, val text2: Color, val text3: Color)

val LocalExtra = staticCompositionLocalOf { Extra(MOCHA.ok, MOCHA.warn, MOCHA.text2, MOCHA.text3) }

/** Material 3 Expressive spring physics (matching MotionScheme.expressive()) shared across all UI transitions. */
object ExpressiveMotion {
  fun <T> fastSpatial(): FiniteAnimationSpec<T> = spring(dampingRatio = 0.6f, stiffness = 800f)

  fun <T> defaultSpatial(): FiniteAnimationSpec<T> = spring(dampingRatio = 0.8f, stiffness = 380f)

  fun <T> slowSpatial(): FiniteAnimationSpec<T> = spring(dampingRatio = 0.8f, stiffness = 200f)

  fun <T> fastEffects(): FiniteAnimationSpec<T> = spring(dampingRatio = 1f, stiffness = 3800f)

  fun <T> defaultEffects(): FiniteAnimationSpec<T> = spring(dampingRatio = 1f, stiffness = 1600f)

  fun <T> slowEffects(): FiniteAnimationSpec<T> = spring(dampingRatio = 1f, stiffness = 800f)
}

/** The user turned animations off (Remove animations, or animator duration scale 0): motion goes, states stay. */
@Composable
fun reducedMotion(): Boolean {
  val ctx = LocalContext.current
  val state = LocalLifecycleOwner.current.lifecycle.currentStateAsState().value
  return remember(state) {
    android.provider.Settings.Global.getFloat(ctx.contentResolver,
      android.provider.Settings.Global.ANIMATOR_DURATION_SCALE, 1f
    ) == 0f
  }
}

/** A row's corners in a segmented group: M3E 16dp outer on the group's ends, 4dp inner between rows. */
fun segment(i: Int, n: Int, outer: Dp = 16.dp, inner: Dp = 4.dp): Shape =
  RoundedCornerShape(if (i == 0) outer else inner, if (i == 0) outer else inner, if (i == n - 1) outer else inner,
    if (i == n - 1) outer else inner
  )

data class SegmentPosition(val top: Dp, val bottom: Dp, val shape: Shape)

val LocalSegmentPosition = compositionLocalOf<SegmentPosition?> { null }

data class GroupRow(val key: String, val content: @Composable (Shape) -> Unit)

fun LazyListScope.grouped(key: String, rows: List<GroupRow>, outer: Dp = 16.dp, inner: Dp = 4.dp, gap: Dp = 2.dp) {
  itemsIndexed(rows, key = { _, r -> "$key-${r.key}" }) { i, r ->
    val top = if (i == 0) outer else inner
    val bottom = if (i == rows.lastIndex) outer else inner
    val shape = RoundedCornerShape(top, top, bottom, bottom)
    CompositionLocalProvider(LocalSegmentPosition provides SegmentPosition(top, bottom, shape)) {
      Box(Modifier.padding(bottom = if (i < rows.lastIndex) gap else 0.dp)) {
        r.content(shape)
      }
    }
  }
}

@Composable
fun GroupedColumn(rows: List<GroupRow>, modifier: Modifier = Modifier, outer: Dp = 16.dp, inner: Dp = 4.dp,
  gap: Dp = 2.dp
) {
  Column(modifier) {
    rows.forEachIndexed { i, r ->
      val top = if (i == 0) outer else inner
      val bottom = if (i == rows.lastIndex) outer else inner
      val shape = RoundedCornerShape(top, top, bottom, bottom)
      CompositionLocalProvider(LocalSegmentPosition provides SegmentPosition(top, bottom, shape)) {
        Box(Modifier.padding(bottom = if (i < rows.lastIndex) gap else 0.dp)) {
          r.content(shape)
        }
      }
    }
  }
}

/** M3E section header: Title Small 14/20, weight 600, 16dp leading inset, quiet trailing metadata. */
@Composable
fun GroupTitle(
  title: String,
  color: Color = Palette.text2,
  trailing: String = "",
  modifier: Modifier = Modifier,
  start: Dp = 16.dp,
  end: Dp = 16.dp,
  top: Dp = 20.dp,
  bottom: Dp = 8.dp,
  trailingContent: (@Composable RowScope.() -> Unit)? = null
) {
  Row(
    modifier.fillMaxWidth().padding(start = start, end = end, top = top, bottom = bottom)
      .semantics { heading() },
    verticalAlignment = Alignment.CenterVertically
  ) {
    Text(
      title,
      Modifier.weight(1f),
      color = color,
      fontSize = 14.sp,
      lineHeight = 20.sp,
      fontWeight = FontWeight.SemiBold,
      maxLines = 2,
      overflow = TextOverflow.Ellipsis
    )
    if (trailing.isNotEmpty())
      Text(
        trailing,
        Modifier.padding(start = 8.dp),
        style = Type.labelMedium.copy(fontFeatureSettings = "tnum"),
        color = Palette.text3,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis
      )
    trailingContent?.invoke(this)
  }
}

@Composable
fun Fact(key: String, value: String, mono: Boolean = false, shape: Shape = RoundedCornerShape(16.dp)) {
  if (value.isEmpty()) return
  val cs = Colors
  Row(
    Modifier.fillMaxWidth()
      .heightIn(min = 48.dp)
      .clip(shape)
      .background(cs.surfaceContainerHigh)
      .padding(horizontal = 16.dp, vertical = 12.dp),
    verticalAlignment = Alignment.CenterVertically
  ) {
    Text(key, style = Type.bodyMedium, color = Palette.text3, modifier = Modifier.width(104.dp))
    Text(
      value,
      style =
        (if (mono) Type.bodySmall.copy(fontFamily = FontFamily.Monospace)
          else Type.bodyMedium)
          .copy(fontFeatureSettings = "tnum"),
      modifier = Modifier.weight(1f)
    )
  }
}

@Composable
fun TuneFact(key: String, value: String, shape: Shape = RoundedCornerShape(16.dp), onClick: () -> Unit) {
  val cs = Colors
  Row(
    Modifier.fillMaxWidth()
      .heightIn(min = 48.dp)
      .clip(shape)
      .background(cs.surfaceContainerHigh)
      .clickable(onClick = onClick)
      .padding(horizontal = 16.dp, vertical = 12.dp),
    verticalAlignment = Alignment.CenterVertically
  ) {
    Text(key, style = Type.bodyMedium, color = Palette.text3, modifier = Modifier.width(104.dp))
    Text(value.ifEmpty { "default" }, style = Type.bodyMedium, modifier = Modifier.weight(1f))
    Icon(Icons.chev, null, Modifier.size(18.dp), tint = Palette.text3)
  }
}

fun sheetBottomScrollGuard(): NestedScrollConnection =
  object : NestedScrollConnection {
    override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset =
      if (available.y < 0f) Offset(0f, available.y) else Offset.Zero

    override suspend fun onPostFling(consumed: androidx.compose.ui.unit.Velocity,
      available: androidx.compose.ui.unit.Velocity
    ): androidx.compose.ui.unit.Velocity =
      if (available.y < 0f) androidx.compose.ui.unit.Velocity(0f, available.y)
      else androidx.compose.ui.unit.Velocity.Zero
  }

/** The web's sheet: 28 corners, drag handle, 20 padding, headline title, a 14 gap, optional sticky footer. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SheetScaffold(onDismiss: () -> Unit, title: String = "", titleAnnotated: AnnotatedString? = null,
  footer: (@Composable () -> Unit)? = null, header: (@Composable () -> Unit)? = null,
  content: @Composable ColumnScope.() -> Unit
) {
  val cs = Colors
  val tall = LocalConfiguration.current.screenHeightDp.dp * .844f - 28.dp
  ModalBottomSheet(onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    containerColor = cs.surfaceContainer, shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
    dragHandle = { BottomSheetDefaults.DragHandle(color = cs.outline) }
  ) {
    Column(Modifier.fillMaxWidth().heightIn(max = tall).imePadding().navigationBarsPadding()) {
      Column(
        Modifier.fillMaxWidth()
          .weight(1f, fill = false)
          .nestedScroll(remember { sheetBottomScrollGuard() })
          .verticalScroll(rememberScrollState())
          .padding(start = 20.dp, end = 20.dp, top = 4.dp, bottom = if (footer != null) 12.dp else 16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)
      ) {
        if (header != null) header()
        else if (titleAnnotated != null)
          Text(titleAnnotated, style = Type.headlineSmall, fontWeight = FontWeight.Medium)
        else if (title.isNotEmpty()) Text(title, style = Type.headlineSmall, fontWeight = FontWeight.Medium)
        content()
      }
      if (footer != null) {
        Box(
          Modifier.fillMaxWidth()
            .background(cs.surfaceContainer)
            .padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 14.dp)
        ) {
          footer()
        }
      }
    }
  }
}

@Composable
fun InfoPill(text: String, bg: Color, fg: Color) {
  Text(text, Modifier.clip(RoundedCornerShape(999.dp)).background(bg).padding(horizontal = 10.dp, vertical = 3.dp),
    style = Type.labelMedium, fontWeight = FontWeight.Medium, color = fg, maxLines = 1,
    overflow = TextOverflow.Ellipsis
  )
}

@Composable
fun SheetRing(pct: Int) {
  val n = pct.coerceIn(0, 100)
  val track = Colors.surfaceContainerHighest
  val fill = if (n >= 80) Tk.warn else Colors.primary
  Box(Modifier.size(44.dp), contentAlignment = Alignment.Center) {
    Canvas(Modifier.size(38.dp)) {
      val w = 3.dp.toPx()
      val r = Size(size.width - w, size.height - w)
      drawArc(track, 0f, 360f, false, Offset(w / 2, w / 2), r, style = Stroke(w))
      drawArc(fill, -90f, 360f * n / 100, false, Offset(w / 2, w / 2), r,
        style = Stroke(w, cap = StrokeCap.Round)
      )
    }
    Text("$n%", style = Type.labelSmall.copy(fontFeatureSettings = "tnum"), fontWeight = FontWeight.SemiBold,
      color = Palette.text2
    )
  }
}

@Composable
fun SheetHero(identity: @Composable () -> Unit, title: String, pct: Int? = null,
  pills: @Composable RowScope.() -> Unit
) {
  Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
    identity()
    Spacer(Modifier.width(12.dp))
    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
      Text(title, style = Type.headlineSmall, fontWeight = FontWeight.SemiBold, maxLines = 2,
        overflow = TextOverflow.Ellipsis
      )
      Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
        content = pills
      )
    }
    if (pct != null) {
      Spacer(Modifier.width(8.dp))
      SheetRing(pct)
    }
  }
}

@Composable
private fun SheetStatCard(label: String, value: String, sub: String, modifier: Modifier = Modifier) {
  Column(modifier.heightIn(min = 88.dp).clip(RoundedCornerShape(16.dp)).background(Colors.surfaceContainerHigh)
    .padding(horizontal = 12.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(2.dp)
  ) {
    Text(label, style = Type.labelSmall, color = Palette.text3)
    Text(value, style = Type.titleMedium.copy(fontFeatureSettings = "tnum"), fontWeight = FontWeight.SemiBold,
      maxLines = 1, overflow = TextOverflow.Ellipsis
    )
    Text(sub, style = Type.labelSmall, color = Palette.text3, maxLines = 1, overflow = TextOverflow.Ellipsis)
  }
}

@Composable
fun SheetStatTrio(cost: String, costSub: String, tokens: String, tokensSub: String, time: String, timeSub: String) {
  Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
    SheetStatCard("Cost", cost, costSub, Modifier.weight(1f))
    SheetStatCard("Tokens", tokens, tokensSub, Modifier.weight(1f))
    SheetStatCard("Time", time, timeSub, Modifier.weight(1f))
  }
}

@Composable
fun SheetItem(title: String, sub: String = "", shape: Shape = RoundedCornerShape(16.dp), mono: Boolean = false,
  onClick: (() -> Unit)? = null, trailing: (@Composable RowScope.() -> Unit)? = null
) {
  val trail: (@Composable RowScope.() -> Unit)? =
    trailing ?: if (onClick != null) {
      { Icon(Icons.chev, null, Modifier.size(18.dp), tint = Palette.text3) }
    } else null
  ListRow(shape, bg = Colors.surfaceContainerHigh, onClick = onClick, minHeight = 56.dp,
    padding = PaddingValues(horizontal = 16.dp, vertical = 10.dp), trailing = trail
  ) {
    Text(title, style = Type.bodyMedium, fontWeight = FontWeight.Medium, color = Colors.onSurface, maxLines = 2,
      overflow = TextOverflow.Ellipsis
    )
    if (sub.isNotEmpty())
      Text(mdInline(sub),
        style = if (mono) Type.bodySmall.copy(fontFamily = FontFamily.Monospace) else Type.bodySmall,
        color = Palette.text3, maxLines = if (mono) 2 else 1, overflow = TextOverflow.Ellipsis
      )
  }
}

@Composable
fun SheetToggleHeader(title: String, expanded: Boolean, onToggle: () -> Unit) {
  val deg by
    animateFloatAsState(if (expanded) 180f else 0f, if (reducedMotion()) snap<Float>() else ExpressiveMotion.fastSpatial(),
      label = "sheetChev"
    )
  Row(
    Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(16.dp))
      .background(Colors.surfaceContainerHigh).clickable(onClick = onToggle)
      .padding(horizontal = 16.dp, vertical = 10.dp)
      .semantics { stateDescription = if (expanded) "Expanded" else "Collapsed"; role = Role.Button },
    verticalAlignment = Alignment.CenterVertically
  ) {
    Text(title, Modifier.weight(1f), style = Type.titleSmall, fontWeight = FontWeight.SemiBold,
      color = Palette.text2
    )
    Icon(Icons.expand, null, Modifier.size(20.dp).rotate(deg), tint = Palette.text3)
  }
}

/** Shared M3 Expressive connected button group: 48dp touch targets, 2dp gaps, outer pill and 8dp inner corners that morph to 4dp on press and pill when selected. */
@Composable
fun ConnectedButtonGroup(options: List<Pair<String, String>>, selected: String, onSelect: (String) -> Unit,
  modifier: Modifier = Modifier, fillWidth: Boolean = true, compact: Boolean = false, height: Dp = 48.dp
) {
  val cs = Colors
  val view = LocalView.current
  val still = reducedMotion()
  val cornerSpec = if (still) snap<Dp>() else ExpressiveMotion.fastSpatial()
  val colorSpec = if (still) snap<Color>() else ExpressiveMotion.fastEffects()
  val outer = if (compact) 18.dp else 24.dp
  val visual = height.coerceIn(32.dp, 56.dp)
  Row((if (fillWidth) modifier.fillMaxWidth() else modifier).selectableGroup(),
    horizontalArrangement = Arrangement.spacedBy(2.dp)
  ) {
    for ((i, opt) in options.withIndex()) {
      val (value, label) = opt
      val on = value == selected
      val src = remember { MutableInteractionSource() }
      val pressed by src.collectIsPressedAsState()
      val targetInner = when {
        on -> outer
        pressed -> 4.dp
        else -> 8.dp
      }
      val inner by animateDpAsState(targetInner, cornerSpec, label = "corner")
      val start = if (i == 0) outer else inner
      val end = if (i == options.lastIndex) outer else inner
      val shape = RoundedCornerShape(start, end, end, start)
      val bg by animateColorAsState(
        if (compact) (if (on) Tk.tonal else cs.surfaceContainer) else (if (on) cs.primary else cs.surfaceContainerHigh),
        colorSpec,
        label = "segBg"
      )
      val fg by animateColorAsState(
        if (compact) (if (on) Tk.onTonal else Tk.text2) else (if (on) cs.onPrimary else cs.onSurface),
        colorSpec,
        label = "segFg"
      )
      val cell = (if (fillWidth) Modifier.weight(1f) else Modifier).heightIn(min = 48.dp)
      Box(
        cell.selectable(selected = on, interactionSource = src, indication = null, role = Role.RadioButton) {
          if (!on) Haptics.segment(view)
          onSelect(value)
        },
        contentAlignment = Alignment.Center
      ) {
        Box(
          Modifier
            .then(if (fillWidth) Modifier.fillMaxWidth() else Modifier)
            .height(visual)
            .clip(shape)
            .background(bg)
            .indication(src, androidx.compose.foundation.LocalIndication.current)
            .padding(horizontal = if (compact) 12.dp else 8.dp),
          contentAlignment = Alignment.Center
        ) {
          Text(label, style = if (compact) Type.labelMedium else Type.labelLarge,
            fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium, color = fg, maxLines = 1,
            overflow = TextOverflow.Ellipsis
          )
        }
      }
    }
  }
}

/** A button that morphs its corners while pressed. */
@Composable
fun PressButton(onClick: () -> Unit, modifier: Modifier = Modifier, tonal: Boolean = true, enabled: Boolean = true,
  content: @Composable RowScope.() -> Unit
) {
  val src = remember { MutableInteractionSource() }
  val down by src.collectIsPressedAsState()
  val r by
    animateDpAsState(if (down) 12.dp else 26.dp, if (reducedMotion()) snap() else ExpressiveMotion.fastSpatial(),
      label = "pressR"
    )
  val shape = RoundedCornerShape(r)
  if (tonal)
    FilledTonalButton(
      onClick,
      modifier.heightIn(min = 52.dp),
      enabled = enabled,
      shape = shape,
      interactionSource = src,
      content = content
    )
  else
    Button(onClick, modifier.heightIn(min = 52.dp), enabled = enabled, shape = shape, interactionSource = src,
      content = content
    )
}

data class PressSpec(val label: String, val onClick: () -> Unit, val icon: ImageVector? = null, val weight: Float = 1f,
  val pressedWeight: Float = 1f, val otherPressedWeight: Float = 1f, val tonal: Boolean = true,
  val enabled: Boolean = true, val busy: Boolean = false, val alpha: Float = 1f
)

/** Two or more buttons whose widths and corners morph together while one is pressed. */
@Composable
fun PressButtonGroup(specs: List<PressSpec>, modifier: Modifier = Modifier, gap: Dp = 2.dp) {
  val sources = remember(specs.size) { List(specs.size) { MutableInteractionSource() } }
  val downs = sources.map { it.collectIsPressedAsState().value }
  val still = reducedMotion()
  val fast = if (still) snap<Float>() else ExpressiveMotion.fastSpatial()
  val cornerSpec = if (still) snap<Dp>() else ExpressiveMotion.fastSpatial()
  Row(modifier, verticalAlignment = Alignment.CenterVertically) {
    specs.forEachIndexed { i, s ->
      if (i > 0) Spacer(Modifier.width(gap))
      val anyOther = downs.indices.any { it != i && downs[it] }
      val w by
        animateFloatAsState(if (downs[i]) s.pressedWeight else if (anyOther) s.otherPressedWeight else s.weight, fast,
          label = "pressW$i"
        )
      val r by animateDpAsState(if (downs[i]) 12.dp else 26.dp, cornerSpec, label = "pressR$i")
      val shape = RoundedCornerShape(r)
      val m = Modifier.weight(w).heightIn(min = 52.dp).alpha(s.alpha)
      val content: @Composable RowScope.() -> Unit = {
        if (s.icon != null) {
          Icon(s.icon, null, Modifier.size(20.dp).alpha(if (s.busy) 0f else 1f))
          Spacer(Modifier.width(8.dp))
        }
        if (s.busy) BusyLabel(s.label, true) else Text(s.label)
      }
      if (s.tonal)
        FilledTonalButton(s.onClick, m, enabled = s.enabled, shape = shape, interactionSource = sources[i],
          content = content
        )
      else Button(s.onClick, m, enabled = s.enabled, shape = shape, interactionSource = sources[i], content = content)
    }
  }
}

/** Swipe left to run [onAction]; a tick when the swipe crosses the threshold. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SwipeAction(onAction: () -> Unit, actionLabel: String, icon: ImageVector, shape: Shape = RoundedCornerShape(16.dp),
  enabled: Boolean = true, gap: Dp = 2.dp, content: @Composable () -> Unit
) {
  val cs = Colors
  val state = rememberSwipeToDismissBoxState()
  val scope = rememberCoroutineScope()
  val haptic = LocalHapticFeedback.current
  LaunchedEffect(state) {
    androidx.compose.runtime
      .snapshotFlow { state.targetValue }
      .collect {
        if (it == SwipeToDismissBoxValue.EndToStart)
          haptic.performHapticFeedback(HapticFeedbackType.GestureThresholdActivate)
      }
  }
  SwipeToDismissBox(
    state,
    modifier = if (gap > 0.dp) Modifier.padding(bottom = gap) else Modifier,
    backgroundContent = {
      Row(Modifier.fillMaxSize().clip(shape).background(cs.secondaryContainer).padding(end = 24.dp),
        horizontalArrangement = Arrangement.End, verticalAlignment = Alignment.CenterVertically
      ) {
        Icon(icon, null, Modifier.size(20.dp), tint = cs.onSecondaryContainer)
        Spacer(Modifier.width(8.dp))
        Text(actionLabel, style = Type.labelLarge, color = cs.onSecondaryContainer)
      }
    },
    enableDismissFromStartToEnd = false,
    gesturesEnabled = enabled,
    onDismiss = {
      if (it == SwipeToDismissBoxValue.EndToStart) onAction()
      scope.launch { state.snapTo(SwipeToDismissBoxValue.Settled) }
    }
  ) {
    Box(
      Modifier.clip(shape).semantics {
        customActions =
          listOf(
            CustomAccessibilityAction(actionLabel) {
              onAction()
              true
            }
          )
      }
    ) {
      content()
    }
  }
}

/** A standard list row: M3E spring corner morph on hover/press/select, background, click, leading/trailing slots. */
@Composable
fun ListRow(shape: Shape, modifier: Modifier = Modifier, bg: Color = Colors.surfaceContainer,
  onClick: (() -> Unit)? = null, minHeight: Dp = 72.dp,
  padding: PaddingValues = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
  selected: Boolean = false, pressCorner: Dp? = null,
  leading: (@Composable () -> Unit)? = null, trailing: (@Composable RowScope.() -> Unit)? = null,
  content: @Composable ColumnScope.() -> Unit
) {
  val seg = LocalSegmentPosition.current
  val still = reducedMotion()
  val cornerSpec = if (still) snap<Dp>() else ExpressiveMotion.fastSpatial()
  val src = if (onClick != null) remember { MutableInteractionSource() } else null
  val pressed = src?.collectIsPressedAsState()?.value ?: false
  val hovered = src?.collectIsHoveredAsState()?.value ?: false
  val focused = src?.collectIsFocusedAsState()?.value ?: false
  val resolvedShape =
    when {
      seg != null && shape == seg.shape && (onClick != null || selected) -> {
        val targetTop = when {
          selected || pressed || focused -> 16.dp
          hovered -> 12.dp
          else -> seg.top
        }
        val targetBot = when {
          selected || pressed || focused -> 16.dp
          hovered -> 12.dp
          else -> seg.bottom
        }
        val top by animateDpAsState(targetTop, cornerSpec, label = "segTop")
        val bot by animateDpAsState(targetBot, cornerSpec, label = "segBot")
        RoundedCornerShape(top, top, bot, bot)
      }
      pressCorner != null && onClick != null -> {
        val r by animateDpAsState(if (pressed) pressCorner else 24.dp, cornerSpec, label = "rowR")
        RoundedCornerShape(r)
      }
      else -> shape
    }
  Row(
    modifier
      .fillMaxWidth()
      .heightIn(min = minHeight)
      .clip(resolvedShape)
      .background(bg)
      .let {
        if (onClick != null)
          it.clickable(interactionSource = src, indication = LocalIndication.current, onClick = onClick)
        else it
      }
      .padding(padding),
    verticalAlignment = Alignment.CenterVertically
  ) {
    if (leading != null) {
      leading()
      Spacer(Modifier.width(12.dp))
    }
    Column(Modifier.weight(1f), content = content)
    trailing?.invoke(this)
  }
}

/** Shared expressive empty state with tonal icon container, title, subtitle, and optional CTA. */
@Composable
fun EmptyState(icon: ImageVector, title: String, subtitle: String = "", action: Pair<String, () -> Unit>? = null) {
  val cs = Colors
  Column(Modifier.fillMaxSize().padding(32.dp), verticalArrangement = Arrangement.Center,
    horizontalAlignment = Alignment.CenterHorizontally
  ) {
    Box(Modifier.size(56.dp).clip(RoundedCornerShape(18.dp)).background(cs.surfaceContainerHigh),
      contentAlignment = Alignment.Center
    ) {
      Icon(icon, null, Modifier.size(26.dp), tint = Palette.text2)
    }
    Spacer(Modifier.height(16.dp))
    Text(title, style = Type.titleMedium, fontWeight = FontWeight.Medium, textAlign = TextAlign.Center)
    if (subtitle.isNotEmpty())
      Text(subtitle, Modifier.padding(top = 6.dp), style = Type.bodyMedium, color = Palette.text3,
        textAlign = TextAlign.Center
      )
    if (action != null) {
      Spacer(Modifier.height(16.dp))
      FilledTonalButton(action.second, Modifier.heightIn(min = 48.dp)) { Text(action.first) }
    }
  }
}

/** Leaf relative timestamp so list screens do not recompose every 30s; adapts cadence by age and stops at 24h. */
@Composable
fun RelativeTimeText(since: Double, done: Boolean, style: androidx.compose.ui.text.TextStyle, color: Color,
  fontWeight: FontWeight? = null
) {
  val lifecycle = LocalLifecycleOwner.current.lifecycle
  val label by
    produceState(if (done) whenText(since) else short(since), since, done, lifecycle) {
      lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
        while (true) {
          value = if (done) whenText(since) else short(since)
          val ageS = maxOf(0L, (System.currentTimeMillis() / 1000.0 - since).toLong())
          val wait =
            when {
              ageS < 3600L -> 30_000L
              ageS < 86_400L -> 15 * 60_000L
              else -> break
            }
          delay(wait)
        }
      }
    }
  Text(label, style = style, color = color, fontWeight = fontWeight)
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

fun toolIcon(name: String) =
  when {
    name == "Bash" -> Icons.bash
    name == "Read" -> Icons.read
    name in setOf("Edit", "Write", "MultiEdit", "NotebookEdit") -> Icons.edit
    name in setOf("Grep", "Glob") -> Icons.search
    name.startsWith("Web") -> Icons.web
    else -> Icons.tool
  }

/** Renders inline Markdown formatting (bold, italic, code, links, math) into an AnnotatedString. */
@Composable
fun mdInline(src: String, linkColor: Color = Colors.primary, codeBg: Color = Colors.surfaceContainerHigh
): AnnotatedString {
  val colors = remember(linkColor, codeBg) { MdColors(linkColor, codeBg) }
  val parser = remember(colors) { Markdown(colors) }
  return remember(src, parser) { parser.inline(src) }
}

/** Shared Markdown block renderer; phone and wear pass their own copy and local-image hooks. */
@Composable
fun MarkdownView(blocks: List<Block>, size: Int = 16, color: Color = Colors.onSurface, select: Boolean = true,
  onCopy: ((String) -> Unit)? = null,
  onLocalImage: @Composable (String, String) -> Unit = { _, alt -> Text(alt, color = color) }
) {
  val body: @Composable () -> Unit = { Blocks(blocks, size, color, onCopy, onLocalImage) }
  if (select) androidx.compose.foundation.text.selection.SelectionContainer { body() } else body()
}

@Composable
fun Blocks(blocks: List<Block>, size: Int, color: Color, onCopy: ((String) -> Unit)? = null,
  onLocalImage: @Composable (String, String) -> Unit = { _, alt -> Text(alt, color = color) }
) {
  Column(verticalArrangement = Arrangement.spacedBy((size * 0.6f).dp)) {
    for (b in blocks) when (b) {
      is Block.Para -> Text(b.text, fontSize = size.sp, lineHeight = (size * 1.5f).sp, color = color)
      is Block.Heading ->
        Text(
          b.text,
          fontSize =
            (when (b.level) {
                1 -> size + 4
                2 -> size + 2
                else -> size
              })
              .sp,
          lineHeight = (size * 1.5f).sp,
          fontWeight = FontWeight.SemiBold,
          color = color,
          modifier = Modifier.padding(top = 6.dp)
        )
      is Block.Code -> {
        val clip = LocalClipboard.current
        val scope = rememberCoroutineScope()
        Box(
          Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(Colors.surfaceContainerLowest)
        ) {
          Text(
            b.text,
            fontFamily = FontFamily.Monospace,
            fontSize = (size - 2).sp,
            lineHeight = ((size - 2) * 1.55f).sp,
            color = color,
            softWrap = false,
            modifier =
              Modifier.fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(start = 12.dp, end = 48.dp, top = 10.dp, bottom = 10.dp)
          )
          Box(
            Modifier.align(Alignment.TopEnd)
              .padding(4.dp)
              .clip(CircleShape)
              .background(Colors.surfaceContainerLowest.copy(alpha = 0.92f))
          ) {
            IconButton(
              {
                scope.launch {
                  clip.setClipEntry(
                    androidx.compose.ui.platform.ClipEntry(android.content.ClipData.newPlainText("code", b.text))
                  )
                }
                onCopy?.invoke("Copied code")
              },
              Modifier.size(48.dp)
            ) {
              Icon(Icons.copy, "Copy code", Modifier.size(16.dp), tint = Palette.text3)
            }
          }
        }
      }
      is Block.Math -> {
        val formatted = remember(b.tex) { formatMath(b.tex) }
        Box(
          Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(Colors.surfaceContainerLowest)
        ) {
          Text(
            formatted,
            fontFamily = FontFamily.Monospace,
            fontSize = (size - 1).sp,
            lineHeight = ((size - 1) * 1.55f).sp,
            color = color,
            softWrap = false,
            modifier =
              Modifier.fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 14.dp, vertical = 10.dp)
          )
        }
      }
      is Block.LocalImage -> onLocalImage(b.path, b.alt)
      is Block.Quote ->
        Row(Modifier.padding(start = 2.dp).height(IntrinsicSize.Min)) {
          Box(Modifier.width(2.dp).fillMaxHeight().background(Colors.outline))
          Spacer(Modifier.width(12.dp))
          Box(Modifier.weight(1f)) { Blocks(b.blocks, size, Palette.text2, onCopy, onLocalImage) }
        }
      is Block.Bullets ->
        Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
          b.items.forEachIndexed { i, it ->
            Row(Modifier.fillMaxWidth()) {
              Text(if (b.ordered) "${b.start + i}." else "•", fontSize = size.sp, lineHeight = (size * 1.5f).sp,
                color = color, textAlign = TextAlign.End,
                modifier = Modifier.width((size * 1.4f).dp).padding(end = 5.dp)
              )
              Box(Modifier.weight(1f)) { Blocks(it, size, color, onCopy, onLocalImage) }
            }
          }
        }
      Block.Rule ->
        Box(
          Modifier.fillMaxWidth()
            .padding(vertical = 6.dp)
            .height(2.dp)
            .clip(CircleShape)
            .background(Colors.surfaceContainerHigh)
        )
      is Block.Table ->
        BoxWithConstraints(Modifier.fillMaxWidth()) {
          val scroll = rememberScrollState()
          val cols = maxOf(1, b.head.size, b.rows.maxOfOrNull { it.size } ?: 0)
          val cell = maxOf(140.dp, maxWidth / cols)
          Box(
            Modifier.clip(RoundedCornerShape(16.dp))
              .background(Colors.surfaceContainer)
              .height(IntrinsicSize.Min)
          ) {
            Box(Modifier.horizontalScroll(scroll)) {
              Column(Modifier.width(IntrinsicSize.Max)) {
                Box(Modifier.fillMaxWidth().background(Colors.surfaceContainerHigh)) {
                  TableRow(b.head, head = true, size, cell)
                }
                b.rows.forEachIndexed { i, r ->
                  Box(
                    Modifier.fillMaxWidth()
                      .background(
                        if (i % 2 == 1) Colors.surfaceContainerHigh.copy(alpha = 0.45f) else Color.Transparent
                      )
                  ) {
                    TableRow(r, head = false, size, cell)
                  }
                }
              }
            }
            val shade = Colors.surfaceContainer.copy(alpha = .85f)
            val endFade = remember(shade) { Brush.horizontalGradient(listOf(Color.Transparent, shade)) }
            val startFade = remember(shade) { Brush.horizontalGradient(listOf(shade, Color.Transparent)) }
            if (scroll.canScrollForward)
              Box(Modifier.align(Alignment.CenterEnd).fillMaxHeight().width(16.dp).background(endFade))
            if (scroll.canScrollBackward)
              Box(Modifier.align(Alignment.CenterStart).fillMaxHeight().width(16.dp).background(startFade))
          }
        }
    }
  }
}

@Composable
fun TableRow(cells: List<AnnotatedString>, head: Boolean, size: Int, cell: Dp = 140.dp) {
  Row {
    for (c in cells) Text(c, fontSize = (size - 2).sp, lineHeight = 20.sp,
      fontWeight = if (head) FontWeight.SemiBold else null, color = if (head) Palette.text2 else Colors.onSurface,
      modifier = Modifier.width(cell).padding(horizontal = 12.dp, vertical = 10.dp)
    )
  }
}

/** A picture full screen: pinch or double-tap to zoom, drag to look around, tap to close when not zoomed. */
@Composable
fun Lightbox(bitmap: ImageBitmap?, onClose: () -> Unit, onSave: (() -> Unit)? = null, saved: Boolean = false,
  saving: Boolean = false, saveLabel: String = "Download original"
) {
  var scale by remember { mutableFloatStateOf(1f) }
  var offset by remember { mutableStateOf(Offset.Zero) }
  var size by remember { mutableStateOf(IntSize.Zero) }
  fun clamp(o: Offset, s: Float) =
    Offset(o.x.coerceIn(-size.width * (s - 1) / 2, size.width * (s - 1) / 2),
      o.y.coerceIn(-size.height * (s - 1) / 2, size.height * (s - 1) / 2)
    )
  Dialog(onClose, DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
    Box(
      Modifier.fillMaxSize()
        .background(Color.Black)
        .onSizeChanged { size = it }
        .pointerInput(Unit) {
          detectTapGestures(
            onTap = { if (scale == 1f) onClose() },
            onDoubleTap = { p ->
              if (scale > 1f) {
                scale = 1f
                offset = Offset.Zero
              } else {
                scale = 2.5f
                offset = clamp((Offset(size.width / 2f, size.height / 2f) - p) * 1.5f, 2.5f)
              }
            }
          )
        }
        .pointerInput(Unit) {
          detectTransformGestures { _, pan, zoom, _ ->
            scale = (scale * zoom).coerceIn(1f, 8f)
            offset = if (scale == 1f) Offset.Zero else clamp(offset + pan, scale)
          }
        },
      contentAlignment = Alignment.Center
    ) {
      if (bitmap == null) Loader(40.dp, contained = false, color = Color.White)
      else
        Image(
          bitmap,
          null,
          Modifier.fillMaxSize().graphicsLayer {
            scaleX = scale
            scaleY = scale
            translationX = offset.x
            translationY = offset.y
          },
          contentScale = ContentScale.Fit
        )
      Row(Modifier.align(Alignment.TopEnd).statusBarsPadding().padding(8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp)
      ) {
        if (onSave != null)
          FilledTonalIconButton(onSave, enabled = !saving && !saved) {
            when {
              saving -> Loader(20.dp, contained = false, color = Colors.onSecondaryContainer)
              saved -> Icon(Icons.check, "Saved", Modifier.size(20.dp))
              else -> Icon(Icons.download, saveLabel, Modifier.size(20.dp))
            }
          }
        FilledTonalIconButton(onClose) { Icon(Icons.close, "Close", Modifier.size(20.dp)) }
      }
    }
  }
}

/** A 1/2/3-column image grid with a GIF badge; [cell] draws each image. */
@Composable
fun ImageGrid(images: List<String>, max: Int = 4, modifier: Modifier = Modifier, cell: @Composable (String) -> Unit) {
  if (images.isEmpty()) return
  if (images.size == 1) {
    cell(images[0])
    return
  }
  val cols = if (images.size == 2 || images.size == 4) 2 else 3
  Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
    for (row in images.take(max).chunked(cols)) {
      Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        for (name in row) Box(Modifier.weight(1f)) { cell(name) }
        repeat(cols - row.size) { Spacer(Modifier.weight(1f)) }
      }
    }
  }
}

@Composable
fun FormField(label: String, value: String, onChange: (String) -> Unit, placeholder: String = "", mono: Boolean = false,
  lines: Int = 1, error: String? = null, keyboardOptions: KeyboardOptions = KeyboardOptions.Default
) {
  TextField(
    value,
    onChange,
    Modifier.fillMaxWidth(),
    label = if (label.isNotEmpty()) ({ Text(label) }) else null,
    placeholder = if (placeholder.isNotEmpty()) ({ Text(placeholder) }) else null,
    singleLine = lines == 1,
    minLines = lines,
    textStyle =
      if (mono) Type.bodyMedium.copy(fontFamily = FontFamily.Monospace)
      else Type.bodyMedium,
    isError = error != null,
    supportingText = error?.let { { Text(it) } },
    keyboardOptions = keyboardOptions,
    shape = RoundedCornerShape(16.dp),
    colors = fieldColors()
  )
}

@Composable
fun ToggleRow(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
  val view = LocalView.current
  Row(
    Modifier.fillMaxWidth()
      .heightIn(min = 48.dp)
      .clip(RoundedCornerShape(12.dp))
      .toggleable(value = checked, onValueChange = {
        Haptics.toggle(view, it)
        onChange(it)
      })
      .padding(horizontal = 12.dp, vertical = 8.dp),
    verticalAlignment = Alignment.CenterVertically
  ) {
    Text(label, Modifier.weight(1f), style = Type.bodyMedium)
    androidx.compose.material3.Switch(checked = checked, onCheckedChange = null)
  }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ChipRow(label: String, options: List<String>, selected: String, labelOf: (String) -> String = { it },
  onSelect: (String) -> Unit
) {
  val cs = Colors
  val view = LocalView.current
  val still = reducedMotion()
  val cornerSpec = if (still) snap<Dp>() else ExpressiveMotion.fastSpatial()
  val colorSpec = if (still) snap<Color>() else ExpressiveMotion.fastEffects()
  Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
    if (label.isNotEmpty()) Text(label, style = Type.labelMedium, color = Palette.text3)
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
      for (o in options) {
        val on = o == selected
        val src = remember { MutableInteractionSource() }
        val pressed by src.collectIsPressedAsState()
        val r by animateDpAsState(if (pressed) 8.dp else if (on) 20.dp else 12.dp, cornerSpec, label = "chipR")
        val bg by animateColorAsState(if (on) cs.primaryContainer else cs.surfaceContainerHigh, colorSpec, label = "chipBg")
        val fg by animateColorAsState(if (on) cs.onPrimaryContainer else cs.onSurfaceVariant, colorSpec, label = "chipFg")
        Box(
          Modifier.heightIn(min = 48.dp)
            .clip(RoundedCornerShape(r))
            .background(bg)
            .selectable(selected = on, interactionSource = src, indication = LocalIndication.current,
              role = Role.RadioButton
            ) {
              if (!on) Haptics.segment(view)
              onSelect(o)
            }
            .padding(horizontal = 14.dp, vertical = 8.dp),
          contentAlignment = Alignment.Center
        ) {
          Text(labelOf(o), style = Type.labelLarge, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium,
            color = fg
          )
        }
      }
    }
  }
}

/** The archive screen shared by Agents, Side threads and Tasks: back header, count, search, empty text, rows. */
@Composable
fun ArchiveScreen(title: String, query: String, onQuery: (String) -> Unit, count: String, empty: String,
  onBack: () -> Unit, modifier: Modifier = Modifier,
  contentPadding: PaddingValues = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp),
  rows: LazyListScope.() -> Unit
) {
  val gesture = predictiveBack(onBack = onBack)
  LazyColumn(modifier.fillMaxSize().then(gesture), contentPadding = contentPadding) {
    item("ahead") {
      Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onBack, Modifier.size(48.dp)) { Icon(Icons.back, "Back", Modifier.size(22.dp)) }
        Text(title, Modifier.weight(1f), style = Type.titleMedium)
        Text(count, style = Type.bodySmall.copy(fontFeatureSettings = "tnum"), color = Palette.text3,
          modifier = Modifier.padding(end = 8.dp)
        )
      }
    }
    item("search") {
      TextField(
        query,
        onQuery,
        Modifier.fillMaxWidth().padding(top = 4.dp, bottom = 8.dp),
        singleLine = true,
        placeholder = { Text("Search") },
        leadingIcon = { Icon(Icons.search, null, Modifier.size(20.dp)) },
        trailingIcon = {
          if (query.isNotEmpty())
            IconButton({ onQuery("") }) { Icon(Icons.close, "Clear search", Modifier.size(18.dp)) }
        },
        shape = RoundedCornerShape(24.dp),
        colors = fieldColors()
      )
    }
    if (count.startsWith("0"))
      item("none") {
        Text(empty, Modifier.fillMaxWidth().padding(32.dp), color = Palette.text3, style = Type.bodyMedium,
          textAlign = TextAlign.Center
        )
      }
    rows()
  }
}

@Composable
fun fieldColors() =
  Colors.let { cs ->
    TextFieldDefaults.colors(focusedContainerColor = cs.surfaceContainerHigh,
      unfocusedContainerColor = cs.surfaceContainerHigh, disabledContainerColor = cs.surfaceContainerHigh,
      focusedIndicatorColor = Color.Transparent, unfocusedIndicatorColor = Color.Transparent,
      disabledIndicatorColor = Color.Transparent
    )
  }

/** Predictive back for a screen: during the gesture it shrinks toward 90% and leans to the swipe edge. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun predictiveBack(enabled: Boolean = true, onBack: () -> Unit): Modifier {
  val back = remember { Animatable(0f) }
  var edge by remember { mutableStateOf(0) }
  val scope = rememberCoroutineScope()
  val ime = androidx.compose.foundation.layout.WindowInsets.isImeVisible
  val still = reducedMotion()
  PredictiveBackHandler(enabled && !ime) { events ->
    try {
      events.collect { e ->
        edge = e.swipeEdge
        back.snapTo(e.progress)
      }
      if (still) back.snapTo(1f) else back.animateTo(1f, ExpressiveMotion.fastEffects())
      onBack()
    } catch (e: kotlinx.coroutines.CancellationException) {
      scope.launch { if (still) back.snapTo(0f) else back.animateTo(0f, ExpressiveMotion.fastSpatial()) }
      throw e
    }
  }
  return Modifier.graphicsLayer {
    val p = back.value
    val s = 1f - .1f * p
    scaleX = s
    scaleY = s
    translationX = (if (edge == BackEventCompat.EDGE_LEFT) 1 else -1) * 8.dp.toPx() * p
    shape = RoundedCornerShape(28.dp * p)
    clip = p > 0f
    alpha = if (p >= 1f) 0f else 1f
  }
}

/** False for tab content occluded behind an open agent/thread/session page, pausing hidden loaders. */
val LocalTabVisible = androidx.compose.runtime.compositionLocalOf { true }

private val LOADER_SHAPES =
  listOf("cookie9", "clover4", "sunny", "flower", "cookie6", "puffy-diamond", "soft-burst").map { SHAPES.getValue(it) }

/** M3 Expressive morphing-shape loading indicator, optionally housed in a primary-container circle. */
@Composable
fun Loader(size: Dp = 48.dp, contained: Boolean = true, color: Color = Colors.primary, modifier: Modifier = Modifier) {
  val started = LocalLifecycleOwner.current.lifecycle.currentStateAsState().value.isAtLeast(Lifecycle.State.STARTED)
  val active = started && LocalTabVisible.current && !reducedMotion()
  val shapeSize = if (contained) size * (38f / 48f) else size * 0.8f
  val activeColor = if (contained && color == Colors.primary) Colors.onPrimaryContainer else color
  val flow = remember { Animatable(0f) }
  LaunchedEffect(active) {
    if (active) {
      flow.animateTo(LOADER_SHAPES.size.toFloat(), tween(2200, easing = LinearEasing))
      flow.snapTo(0f)
    } else flow.snapTo(0f)
  }
  val progress = flow.value
  val deg = if (LOADER_SHAPES.isEmpty()) 0f else progress / LOADER_SHAPES.size * 720f
  val path = remember { Path() }
  Box(
    modifier
      .size(size)
      .then(if (contained) Modifier.clip(CircleShape).background(Colors.primaryContainer) else Modifier),
    contentAlignment = Alignment.Center
  ) {
    Canvas(Modifier.size(shapeSize).rotate(deg)) {
      val n = LOADER_SHAPES.size
      val idx = progress.toInt() % n
      val next = (idx + 1) % n
      val frac = progress - progress.toInt()
      val smooth = frac * frac * (3f - 2f * frac)
      writePolyPath(path, LOADER_SHAPES[idx], LOADER_SHAPES[next], smooth, this.size.width, this.size.height)
      drawPath(path, activeColor)
    }
  }
}

/**
 * A button's label that stays while it works: the indicator sits over the hidden label, so the button keeps its size.
 */
@Composable
fun BusyLabel(text: String, busy: Boolean,
  fontSize: androidx.compose.ui.unit.TextUnit = androidx.compose.ui.unit.TextUnit.Unspecified
) {
  Box(contentAlignment = Alignment.Center) {
    Text(text, Modifier.alpha(if (busy) 0f else 1f), fontSize = fontSize)
    if (busy) Loader(24.dp, contained = false, color = LocalContentColor.current)
  }
}
