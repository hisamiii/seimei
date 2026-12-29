package com.hisamiowo.seimei

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.unit.*

private val MODES = listOf("system" to "System", "light" to "Light", "dark" to "Dark")

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ThemeSheet(vm: Seimei, done: () -> Unit) {
    val ctx = LocalContext.current
    val cs = MaterialTheme.colorScheme
    val dark = isDark(vm.themeMode)
    SheetScaffold(done, "Theme") {
        ConnectedButtonGroup(MODES, vm.themeMode, { vm.setTheme(mode = it) })
        for (pair in appAvailableThemes(vm.customTheme).chunked(2)) Row(
            horizontalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            for (name in pair) {
                val usable = name != "material-you" || dynamicColors
                val t =
                    remember(name, dark, vm.accent, vm.customTheme, vm.flavor) {
                        themeTokens(ctx, name, dark, vm.accent, vm.customTheme, vm.flavor)
                    }
                val (title, sub) =
                    when (name) {
                        CUSTOM_THEME -> {
                            val c = vm.customTheme
                            (c?.optString("name")?.ifEmpty { null } ?: "Custom") to
                                (c?.optJSONObject(if (dark) "dark" else "light")
                                    ?.optString("label")
                                    ?.ifEmpty { null } ?: if (dark) "Dark" else "Light")
                        }
                        "oled" -> "OLED" to (if (dark) "True black" else "Pure white")
                        else -> {
                            val f = themeFile(ctx, name)
                            f.getString("name") to
                                when {
                                    !usable -> "Needs Android 12"
                                    name == "material-you" -> "From your wallpaper"
                                    name == "catppuccin" && dark ->
                                        CATPPUCCIN_FLAVORS.firstOrNull { it.first == vm.flavor }
                                            ?.second ?: "Mocha"
                                    else ->
                                        f.getJSONObject(if (dark) "dark" else "light")
                                            .getString("label")
                                }
                        }
                    }
                Tile(title, sub, t, name == vm.theme, usable, Modifier.weight(1f)) {
                    vm.setTheme(name = name)
                }
            }
            if (pair.size == 1) Spacer(Modifier.weight(1f))
        }
        if (vm.theme == "catppuccin" || vm.theme == "oled") {
            if (dark && vm.theme == "catppuccin")
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        "Flavor",
                        style = MaterialTheme.typography.labelLarge,
                        color = LocalExtra.current.text2,
                    )
                    ConnectedButtonGroup(
                        CATPPUCCIN_FLAVORS,
                        vm.flavor,
                        { vm.setTheme(flavor = it) },
                    )
                }
            val f = themeFile(ctx, "catppuccin")
            val accents = f.getJSONObject("accents").getJSONObject(if (dark) "dark" else "light")
            val on = vm.accent ?: f.getString("accent")
            Text(
                "Accent",
                style = MaterialTheme.typography.labelLarge,
                color = LocalExtra.current.text2,
            )
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                for (n in accents.keys()) {
                    val c = hex(accents.getJSONObject(n).getString("primary"))
                    val active = n == on
                    Box(
                        Modifier.size(48.dp)
                            .clip(CircleShape)
                            .clickable { vm.setTheme(accent = n) }
                            .semantics {
                                contentDescription = "Accent $n"
                                selected = active
                                role = Role.RadioButton
                            },
                        contentAlignment = Alignment.Center,
                    ) {
                        Box(
                            Modifier.size(40.dp)
                                .then(
                                    if (active)
                                        Modifier.border(2.dp, cs.onSurface, CircleShape)
                                            .padding(3.dp)
                                    else Modifier
                                )
                                .clip(CircleShape)
                                .background(c)
                        )
                    }
                }
            }
        }
        var icon by remember { mutableStateOf(appIcon(ctx)) }
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                "App icon",
                style = MaterialTheme.typography.labelLarge,
                color = LocalExtra.current.text2,
            )
            ConnectedButtonGroup(
                APP_ICONS,
                icon,
                {
                    setAppIcon(ctx, it)
                    icon = it
                },
            )
        }
    }
}

@Composable
private fun Tile(
    name: String,
    sub: String,
    t: Tokens,
    picked: Boolean,
    usable: Boolean,
    modifier: Modifier,
    pick: () -> Unit,
) {
    val cs = MaterialTheme.colorScheme
    Column(
        modifier
            .clip(RoundedCornerShape(28.dp))
            .background(cs.surfaceContainerHigh)
            .then(
                if (picked) Modifier.border(2.dp, cs.primary, RoundedCornerShape(28.dp))
                else Modifier
            )
            .clickable(enabled = usable, onClick = pick)
            .alpha(if (usable) 1f else .5f)
            .padding(6.dp)
            .semantics { selected = picked },
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Box {
            Preview(t)
            if (picked)
                Box(
                    Modifier.padding(6.dp).size(22.dp).clip(CircleShape).background(cs.primary),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        "✓",
                        color = cs.onPrimary,
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.Bold,
                    )
                }
        }
        Column(Modifier.padding(start = 6.dp, end = 6.dp, bottom = 4.dp)) {
            Text(name, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Bold)
            Text(sub, style = MaterialTheme.typography.bodySmall, color = LocalExtra.current.text3)
        }
    }
}

@Composable
private fun Preview(t: Tokens) {
    val mono =
        SpanStyle(
            color = t.primary,
            fontFamily = FontFamily.Monospace,
            fontWeight = FontWeight.Medium,
        )
    val monoSmall = SpanStyle(color = t.text2, fontFamily = FontFamily.Monospace, fontSize = 11.sp)
    Column(
        Modifier.fillMaxWidth()
            .heightIn(min = 150.dp)
            .clip(RoundedCornerShape(22.dp))
            .background(t.surface)
            .padding(start = 10.dp, end = 10.dp, top = 12.dp, bottom = 10.dp),
        verticalArrangement = Arrangement.spacedBy(7.dp),
    ) {
        Text(
            "ship it",
            Modifier.align(Alignment.End)
                .clip(RoundedCornerShape(12.dp, 12.dp, 3.dp, 12.dp))
                .background(t.primaryContainer)
                .padding(horizontal = 10.dp, vertical = 5.dp),
            color = t.onPrimaryContainer,
            style = MaterialTheme.typography.labelMedium,
        )
        Text(
            buildAnnotatedString {
                append("Deployed ")
                withStyle(mono) { append("0ea1eca") }
                append(". Tests pass.")
            },
            color = t.text,
            style = MaterialTheme.typography.labelMedium,
        )
        Spacer(Modifier.weight(1f, fill = false))
        Column(
            Modifier.fillMaxWidth()
                .clip(RoundedCornerShape(11.dp))
                .background(t.containerHigh)
                .padding(horizontal = 9.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(7.dp),
        ) {
            Text(
                buildAnnotatedString {
                    append("Run ")
                    withStyle(monoSmall) { append("deploy.sh") }
                    append("?")
                },
                color = t.text,
                style = MaterialTheme.typography.labelMedium,
            )
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for ((lbl, bg, fg) in
                    listOf(
                        Triple("Deny", t.tonal, t.onTonal),
                        Triple("Allow", t.primary, t.onPrimary),
                    )) Text(
                    lbl,
                    Modifier.clip(CircleShape)
                        .background(bg)
                        .padding(horizontal = 10.dp, vertical = 3.dp),
                    color = fg,
                    style = MaterialTheme.typography.labelSmall,
                    fontWeight = FontWeight.SemiBold,
                )
            }
        }
    }
}
