package com.hisamiowo.seimei

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.wear.compose.material3.Icon
import androidx.wear.compose.material3.IconButton
import androidx.wear.compose.material3.IconButtonDefaults
import androidx.wear.compose.material3.IconToggleButton
import androidx.wear.compose.material3.IconToggleButtonDefaults

/**
 * A voice call (docs/voice.md) lives in the chat, as on the phone: its turns are chat messages, and this bar takes the composer's place.
 * Shows live partner captions when speaking, a discoverable speed chip with elapsed time, and full-size 48-52dp Mute and Hang-up controls.
 */
@Composable
fun CallBar(c: VoiceCall, vm: Model) {
    val t = LocalT.current
    val time = "%d:%02d".format(c.seconds / 60, c.seconds % 60)
    val status = if (c.state == "connecting" || c.state == "reconnecting") c.label else time
    Column(
        Modifier.fillMaxWidth(0.86f),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (c.saying.isNotBlank()) {
            Box(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(t.containerHigh)
                    .padding(horizontal = 8.dp, vertical = 4.dp),
            ) {
                T(c.saying, size = SMALL, color = t.text, lines = 2, align = TextAlign.Center)
            }
        }
        Row(
            Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
        ) {
            IconToggleButton(
                c.muted,
                { c.toggleMute() },
                Modifier.size(48.dp),
                colors = IconToggleButtonDefaults.colors(
                    checkedContainerColor = t.onTonal,
                    checkedContentColor = t.tonal,
                    uncheckedContainerColor = t.tonal,
                    uncheckedContentColor = t.onTonal,
                ),
                shapes = IconToggleButtonDefaults.animatedShapes(),
            ) {
                Icon(if (c.muted) Icons.micOff else Icons.mic, if (c.muted) "Unmute" else "Mute", Modifier.size(20.dp))
            }
            Column(
                Modifier.weight(1f).heightIn(min = 48.dp).clip(CircleShape).background(t.containerHigh)
                    .clickable(onClickLabel = "Change playback speed") { vm.nextSpeed() }
                    .semantics { contentDescription = "Status $status, speed ${Voice.speedText(vm.voiceSpeed)}" }
                    .padding(horizontal = 6.dp, vertical = 4.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                T(status, size = SMALL, color = if (c.talking) t.primary else t.text, weight = FontWeight.Medium, lines = 1, align = TextAlign.Center, tnum = true)
                T(Voice.speedText(vm.voiceSpeed), size = LABEL, color = t.primary, weight = FontWeight.SemiBold, lines = 1, align = TextAlign.Center, tnum = true)
            }
            IconButton(
                c::hangUp,
                Modifier.size(52.dp),
                colors = IconButtonDefaults.filledIconButtonColors(containerColor = t.error, contentColor = t.onError),
                shapes = IconButtonDefaults.animatedShapes(),
            ) {
                Icon(Icons.hangUp, "Hang up", Modifier.size(22.dp, 17.dp))
            }
        }
    }
}
