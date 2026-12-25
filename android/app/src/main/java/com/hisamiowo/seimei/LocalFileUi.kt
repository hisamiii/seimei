package com.hisamiowo.seimei

import android.content.ClipData
import android.content.ClipboardManager
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties

val LocalSeimei = staticCompositionLocalOf<Seimei?> { null }

/** Inline thumbnail for `![alt](file:///.../img.png)` blocks; tapping opens the fullscreen viewer. */
@Composable
fun LocalInlineImage(path: String, alt: String) {
    val vm = LocalSeimei.current
    var bmp by remember(path) { mutableStateOf<ImageBitmap?>(null) }
    var failed by remember(path) { mutableStateOf(false) }
    LaunchedEffect(path, vm) {
        if (vm != null) {
            val loaded = vm.localImage(path, full = false)
            bmp = loaded
            failed = loaded == null
        }
    }
    val img = bmp
    when {
        img != null -> Image(
            img,
            alt.ifBlank { path.substringAfterLast('/') },
            Modifier
                .widthIn(max = 320.dp)
                .heightIn(max = 260.dp)
                .clip(RoundedCornerShape(12.dp))
                .background(MaterialTheme.colorScheme.surfaceContainerLowest)
                .clickable { vm?.localImageViewer = path },
            contentScale = ContentScale.Fit,
        )
        failed -> Box(
            Modifier
                .heightIn(min = 48.dp)
                .clickable { vm?.openLocalFile("file://$path") },
            contentAlignment = Alignment.CenterStart,
        ) {
            Text(
                alt.ifBlank { path.substringAfterLast('/') },
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.primary,
                modifier = Modifier
                    .clip(RoundedCornerShape(8.dp))
                    .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                    .padding(horizontal = 10.dp, vertical = 6.dp),
            )
        }
        else -> Box(
            Modifier
                .size(120.dp, 80.dp)
                .clip(RoundedCornerShape(12.dp))
                .background(MaterialTheme.colorScheme.surfaceContainerLowest),
            contentAlignment = Alignment.Center,
        ) {
            Loader(24.dp, contained = false)
        }
    }
}

