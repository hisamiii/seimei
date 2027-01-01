package com.hisamiowo.seimei

import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.interaction.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.focus.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import androidx.wear.compose.foundation.*
import androidx.wear.compose.foundation.lazy.TransformingLazyColumnItemScope
import androidx.wear.compose.foundation.rotary.*
import androidx.wear.compose.material3.*
import androidx.wear.compose.material3.lazy.*
import com.hisamiowo.seimei.shared.R

val BODY = 14.sp
val SMALL = 12.sp
val TITLE = 16.sp
val SMALL1 = 13.sp
val SMALL0 = 11.sp
val BODY1 = 15.sp
val BODY_H = 14.sp
val LABEL = 11.sp
/** The theme's tokens; the watch is always dark. */
val LocalT = staticCompositionLocalOf { MOCHA }
private val WearTypography = Typography(defaultFontFamily = Sans)
private val MobileBase = androidx.compose.material3.Typography()
private val MobileTypography =
  androidx.compose.material3.Typography(
    displayLarge = WearTypography.displayLarge,
    displayMedium = WearTypography.displayMedium,
    displaySmall = WearTypography.displaySmall,
    headlineLarge = MobileBase.headlineLarge.copy(fontFamily = Sans),
    headlineMedium = MobileBase.headlineMedium.copy(fontFamily = Sans),
    headlineSmall = MobileBase.headlineSmall.copy(fontFamily = Sans),
    titleLarge = WearTypography.titleLarge,
    titleMedium = WearTypography.titleMedium,
    titleSmall = WearTypography.titleSmall,
    bodyLarge = WearTypography.bodyLarge,
    bodyMedium = WearTypography.bodyMedium,
    bodySmall = WearTypography.bodySmall,
    labelLarge = WearTypography.labelLarge,
    labelMedium = WearTypography.labelMedium,
    labelSmall = WearTypography.labelSmall
  )

@Composable
fun WearTheme(name: String, custom: org.json.JSONObject? = null, content: @Composable () -> Unit) {
  val ctx = LocalContext.current
  val t = remember(name, custom) { resolveTheme(ctx, name, true, custom = custom, materialYou = true) }
  val dyn = if (name == "material-you") dynamicColorScheme(ctx) else null
  val cs =
    remember(t, dyn) {
      if (dyn != null) {
        dyn.copy(background = Color.Black, surfaceContainerLow = Color.Black)
      } else {
        val secondary = mix(t.primary, t.text2, 0.45f)
        ColorScheme(primary = t.primary, primaryDim = mix(t.primary, t.surface, 0.80f),
          primaryContainer = t.primaryContainer, onPrimary = t.onPrimary, onPrimaryContainer = t.onPrimaryContainer,
          secondary = secondary, secondaryDim = mix(secondary, t.surface, 0.80f), secondaryContainer = t.tonal,
          onSecondary = onTone(secondary), onSecondaryContainer = t.onTonal, tertiary = t.warn,
          tertiaryDim = mix(t.warn, t.surface, 0.80f), tertiaryContainer = t.warnContainer, onTertiary = t.onWarn,
          onTertiaryContainer = t.onWarnContainer, surfaceContainerLow = Color.Black, surfaceContainer = t.container,
          surfaceContainerHigh = t.containerHigh, onSurface = t.text, onSurfaceVariant = t.text2, outline = t.outline,
          outlineVariant = t.containerHighest, background = Color.Black, onBackground = t.text, error = t.error,
          errorDim = mix(t.error, t.surface, 0.80f), errorContainer = t.errorContainer, onError = t.onError,
          onErrorContainer = t.onErrorContainer
        )
      }
    }
  // Shared components (markdown, fields, empty states, loaders) use the phone MaterialTheme:
  // map it to the same dark tokens and keep its surfaces pure black for OLED.
  val mcs =
    remember(t) {
      schemeOf(t, true).copy(
        background = Color.Black,
        surface = Color.Black,
        surfaceContainerLow = Color.Black,
        surfaceContainerLowest = Color.Black
      )
    }
  MaterialTheme(colorScheme = cs, typography = WearTypography, motionScheme = MotionScheme.expressive()) {
    androidx.compose.material3.MaterialTheme(colorScheme = mcs, typography = MobileTypography) {
      CompositionLocalProvider(
        LocalT provides t,
        LocalTokens provides t,
        LocalExtra provides Extra(t.ok, t.warn, t.text2, t.text3),
        content = content
      )
    }
  }
}

