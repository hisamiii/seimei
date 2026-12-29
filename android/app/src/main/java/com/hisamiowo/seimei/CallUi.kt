package com.hisamiowo.seimei

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.snap
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat

// Voice calls in the chat (docs/voice.md): header call button with confirmation, active call bar, and live partner captions.

/** Header voice-call entry: confirms before connecting the microphone so stray taps never start a call. */
@Composable
fun HeaderTalkButton(vm: Seimei) {
    val ctx = LocalContext.current
    var confirm by remember { mutableStateOf(false) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) vm.startCall() else vm.tell("Allow microphone access to start a voice call.", null)
    }
    IconButton({ confirm = true }, Modifier.size(48.dp)) {
        Icon(Icons.wave, "Start voice call", Modifier.size(22.dp))
    }
    if (confirm) {
        AlertDialog(
            onDismissRequest = { confirm = false },
            icon = { Icon(Icons.wave, null, Modifier.size(24.dp), tint = MaterialTheme.colorScheme.primary) },
            title = { Text("Start voice call?") },
            text = { Text("Connects your microphone for a live voice conversation with ${vm.brand}.") },
            confirmButton = {
                Button({
                    confirm = false
                    if (ContextCompat.checkSelfPermission(ctx, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) vm.startCall()
                    else ask.launch(Manifest.permission.RECORD_AUDIO)
                }) { Text("Start call") }
            },
            dismissButton = { TextButton({ confirm = false }) { Text("Cancel") } },
        )
    }
}

/** During a call, in the composer's place: live partner captions when speaking, mute, status pill, speed, and hang-up. */
@Composable
fun CallBar(vm: Seimei, c: VoiceCall) {
    val cs = MaterialTheme.colorScheme
    val x = LocalTokens.current
    Column(Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 10.dp, bottom = 2.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        AnimatedVisibility(c.saying.isNotBlank()) {
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(cs.surfaceContainerHigh)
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
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Round(if (c.muted) cs.errorContainer else x.tonal, if (c.muted) "Unmute" else "Mute", c::toggleMute) {
                Icon(if (c.muted) Icons.micOff else Icons.mic, null, Modifier.size(22.dp), tint = if (c.muted) cs.onErrorContainer else x.onTonal)
            }
            val pill = RoundedCornerShape(28.dp)
            val them = c.playing && !c.talking
            Row(Modifier.weight(1f).height(52.dp).clip(pill).background(cs.surfaceContainerHigh)
                .then(if (c.talking && !c.muted) Modifier.border(2.dp, cs.primary, pill) else Modifier).padding(horizontal = 16.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    c.label,
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.Medium,
                    color = cs.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                // Newest at the end, which stays in view when the pill is narrow.
                val barColor = if (them) cs.secondary else cs.primary
                Canvas(Modifier.weight(1f).height(30.dp).clipToBounds()) {
                    val ls = c.levels
                    if (ls.isEmpty()) return@Canvas
                    val barW = 3.dp.toPx()
                    val gap = 3.dp.toPx()
                    val rad = CornerRadius(2.dp.toPx())
                    val startX = size.width - (ls.size * barW + (ls.size - 1) * gap)
                    for (i in ls.indices) {
                        val left = startX + i * (barW + gap)
                        if (left + barW < 0f) continue
                        val h = (4f + 24f * ls[i]).dp.toPx()
                        drawRoundRect(barColor, Offset(left, (size.height - h) / 2f), Size(barW, h), rad)
                    }
                }
                Text("%d:%02d".format(c.seconds / 60, c.seconds % 60),
                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                    fontWeight = FontWeight.Medium, color = x.text2)
            }
            Round(x.tonal, "Speed ${Voice.speedText(vm.voiceSpeed)}", vm::nextSpeed) {
                Text(Voice.speedText(vm.voiceSpeed), style = MaterialTheme.typography.labelLarge.copy(fontFeatureSettings = "tnum"), color = x.onTonal)
            }
            Round(cs.error, "Hang up", c::hangUp) { Icon(Icons.hangUp, null, Modifier.size(30.dp, 23.3.dp), tint = cs.onError) }
        }
    }
}

@Composable
private fun Round(bg: androidx.compose.ui.graphics.Color, label: String, onClick: () -> Unit, content: @Composable () -> Unit) {
    val src = remember { MutableInteractionSource() }
    val pressed by src.collectIsPressedAsState()
    val r by animateDpAsState(if (pressed) 16.dp else 26.dp, if (reducedMotion()) snap() else ExpressiveMotion.fastSpatial(), label = "callBtn")
    Box(Modifier.size(52.dp).clip(RoundedCornerShape(r)).background(bg)
        .clickable(interactionSource = src, indication = androidx.compose.foundation.LocalIndication.current, onClickLabel = label, onClick = onClick)
        .semantics { contentDescription = label }, contentAlignment = Alignment.Center) { content() }
}
