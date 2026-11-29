package com.hisamiowo.seimei

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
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
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat

// Voice calls in the chat (docs/voice.md), as the page draws them: the talk button, the call bar, and the call's turns.

/** The talk button, in the send button's place on an empty composer; it asks for the microphone first. */
@Composable
fun TalkButton(vm: Seimei) {
    val ctx = LocalContext.current
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) vm.startCall() else vm.tell("Allow the microphone to talk", null)
    }
    FilledIconButton({
        if (ContextCompat.checkSelfPermission(ctx, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) vm.startCall()
        else ask.launch(Manifest.permission.RECORD_AUDIO)
    }, Modifier.size(52.dp)) {
        Icon(Icons.wave, "Talk", Modifier.size(24.dp))
    }
}

/** During a call, in the composer's place: mute, the pill with the state, the level and the time, the speed, and the red hang-up. */
@Composable
fun CallBar(vm: Seimei, c: VoiceCall) {
    val cs = MaterialTheme.colorScheme
    val x = LocalTokens.current
    Row(Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 10.dp, bottom = 2.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Round(if (c.muted) x.onTonal else x.tonal, if (c.muted) "Unmute" else "Mute", c::toggleMute) {
            Icon(if (c.muted) Icons.micOff else Icons.mic, null, Modifier.size(22.dp), tint = if (c.muted) x.tonal else x.onTonal)
        }
        val pill = RoundedCornerShape(28.dp)
        val them = c.playing && !c.talking
        Row(Modifier.weight(1f).height(52.dp).clip(pill).background(cs.surfaceContainerHigh)
            .then(if (c.talking && !c.muted) Modifier.border(2.dp, cs.primary, pill) else Modifier).padding(horizontal = 18.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(c.label, fontSize = 14.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Clip)
            // Newest at the end, which stays in view when the pill is narrow.
            val barColor = if (them) cs.onPrimaryContainer.copy(alpha = .75f) else cs.primary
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
        Round(x.error, "Hang up", c::hangUp) { Icon(Icons.hangUp, null, Modifier.size(30.dp, 23.3.dp), tint = cs.surface) }
    }
}

@Composable
private fun Round(bg: androidx.compose.ui.graphics.Color, label: String, onClick: () -> Unit, content: @Composable () -> Unit) {
    Box(Modifier.size(52.dp).clip(CircleShape).background(bg).clickable(onClickLabel = label, onClick = onClick)
        .semantics { contentDescription = label }, contentAlignment = Alignment.Center) { content() }
}

