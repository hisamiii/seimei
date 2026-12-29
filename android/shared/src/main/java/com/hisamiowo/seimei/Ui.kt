package com.hisamiowo.seimei

import androidx.activity.BackEventCompat
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FiniteAnimationSpec
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.spring
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.indication
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import androidx.lifecycle.repeatOnLifecycle
import java.time.LocalDate
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Colors the Material roles do not name: good, warning, and the dimmer text tones. */
data class Extra(val ok: Color, val warn: Color, val text2: Color, val text3: Color)

val LocalExtra = staticCompositionLocalOf { Extra(MOCHA.ok, MOCHA.warn, MOCHA.text2, MOCHA.text3) }

/**
 * Material 3 Expressive spring physics shared across transitions, drawers, sheets, and shape morphs.
 */
object ExpressiveMotion {
    fun <T> fastSpatial(): FiniteAnimationSpec<T> = spring(dampingRatio = 0.6f, stiffness = 800f)

    fun <T> defaultSpatial(): FiniteAnimationSpec<T> = spring(dampingRatio = 0.8f, stiffness = 380f)

    fun <T> slowSpatial(): FiniteAnimationSpec<T> = spring(dampingRatio = 0.8f, stiffness = 200f)

    fun <T> fastEffects(): FiniteAnimationSpec<T> = spring(dampingRatio = 1f, stiffness = 3800f)

    fun <T> defaultEffects(): FiniteAnimationSpec<T> = spring(dampingRatio = 1f, stiffness = 1600f)
}

/**
 * The user turned animations off (Remove animations, or animator duration scale 0): motion goes, states stay.
 */
@Composable
fun reducedMotion(): Boolean {
    val ctx = LocalContext.current
    val state = LocalLifecycleOwner.current.lifecycle.currentStateAsState().value
    return remember(state) {
        android.provider.Settings.Global.getFloat(
            ctx.contentResolver,
            android.provider.Settings.Global.ANIMATOR_DURATION_SCALE,
            1f,
        ) == 0f
    }
}

/**
 * A row's corners in a segmented group: M3E 16dp outer on the group's ends, 4dp inner between rows.
 */
fun segment(i: Int, n: Int, outer: Dp = 16.dp, inner: Dp = 4.dp): Shape =
    RoundedCornerShape(
        if (i == 0) outer else inner,
        if (i == 0) outer else inner,
        if (i == n - 1) outer else inner,
        if (i == n - 1) outer else inner,
    )

data class GroupRow(val key: String, val content: @Composable (Shape) -> Unit)

fun LazyListScope.grouped(
    key: String,
    rows: List<GroupRow>,
    outer: Dp = 16.dp,
    inner: Dp = 4.dp,
    gap: Dp = 2.dp,
) {
    itemsIndexed(rows, key = { _, r -> "$key-${r.key}" }) { i, r ->
        Box(Modifier.padding(bottom = if (i < rows.lastIndex) gap else 0.dp)) {
            r.content(segment(i, rows.size, outer, inner))
        }
    }
}

@Composable
fun GroupedColumn(
    rows: List<GroupRow>,
    modifier: Modifier = Modifier,
    outer: Dp = 16.dp,
    inner: Dp = 4.dp,
    gap: Dp = 2.dp,
) {
    Column(modifier) {
        rows.forEachIndexed { i, r ->
            Box(Modifier.padding(bottom = if (i < rows.lastIndex) gap else 0.dp)) {
                r.content(segment(i, rows.size, outer, inner))
            }
        }
    }
}

@Composable
fun GroupTitle(title: String, color: Color) =
    Text(
        title,
        color = color,
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.SemiBold,
        modifier =
            Modifier.padding(start = 16.dp, top = 20.dp, bottom = 8.dp).semantics { heading() },
    )

