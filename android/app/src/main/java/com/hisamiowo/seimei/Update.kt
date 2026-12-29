package com.hisamiowo.seimei

import android.app.PendingIntent
import android.content.*
import android.content.pm.PackageInstaller
import android.net.Uri
import android.provider.Settings
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.platform.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.unit.*
import java.io.File
import kotlinx.coroutines.*

data class Release(val version: String, val code: Int, val size: Long)

sealed interface Updating {
    data object Idle : Updating

    data class Downloading(val done: Long, val total: Long) : Updating

    data object Confirming : Updating

    data class Failed(val why: String) : Updating
}

object Updater {
    var state by mutableStateOf<Updating>(Updating.Idle)
    val enabled
        get() = BuildConfig.UPDATER

    fun canInstall(ctx: Context) = ctx.packageManager.canRequestPackageInstalls()

    fun allowInstalls(ctx: Context) =
        ctx.startActivity(
            Intent(
                    Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.parse("package:${ctx.packageName}"),
                )
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        )

    suspend fun install(ctx: Context, api: Api, r: Release) {
        val apk = File(ctx.cacheDir, "update.apk")
        try {
            state = Updating.Downloading(0, r.size)
            apk.outputStream().use { out ->
                api.download("api/app/seimei.apk", out) { state = Updating.Downloading(it, r.size) }
            }
            state = Updating.Confirming
            withContext(Dispatchers.IO) {
                val pi = ctx.packageManager.packageInstaller
                val params =
                    PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
                        .apply {
                            setAppPackageName(ctx.packageName)
                            if (android.os.Build.VERSION.SDK_INT >= 31)
                                setRequireUserAction(
                                    PackageInstaller.SessionParams.USER_ACTION_REQUIRED
                                )
                        }
                val id = pi.createSession(params)
                pi.openSession(id).use { s ->
                    s.openWrite("seimei.apk", 0, apk.length()).use { out ->
                        apk.inputStream().use { it.copyTo(out) }
                        s.fsync(out)
                    }
                    val back =
                        PendingIntent.getBroadcast(
                            ctx,
                            id,
                            Intent(ctx, InstallResult::class.java).setPackage(ctx.packageName),
                            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE,
                        )
                    s.commit(back.intentSender)
                }
            }
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            state =
                Updating.Failed(
                    if (e is HttpError) "Update package unavailable (HTTP ${e.code})."
                    else "Couldn't download update."
                )
        } finally {
            if (state !is Updating.Confirming) apk.delete()
        }
    }
}

class InstallResult : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                @Suppress("DEPRECATION")
                val confirm = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT) ?: return
                ctx.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
            PackageInstaller.STATUS_SUCCESS,
            PackageInstaller.STATUS_FAILURE_ABORTED -> Updater.state = Updating.Idle
            else ->
                Updater.state =
                    Updating.Failed(
                        intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)?.let {
                            "The install failed: $it"
                        } ?: "The install failed"
                    )
        }
        if (Updater.state !is Updating.Confirming) File(ctx.cacheDir, "update.apk").delete()
    }
}

fun sizeMb(n: Long) = "%.1f MB".format(n / 1048576.0)

@Composable
fun AboutSheet(vm: Seimei, onClose: () -> Unit) {
    val ctx = LocalContext.current
    val x = LocalExtra.current
    val cs = MaterialTheme.colorScheme
    val r = vm.release
    val st = Updater.state
    SheetScaffold(onClose, "${vm.brand} for Android") {
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(
                "Version ${BuildConfig.VERSION_NAME}",
                style = MaterialTheme.typography.bodyMedium,
                color = x.text3,
            )
            Spacer(Modifier.height(6.dp))
            when {
                !Updater.enabled ->
                    Text(
                        "In-app updates are disabled in debug builds.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = x.text2,
                    )
                r == null -> {
                    Text(
                        if (vm.checking) "Checking for updates…" else "Up to date",
                        style = MaterialTheme.typography.bodyLarge,
                    )
                    TextButton(vm::checkUpdate, enabled = !vm.checking) { Text("Check again") }
                }
                else -> {
                    Text(
                        "Update available: ${r.version}",
                        style = MaterialTheme.typography.titleMedium,
                        color = cs.primary,
                    )
                    Text(
                        sizeMb(r.size),
                        style = MaterialTheme.typography.bodySmall,
                        color = x.text3,
                    )
                    Spacer(Modifier.height(8.dp))
                    when (st) {
                        is Updating.Downloading -> {
                            LinearProgressIndicator(
                                { if (st.total > 0) st.done.toFloat() / st.total else 0f },
                                Modifier.fillMaxWidth(),
                            )
                            Text(
                                "Downloading…",
                                style = MaterialTheme.typography.bodySmall,
                                color = x.text3,
                            )
                        }
                        Updating.Confirming ->
                            Text(
                                "Confirm installation in the system prompt.",
                                style = MaterialTheme.typography.bodyMedium,
                            )
                        else -> {
                            if (st is Updating.Failed)
                                Text(
                                    st.why,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = cs.error,
                                )
                            if (vm.installAllowed)
                                Button(vm::installUpdate, Modifier.fillMaxWidth()) {
                                    Text("Download and install")
                                }
                            else {
                                Text(
                                    "Allow ${vm.brand} to install updates first.",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = x.text2,
                                )
                                Button({ Updater.allowInstalls(ctx) }, Modifier.fillMaxWidth()) {
                                    Text("Allow updates from ${vm.brand}")
                                }
                            }
                        }
                    }
                }
            }
            var license by remember { mutableStateOf<String?>(null) }
            TextButton(
                {
                    license =
                        if (license == null)
                            ctx.assets
                                .open("licenses/OFL-GoogleSansFlex.txt")
                                .bufferedReader()
                                .use { it.readText() }
                        else null
                },
                Modifier.heightIn(min = 48.dp),
            ) {
                Text(
                    if (license == null) "Font: Google Sans Flex (SIL Open Font License)"
                    else "Hide font license",
                    style = MaterialTheme.typography.labelLarge,
                )
            }
            license?.let {
                Text(
                    it,
                    style =
                        MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    color = x.text3,
                )
            }
        }
    }
}