@Composable fun isLargeWatch(): Boolean = LocalConfiguration.current.screenWidthDp >= 225

@Composable fun bezelHorizontalInset(): Dp = (LocalConfiguration.current.screenWidthDp * 0.085f).dp.coerceAtLeast(14.dp)

@Composable fun bezelTopInset(): Dp = (LocalConfiguration.current.screenHeightDp * 0.16f).dp.coerceAtLeast(34.dp)

@Composable
fun bezelBottomInset(hasEdgeButton: Boolean = false): Dp =
  (LocalConfiguration.current.screenHeightDp * if (hasEdgeButton) 0.28f else 0.22f)
    .dp
    .coerceAtLeast(if (hasEdgeButton) 60.dp else 48.dp)

@Composable fun ambient() = LocalAmbientModeManager.current?.currentAmbientMode is AmbientMode.Ambient

@Composable
private fun wearTypeFor(size: TextUnit): TextStyle {
  val ty = MaterialTheme.typography
  return when {
    size >= TITLE -> ty.titleMedium
    size >= BODY1 -> ty.bodyLarge
    size >= BODY -> ty.bodyMedium
    size >= SMALL1 -> ty.bodySmall
    size >= SMALL -> ty.labelMedium
    else -> ty.labelSmall
  }
}

@Composable
fun T(text: String, modifier: Modifier = Modifier, size: TextUnit = BODY, color: Color = LocalT.current.text,
  weight: FontWeight = FontWeight.Normal, lines: Int = Int.MAX_VALUE, lineHeight: TextUnit = TextUnit.Unspecified,
  mono: Boolean = false, align: TextAlign? = null, tnum: Boolean = false
) {
  val base = wearTypeFor(size)
  Text(
    text,
    modifier,
    color = color,
    maxLines = lines,
    overflow = TextOverflow.Ellipsis,
    textAlign = align,
    style =
      base.copy(fontWeight = weight,
        lineHeight = if (lineHeight == TextUnit.Unspecified) base.lineHeight else lineHeight,
        fontFamily = if (mono) FontFamily.Monospace else base.fontFamily,
        fontFeatureSettings = if (tnum) "tnum" else base.fontFeatureSettings
      )
  )
}

@Composable
fun Ico(v: ImageVector, size: Dp = 16.dp, tint: Color = LocalT.current.text2, desc: String? = null) =
  Icon(v, desc, Modifier.size(size), tint = tint)

fun Modifier.fadeEdges(top: Dp, bottom: Dp = 0.dp) =
  this.graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen).drawWithCache {
    val h = size.height
    val topBrush =
      if (top > 0.dp && h > 0f)
        Brush.verticalGradient(0f to Color.Transparent, top.toPx() / 2 / h to Color.Transparent,
          top.toPx() / h to Color.Black
        )
      else null
    val bottomBrush =
      if (bottom > 0.dp && h > 0f)
        Brush.verticalGradient(1f - bottom.toPx() / h to Color.Black, 1f - bottom.toPx() / 2 / h to Color.Transparent,
          1f to Color.Transparent
        )
      else null
    onDrawWithContent {
      drawContent()
      if (topBrush != null) drawRect(topBrush, blendMode = BlendMode.DstIn)
      if (bottomBrush != null) drawRect(bottomBrush, blendMode = BlendMode.DstIn)
    }
  }

@Composable
fun Modifier.crown(state: ScrollableState, reverse: Boolean = false, active: Boolean = true): Modifier {
  val focus = remember { FocusRequester() }
  LaunchedEffect(active) { if (active) runCatching { focus.requestFocus() } }
  return this.rotaryScrollable(RotaryScrollableDefaults.behavior(state), focus, reverse)
}

@Composable
fun SectionText(text: String, modifier: Modifier = Modifier, color: Color = LocalT.current.text2,
  align: TextAlign? = null
) {
  Text(
    text,
    modifier,
    color = color,
    style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
    maxLines = 2,
    overflow = TextOverflow.Ellipsis,
    textAlign = align
  )
}

