package com.hisamiowo.seimei

import android.content.*
import android.net.Uri
import android.provider.Settings
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*

data class Route(val title: String, val text: String, val ok: Boolean)

private val link =
    icon(
        "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1",
        stroke = 1.8f,
    )

@Composable
fun NotificationsSheet(vm: Seimei, done: () -> Unit) {
    val ctx = LocalContext.current
    val cs = MaterialTheme.colorScheme
    val x = LocalExtra.current
    var seen by remember { mutableIntStateOf(0) }
    val route = remember(seen) { Delivery.route(ctx, vm.prefs) }
    val apps = remember(seen) { Delivery.pushApps(ctx) }
    fun changed() {
        vm.registerPush()
        vm.pushTest = null
        seen++
    }
    SheetScaffold(done, "Notifications") {
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            val tone = if (route.ok) x.ok else x.warn
            ListRow(
                RoundedCornerShape(20.dp),
                bg = cs.surfaceContainerHigh,
                padding = PaddingValues(16.dp),
                leading = {
                    Box(
                        Modifier.size(40.dp).clip(CircleShape).background(tone.copy(alpha = 0.18f)),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            if (route.ok) Icons.check else Icons.fail,
                            null,
                            Modifier.size(20.dp),
                            tint = tone,
                        )
                    }
                },
            ) {
                Text(route.title, style = MaterialTheme.typography.bodyLarge)
                if (route.text.isNotEmpty())
                    Text(route.text, style = MaterialTheme.typography.bodySmall, color = x.text2)
            }
            Spacer(Modifier.height(4.dp))
            if (apps.isNotEmpty()) {
                var picking by remember { mutableStateOf(false) }
                Box {
                    val more = if (apps.size > 1) " (${apps.size} on this device)" else ""
                    SheetRow(
                        link,
                        "Push app",
                        Delivery.label(ctx, Delivery.current(ctx)) + more,
                        chevron = apps.size > 1,
                    ) {
                        picking = apps.size > 1
                    }
                    DropdownMenu(picking, { picking = false }) {
                        for (a in apps) DropdownMenuItem(
                            text = { Text(Delivery.label(ctx, a)) },
                            onClick = {
                                picking = false
                                Delivery.pick(ctx, a)
                                changed()
                            },
                        )
                    }
                }
            } else if (Delivery.FOSS) {
                ToggleRow("Background connection", vm.prefs.listen) {
                    vm.prefs.listen = it
                    changed()
                }
                SheetRow(link, "Get a push app", "ntfy on F-Droid or Google Play") {
                    try {
                        ctx.startActivity(
                            Intent(
                                Intent.ACTION_VIEW,
                                Uri.parse("market://details?id=io.heckel.ntfy"),
                            )
                        )
                    } catch (e: ActivityNotFoundException) {
                        ctx.startActivity(
                            Intent(
                                Intent.ACTION_VIEW,
                                Uri.parse("https://f-droid.org/packages/io.heckel.ntfy/"),
                            )
                        )
                    }
                }
            }
            val about = Push.about(vm.brand)
            for ((id, name, _) in Push.CHANNELS) {
                if (id == "listen" && !vm.prefs.listen) continue
                SheetRow(Icons.bell, name, about[id].orEmpty()) {
                    ctx.startActivity(
                        Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
                            .putExtra(Settings.EXTRA_APP_PACKAGE, ctx.packageName)
                            .putExtra(Settings.EXTRA_CHANNEL_ID, id)
                    )
                }
            }
            Spacer(Modifier.height(8.dp))
            PressButton(
                { vm.testPush() },
                Modifier.fillMaxWidth(),
                enabled = vm.pushTest != "Sending…",
            ) {
                Text("Send a test notification")
            }
            vm.pushTest?.let {
                Text(
                    it,
                    Modifier.fillMaxWidth().padding(top = 4.dp),
                    style = MaterialTheme.typography.bodySmall,
                    color = x.text2,
                    textAlign = TextAlign.Center,
                )
            }
        }
    }
}

@Composable
private fun SheetRow(
    icon: ImageVector,
    title: String,
    sub: String,
    chevron: Boolean = true,
    onClick: () -> Unit,
) {
    ListRow(
        RoundedCornerShape(12.dp),
        bg = Color.Transparent,
        onClick = onClick,
        minHeight = 48.dp,
        padding = PaddingValues(horizontal = 4.dp, vertical = 12.dp),
        leading = { Icon(icon, null, Modifier.size(22.dp), tint = LocalExtra.current.text2) },
        trailing = {
            if (chevron)
                Icon(Icons.chev, null, Modifier.size(20.dp), tint = LocalExtra.current.text2)
        },
    ) {
        Text(title, style = MaterialTheme.typography.bodyLarge)
        Text(sub, style = MaterialTheme.typography.bodySmall, color = LocalExtra.current.text2)
    }
}
