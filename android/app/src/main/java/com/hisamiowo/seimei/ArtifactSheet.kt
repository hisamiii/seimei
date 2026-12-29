package com.hisamiowo.seimei

import android.annotation.SuppressLint
import android.content.ClipData
import android.content.ClipboardManager
import android.view.ViewGroup
import android.webkit.*
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.io.ByteArrayInputStream
import kotlinx.coroutines.CancellationException

private class SandboxedArtifactClient : WebViewClient() {
    override fun shouldOverrideUrlLoading(view: WebView?, request: WebResourceRequest?) = true

    override fun shouldInterceptRequest(
        view: WebView?,
        request: WebResourceRequest?,
    ): WebResourceResponse? {
        val scheme = request?.url?.scheme?.lowercase() ?: return forbidden()
        // Allow only inline data/blob/about URLs; block http/https and all other external or local schemes.
        return if (scheme == "data" || scheme == "blob" || scheme == "about") null else forbidden()
    }

    private fun forbidden() =
        WebResourceResponse(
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

private fun artifactError(e: Exception) =
    when ((e as? HttpError)?.code) {
        404 -> "Artifact not found on server"
        401 -> "Authentication required"
        else -> "Could not load artifact"
    }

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
        activeWebView?.let {
            activeWebView = null
            tearDownWebView(it)
        }
    }
    fun close() {
        releaseActive()
        onDismiss()
    }
    LaunchedEffect(artifact.id) {
        content = null
        error = null
        try {
            content = vm.fetchArtifact(artifact)
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            error = artifactError(e)
        }
    }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_STOP -> {
                    stopped = true
                    releaseActive()
                }
                Lifecycle.Event.ON_START -> stopped = false
                else -> {}
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            releaseActive()
        }
    }
    val isHtml = artifact.kind == "html"
    val mime = if (isHtml) "text/html" else "image/svg+xml"
    SheetScaffold(::close, artifact.title.ifEmpty { "Artifact" }) {
        val body = content
        val err = error
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(
                if (artifact.kind == "svg") "SVG" else "HTML",
                color = cs.onSecondaryContainer,
                style = MaterialTheme.typography.labelSmall,
                fontWeight = FontWeight.SemiBold,
                modifier =
                    Modifier.clip(RoundedCornerShape(8.dp))
                        .background(cs.secondaryContainer)
                        .padding(horizontal = 6.dp, vertical = 2.dp),
            )
            Spacer(Modifier.weight(1f))
            if (body != null)
                IconButton({
                    ctx.getSystemService(ClipboardManager::class.java)
                        ?.setPrimaryClip(ClipData.newPlainText("artifact", body))
                    vm.tell("Copied artifact source", null)
                }) {
                    Icon(Icons.copy, "Copy", Modifier.size(20.dp), tint = cs.onSurfaceVariant)
                }
            IconButton({ vm.downloadArtifact(artifact) }) {
                Icon(Icons.download, "Download", Modifier.size(20.dp), tint = cs.onSurfaceVariant)
            }
            IconButton(::close) {
                Icon(Icons.close, "Close", Modifier.size(20.dp), tint = cs.onSurface)
            }
        }
        Box(
            Modifier.fillMaxWidth()
                .height((LocalConfiguration.current.screenHeightDp * 0.58f).dp)
                .background(cs.surface),
            contentAlignment = Alignment.Center,
        ) {
            when {
                err != null ->
                    Text(
                        err,
                        color = cs.error,
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.padding(16.dp),
                    )
                body == null -> Loader(36.dp, contained = false)
                !stopped ->
                    AndroidView(
                        modifier = Modifier.fillMaxSize(),
                        factory = { viewCtx ->
                            WebView(viewCtx).apply {
                                layoutParams =
                                    ViewGroup.LayoutParams(
                                        ViewGroup.LayoutParams.MATCH_PARENT,
                                        ViewGroup.LayoutParams.MATCH_PARENT,
                                    )
                                settings.apply {
                                    allowFileAccess = false
                                    allowContentAccess = false
                                    domStorageEnabled = false
                                    @Suppress("DEPRECATION") databaseEnabled = false
                                    @Suppress("DEPRECATION") setGeolocationEnabled(false)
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
