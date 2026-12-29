package com.hisamiowo.seimei

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.ScrollableState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.wear.compose.material3.ListHeader
import androidx.wear.compose.material3.MotionScheme
import androidx.compose.ui.text.ExperimentalTextApi
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.wear.compose.foundation.AmbientMode
import androidx.wear.compose.foundation.LocalAmbientModeManager
import androidx.wear.compose.foundation.lazy.TransformingLazyColumnItemScope
import androidx.wear.compose.foundation.rotary.RotaryScrollableDefaults
import androidx.wear.compose.foundation.rotary.rotaryScrollable
import androidx.wear.compose.material3.ColorScheme
import androidx.wear.compose.material3.Icon
import androidx.wear.compose.material3.MaterialTheme
import androidx.wear.compose.material3.Text
import androidx.wear.compose.material3.Typography
import androidx.wear.compose.material3.lazy.TransformationSpec
import androidx.wear.compose.material3.lazy.transformedHeight
import com.hisamiowo.seimei.shared.R

// Wear M3 type scale aligned to clean integer tokens (backed by WearTypography).
val BODY = 14.sp
val BODY_LH = 18.sp
val SMALL = 12.sp
val TITLE = 16.sp
val SMALL1 = 13.sp
val SMALL0 = 11.sp
val BODY1 = 15.sp
val BODY_H = 14.sp
val LABEL = 11.sp

@OptIn(ExperimentalTextApi::class)
val Sans = FontFamily(listOf(400, 500, 600, 700).map { w ->
    Font(R.font.google_sans_flex, FontWeight(w), variationSettings = FontVariation.Settings(FontVariation.weight(w)))
})

/** The theme's tokens; the watch is always dark. */
val LocalT = staticCompositionLocalOf { MOCHA }

private val WearTypography = Typography(defaultFontFamily = Sans)

@Composable
fun WearTheme(name: String, custom: org.json.JSONObject? = null, content: @Composable () -> Unit) {
    val ctx = LocalContext.current
    val t = remember(name, custom) {
        if (name == CUSTOM_THEME && custom != null) customTokens(custom, true) ?: fixedTokens(ctx, "catppuccin", true, null)
        else fixedTokens(ctx, if (name in THEMES && name != "material-you") name else "catppuccin", true, null)
    }
    val cs = remember(t) {
        val secondary = mix(t.primary, t.text2, 0.45f)
        ColorScheme(
            primary = t.primary,
            primaryDim = mix(t.primary, t.surface, 0.80f),
            primaryContainer = t.primaryContainer,
            onPrimary = t.onPrimary,
            onPrimaryContainer = t.onPrimaryContainer,
            secondary = secondary,
            secondaryDim = mix(secondary, t.surface, 0.80f),
            secondaryContainer = t.tonal,
            onSecondary = onTone(secondary),
            onSecondaryContainer = t.onTonal,
            tertiary = t.warn,
            tertiaryDim = mix(t.warn, t.surface, 0.80f),
            tertiaryContainer = t.warnContainer,
            onTertiary = t.onWarn,
            onTertiaryContainer = t.onWarnContainer,
            surfaceContainerLow = t.surfaceLow,
            surfaceContainer = t.container,
            surfaceContainerHigh = t.containerHigh,
            onSurface = t.text,
            onSurfaceVariant = t.text2,
            outline = t.outline,
            outlineVariant = t.containerHighest,
            background = t.surface,
            onBackground = t.text,
            error = t.error,
            errorDim = mix(t.error, t.surface, 0.80f),
            errorContainer = t.errorContainer,
            onError = t.onError,
            onErrorContainer = t.onErrorContainer,
        )
    }
    MaterialTheme(colorScheme = cs, typography = WearTypography, motionScheme = MotionScheme.expressive()) {
        CompositionLocalProvider(LocalT provides t, LocalTokens provides t, content = content)
    }
}

/** Responsive horizontal round-bezel inset (8.5% of screen width, at least 14dp) so cards never clip on circular displays. */
@Composable
fun bezelHorizontalInset(): Dp = (LocalConfiguration.current.screenWidthDp * 0.085f).dp.coerceAtLeast(14.dp)

