package com.hisamiowo.seimei

import android.content.ClipData
import android.content.ClipboardManager
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

val LocalSeimei = staticCompositionLocalOf<Seimei?> { null }

@Composable
fun LocalInlineImage(path: String, alt: String) {
    val vm = LocalSeimei.current
    val state by
        produceState<Pair<Boolean, ImageBitmap?>>(false to null, path, vm) {
            if (vm != null) {
                val loaded = vm.localImage(path, full = false)
                value = (loaded == null) to loaded
            }
        }
    val (failed, img) = state
    val label = alt.ifBlank { path.substringAfterLast('/') }
    when {
        img != null ->
            Image(
                img,
                label,
                Modifier.widthIn(max = 320.dp)
                    .heightIn(max = 260.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(MaterialTheme.colorScheme.surfaceContainerLowest)
                    .clickable { vm?.localImageViewer = path },
                contentScale = ContentScale.Fit,
            )
        failed ->
            Box(
                Modifier.heightIn(min = 48.dp).clickable { vm?.openLocalFile("file://$path") },
                contentAlignment = Alignment.CenterStart,
            ) {
                Text(
                    label,
                    style =
                        MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.primary,
                    modifier =
                        Modifier.clip(RoundedCornerShape(8.dp))
                            .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                            .padding(horizontal = 10.dp, vertical = 6.dp),
                )
            }
        else ->
            Box(
                Modifier.size(120.dp, 80.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(MaterialTheme.colorScheme.surfaceContainerLowest),
                contentAlignment = Alignment.Center,
            ) {
                Loader(24.dp, contained = false)
            }
    }
}

@Composable
fun LocalFileSheet(vm: Seimei, preview: Seimei.LocalPreview, onDismiss: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val extra = LocalExtra.current
    val ctx = LocalContext.current
    val listState = rememberLazyListState()
    val hScroll = rememberScrollState()
    val lo = preview.start
    val hi = maxOf(lo, preview.end)
    LaunchedEffect(preview.path, lo) {
        if (lo > 1 && preview.lines.isNotEmpty())
            listState.scrollToItem((lo - 4).coerceAtLeast(0).coerceAtMost(preview.lines.lastIndex))
    }
    val maxCodeHeight = (LocalConfiguration.current.screenHeightDp.dp * 0.55f).coerceAtLeast(220.dp)
    SheetScaffold(onDismiss, preview.name) {
        Text(
            preview.path,
            fontFamily = FontFamily.Monospace,
            fontSize = 11.5.sp,
            lineHeight = 16.sp,
            color = extra.text3,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            FilledTonalButton({
                ctx.getSystemService(ClipboardManager::class.java)
                    ?.setPrimaryClip(ClipData.newPlainText("path", preview.path))
                vm.tell("Copied path", null)
            }) {
                Text("Copy path", fontSize = 13.sp)
            }
            if (preview.error == null)
                FilledTonalButton({ vm.downloadLocalFile(preview.path, preview.name) }) {
                    Text("Download", fontSize = 13.sp)
                }
        }
        if (preview.error != null) Text(preview.error, color = cs.error, fontSize = 14.sp)
        else {
            val hlBg = cs.primary.copy(alpha = 0.16f)
            val gutterW = (preview.lines.size.toString().length.coerceAtLeast(3) * 8 + 8).dp
            val maxChars = remember(preview.lines) { preview.lines.maxOfOrNull { it.length } ?: 0 }
            val contentW = gutterW + (maxChars * 7.6f + 36f).dp
            BoxWithConstraints(
                Modifier.fillMaxWidth()
                    .heightIn(max = maxCodeHeight)
                    .clip(RoundedCornerShape(12.dp))
                    .background(cs.surfaceContainerLowest)
            ) {
                val sheetW = maxOf(maxWidth, contentW)
                Box(Modifier.fillMaxWidth().horizontalScroll(hScroll)) {
                    LazyColumn(
                        state = listState,
                        modifier = Modifier.width(sheetW).padding(vertical = 8.dp),
                    ) {
                        itemsIndexed(preview.lines) { idx, line ->
                            val n = idx + 1
                            val hit = lo > 0 && n in lo..hi
                            Row(
                                Modifier.fillMaxWidth()
                                    .then(if (hit) Modifier.background(hlBg) else Modifier)
                                    .padding(horizontal = 10.dp, vertical = 1.dp)
                            ) {
                                Text(
                                    n.toString(),
                                    fontFamily = FontFamily.Monospace,
                                    fontSize = 11.5.sp,
                                    lineHeight = 18.sp,
                                    color = extra.text3,
                                    textAlign = TextAlign.End,
                                    modifier = Modifier.width(gutterW).padding(end = 10.dp),
                                )
                                Text(
                                    line.ifEmpty { " " },
                                    fontFamily = FontFamily.Monospace,
                                    fontSize = 12.sp,
                                    lineHeight = 18.sp,
                                    color = if (hit) cs.onSurface else extra.text2,
                                    softWrap = false,
                                )
                            }
                        }
                    }
                }
            }
            if (preview.truncated)
                Text(
                    "Showing the first 512 KB. Use Download for the full file.",
                    style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = "tnum"),
                    color = extra.text3,
                )
        }
    }
}

@Composable
fun LocalLightbox(vm: Seimei, path: String, close: () -> Unit) {
    var bmp by remember(path) { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(path) { bmp = vm.localImage(path, full = true) }
    val key = "local:$path"
    Lightbox(
        bmp,
        close,
        onSave = { vm.saveLocalPicture(path) },
        saved = key in vm.picturesSaved,
        saving = key in vm.picturesSaving,
        saveLabel = "Save to Pictures",
    )
}
