package com.hisamiowo.seimei

import android.graphics.Paint
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import com.hisamiowo.seimei.shared.R as SharedR

// The status rim (mockup v5): thin arcs in the screen's edge, outside the content's circle.
// Angles count clockwise from 12 o'clock, in degrees; lengths are in 480 px units of the round screen.
private const val R = 229f
private const val W = 6f
private const val SEG = 6.5f
private const val GAP = 3f
private const val FIRST = 303f
private const val MAX_ARCS = 8

/** The rim over every screen: one arc per agent down the left edge (tap: the agents), the 5-hour window along the bottom. */
@Composable
fun Rim(vm: Model, usageArc: Boolean = true) {
    val t = LocalT.current
    val states = remember(vm.workers, vm.sessions, vm.seen) {
        vm.agents().map { it.state }.sortedBy { when (it) { "ask" -> 0; "work" -> 1; else -> 2 } }.take(MAX_ARCS)
    }
    val five = vm.usage?.optJSONObject("windows")?.optJSONObject("five_hour")
    val share = five?.optDouble("utilization", 0.0)?.toFloat()?.coerceIn(0f, 1f)
    val idle = mix(t.containerHighest, t.text3, .55f)
    val ctx = LocalContext.current
    val paint = remember(ctx) {
        Paint(Paint.ANTI_ALIAS_FLAG).apply {
            textAlign = Paint.Align.CENTER
            typeface = runCatching { ctx.resources.getFont(SharedR.font.google_sans_flex) }.getOrNull()
            fontFeatureSettings = "tnum"
        }
    }
    val path = remember { android.graphics.Path() }
    val started = LocalLifecycleOwner.current.lifecycle.currentStateAsState().value.isAtLeast(Lifecycle.State.STARTED)
    val reduced = remember(ctx, started) {
        android.provider.Settings.Global.getFloat(
            ctx.contentResolver,
            android.provider.Settings.Global.ANIMATOR_DURATION_SCALE,
            1f,
        ) == 0f
    }
    Box(Modifier.fillMaxSize()) {
        // Isolate the pulsing ask-arc glow so static arcs and curved text never re-rasterize at 60 fps.
        if (states.firstOrNull() == "ask" && !ambient() && started && !reduced) {
            AskRimGlow(t.warn)
        }
        Canvas(Modifier.fillMaxSize()) {
            val k = size.minDimension / 480f
            var a = FIRST
            for (s in states) {
                val c = when (s) { "ask" -> t.warn; "work" -> t.primary; else -> idle }
                arc(a - SEG, SEG, R, W * k, c, k)
                a -= SEG + GAP
            }
            if (usageArc && share != null) {
                arc(157f, 46f, R, W * k, t.containerHigh, k)
                if (share > 0f) arc(203f - share * 46f, share * 46f, R, W * k, if (share >= .9f) t.error else t.text3, k)
                val r = (R - 10f) * k
                path.reset()
                path.addArc(center.x - r, center.y - r, center.x + r, center.y + r, 212f - 90f, -64f)
                paint.textSize = 15f * k
                paint.color = t.text3.toArgb()
                paint.isFakeBoldText = false
                paint.letterSpacing = .03f
                drawIntoCanvas { it.nativeCanvas.drawTextOnPath(pct(share.toDouble()), path, 0f, 0f, paint) }
            }
        }
        // The left edge is the agents' door: a 48dp-wide touch target with ripple affordance over the rim arcs.
        if (states.isNotEmpty()) Box(
            Modifier.offset(0.dp, 40.dp).size(48.dp, 84.dp)
                .clip(RoundedCornerShape(topEnd = 24.dp, bottomEnd = 24.dp))
                .clickable(onClickLabel = "Agents") { vm.push(Screen.Agents) }
                .semantics { contentDescription = "Agents" },
        )
    }
}

@Composable
private fun AskRimGlow(color: Color) {
    val run = rememberInfiniteTransition("rim")
    val pulse = run.animateFloat(.25f, .8f, infiniteRepeatable(tween(1100, easing = LinearEasing), RepeatMode.Reverse), "pulse")
    Canvas(Modifier.fillMaxSize().graphicsLayer { alpha = .35f * pulse.value }) {
        val k = size.minDimension / 480f
        arc(FIRST - SEG, SEG, R, 16f * k, color, k)
    }
}

/** An arc of the rim from [from] clockwise over [sweep] degrees. */
private fun DrawScope.arc(from: Float, sweep: Float, r: Float, width: Float, color: Color, k: Float) {
    val rr = r * k
    drawArc(color, from - 90f, sweep, false, Offset(center.x - rr, center.y - rr), Size(2 * rr, 2 * rr), style = Stroke(width, cap = StrokeCap.Round))
}
