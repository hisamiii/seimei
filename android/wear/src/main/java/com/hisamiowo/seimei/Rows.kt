package com.hisamiowo.seimei

import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.*
import androidx.wear.compose.material3.*
import kotlinx.coroutines.*

@Composable
fun Md(src: String, color: Color = LocalT.current.text) {
    val t = LocalT.current
    val colors = remember(t.primary, t.containerHigh) { MdColors(t.primary, t.containerHigh) }
    val stream = remember(colors) { MdStream(Markdown(colors)) }
    val blocks = remember(src, stream) { stream.parse(src) }
    MarkdownView(blocks, size = 13, color = color, select = false, onCopy = null)
}

@Composable
fun Chip(
    text: String,
    icon: androidx.compose.ui.graphics.vector.ImageVector? = null,
    bold: String = "",
    onClick: (() -> Unit)? = null,
) {
    val t = LocalT.current
    Row(
        Modifier.heightIn(min = if (onClick != null) 48.dp else 36.dp)
            .clip(RoundedCornerShape(16.dp))
            .background(t.container)
            .let { if (onClick != null) it.clickable(onClick = onClick) else it }
            .padding(start = 10.dp, end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (icon != null) Ico(icon, 14.dp, t.text2)
        if (bold.isNotEmpty()) T(bold, size = BODY, weight = FontWeight.Medium, lines = 1)
        T(
            text,
            Modifier.weight(1f, fill = false),
            SMALL,
            if (bold.isEmpty()) t.text2 else t.text3,
            lines = 1,
        )
        if (onClick != null) Ico(Icons.chev, 16.dp, t.text3)
    }
}

private fun workerWord(w: Item.Worker): String =
    when (w.event) {
        "summoned" ->
            listOf(modelName(w.model), w.effort).filter { it.isNotEmpty() }.joinToString(" ")
        "done" -> "finished"
        "failed" -> "failed"
        "asking" -> w.settled?.lowercase() ?: "asks"
        else -> w.event
    }

@Composable
fun ItemRow(it: Item, vm: Model, lane: String, onFold: (String) -> Unit = {}) {
    val t = LocalT.current
    when (it) {
        is Item.Day ->
            T(
                dayLabel(it.t),
                Modifier.fillMaxWidth().padding(top = 4.dp),
                LABEL,
                t.text3,
                FontWeight.Medium,
                1,
                align = TextAlign.Center,
            )
        is Item.Msg ->
            if (it.role == "user")
                Bubble(
                    it.text +
                        if (it.images.isNotEmpty())
                            "  [${plural(it.images.size, "photo", "photos")}]"
                        else ""
                )
            else Md(it.text)
        is Item.Fold ->
            if (it.text.isNotEmpty()) Chip(it.text.cap(), Icons.list) { onFold(it.goto) }
        is Item.Trig -> T(it.text, size = LABEL, color = t.text3, lines = 1)
        is Item.Note ->
            T(
                it.text + if (it.n > 1) " (${it.n}x)" else "",
                size = SMALL,
                lines = 3,
                color =
                    when (it.level) {
                        "error" -> t.error
                        "warn" -> t.warn
                        else -> t.text3
                    },
            )
        is Item.Activity ->
            Chip(
                activityStepsLabel(it.steps),
                it.calls.lastOrNull()?.let { c ->
                    if (c.name == "mcp__seimei__workers") Icons.agents else toolIcon(c.name)
                } ?: Icons.think,
            )
        is Item.Worker -> {
            val open = { vm.push(Screen.Agent("worker", it.worker)) }
            if (it.event == "asking" && it.settled == null && it.text.isNotEmpty())
                Column(
                    Modifier.fillMaxWidth()
                        .clip(RoundedCornerShape(16.dp))
                        .background(t.warnContainer)
                        .clickable(onClick = open)
                        .padding(8.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    T(
                        it.name,
                        size = BODY,
                        color = t.onWarnContainer,
                        weight = FontWeight.Bold,
                        lines = 1,
                    )
                    Md(it.text, t.onWarnContainer)
                }
            else
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Chip(workerWord(it), bold = it.name, onClick = open)
                    if (it.event in setOf("done", "failed") && it.text.isNotEmpty() && lane != "c")
                        Md(it.text, t.text2)
                }
        }
        is Item.Approval -> ApprovalCard(it, vm)
        is Item.Shown -> Picture(it.file, it.caption, vm)
        is Item.Sent -> Chip(it.file.name, Icons.doc)
        is Item.Artifact -> Chip(it.artifact.title.ifEmpty { "Artifact" }, Icons.code)
        is Item.Hop ->
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                T(
                    "${it.from} -> ${it.to}",
                    size = LABEL,
                    color = t.text3,
                    weight = FontWeight.Medium,
                    lines = 1,
                )
                if (it.text.isNotEmpty()) T(it.text, size = SMALL, color = t.text2, lines = 3)
            }
    }
}