/** Read-only line-numbered host file preview sheet for tapped `file://` text links. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LocalFileSheet(vm: Seimei, preview: Seimei.LocalPreview, onDismiss: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val extra = LocalExtra.current
    val ctx = LocalContext.current
    val listState = rememberLazyListState()
    val hScroll = rememberScrollState()
    val lo = preview.start
    val hi = if (preview.end >= lo) preview.end else lo

    LaunchedEffect(preview.path, lo) {
        if (lo > 1 && preview.lines.isNotEmpty()) {
            listState.scrollToItem((lo - 4).coerceAtLeast(0).coerceAtMost(preview.lines.lastIndex))
        }
    }

    val maxCodeHeight = (LocalConfiguration.current.screenHeightDp.dp * 0.55f).coerceAtLeast(220.dp)
    ModalBottomSheet(
        onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = cs.surfaceContainer,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        dragHandle = { BottomSheetDefaults.DragHandle(color = cs.outline) },
    ) {
        Column(
            Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp)
                .padding(bottom = 16.dp),
        ) {
            Text(preview.name, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, color = cs.onSurface, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            Text(preview.path, fontFamily = FontFamily.Monospace, fontSize = 11.5.sp, lineHeight = 16.sp, color = extra.text3, maxLines = 2, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            Spacer(Modifier.height(10.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilledTonalButton({
                    val cm = ctx.getSystemService(ClipboardManager::class.java)
                    cm?.setPrimaryClip(ClipData.newPlainText("path", preview.path))
                    vm.tell("Copied path", null)
                }) { Text("Copy path", fontSize = 13.sp) }
                if (preview.error == null) {
                    FilledTonalButton({ vm.downloadLocalFile(preview.path, preview.name) }) {
                        Text("Download", fontSize = 13.sp)
                    }
                }
            }
            Spacer(Modifier.height(10.dp))
            if (preview.error != null) {
                Text(preview.error, color = cs.error, fontSize = 14.sp)
            } else {
                val hlBg = cs.primary.copy(alpha = 0.16f)
                val gutterW = (preview.lines.size.toString().length.coerceAtLeast(3) * 8 + 8).dp
                val maxChars = remember(preview.lines) { preview.lines.maxOfOrNull { it.length } ?: 0 }
                val contentW = gutterW + (maxChars * 7.6f + 36f).dp
                BoxWithConstraints(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(max = maxCodeHeight)
                        .nestedScroll(remember { sheetBottomScrollGuard() })
                        .clip(RoundedCornerShape(12.dp))
                        .background(cs.surfaceContainerLowest),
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
                                    Modifier
                                        .fillMaxWidth()
                                        .then(if (hit) Modifier.background(hlBg) else Modifier)
                                        .padding(horizontal = 10.dp, vertical = 1.dp),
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
                if (preview.truncated) {
                    Spacer(Modifier.height(6.dp))
                    Text("Showing the first 512 KB. Use Download for the full file.", style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = "tnum"), color = extra.text3)
                }
            }
        }
    }
}

/** Fullscreen pinch-to-zoom lightbox for a host image opened via a `file://` link. */
@Composable
fun LocalLightbox(vm: Seimei, path: String, close: () -> Unit) {
    var bmp by remember(path) { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(path) { bmp = vm.localImage(path, full = true) }
    var scale by remember { mutableFloatStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }
    var size by remember { mutableStateOf(IntSize.Zero) }
    fun clamp(o: Offset, s: Float): Offset {
        val mx = (size.width * (s - 1f) / 2f).coerceAtLeast(0f)
        val my = (size.height * (s - 1f) / 2f).coerceAtLeast(0f)
        return Offset(o.x.coerceIn(-mx, mx), o.y.coerceIn(-my, my))
    }
    Dialog(close, DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Box(
            Modifier
                .fillMaxSize()
                .background(Color.Black)
                .onSizeChanged { size = it }
                .pointerInput(Unit) {
                    detectTapGestures(onTap = { if (scale == 1f) close() }, onDoubleTap = { p ->
                        if (scale > 1f) {
                            scale = 1f
                            offset = Offset.Zero
                        } else {
                            scale = 2.5f
                            offset = clamp((Offset(size.width / 2f, size.height / 2f) - p) * 1.5f, 2.5f)
                        }
                    })
                }
                .pointerInput(Unit) {
                    detectTransformGestures { _, pan, zoom, _ ->
                        scale = (scale * zoom).coerceIn(1f, 8f)
                        offset = if (scale == 1f) Offset.Zero else clamp(offset + pan, scale)
                    }
                },
            contentAlignment = Alignment.Center,
        ) {
            val b = bmp
            if (b == null) Loader(40.dp, contained = false, color = Color.White)
            else Image(b, null, Modifier.fillMaxSize().graphicsLayer {
                scaleX = scale
                scaleY = scale
                translationX = offset.x
                translationY = offset.y
            }, contentScale = ContentScale.Fit)
            Row(Modifier.align(Alignment.TopEnd).statusBarsPadding().padding(8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val key = "local:$path"
                val saving = key in vm.picturesSaving
                val saved = key in vm.picturesSaved
                FilledTonalIconButton({ vm.saveLocalPicture(path) }, enabled = !saving && !saved) {
                    when {
                        saving -> Loader(20.dp, contained = false, color = MaterialTheme.colorScheme.onSecondaryContainer)
                        saved -> Icon(Icons.check, "Saved to Pictures/seimei", Modifier.size(20.dp))
                        else -> Icon(Icons.download, "Save to Pictures", Modifier.size(20.dp))
                    }
                }
                FilledTonalIconButton(close) { Icon(Icons.close, "Close", Modifier.size(20.dp)) }
            }
        }
    }
}
