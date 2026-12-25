package com.hisamiowo.seimei

import android.Manifest
import android.content.pm.PackageManager
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.content.MediaType
import androidx.compose.foundation.content.ReceiveContentListener
import androidx.compose.foundation.content.consume
import androidx.compose.foundation.content.contentReceiver
import androidx.compose.foundation.content.hasMediaType
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.FrameRateCategory
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.preferredFrameRate
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.sin
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.OutputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlinx.coroutines.delay
import org.json.JSONObject

/**
 * The composer's text field: [text] and [onChange], plus [target]'s dictated text inserted at the cursor and tinted for 2 s.
 * When [onReceiveContent] is set, accepts keyboard GIFs, stickers and pasted images via Compose's contentReceiver.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun DraftField(
    text: String, onChange: (String) -> Unit, hint: String, target: String, d: Dictation, modifier: Modifier,
    maxLines: Int, enabled: Boolean = true, focus: FocusRequester? = null,
    onReceiveContent: ((List<Uri>, String?, Any?) -> Unit)? = null,
) {
    val cs = MaterialTheme.colorScheme
    val x = LocalTokens.current
    val state = rememberTextFieldState(text)
    var lastSynced by remember { mutableStateOf(text) }
    var tint by remember { mutableStateOf<TextRange?>(null) }
    val currentOnChange by rememberUpdatedState(onChange)
    val currentOnReceive by rememberUpdatedState(onReceiveContent)
    // A draft changed from outside (sent, shared in, a reply) puts the cursor at its end.
    LaunchedEffect(text) {
        if (state.text.toString() != text) {
            lastSynced = text
            state.setTextAndPlaceCursorAtEnd(text)
        }
    }
    LaunchedEffect(state) {
        snapshotFlow { state.text.toString() }.collect { next ->
            if (next != lastSynced) {
                lastSynced = next
                tint = null
                currentOnChange(next)
            }
        }
    }
    LaunchedEffect(d.results.size, d.target) {
        if (d.target != target || d.results.isEmpty()) return@LaunchedEffect
        // Phrases that came in together go in as one run, in their order.
        val t = d.results.joinToString(" ")
        d.results.clear()
        val cur = state.text.toString()
        val at = state.selection.max.coerceIn(0, cur.length)
        val before = cur.substring(0, at)
        val after = cur.substring(at)
        val lead = if (before.isNotEmpty() && !before.last().isWhitespace()) " " else ""
        val trail = if (after.isNotEmpty() && !after.first().isWhitespace()) " " else ""
        val inserted = lead + t + trail
        val end = at + lead.length + t.length
        state.edit {
            replace(at, at, inserted)
            selection = TextRange(end)
        }
        val next = state.text.toString()
        lastSynced = next
        currentOnChange(next)
        tint = TextRange(at + lead.length, end)
    }
    LaunchedEffect(tint) {
        if (tint != null) {
            delay(2000)
            tint = null
        }
    }
    val tintColor = cs.primary.copy(alpha = .22f)
    val output = remember(tint, tintColor) {
        val r = tint
        if (r == null) null
        else OutputTransformation {
            val start = r.start.coerceIn(0, length)
            val end = r.end.coerceIn(start, length)
            if (end > start) addStyle(SpanStyle(background = tintColor), start, end)
        }
    }
    val receiver = remember {
        ReceiveContentListener { content ->
            val handler = currentOnReceive ?: return@ReceiveContentListener content
            val desc = content.clipMetadata.clipDescription
            val hasImage = content.hasMediaType(MediaType.Image) ||
                (0 until desc.mimeTypeCount).any { desc.getMimeType(it).startsWith("image/") }
            if (!hasImage) return@ReceiveContentListener content
            val mime = (0 until desc.mimeTypeCount).map { desc.getMimeType(it) }
                .firstOrNull { it.startsWith("image/") && it != "image/*" }
            val uris = mutableListOf<Uri>()
            val remaining = content.consume { item ->
                val uri = item.uri
                if (uri != null) {
                    uris += uri
                    true
                } else false
            }
            if (uris.isNotEmpty()) handler(uris, mime, content.platformTransferableContent)
            remaining
        }
    }
    BasicTextField(
        state = state,
        enabled = enabled,
        lineLimits = TextFieldLineLimits.MultiLine(maxHeightInLines = maxLines),
        textStyle = MaterialTheme.typography.bodyLarge.copy(color = x.text),
        cursorBrush = SolidColor(cs.primary),
        outputTransformation = output,
        modifier = modifier.preferredFrameRate(FrameRateCategory.Normal).graphicsLayer()
            .then(if (focus != null) Modifier.focusRequester(focus) else Modifier)
            .then(if (onReceiveContent != null) Modifier.contentReceiver(receiver) else Modifier)
            .semantics { contentDescription = hint },
        decorator = { field ->
            Box {
                if (state.text.isEmpty()) Text(hint, style = MaterialTheme.typography.bodyLarge, color = x.text3, maxLines = 1)
                field()
            }
        },
    )
}

/** The trailing mic in the field, an M3E loader while seimei transcribes; hidden without a key on the server. */
@Composable
fun MicSlot(d: Dictation, target: String, enabled: Boolean, hint: () -> JSONObject) {
    val ctx = LocalContext.current
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) d.start(target, hint()) else d.host.tell("Allow the microphone to dictate", null)
    }
    Box(Modifier.padding(end = 4.dp, bottom = 2.dp).size(48.dp), contentAlignment = Alignment.Center) {
        if (d.state == Dictation.State.TRANSCRIBING && d.target == target) {
            Loader(24.dp, contained = false, modifier = Modifier.semantics { contentDescription = "Transcribing" })
        } else {
            IconButton({
                if (ContextCompat.checkSelfPermission(ctx, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) d.start(target, hint())
                else ask.launch(Manifest.permission.RECORD_AUDIO)
            }, Modifier.size(48.dp), enabled = enabled && d.state == Dictation.State.IDLE) {
                Icon(Icons.mic, "Dictate", Modifier.size(22.dp), tint = LocalTokens.current.text3)
            }
        }
    }
}