@Composable
fun Bubble(
    text: String,
    dim: Boolean = false,
    failed: Boolean = false,
    onClick: (() -> Unit)? = null,
) {
    val t = LocalT.current
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
        Box(
            Modifier.fillMaxWidth(0.88f)
                .alpha(if (dim) .6f else 1f)
                .clip(RoundedCornerShape(12.dp, 12.dp, 4.dp, 12.dp))
                .background(if (failed) t.errorContainer else t.primaryContainer)
                .let { if (onClick != null) it.clickable(onClick = onClick) else it }
                .padding(horizontal = 8.dp, vertical = 6.dp)
        ) {
            T(text, size = BODY, color = if (failed) t.onErrorContainer else t.onPrimaryContainer)
        }
    }
}

@Composable
fun ApprovalCard(a: Item.Approval, vm: Model) {
    val t = LocalT.current
    var sent by remember(a.aid) { mutableStateOf<Boolean?>(null) }
    val open = a.outcome == null && sent == null
    val secret = a.secret
    val who = a.who.let { if (it.isEmpty() || it == "seimei") vm.brand else it }
    val title =
        if (secret != null) "$who requested a secret: ${secret.label}"
        else if (a.action == "question") "$who asked a question"
        else "$who wants to ${a.target.ifEmpty { a.action }}"
    Column(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .background(t.container)
            .padding(8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        T(
            title,
            Modifier.padding(horizontal = 2.dp),
            BODY,
            if (open) t.text else t.text2,
            FontWeight.SemiBold,
            4,
        )
        if (a.detail.isNotEmpty() && secret == null)
            Text(
                a.detail.take(400),
                color = if (open) t.text else t.text2,
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                maxLines = 6,
                modifier =
                    Modifier.fillMaxWidth()
                        .clip(RoundedCornerShape(8.dp))
                        .background(t.surface)
                        .padding(horizontal = 6.dp, vertical = 4.dp),
            )
        if (open && secret != null)
            T(
                "Enter this secret on your phone or web.",
                Modifier.padding(horizontal = 2.dp),
                SMALL,
                t.text3,
                FontWeight.Medium,
                2,
            )
        else if (open)
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Pill("Deny", t.tonal, t.onTonal, Modifier.weight(1f)) {
                    sent = false
                    vm.decide(a, false) { sent = null }
                }
                Pill("Allow", t.primary, t.onPrimary, Modifier.weight(1.4f), Icons.check) {
                    sent = true
                    vm.decide(a, true) { sent = null }
                }
            }
        else {
            val outcome = a.outcome ?: if (sent == true) "approved" else "denied"
            val word =
                when (outcome) {
                    "approved" -> if (secret != null) "Given" else "Allowed"
                    "denied" -> if (secret != null) "Refused" else "Denied"
                    "expired" -> "Expired"
                    else -> "Canceled"
                }
            val tone =
                when (outcome) {
                    "approved" -> t.ok
                    "denied",
                    "expired" -> t.error
                    else -> t.text3
                }
            T(
                word + if (a.outcome == null) "…" else "",
                Modifier.padding(horizontal = 2.dp),
                SMALL,
                tone,
                FontWeight.Medium,
                1,
            )
        }
    }
}

@Composable
fun Pill(
    label: String,
    bg: Color,
    fg: Color,
    modifier: Modifier = Modifier,
    icon: androidx.compose.ui.graphics.vector.ImageVector? = null,
    minHeight: Dp = 48.dp,
    onClick: () -> Unit,
) =
    Row(
        modifier
            .heightIn(min = minHeight)
            .clip(RoundedCornerShape(minHeight / 2))
            .background(bg)
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.Center,
    ) {
        if (icon != null) {
            Ico(icon, 16.dp, fg)
            Box(Modifier.width(5.dp))
        }
        T(label, size = SMALL1, color = fg, weight = FontWeight.Medium, lines = 1)
    }

private val pictures =
    object : LruCache<String, ImageBitmap>(4_096) {
        override fun sizeOf(key: String, value: ImageBitmap): Int =
            maxOf(1, value.asAndroidBitmap().allocationByteCount / 1024)
    }

@Composable
fun Picture(name: String, caption: String, vm: Model, width: Dp = 158.dp) {
    val img by
        produceState(pictures.get(name), name) {
            if (value != null) return@produceState
            value =
                try {
                    val bytes = vm.api.bytes("api/files/$name?w=thumb")
                    withContext(Dispatchers.Default) {
                            BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
                        }
                        ?.also { pictures.put(name, it) }
                } catch (e: Exception) {
                    null
                }
        }
    Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
        val b = img
        if (b != null)
            Image(
                b,
                caption,
                Modifier.width(width).clip(RoundedCornerShape(12.dp)),
                contentScale = ContentScale.FillWidth,
            )
        else
            Box(
                Modifier.size(width, width * .6f)
                    .clip(RoundedCornerShape(12.dp))
                    .background(LocalT.current.container)
            )
        if (caption.isNotEmpty()) T(caption, size = SMALL, color = LocalT.current.text2, lines = 3)
    }
}
