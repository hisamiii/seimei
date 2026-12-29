package com.hisamiowo.seimei

import android.Manifest
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.content.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.*
import androidx.compose.foundation.text.input.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.unit.*
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.sin
import kotlinx.coroutines.delay

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun DraftField(
    text: String,
    onChange: (String) -> Unit,
    hint: String,
    target: String,
    d: Dictation,
    modifier: Modifier,
    maxLines: Int,
    enabled: Boolean = true,
    focus: FocusRequester? = null,
    onReceiveContent: ((List<Uri>, String?, Any?) -> Unit)? = null,
) {
    val cs = MaterialTheme.colorScheme
    val x = LocalTokens.current
    val state = rememberTextFieldState(text)
    var lastSynced by remember { mutableStateOf(text) }
    var tint by remember { mutableStateOf<TextRange?>(null) }
    val currentOnChange by rememberUpdatedState(onChange)
    val currentOnReceive by rememberUpdatedState(onReceiveContent)
    LaunchedEffect(text) {
        if (state.text.toString() != text) {
            lastSynced = text
            state.setTextAndPlaceCursorAtEnd(text)
        }
    }
    LaunchedEffect(state) {
        snapshotFlow { state.text.toString() }
            .collect { next ->
                if (next != lastSynced) {
                    lastSynced = next
                    tint = null
                    currentOnChange(next)
                }
            }
    }
    LaunchedEffect(d.results.size, d.target) {
        if (d.target != target || d.results.isEmpty()) return@LaunchedEffect
        val t = d.results.joinToString(" ")
        d.results.clear()
        val cur = state.text.toString()
        val at = state.selection.max.coerceIn(0, cur.length)
        val before = cur.substring(0, at)
        val after = cur.substring(at)
        val lead = if (before.isNotEmpty() && !before.last().isWhitespace()) " " else ""
        val trail = if (after.isNotEmpty() && !after.first().isWhitespace()) " " else ""
        val end = at + lead.length + t.length
        state.edit {
            replace(at, at, lead + t + trail)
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
    val output =
        remember(tint, tintColor) {
            val r = tint
            if (r == null) null
            else
                OutputTransformation {
                    val start = r.start.coerceIn(0, length)
                    val end = r.end.coerceIn(start, length)
                    if (end > start) addStyle(SpanStyle(background = tintColor), start, end)
                }
        }
    val receiver = remember {
        ReceiveContentListener { content ->
            val handler = currentOnReceive ?: return@ReceiveContentListener content
            val desc = content.clipMetadata.clipDescription
            val mimes = (0 until desc.mimeTypeCount).map { desc.getMimeType(it) }
            val hasImage =
                content.hasMediaType(MediaType.Image) || mimes.any { it.startsWith("image/") }
            if (!hasImage) return@ReceiveContentListener content
            val mime = mimes.firstOrNull { it.startsWith("image/") && it != "image/*" }
            val uris = mutableListOf<Uri>()
            val remaining = content.consume { item -> item.uri?.also { uris += it } != null }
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
        modifier =
            modifier
                .preferredFrameRate(FrameRateCategory.Normal)
                .graphicsLayer()
                .then(if (focus != null) Modifier.focusRequester(focus) else Modifier)
                .then(
                    if (onReceiveContent != null) Modifier.contentReceiver(receiver) else Modifier
                )
                .semantics { contentDescription = hint },
        decorator = { field ->
            Box {
                if (state.text.isEmpty())
                    Text(
                        hint,
                        style = MaterialTheme.typography.bodyLarge,
                        color = x.text3,
                        maxLines = 1,
                    )
                field()
            }
        },
    )
}

@Composable
fun MicSlot(d: Dictation, target: String, enabled: Boolean, hint: () -> org.json.JSONObject) {
    val ctx = LocalContext.current
    val ask =
        rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            if (granted) d.start(target, hint())
            else d.host.tell("Allow the microphone to dictate", null)
        }
    Box(
        Modifier.padding(end = 4.dp, bottom = 2.dp).size(48.dp),
        contentAlignment = Alignment.Center,
    ) {
        if (d.state == Dictation.State.TRANSCRIBING && d.target == target)
            Loader(
                24.dp,
                contained = false,
                modifier = Modifier.semantics { contentDescription = "Transcribing" },
            )
        else
            IconButton(
                {
                    if (micGranted(ctx)) d.start(target, hint())
                    else ask.launch(Manifest.permission.RECORD_AUDIO)
                },
                Modifier.size(48.dp),
                enabled = enabled && d.state == Dictation.State.IDLE,
            ) {
                Icon(Icons.mic, "Dictate", Modifier.size(22.dp), tint = LocalTokens.current.text3)
            }
    }
}

@Composable
fun RecordingBar(d: Dictation, draft: String, modifier: Modifier) {
    val cs = MaterialTheme.colorScheme
    val shape = RoundedCornerShape(26.dp)
    Column(
        modifier.clip(shape).background(cs.surfaceContainerHigh).border(2.dp, cs.primary, shape)
    ) {
        if (draft.isNotEmpty() || d.results.isNotEmpty() || d.partial.isNotEmpty() || d.waiting)
            LiveText(d, draft)
        RecordingRow(d)
    }
}

@Composable
private fun WaitingDots(color: Color) {
    val started =
        LocalLifecycleOwner.current.lifecycle
            .currentStateAsState()
            .value
            .isAtLeast(Lifecycle.State.STARTED)
    val pulse =
        if (started && !reducedMotion())
            rememberInfiniteTransition(label = "dots")
                .animateFloat(
                    0f,
                    1f,
                    infiniteRepeatable(tween(1200, easing = LinearEasing)),
                    label = "dots",
                )
        else null
    Canvas(Modifier.fillMaxSize().preferredFrameRate(FrameRateCategory.Normal).graphicsLayer()) {
        val p = pulse?.value ?: 0f
        val r = 2.dp.toPx()
        val gap = 6.dp.toPx()
        val startX = (size.width - 2 * gap) / 2f
        val cy = size.height / 2f
        for (i in 0..2) drawCircle(
            color.copy(alpha = .3f + .7f * abs(sin(PI.toFloat() * (p - i * .17f)))),
            r,
            Offset(startX + i * gap, cy),
        )
    }
}

@Composable
private fun LiveText(d: Dictation, draft: String) {
    val cs = MaterialTheme.colorScheme
    val scroll = rememberScrollState()
    LaunchedEffect(scroll) { snapshotFlow { scroll.maxValue }.collect { scroll.scrollTo(it) } }
    val texts = d.results.toList()
    val inlineContent =
        remember(cs.primary) {
            mapOf(
                "dots" to
                    InlineTextContent(
                        Placeholder(24.sp, 16.sp, PlaceholderVerticalAlign.TextCenter)
                    ) {
                        WaitingDots(cs.primary)
                    }
            )
        }
    val text = buildAnnotatedString {
        append(draft)
        if (texts.isNotEmpty()) {
            if (draft.isNotEmpty() && !draft.last().isWhitespace()) append(" ")
            texts.dropLast(1).forEach {
                append(it)
                append(" ")
            }
            withStyle(SpanStyle(background = cs.primary.copy(alpha = .22f))) {
                append(texts.last())
            }
        }
        if (d.partial.isNotEmpty()) {
            if ((draft.isNotEmpty() && !draft.last().isWhitespace()) || texts.isNotEmpty())
                append(" ")
            withStyle(SpanStyle(background = cs.primary.copy(alpha = .14f))) { append(d.partial) }
        }
        if (d.waiting) {
            append(" ")
            appendInlineContent("dots", "...")
        }
    }
    Text(
        text,
        Modifier.fillMaxWidth()
            .heightIn(max = 154.dp)
            .verticalScroll(scroll)
            .padding(start = 20.dp, end = 20.dp, top = 14.dp),
        style = MaterialTheme.typography.bodyLarge,
        color = LocalTokens.current.text,
        inlineContent = inlineContent,
    )
}

@Composable
private fun RecordingRow(d: Dictation) {
    val cs = MaterialTheme.colorScheme
    val x = LocalTokens.current
    Row(
        Modifier.fillMaxWidth().heightIn(min = 52.dp).padding(start = 4.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(d::drop, Modifier.size(48.dp)) {
            Icon(Icons.close, "Discard recording", Modifier.size(18.dp), tint = x.text3)
        }
        LevelBars(
            d.levels,
            cs.primary,
            Modifier.weight(1f).height(32.dp),
            minHeight = 32.dp * .12f,
            maxHeight = 32.dp,
        )
        Spacer(Modifier.width(8.dp))
        Text(
            "%d:%02d".format(d.seconds / 60, d.seconds % 60),
            style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
            color = x.text2,
            modifier =
                Modifier.semantics { contentDescription = "Recording, ${d.seconds} seconds" },
        )
        Spacer(Modifier.width(8.dp))
        Box(
            Modifier.size(48.dp)
                .clip(RoundedCornerShape(16.dp))
                .background(cs.primary)
                .clickable(onClickLabel = "Stop and transcribe", onClick = d::stop)
                .semantics { contentDescription = "Stop and transcribe" },
            contentAlignment = Alignment.Center,
        ) {
            Box(Modifier.size(14.dp).clip(RoundedCornerShape(4.dp)).background(cs.onPrimary))
        }
    }
}