@Composable
fun Fact(
    key: String,
    value: String,
    mono: Boolean = false,
    shape: Shape = RoundedCornerShape(16.dp),
) {
    if (value.isEmpty()) return
    val cs = MaterialTheme.colorScheme
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(shape)
            .background(cs.surfaceContainerHigh)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            key,
            style = MaterialTheme.typography.bodyMedium,
            color = LocalExtra.current.text3,
            modifier = Modifier.width(104.dp),
        )
        Text(
            value,
            style =
                (if (mono)
                        MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace)
                    else MaterialTheme.typography.bodyMedium)
                    .copy(fontFeatureSettings = "tnum"),
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
fun TuneFact(
    key: String,
    value: String,
    shape: Shape = RoundedCornerShape(16.dp),
    onClick: () -> Unit,
) {
    val cs = MaterialTheme.colorScheme
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(shape)
            .background(cs.surfaceContainerHigh)
            .clickable(onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            key,
            style = MaterialTheme.typography.bodyMedium,
            color = LocalExtra.current.text3,
            modifier = Modifier.width(104.dp),
        )
        Text(
            value.ifEmpty { "default" },
            style = MaterialTheme.typography.bodyMedium,
            modifier = Modifier.weight(1f),
        )
        Icon(Icons.chev, null, Modifier.size(18.dp), tint = LocalExtra.current.text3)
    }
}

internal fun sheetBottomScrollGuard(): NestedScrollConnection =
    object : NestedScrollConnection {
        override fun onPostScroll(
            consumed: Offset,
            available: Offset,
            source: NestedScrollSource,
        ): Offset = if (available.y < 0f) Offset(0f, available.y) else Offset.Zero

        override suspend fun onPostFling(
            consumed: androidx.compose.ui.unit.Velocity,
            available: androidx.compose.ui.unit.Velocity,
        ): androidx.compose.ui.unit.Velocity =
            if (available.y < 0f) androidx.compose.ui.unit.Velocity(0f, available.y)
            else androidx.compose.ui.unit.Velocity.Zero
    }

/**
 * The web's sheet: 28 corners, drag handle, 20 padding, headline title, a 14 gap, optional sticky footer.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SheetScaffold(
    onDismiss: () -> Unit,
    title: String,
    titleAnnotated: AnnotatedString? = null,
    footer: (@Composable () -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val cs = MaterialTheme.colorScheme
    val tall = LocalConfiguration.current.screenHeightDp.dp * .844f - 28.dp
    ModalBottomSheet(
        onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = cs.surfaceContainer,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        dragHandle = { BottomSheetDefaults.DragHandle(color = cs.outline) },
    ) {
        Column(Modifier.fillMaxWidth().heightIn(max = tall).imePadding().navigationBarsPadding()) {
            Column(
                Modifier.fillMaxWidth()
                    .weight(1f, fill = false)
                    .nestedScroll(remember { sheetBottomScrollGuard() })
                    .verticalScroll(rememberScrollState())
                    .padding(
                        start = 20.dp,
                        end = 20.dp,
                        top = 4.dp,
                        bottom = if (footer != null) 12.dp else 16.dp,
                    ),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                if (titleAnnotated != null)
                    Text(
                        titleAnnotated,
                        style = MaterialTheme.typography.headlineSmall,
                        fontWeight = FontWeight.Medium,
                    )
                else
                    Text(
                        title,
                        style = MaterialTheme.typography.headlineSmall,
                        fontWeight = FontWeight.Medium,
                    )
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

/**
 * Shared M3 Expressive connected button group: 48dp touch targets, 2dp gaps, outer pill and 8dp inner corners, spring morph to pill when selected.
 */