@Composable
fun Label(text: String, color: Color = LocalT.current.text2, modifier: Modifier = Modifier) {
  val large = isLargeWatch()
  ListHeader(
    modifier = modifier,
    contentColor = color,
    contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 12.dp)
  ) {
    SectionText(
      text,
      modifier = if (large) Modifier.fillMaxWidth() else Modifier,
      color = color,
      align = if (large) TextAlign.Start else TextAlign.Center
    )
  }
}

@Composable
fun Meta(text: String, modifier: Modifier = Modifier, color: Color = LocalT.current.text3) =
  T(text, modifier, LABEL, color, FontWeight.Medium, 1, tnum = true)

/** M3E segmented list corner geometry: 16dp outer, 4dp inner, 16dp all around when pressed or selected. */
@Composable
fun segmentShape(i: Int, n: Int, pressed: Boolean = false, selected: Boolean = false): Shape {
  val spec: FiniteAnimationSpec<Dp> = if (reducedMotion()) snap<Dp>() else ExpressiveMotion.fastSpatial()
  val top by
    animateDpAsState(
      if (selected || pressed) 16.dp else if (i == 0) 16.dp else 4.dp, spec, label = "segTop"
    )
  val bottom by
    animateDpAsState(
      if (selected || pressed) 16.dp else if (n <= 1 || i == n - 1) 16.dp else 4.dp, spec, label = "segBottom"
    )
  return RoundedCornerShape(top, top, bottom, bottom)
}

@Composable
fun TransformingLazyColumnItemScope.transformMod(spec: TransformationSpec): Modifier =
  Modifier.transformedHeight(this, spec).graphicsLayer { with(spec) { applyContainerTransformation(scrollProgress) } }

@Composable
fun TransformingLazyColumnItemScope.WearRow(name: String, spec: TransformationSpec, modifier: Modifier = Modifier,
  height: Dp = 48.dp, bg: Color = LocalT.current.container, segment: Pair<Int, Int>? = null,
  selected: Boolean = false, lines: Int = 2, lead: (@Composable () -> Unit)? = null,
  trail: (@Composable RowScope.() -> Unit)? = null, weight: FontWeight = FontWeight.Medium,
  color: Color = LocalT.current.text, onClick: (() -> Unit)? = null
) {
  val src = if (onClick != null) remember { MutableInteractionSource() } else null
  val pressed = src?.collectIsPressedAsState()?.value ?: false
  val resolvedShape =
    if (segment != null) segmentShape(segment.first, segment.second, pressed, selected)
    else RoundedCornerShape(16.dp)
  Row(
    modifier
      .then(transformMod(spec))
      .fillMaxWidth()
      .heightIn(min = height)
      .clip(resolvedShape)
      .background(bg)
      .let {
        if (onClick != null)
          it.clickable(interactionSource = src, indication = LocalIndication.current, onClick = onClick)
        else it
      }
      .padding(horizontal = 12.dp, vertical = 6.dp),
    verticalAlignment = Alignment.CenterVertically,
    horizontalArrangement = Arrangement.spacedBy(8.dp)
  ) {
    if (lead != null) Box(Modifier.size(20.dp), contentAlignment = Alignment.Center) { lead() }
    T(name, Modifier.weight(1f), BODY, color, weight, lines)
    trail?.invoke(this)
  }
}

@Composable fun Gap(h: Dp) = Spacer(Modifier.height(h))

@Composable
fun Tile(a: Agent, size: Dp) {
  val t = LocalT.current
  val (bg, fg) =
    when (a.state) {
      "ask" -> t.warn to t.onWarn
      "work" -> t.primary to t.onPrimary
      "idle" -> t.containerHighest to t.text2
      else -> t.containerHigh to if (a.bad) t.error else t.text2
    }
  val shape = if (a.state == "done") CircleShape else shape(shapeOf(a.name))
  Box(Modifier.size(size).clip(shape).background(bg), contentAlignment = Alignment.Center) {
    when (a.state) {
      "ask" -> Ico(Icons.question, size * .5f, fg)
      "work" -> Ico(a.icon ?: if (a.kind == "session") Icons.bash else Icons.pulse, size * .5f, fg)
      "idle" -> Ico(a.icon ?: Icons.clock, size * .5f, fg)
      "done" -> Ico(if (a.bad) Icons.alert else Icons.check, size * .5f, fg)
    }
  }
}
