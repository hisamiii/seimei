package com.hisamiowo.seimei

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import androidx.core.content.ContextCompat

internal fun micGranted(ctx: Context) =
    ContextCompat.checkSelfPermission(ctx, Manifest.permission.RECORD_AUDIO) ==
        PackageManager.PERMISSION_GRANTED

@Composable
internal fun LevelBars(
    levels: List<Float>,
    color: Color,
    modifier: Modifier = Modifier,
    alignEnd: Boolean = false,
    minHeight: Dp = 4.dp,
    maxHeight: Dp = 28.dp,
) {
    Canvas(modifier) {
        if (levels.isEmpty()) return@Canvas
        val barW = 3.dp.toPx()
        val gap = 3.dp.toPx()
        val rad = CornerRadius(2.dp.toPx())
        val total = levels.size * barW + (levels.size - 1) * gap
        val startX = if (alignEnd) size.width - total else 0f
        for (i in levels.indices) {
            val left = startX + i * (barW + gap)
            if (left > size.width) break
            if (left + barW < 0f) continue
            val h = (minHeight + (maxHeight - minHeight) * levels[i]).toPx()
            drawRoundRect(color, Offset(left, (size.height - h) / 2f), Size(barW, h), rad)
        }
    }
}

@Composable
fun HeaderTalkButton(vm: Seimei) {
    val ctx = LocalContext.current
    var confirm by remember { mutableStateOf(false) }
    val ask =
        rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            if (granted) vm.startCall()
            else vm.tell("Allow microphone access to start a voice call.", null)
        }
    IconButton({ confirm = true }, Modifier.size(48.dp)) {
        Icon(Icons.wave, "Start voice call", Modifier.size(22.dp))
    }
    if (confirm)
        AlertDialog(
            onDismissRequest = { confirm = false },
            icon = {
                Icon(
                    Icons.wave,
                    null,
                    Modifier.size(24.dp),
                    tint = MaterialTheme.colorScheme.primary,
                )
            },
            title = { Text("Start voice call?") },
            text = {
                Text("Connects your microphone for a live voice conversation with ${vm.brand}.")
            },
            confirmButton = {
                Button({
                    confirm = false
                    if (micGranted(ctx)) vm.startCall()
                    else ask.launch(Manifest.permission.RECORD_AUDIO)
                }) {
                    Text("Start call")
                }
            },
            dismissButton = { TextButton({ confirm = false }) { Text("Cancel") } },
        )
}

@Composable
fun CallBar(vm: Seimei, c: VoiceCall) {
    val cs = MaterialTheme.colorScheme
    val x = LocalTokens.current
    Column(
        Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 10.dp, bottom = 2.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        AnimatedVisibility(c.saying.isNotBlank()) {
            Row(
                Modifier.fillMaxWidth()
                    .clip(RoundedCornerShape(16.dp))
                    .background(cs.surfaceContainerHigh)
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Icon(Icons.wave, null, Modifier.padding(top = 2.dp).size(16.dp), tint = cs.primary)
                Spacer(Modifier.width(10.dp))
                Text(
                    c.saying,
                    style = MaterialTheme.typography.bodyMedium,
                    color = cs.onSurface,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Row(
            Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Round(
                if (c.muted) cs.errorContainer else x.tonal,
                if (c.muted) "Unmute" else "Mute",
                c::toggleMute,
            ) {
                Icon(
                    if (c.muted) Icons.micOff else Icons.mic,
                    null,
                    Modifier.size(22.dp),
                    tint = if (c.muted) cs.onErrorContainer else x.onTonal,
                )
            }
            val pill = RoundedCornerShape(28.dp)
            val them = c.playing && !c.talking
            Row(
                Modifier.weight(1f)
                    .height(52.dp)
                    .clip(pill)
                    .background(cs.surfaceContainerHigh)
                    .then(
                        if (c.talking && !c.muted) Modifier.border(2.dp, cs.primary, pill)
                        else Modifier
                    )
                    .padding(horizontal = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    c.label,
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.Medium,
                    color = cs.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                LevelBars(
                    c.levels,
                    if (them) cs.secondary else cs.primary,
                    Modifier.weight(1f).height(30.dp).clipToBounds(),
                    alignEnd = true,
                    minHeight = 4.dp,
                    maxHeight = 28.dp,
                )
                Text(
                    "%d:%02d".format(c.seconds / 60, c.seconds % 60),
                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                    fontWeight = FontWeight.Medium,
                    color = x.text2,
                )
            }
            PressButton(
                onClick = vm::nextSpeed,
                modifier =
                    Modifier.size(52.dp).semantics {
                        contentDescription = "Speed ${Voice.speedText(vm.voiceSpeed)}"
                    },
            ) {
                Text(
                    Voice.speedText(vm.voiceSpeed),
                    style = MaterialTheme.typography.labelLarge.copy(fontFeatureSettings = "tnum"),
                )
            }
            Round(cs.error, "Hang up", c::hangUp) {
                Icon(Icons.hangUp, null, Modifier.size(30.dp, 23.3.dp), tint = cs.onError)
            }
        }
    }
}

@Composable
private fun Round(
    bg: Color,
    label: String,
    onClick: () -> Unit,
    content: @Composable () -> Unit,
) {
    val src = remember { MutableInteractionSource() }
    val pressed by src.collectIsPressedAsState()
    val r by
        animateDpAsState(
            if (pressed) 16.dp else 26.dp,
            if (reducedMotion()) snap() else ExpressiveMotion.fastSpatial(),
            label = "callBtn",
        )
    Box(
        Modifier.size(52.dp)
            .clip(RoundedCornerShape(r))
            .background(bg)
            .clickable(
                interactionSource = src,
                indication = LocalIndication.current,
                onClickLabel = label,
                onClick = onClick,
            )
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        content()
    }
}
