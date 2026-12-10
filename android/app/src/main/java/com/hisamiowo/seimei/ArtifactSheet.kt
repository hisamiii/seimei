package com.hisamiowo.seimei

import android.annotation.SuppressLint
import android.content.ClipData
import android.content.ClipboardManager
import android.view.ViewGroup
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.io.ByteArrayInputStream

/** Hardened WebViewClient that blocks all external navigations and network subresource requests. */
private class SandboxedArtifactClient : WebViewClient() {
    override fun shouldOverrideUrlLoading(view: WebView?, request: WebResourceRequest?): Boolean = true

    override fun shouldInterceptRequest(view: WebView?, request: WebResourceRequest?): WebResourceResponse? {
        val scheme = request?.url?.scheme?.lowercase() ?: return forbidden()
        // Allow only inline data/blob/about URLs; block http/https and all other external or local schemes.
        if (scheme == "data" || scheme == "blob" || scheme == "about") return null
        return forbidden()
    }

    private fun forbidden() = WebResourceResponse(
        "text/plain",
        "utf-8",
        403,
        "Forbidden",
        emptyMap(),
        ByteArrayInputStream(ByteArray(0)),
    )
}

private fun tearDownWebView(wv: WebView) {
    wv.onPause()
    wv.stopLoading()
    wv.loadUrl("about:blank")
    (wv.parent as? ViewGroup)?.removeView(wv)
    wv.destroy()
}

/** Ephemeral full-height modal sheet that fetches and renders one HTML/SVG artifact inside a sandboxed WebView. */
@OptIn(ExperimentalMaterial3Api::class)
@SuppressLint("SetJavaScriptEnabled")
@Composable
fun ArtifactSheet(vm: Seimei, artifact: ArtifactRef, onDismiss: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val ctx = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current

    var content by remember(artifact.id) { mutableStateOf<String?>(null) }
    var error by remember(artifact.id) { mutableStateOf<String?>(null) }
    var stopped by remember { mutableStateOf(false) }
    var activeWebView by remember { mutableStateOf<WebView?>(null) }

    fun releaseActive() {
        val wv = activeWebView ?: return
        activeWebView = null
        tearDownWebView(wv)
    }

    // Fetch artifact bytes only when the sheet opens.
    LaunchedEffect(artifact.id) {
        content = null
        error = null
        try {
            content = vm.fetchArtifact(artifact)
        } catch (e: Exception) {
            if (e is kotlinx.coroutines.CancellationException) throw e
            error = when ((e as? HttpError)?.code) {
                404 -> "Artifact not found on server"
                401 -> "Authentication required"
                else -> "Could not load artifact"
            }
        }
    }

    // Immediately destroy the WebView when the app backgrounds (ON_STOP) or the sheet dismisses so idle CPU/RAM is zero.
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_STOP -> {
                    stopped = true
                    releaseActive()
                }
                Lifecycle.Event.ON_START -> {
                    stopped = false
                }
                else -> {}
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            releaseActive()
        }
    }

    ModalBottomSheet(
        onDismissRequest = {
            releaseActive()
            onDismiss()
        },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = cs.surfaceContainer,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        dragHandle = { BottomSheetDefaults.DragHandle(color = cs.outline) },
    ) {
        Column(
            Modifier
                .fillMaxWidth()
                .fillMaxHeight(0.92f)
                .navigationBarsPadding(),
        ) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .background(cs.surfaceContainerHigh)
                    .padding(start = 16.dp, end = 6.dp, top = 8.dp, bottom = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    artifact.title.ifEmpty { "Artifact" },
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = cs.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.width(8.dp))
                Text(
                    if (artifact.kind == "svg") "SVG" else "HTML",
                    color = cs.onSecondaryContainer,
                    style = MaterialTheme.typography.labelSmall,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier
                        .clip(RoundedCornerShape(8.dp))
                        .background(cs.secondaryContainer)
                        .padding(horizontal = 6.dp, vertical = 2.dp),
                )
                val body = content
                if (body != null) {
                    IconButton({
                        val cm = ctx.getSystemService(ClipboardManager::class.java)
                        cm?.setPrimaryClip(ClipData.newPlainText("artifact", body))
                        vm.tell("Copied artifact source", null)
                    }) {
                        Icon(Icons.copy, "Copy", Modifier.size(20.dp), tint = cs.onSurfaceVariant)
                    }
                }
                IconButton({ vm.downloadArtifact(artifact) }) {
                    Icon(Icons.download, "Download", Modifier.size(20.dp), tint = cs.onSurfaceVariant)
                }
                IconButton({
                    releaseActive()
                    onDismiss()
                }) {
                    Icon(Icons.close, "Close", Modifier.size(20.dp), tint = cs.onSurface)
                }
            }

            Box(
                Modifier
                    .fillMaxWidth()
                    .weight(1f)
                    .background(cs.surface),
                contentAlignment = Alignment.Center,
            ) {
                val err = error
                val body = content
                when {
                    err != null -> Text(err, color = cs.error, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(16.dp))
                    body == null -> Loader(36.dp, contained = false)
                    !stopped -> {
                        val isHtml = artifact.kind == "html"
                        val mime = if (isHtml) "text/html" else "image/svg+xml"
                        AndroidView(
                            modifier = Modifier.fillMaxSize(),
                            factory = { viewCtx ->
                                WebView(viewCtx).apply {
                                    layoutParams = ViewGroup.LayoutParams(
                                        ViewGroup.LayoutParams.MATCH_PARENT,
                                        ViewGroup.LayoutParams.MATCH_PARENT,
                                    )
                                    settings.apply {
                                        allowFileAccess = false
                                        allowContentAccess = false
                                        domStorageEnabled = false
                                        @Suppress("DEPRECATION")
                                        databaseEnabled = false
                                        @Suppress("DEPRECATION")
                                        setGeolocationEnabled(false)
                                        javaScriptEnabled = isHtml
                                        mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
                                        builtInZoomControls = true
                                        displayZoomControls = false
                                        useWideViewPort = true
                                        loadWithOverviewMode = true
                                    }
                                    webViewClient = SandboxedArtifactClient()
                                    // Opaque null origin so the artifact cannot touch app cookies, storage, or server origin.
                                    loadDataWithBaseURL(null, body, mime, "utf-8", null)
                                    activeWebView = this
                                }
                            },
                            onRelease = { wv ->
                                if (activeWebView === wv) activeWebView = null
                                tearDownWebView(wv)
                            },
                        )
                    }
                }
            }
        }
    }
}