/**
 * The field while recording: the [draft] with the texts so far (the newest tinted, dots while a phrase is on its way) where they will go, at its end.
 * Under it the bar: x to drop, the level, the time, the square to stop.
 */
@Composable
fun RecordingBar(d: Dictation, draft: String, modifier: Modifier) {
    val cs = MaterialTheme.colorScheme
    val shape = RoundedCornerShape(26.dp)
    Column(modifier.clip(shape).background(cs.surfaceContainerHigh).border(2.dp, cs.primary, shape)) {
        if (draft.isNotEmpty() || d.results.isNotEmpty() || d.partial.isNotEmpty() || d.waiting) LiveText(d, draft)
        RecordingRow(d)
    }
}

@Composable
private fun WaitingDots(color: Color) {
    val started = LocalLifecycleOwner.current.lifecycle.currentStateAsState().value.isAtLeast(Lifecycle.State.STARTED)
    val pulse = if (started && !reducedMotion()) {
        rememberInfiniteTransition(label = "dots").animateFloat(
            0f, 1f, infiniteRepeatable(tween(1200, easing = LinearEasing)), label = "dots",
        )
    } else null
    Canvas(Modifier.fillMaxSize().preferredFrameRate(FrameRateCategory.Normal).graphicsLayer()) {
        val p = pulse?.value ?: 0f
        val r = 2.dp.toPx()
        val gap = 6.dp.toPx()
        val startX = (size.width - 2 * gap) / 2f
        val cy = size.height / 2f
        for (i in 0..2) {
            val a = .3f + .7f * abs(sin(PI.toFloat() * (p - i * .17f)))
            drawCircle(color.copy(alpha = a), r, Offset(startX + i * gap, cy))
        }
    }
}

@Composable
private fun LiveText(d: Dictation, draft: String) {
    val cs = MaterialTheme.colorScheme
    val scroll = rememberScrollState()
    // The end is where the text goes: keep it in view.
    LaunchedEffect(scroll) { snapshotFlow { scroll.maxValue }.collect { scroll.scrollTo(it) } }
    val texts = d.results.toList()
    val inlineContent = remember(cs.primary) {
        mapOf("dots" to InlineTextContent(Placeholder(24.sp, 16.sp, PlaceholderVerticalAlign.TextCenter)) { WaitingDots(cs.primary) })
    }
    val text = buildAnnotatedString {
        append(draft)
        if (texts.isNotEmpty()) {
            if (draft.isNotEmpty() && !draft.last().isWhitespace()) append(" ")
            texts.dropLast(1).forEach { append(it); append(" ") }
            withStyle(SpanStyle(background = cs.primary.copy(alpha = .22f))) { append(texts.last()) }
        }
        if (d.partial.isNotEmpty()) {
            if ((draft.isNotEmpty() && !draft.last().isWhitespace()) || texts.isNotEmpty()) append(" ")
            withStyle(SpanStyle(background = cs.primary.copy(alpha = .14f))) { append(d.partial) }
        }
        if (d.waiting) {
            append(" ")
            appendInlineContent("dots", "...")
        }
    }
    Text(text, Modifier.fillMaxWidth().heightIn(max = 154.dp).verticalScroll(scroll).padding(start = 20.dp, end = 20.dp, top = 14.dp),
        style = MaterialTheme.typography.bodyLarge, color = LocalTokens.current.text, inlineContent = inlineContent)
}

@Composable
private fun RecordingRow(d: Dictation) {
    val cs = MaterialTheme.colorScheme
    val x = LocalTokens.current
    Row(Modifier.fillMaxWidth().heightIn(min = 52.dp).padding(start = 4.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(d::drop, Modifier.size(48.dp)) { Icon(Icons.close, "Discard recording", Modifier.size(18.dp), tint = x.text3) }
        Canvas(Modifier.weight(1f).height(32.dp)) {
            val ls = d.levels
            if (ls.isEmpty()) return@Canvas
            val barW = 3.dp.toPx()
            val gap = 3.dp.toPx()
            val rad = CornerRadius(2.dp.toPx())
            for (i in ls.indices) {
                val left = i * (barW + gap)
                if (left > size.width) break
                val h = size.height * (.12f + .88f * ls[i])
                drawRoundRect(cs.primary, Offset(left, (size.height - h) / 2f), Size(barW, h), rad)
            }
        }
        Spacer(Modifier.width(8.dp))
        Text("%d:%02d".format(d.seconds / 60, d.seconds % 60),
            style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"), color = x.text2,
            modifier = Modifier.semantics { contentDescription = "Recording, ${d.seconds} seconds" })
        Spacer(Modifier.width(8.dp))
        Box(Modifier.size(48.dp).clip(RoundedCornerShape(16.dp)).background(cs.primary)
            .clickable(onClickLabel = "Stop and transcribe", onClick = d::stop).semantics { contentDescription = "Stop and transcribe" },
            contentAlignment = Alignment.Center) {
            Box(Modifier.size(14.dp).clip(RoundedCornerShape(4.dp)).background(cs.onPrimary))
        }
    }
}