@Composable
fun ConnectedButtonGroup(
    options: List<Pair<String, String>>,
    selected: String,
    onSelect: (String) -> Unit,
    modifier: Modifier = Modifier,
    fillWidth: Boolean = true,
    compact: Boolean = false,
) {
    val cs = MaterialTheme.colorScheme
    val tk = LocalTokens.current
    val still = reducedMotion()
    val cornerSpec = if (still) snap<Dp>() else ExpressiveMotion.fastSpatial()
    Row(
        (if (fillWidth) modifier.fillMaxWidth() else modifier).selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        for ((i, opt) in options.withIndex()) {
            val (value, label) = opt
            val on = value == selected
            val inner by animateDpAsState(if (on) 24.dp else 8.dp, cornerSpec, label = "corner")
            val start = if (i == 0) 24.dp else inner
            val end = if (i == options.lastIndex) 24.dp else inner
            val shape = RoundedCornerShape(start, end, end, start)
            val bg =
                if (compact) (if (on) tk.tonal else cs.surfaceContainer)
                else (if (on) cs.primary else cs.surfaceContainerHigh)
            val fg =
                if (compact) (if (on) tk.onTonal else tk.text2)
                else (if (on) cs.onPrimary else cs.onSurface)
            val src = remember { MutableInteractionSource() }
            val cell = (if (fillWidth) Modifier.weight(1f) else Modifier).heightIn(min = 48.dp)
            Box(
                if (compact)
                    cell.selectable(
                        selected = on,
                        interactionSource = src,
                        indication = null,
                        role = Role.RadioButton,
                    ) {
                        onSelect(value)
                    }
                else
                    cell
                        .clip(shape)
                        .background(bg)
                        .selectable(selected = on, role = Role.RadioButton) { onSelect(value) }
                        .padding(horizontal = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    if (compact)
                        Modifier.height(36.dp)
                            .clip(shape)
                            .background(bg)
                            .indication(src, androidx.compose.foundation.LocalIndication.current)
                            .padding(horizontal = 12.dp)
                    else Modifier,
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        label,
                        style =
                            if (compact) MaterialTheme.typography.labelMedium
                            else MaterialTheme.typography.labelLarge,
                        fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium,
                        color = fg,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

/** A button that morphs its corners while pressed. */
@Composable
fun PressButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    tonal: Boolean = true,
    enabled: Boolean = true,
    content: @Composable RowScope.() -> Unit,
) {
    val src = remember { MutableInteractionSource() }
    val down by src.collectIsPressedAsState()
    val r by
        animateDpAsState(
            if (down) 12.dp else 26.dp,
            if (reducedMotion()) snap() else ExpressiveMotion.fastSpatial(),
            label = "pressR",
        )
    val shape = RoundedCornerShape(r)
    if (tonal)
        FilledTonalButton(
            onClick,
            modifier.heightIn(min = 52.dp),
            enabled = enabled,
            shape = shape,
            interactionSource = src,
            content = content,
        )
    else
        Button(
            onClick,
            modifier.heightIn(min = 52.dp),
            enabled = enabled,
            shape = shape,
            interactionSource = src,
            content = content,
        )
}

data class PressSpec(
    val label: String,
    val onClick: () -> Unit,
    val icon: ImageVector? = null,
    val weight: Float = 1f,
    val pressedWeight: Float = 1f,
    val otherPressedWeight: Float = 1f,
    val tonal: Boolean = true,
    val enabled: Boolean = true,
    val busy: Boolean = false,
    val alpha: Float = 1f,
)

/** Two or more buttons whose widths and corners morph together while one is pressed. */
@Composable
fun PressButtonGroup(specs: List<PressSpec>, modifier: Modifier = Modifier, gap: Dp = 8.dp) {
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
                animateFloatAsState(
                    if (downs[i]) s.pressedWeight
                    else if (anyOther) s.otherPressedWeight else s.weight,
                    fast,
                    label = "pressW$i",
                )
            val r by
                animateDpAsState(if (downs[i]) 12.dp else 26.dp, cornerSpec, label = "pressR$i")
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
                FilledTonalButton(
                    s.onClick,
                    m,
                    enabled = s.enabled,
                    shape = shape,
                    interactionSource = sources[i],
                    content = content,
                )
            else
                Button(
                    s.onClick,
                    m,
                    enabled = s.enabled,
                    shape = shape,
                    interactionSource = sources[i],
                    content = content,
                )
        }
    }
}

/** Swipe left to run [onAction]; a tick when the swipe crosses the threshold. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SwipeAction(
    onAction: () -> Unit,
    actionLabel: String,
    icon: ImageVector,
    shape: Shape = RoundedCornerShape(16.dp),
    enabled: Boolean = true,
    content: @Composable () -> Unit,
) {
    val cs = MaterialTheme.colorScheme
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
        modifier = Modifier.padding(bottom = 2.dp),
        backgroundContent = {
            Row(
                Modifier.fillMaxSize()
                    .clip(shape)
                    .background(cs.secondaryContainer)
                    .padding(end = 24.dp),
                horizontalArrangement = Arrangement.End,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(icon, null, Modifier.size(20.dp), tint = cs.onSecondaryContainer)
                Spacer(Modifier.width(8.dp))
                Text(
                    actionLabel,
                    style = MaterialTheme.typography.labelLarge,
                    color = cs.onSecondaryContainer,
                )
            }
        },
        enableDismissFromStartToEnd = false,
        gesturesEnabled = enabled,
        onDismiss = {
            if (it == SwipeToDismissBoxValue.EndToStart) onAction()
            scope.launch { state.snapTo(SwipeToDismissBoxValue.Settled) }
        },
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

/**
 * A standard list row: shape, background, click, leading tile, title/subtitle, trailing content.
 */
@Composable
fun ListRow(
    shape: Shape,
    modifier: Modifier = Modifier,
    bg: Color = MaterialTheme.colorScheme.surfaceContainer,
    onClick: (() -> Unit)? = null,
    minHeight: Dp = 64.dp,
    padding: PaddingValues = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
    leading: (@Composable () -> Unit)? = null,
    trailing: (@Composable RowScope.() -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    Row(
        modifier
            .fillMaxWidth()
            .heightIn(min = minHeight)
            .clip(shape)
            .background(bg)
            .let { if (onClick != null) it.clickable(onClick = onClick) else it }
            .padding(padding),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (leading != null) {
            leading()
            Spacer(Modifier.width(14.dp))
        }
        Column(Modifier.weight(1f), content = content)
        trailing?.invoke(this)
    }
}

/** Shared expressive empty state with tonal icon container, title, subtitle, and optional CTA. */
@Composable
fun EmptyState(
    icon: ImageVector,
    title: String,
    subtitle: String = "",
    action: Pair<String, () -> Unit>? = null,
) {
    val cs = MaterialTheme.colorScheme
    Column(
        Modifier.fillMaxSize().padding(32.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            Modifier.size(56.dp)
                .clip(RoundedCornerShape(18.dp))
                .background(cs.surfaceContainerHigh),
            contentAlignment = Alignment.Center,
        ) {
            Icon(icon, null, Modifier.size(26.dp), tint = LocalExtra.current.text2)
        }
        Spacer(Modifier.height(16.dp))
        Text(
            title,
            style = MaterialTheme.typography.titleMedium,
            fontWeight = FontWeight.Medium,
            textAlign = TextAlign.Center,
        )
        if (subtitle.isNotEmpty())
            Text(
                subtitle,
                Modifier.padding(top = 6.dp),
                style = MaterialTheme.typography.bodyMedium,
                color = LocalExtra.current.text3,
                textAlign = TextAlign.Center,
            )
        if (action != null) {
            Spacer(Modifier.height(16.dp))
            FilledTonalButton(action.second, Modifier.heightIn(min = 48.dp)) { Text(action.first) }
        }
    }
}

/**
 * Leaf relative timestamp so list screens do not recompose every 30s; adapts cadence by age and stops at 24h.
 */
@Composable
fun RelativeTimeText(
    since: Double,
    done: Boolean,
    style: androidx.compose.ui.text.TextStyle,
    color: Color,
    fontWeight: FontWeight? = null,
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
fun mdInline(
    src: String,
    linkColor: Color = MaterialTheme.colorScheme.primary,
    codeBg: Color = MaterialTheme.colorScheme.surfaceContainerHigh,
): AnnotatedString {
    val colors = remember(linkColor, codeBg) { MdColors(linkColor, codeBg) }
    val parser = remember(colors) { Markdown(colors) }
    return remember(src, parser) { parser.inline(src) }
}

/** Shared Markdown block renderer; phone and wear pass their own copy and local-image hooks. */
@Composable
fun MarkdownView(
    blocks: List<Block>,
    size: Int = 16,
    color: Color = MaterialTheme.colorScheme.onSurface,
    select: Boolean = true,
    onCopy: ((String) -> Unit)? = null,
    onLocalImage: @Composable (String, String) -> Unit = { _, alt -> Text(alt, color = color) },
) {
    val body: @Composable () -> Unit = { Blocks(blocks, size, color, onCopy, onLocalImage) }
    if (select) androidx.compose.foundation.text.selection.SelectionContainer { body() } else body()
}

@Composable
fun Blocks(
    blocks: List<Block>,
    size: Int,
    color: Color,
    onCopy: ((String) -> Unit)? = null,
    onLocalImage: @Composable (String, String) -> Unit = { _, alt -> Text(alt, color = color) },
) {
    Column(verticalArrangement = Arrangement.spacedBy((size * 0.6f).dp)) {
        for (b in blocks) when (b) {
            is Block.Para ->
                Text(b.text, fontSize = size.sp, lineHeight = (size * 1.5f).sp, color = color)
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
                    modifier = Modifier.padding(top = 6.dp),
                )
            is Block.Code -> {
                val clip = LocalClipboard.current
                val scope = rememberCoroutineScope()
                Box(
                    Modifier.fillMaxWidth()
                        .clip(RoundedCornerShape(12.dp))
                        .background(MaterialTheme.colorScheme.surfaceContainerLowest)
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
                                .padding(start = 12.dp, end = 48.dp, top = 10.dp, bottom = 10.dp),
                    )
                    Box(
                        Modifier.align(Alignment.TopEnd)
                            .padding(4.dp)
                            .clip(CircleShape)
                            .background(
                                MaterialTheme.colorScheme.surfaceContainerLowest.copy(alpha = 0.92f)
                            )
                    ) {
                        IconButton(
                            {
                                scope.launch {
                                    clip.setClipEntry(
                                        androidx.compose.ui.platform.ClipEntry(
                                            android.content.ClipData.newPlainText("code", b.text)
                                        )
                                    )
                                }
                                onCopy?.invoke("Copied code")
                            },
                            Modifier.size(48.dp),
                        ) {
                            Icon(
                                Icons.copy,
                                "Copy code",
                                Modifier.size(16.dp),
                                tint = LocalExtra.current.text3,
                            )
                        }
                    }
                }
            }
            is Block.Math -> {
                val formatted = remember(b.tex) { formatMath(b.tex) }
                Box(
                    Modifier.fillMaxWidth()
                        .clip(RoundedCornerShape(12.dp))
                        .background(MaterialTheme.colorScheme.surfaceContainerLowest)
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
                                .padding(horizontal = 14.dp, vertical = 10.dp),
                    )
                }
            }
            is Block.LocalImage -> onLocalImage(b.path, b.alt)
            is Block.Quote ->
                Row(Modifier.padding(start = 2.dp).height(IntrinsicSize.Min)) {
                    Box(
                        Modifier.width(2.dp)
                            .fillMaxHeight()
                            .background(MaterialTheme.colorScheme.outline)
                    )
                    Spacer(Modifier.width(12.dp))
                    Box(Modifier.weight(1f)) {
                        Blocks(b.blocks, size, LocalExtra.current.text2, onCopy, onLocalImage)
                    }
                }
            is Block.Bullets ->
                Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    b.items.forEachIndexed { i, it ->
                        Row(Modifier.fillMaxWidth()) {
                            Text(
                                if (b.ordered) "${b.start + i}." else "•",
                                fontSize = size.sp,
                                lineHeight = (size * 1.5f).sp,
                                color = color,
                                textAlign = TextAlign.End,
                                modifier = Modifier.width((size * 1.4f).dp).padding(end = 5.dp),
                            )
                            Box(Modifier.weight(1f)) {
                                Blocks(it, size, color, onCopy, onLocalImage)
                            }
                        }
                    }
                }
            Block.Rule ->
                Box(
                    Modifier.fillMaxWidth()
                        .padding(vertical = 4.dp)
                        .size(1.dp)
                        .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                )
            is Block.Table ->
                BoxWithConstraints(Modifier.fillMaxWidth()) {
                    val scroll = rememberScrollState()
                    val cols = maxOf(1, b.head.size, b.rows.maxOfOrNull { it.size } ?: 0)
                    val cell = maxOf(140.dp, maxWidth / cols)
                    Box(
                        Modifier.clip(RoundedCornerShape(16.dp))
                            .background(MaterialTheme.colorScheme.surfaceContainer)
                            .height(IntrinsicSize.Min)
                    ) {
                        Box(Modifier.horizontalScroll(scroll)) {
                            Column(Modifier.width(IntrinsicSize.Max)) {
                                TableRow(b.head, head = true, size, cell)
                                for (r in b.rows) {
                                    Box(
                                        Modifier.fillMaxWidth()
                                            .size(1.dp)
                                            .background(
                                                MaterialTheme.colorScheme.surfaceContainerHighest
                                            )
                                    )
                                    TableRow(r, head = false, size, cell)
                                }
                            }
                        }
                        val shade = MaterialTheme.colorScheme.surfaceContainer.copy(alpha = .85f)
                        val endFade =
                            remember(shade) {
                                Brush.horizontalGradient(listOf(Color.Transparent, shade))
                            }
                        val startFade =
                            remember(shade) {
                                Brush.horizontalGradient(listOf(shade, Color.Transparent))
                            }
                        if (scroll.canScrollForward)
                            Box(
                                Modifier.align(Alignment.CenterEnd)
                                    .fillMaxHeight()
                                    .width(16.dp)
                                    .background(endFade)
                            )
                        if (scroll.canScrollBackward)
                            Box(
                                Modifier.align(Alignment.CenterStart)
                                    .fillMaxHeight()
                                    .width(16.dp)
                                    .background(startFade)
                            )
                    }
                }
        }
    }
}