/** Responsive top inset clearing curved TimeText on round bezels. */
@Composable
fun bezelTopInset(): Dp = (LocalConfiguration.current.screenHeightDp * 0.16f).dp.coerceAtLeast(34.dp)

/** Responsive bottom inset clearing the bottom rim arc or EdgeButton. */
@Composable
fun bezelBottomInset(hasEdgeButton: Boolean = false): Dp =
    (LocalConfiguration.current.screenHeightDp * if (hasEdgeButton) 0.28f else 0.22f).dp.coerceAtLeast(if (hasEdgeButton) 60.dp else 48.dp)

/** True while the watch is in ambient mode, where nothing may animate. */
@Composable
fun ambient() = LocalAmbientModeManager.current?.currentAmbientMode is AmbientMode.Ambient

/** Maps the legacy size token to the closest Wear M3E typography role. */
@Composable
private fun wearTypeFor(size: TextUnit): TextStyle = when {
    size >= TITLE -> MaterialTheme.typography.titleMedium
    size >= BODY1 -> MaterialTheme.typography.bodyLarge
    size >= BODY -> MaterialTheme.typography.bodyMedium
    size >= SMALL1 -> MaterialTheme.typography.bodySmall
    size >= SMALL -> MaterialTheme.typography.labelMedium
    else -> MaterialTheme.typography.labelSmall
}

/** A line of text backed by Wear M3E MaterialTheme.typography. */
@Composable
fun T(
    text: String, modifier: Modifier = Modifier, size: TextUnit = BODY, color: Color = LocalT.current.text, weight: FontWeight = FontWeight.Normal,
    lines: Int = Int.MAX_VALUE, lineHeight: TextUnit = TextUnit.Unspecified, mono: Boolean = false, align: TextAlign? = null, tnum: Boolean = false,
) {
    val base = wearTypeFor(size)
    Text(
        text,
        modifier,
        color = color,
        maxLines = lines,
        overflow = TextOverflow.Ellipsis,
        textAlign = align,
        style = base.copy(
            fontWeight = weight,
            lineHeight = if (lineHeight == TextUnit.Unspecified) base.lineHeight else lineHeight,
            fontFamily = if (mono) FontFamily.Monospace else base.fontFamily,
            fontFeatureSettings = if (tnum) "tnum" else base.fontFeatureSettings,
        ),
    )
}

@Composable
fun Ico(v: ImageVector, size: Dp = 16.dp, tint: Color = LocalT.current.text2, desc: String? = null) =
    Icon(v, desc, Modifier.size(size), tint = tint)

/** A row's corners in a segmented group: big outer ones on the group's ends, small ones between the rows. */
fun segment(i: Int, n: Int, outer: Dp = 16.dp, inner: Dp = 4.dp): Shape =
    RoundedCornerShape(if (i == 0) outer else inner, if (i == 0) outer else inner, if (i == n - 1) outer else inner, if (i == n - 1) outer else inner)

/** Fades the top [top] and bottom [bottom] of a scrolling list into the background. */
fun Modifier.fadeEdges(top: Dp, bottom: Dp = 0.dp) = this
    .graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)
    .drawWithCache {
        val h = size.height
        val topBrush = if (top > 0.dp && h > 0f) {
            Brush.verticalGradient(0f to Color.Transparent, top.toPx() / 2 / h to Color.Transparent, top.toPx() / h to Color.Black)
        } else null
        val bottomBrush = if (bottom > 0.dp && h > 0f) {
            Brush.verticalGradient(1f - bottom.toPx() / h to Color.Black, 1f - bottom.toPx() / 2 / h to Color.Transparent, 1f to Color.Transparent)
        } else null
        onDrawWithContent {
            drawContent()
            // The outer half of each edge is gone, the inner half ramps in: rows under the clock or the usage arc stay unread.
            if (topBrush != null) drawRect(topBrush, blendMode = BlendMode.DstIn)
            if (bottomBrush != null) drawRect(bottomBrush, blendMode = BlendMode.DstIn)
        }
    }

