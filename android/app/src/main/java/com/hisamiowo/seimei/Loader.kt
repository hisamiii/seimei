package com.hisamiowo.seimei

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState

/** False for tab content occluded behind an open agent/thread/session page, pausing hidden loaders. */
val LocalTabVisible = compositionLocalOf { true }

/** Native Material 3 loading indicator, optionally housed in a primary-container circle. */
@Composable
fun Loader(size: Dp = 48.dp, contained: Boolean = true, color: Color = MaterialTheme.colorScheme.primary, modifier: Modifier = Modifier) {
    val started = LocalLifecycleOwner.current.lifecycle.currentStateAsState().value.isAtLeast(Lifecycle.State.STARTED)
    val active = started && LocalTabVisible.current && !reducedMotion()
    val stroke = (size.value * 0.085f).coerceIn(2f, 4f).dp
    val ringSize = if (contained) size * 0.58f else size * 0.8f
    val track = color.copy(alpha = 0.2f)
    Box(
        modifier.size(size).then(if (contained) Modifier.clip(CircleShape).background(MaterialTheme.colorScheme.primaryContainer) else Modifier),
        contentAlignment = Alignment.Center,
    ) {
        if (active) {
            CircularProgressIndicator(Modifier.size(ringSize), color = color, trackColor = track, strokeWidth = stroke, strokeCap = StrokeCap.Round)
        } else {
            CircularProgressIndicator(progress = { 0.72f }, modifier = Modifier.size(ringSize), color = color, trackColor = track, strokeWidth = stroke, strokeCap = StrokeCap.Round)
        }
    }
}