@Composable
fun TableRow(cells: List<AnnotatedString>, head: Boolean, size: Int, cell: Dp = 140.dp) {
    Row {
        for (c in cells) Text(
            c,
            fontSize = (size - 2).sp,
            lineHeight = 20.sp,
            fontWeight = if (head) FontWeight.SemiBold else null,
            color = if (head) LocalExtra.current.text2 else MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.width(cell).padding(horizontal = 12.dp, vertical = 10.dp),
        )
    }
}

/**
 * A picture full screen: pinch or double-tap to zoom, drag to look around, tap to close when not zoomed.
 */
@Composable
fun Lightbox(
    bitmap: ImageBitmap?,
    onClose: () -> Unit,
    onSave: (() -> Unit)? = null,
    saved: Boolean = false,
    saving: Boolean = false,
    saveLabel: String = "Download original",
) {
    var scale by remember { mutableFloatStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }
    var size by remember { mutableStateOf(IntSize.Zero) }
    fun clamp(o: Offset, s: Float) =
        Offset(
            o.x.coerceIn(-size.width * (s - 1) / 2, size.width * (s - 1) / 2),
            o.y.coerceIn(-size.height * (s - 1) / 2, size.height * (s - 1) / 2),
        )
    Dialog(
        onClose,
        DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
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
                                offset =
                                    clamp(
                                        (Offset(size.width / 2f, size.height / 2f) - p) * 1.5f,
                                        2.5f,
                                    )
                            }
                        },
                    )
                }
                .pointerInput(Unit) {
                    detectTransformGestures { _, pan, zoom, _ ->
                        scale = (scale * zoom).coerceIn(1f, 8f)
                        offset = if (scale == 1f) Offset.Zero else clamp(offset + pan, scale)
                    }
                },
            contentAlignment = Alignment.Center,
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
                    contentScale = ContentScale.Fit,
                )
            Row(
                Modifier.align(Alignment.TopEnd).statusBarsPadding().padding(8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (onSave != null)
                    FilledTonalIconButton(onSave, enabled = !saving && !saved) {
                        when {
                            saving ->
                                Loader(
                                    20.dp,
                                    contained = false,
                                    color = MaterialTheme.colorScheme.onSecondaryContainer,
                                )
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
fun ImageGrid(
    images: List<String>,
    max: Int = 4,
    modifier: Modifier = Modifier,
    cell: @Composable (String) -> Unit,
) {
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
fun FormField(
    label: String,
    value: String,
    onChange: (String) -> Unit,
    placeholder: String = "",
    mono: Boolean = false,
    lines: Int = 1,
    error: String? = null,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
) {
    OutlinedTextField(
        value,
        onChange,
        Modifier.fillMaxWidth(),
        label = if (label.isNotEmpty()) ({ Text(label) }) else null,
        placeholder = if (placeholder.isNotEmpty()) ({ Text(placeholder) }) else null,
        singleLine = lines == 1,
        minLines = lines,
        textStyle =
            if (mono) MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace)
            else MaterialTheme.typography.bodyMedium,
        isError = error != null,
        supportingText = error?.let { { Text(it) } },
        keyboardOptions = keyboardOptions,
        shape = RoundedCornerShape(12.dp),
    )
}

@Composable
fun ToggleRow(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(RoundedCornerShape(12.dp))
            .toggleable(value = checked, onValueChange = onChange)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
        androidx.compose.material3.Switch(checked = checked, onCheckedChange = null)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ChipRow(
    label: String,
    options: List<String>,
    selected: String,
    labelOf: (String) -> String = { it },
    onSelect: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (label.isNotEmpty())
            Text(
                label,
                style = MaterialTheme.typography.labelMedium,
                color = LocalExtra.current.text3,
            )
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            for (o in options) FilterChip(
                selected = o == selected,
                onClick = { onSelect(o) },
                label = { Text(labelOf(o)) },
            )
        }
    }
}

/**
 * The archive screen shared by Agents, Side threads and Tasks: back header, count, search, empty text, rows.
 */
@Composable
fun ArchiveScreen(
    title: String,
    query: String,
    onQuery: (String) -> Unit,
    count: String,
    empty: String,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
    contentPadding: PaddingValues = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp),
    rows: LazyListScope.() -> Unit,
) {
    val gesture = predictiveBack(onBack = onBack)
    LazyColumn(modifier.fillMaxSize().then(gesture), contentPadding = contentPadding) {
        item("ahead") {
            Row(
                Modifier.fillMaxWidth().padding(top = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onBack, Modifier.size(48.dp)) {
                    Icon(Icons.back, "Back", Modifier.size(22.dp))
                }
                Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                Text(
                    count,
                    style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = "tnum"),
                    color = LocalExtra.current.text3,
                    modifier = Modifier.padding(end = 8.dp),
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
                        IconButton({ onQuery("") }) {
                            Icon(Icons.close, "Clear search", Modifier.size(18.dp))
                        }
                },
                shape = RoundedCornerShape(24.dp),
                colors = fieldColors(),
            )
        }
        if (count.startsWith("0"))
            item("none") {
                Text(
                    empty,
                    Modifier.fillMaxWidth().padding(32.dp),
                    color = LocalExtra.current.text3,
                    style = MaterialTheme.typography.bodyMedium,
                    textAlign = TextAlign.Center,
                )
            }
        rows()
    }
}

@Composable
fun fieldColors() =
    MaterialTheme.colorScheme.let { cs ->
        TextFieldDefaults.colors(
            focusedContainerColor = cs.surfaceContainerHigh,
            unfocusedContainerColor = cs.surfaceContainerHigh,
            disabledContainerColor = cs.surfaceContainerHigh,
            focusedIndicatorColor = Color.Transparent,
            unfocusedIndicatorColor = Color.Transparent,
            disabledIndicatorColor = Color.Transparent,
        )
    }

/**
 * Predictive back for a screen: during the gesture it shrinks toward 90% and leans to the swipe edge.
 */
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
            scope.launch {
                if (still) back.snapTo(0f) else back.animateTo(0f, ExpressiveMotion.fastSpatial())
            }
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

/**
 * False for tab content occluded behind an open agent/thread/session page, pausing hidden loaders.
 */
val LocalTabVisible = androidx.compose.runtime.compositionLocalOf { true }

/** Native Material 3 loading indicator, optionally housed in a primary-container circle. */
@Composable
fun Loader(
    size: Dp = 48.dp,
    contained: Boolean = true,
    color: Color = MaterialTheme.colorScheme.primary,
    modifier: Modifier = Modifier,
) {
    val started =
        LocalLifecycleOwner.current.lifecycle
            .currentStateAsState()
            .value
            .isAtLeast(Lifecycle.State.STARTED)
    val active = started && LocalTabVisible.current && !reducedMotion()
    val stroke = (size.value * 0.085f).coerceIn(2f, 4f).dp
    val ringSize = if (contained) size * 0.58f else size * 0.8f
    val track = color.copy(alpha = 0.2f)
    Box(
        modifier
            .size(size)
            .then(
                if (contained)
                    Modifier.clip(CircleShape)
                        .background(MaterialTheme.colorScheme.primaryContainer)
                else Modifier
            ),
        contentAlignment = Alignment.Center,
    ) {
        if (active)
            CircularProgressIndicator(
                Modifier.size(ringSize),
                color = color,
                trackColor = track,
                strokeWidth = stroke,
                strokeCap = androidx.compose.ui.graphics.StrokeCap.Round,
            )
        else
            CircularProgressIndicator(
                progress = { 0.72f },
                modifier = Modifier.size(ringSize),
                color = color,
                trackColor = track,
                strokeWidth = stroke,
                strokeCap = androidx.compose.ui.graphics.StrokeCap.Round,
            )
    }
}

/**
 * A button's label that stays while it works: the indicator sits over the hidden label, so the button keeps its size.
 */
@Composable
fun BusyLabel(
    text: String,
    busy: Boolean,
    fontSize: androidx.compose.ui.unit.TextUnit = androidx.compose.ui.unit.TextUnit.Unspecified,
) {
    Box(contentAlignment = Alignment.Center) {
        Text(text, Modifier.alpha(if (busy) 0f else 1f), fontSize = fontSize)
        if (busy) Loader(24.dp, contained = false, color = LocalContentColor.current)
    }
}