/** Turns the crown or bezel into scrolling for [state]; the list takes the focus once shown. */
@Composable
fun Modifier.crown(state: ScrollableState, reverse: Boolean = false, active: Boolean = true): Modifier {
    val focus = remember { FocusRequester() }
    LaunchedEffect(active) { if (active) runCatching { focus.requestFocus() } }
    return this.rotaryScrollable(RotaryScrollableDefaults.behavior(state), focus, reverse)
}

/** A Wear M3 section header over a list's group: "Needs you", "Working". */
@Composable
fun Label(text: String, color: Color, modifier: Modifier = Modifier) =
    ListHeader(modifier = modifier, contentColor = color) {
        T(text, size = LABEL, color = color, weight = FontWeight.SemiBold, lines = 1, align = TextAlign.Center)
    }

/** Applies Wear M3E TransformingLazyColumn scroll scaling and edge morphing to an item. */
@Composable
fun TransformingLazyColumnItemScope.transformMod(spec: TransformationSpec): Modifier =
    Modifier.transformedHeight(this, spec).graphicsLayer { with(spec) { applyContainerTransformation(scrollProgress) } }

/** One row inside a Wear M3E TransformingLazyColumn: full width with native curved scroll scaling. */
@Composable
fun TransformingLazyColumnItemScope.ListRow(
    name: String,
    spec: TransformationSpec,
    modifier: Modifier = Modifier,
    height: Dp = 48.dp,
    bg: Color = LocalT.current.container,
    shape: Shape = RoundedCornerShape(24.dp),
    lead: (@Composable () -> Unit)? = null,
    trail: (@Composable RowScope.() -> Unit)? = null,
    weight: FontWeight = FontWeight.Medium,
    color: Color = LocalT.current.text,
    onClick: (() -> Unit)? = null,
) {
    Row(
        modifier.then(transformMod(spec)).fillMaxWidth().heightIn(min = height).clip(shape).background(bg)
            .let { if (onClick != null) it.clickable(onClick = onClick) else it }
            .padding(horizontal = 12.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (lead != null) Box(Modifier.size(20.dp), contentAlignment = Alignment.Center) { lead() }
        T(name, Modifier.weight(1f), BODY, color, weight, 1)
        trail?.invoke(this)
    }
}

/** Compact numeric badge replacing bare status dots. */
@Composable
fun CountBadge(n: Int) {
    val t = LocalT.current
    Box(Modifier.clip(CircleShape).background(t.primary).padding(horizontal = 6.dp, vertical = 2.dp), contentAlignment = Alignment.Center) {
        T(if (n > 99) "99+" else "$n", size = LABEL, color = t.onPrimary, weight = FontWeight.SemiBold, lines = 1, tnum = true)
    }
}

@Composable
fun Gap(h: Dp) = Spacer(Modifier.height(h))

/** An agent's tile at list size: its identity shape in its state's tone, with a centered glyph. */
@Composable
fun Tile(a: Agent, size: Dp) {
    val t = LocalT.current
    val (bg, fg) = when (a.state) {
        "ask" -> t.warn to t.onWarn
        "work" -> t.primary to t.onPrimary
        "idle" -> t.containerHighest to t.text2
        else -> t.containerHigh to if (a.bad) t.error else t.text2
    }
    val shape = if (a.state == "done") CircleShape else shape(shapeOf(a.name))
    Box(Modifier.size(size).clip(shape).background(bg), contentAlignment = Alignment.Center) {
        when (a.state) {
            "ask" -> Ico(Icons.question, size * .5f, fg)
            "work" -> Ico(a.icon ?: if (a.kind == "session") Icons.bash else Icons.spark, size * .5f, fg)
            "idle" -> Ico(a.icon ?: Icons.clock, size * .5f, fg)
            "done" -> Ico(if (a.bad) Icons.alert else Icons.check, size * .5f, fg)
        }
    }
}
