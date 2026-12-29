package com.hisamiowo.seimei

import android.content.Context
import android.content.res.Configuration
import android.os.Build
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import org.json.JSONObject

/** An M3 scheme (Android's wallpaper colors) as seimei's tokens, by the same rules as theme.js. */
fun materialTokens(ctx: Context, cs: ColorScheme, dark: Boolean): Tokens {
    val side = themeFile(ctx, "material-you").getJSONObject(if (dark) "dark" else "light")
    val ok = hex(side.getString("ok")); val warn = hex(side.getString("warn"))
    val on = { c: Color -> if (dark) mix(c, Color.White, .46f) else mix(c, Color.Black, .5f) }
    val box = { c: Color -> if (dark) mix(c, cs.surface, .18f) else mix(c, cs.surface, .14f) }
    val m = mapOf(
        "surface" to cs.surface, "surface-low" to cs.surfaceContainerLow, "surface-lowest" to cs.surfaceContainerLowest,
        "container" to cs.surfaceContainer, "container-high" to cs.surfaceContainerHigh, "container-highest" to cs.surfaceContainerHighest,
        "primary" to cs.primary, "on-primary" to cs.onPrimary, "primary-container" to cs.primaryContainer,
        "on-primary-container" to cs.onPrimaryContainer, "inverse-primary" to cs.inversePrimary, "tint" to mix(cs.primary, cs.surface, .07f),
        "tonal" to cs.secondaryContainer, "on-tonal" to cs.onSecondaryContainer, "ok" to ok, "warn" to warn, "error" to cs.error,
        "text" to cs.onSurface, "text-2" to cs.onSurfaceVariant, "text-3" to mix(cs.onSurfaceVariant, cs.surface, .78f), "outline" to cs.outline,
        "warn-container" to box(warn), "on-warn-container" to on(warn), "ok-container" to box(ok), "on-ok-container" to on(ok),
        "error-container" to cs.errorContainer, "on-error-container" to cs.onErrorContainer,
        "on-warn" to if (dark) mix(warn, Color.Black, .22f) else Color.White,
        "on-error" to cs.onError, "on-ok" to onTone(ok),
    )
    val t = side.getJSONArray("tints")
    return Tokens(m, List(t.length()) { hex(t.getString(it)) })
}

/** Themes offered in the phone's picker: the shared ones plus pure-black OLED. */
val APP_THEMES = THEMES + "oled"

fun appAvailableThemes(custom: JSONObject?): List<String> =
    if (custom != null) listOf(CUSTOM_THEME) + APP_THEMES else APP_THEMES

/** True-black OLED surfaces in dark mode (and pure white in light) paired with [base]'s accent and status colors. */
fun oledTokens(base: Tokens, dark: Boolean): Tokens {
    val lowest = if (dark) Color.Black else Color.White
    val surface = if (dark) Color(0xFF08080C) else Color(0xFFFAFAFC)
    val m = if (dark) mapOf(
        "surface" to surface, "surface-low" to Color(0xFF050508), "surface-lowest" to lowest,
        "container" to Color(0xFF121218), "container-high" to Color(0xFF1B1B24), "container-highest" to Color(0xFF262632),
        "primary" to base.primary, "on-primary" to base.onPrimary,
        "primary-container" to mix(base.primaryContainer, lowest, .75f), "on-primary-container" to base.onPrimaryContainer,
        "inverse-primary" to base.inversePrimary, "tint" to mix(base.primary, surface, .08f),
        "tonal" to Color(0xFF20202B), "on-tonal" to Color(0xFFE4E6F5),
        "ok" to base.ok, "warn" to base.warn, "error" to base.error,
        "text" to Color(0xFFF0F2FA), "text-2" to Color(0xFFC2C6D8), "text-3" to Color(0xFF8E93A8), "outline" to Color(0xFF525568),
        "warn-container" to mix(base.warn, surface, .18f), "on-warn-container" to base.onWarnContainer,
        "ok-container" to mix(base.ok, surface, .18f), "on-ok-container" to base.onOkContainer,
        "error-container" to mix(base.error, surface, .20f), "on-error-container" to base.onErrorContainer,
        "on-warn" to base.onWarn, "on-error" to base.onError, "on-ok" to base.onOk,
    ) else mapOf(
        "surface" to surface, "surface-low" to Color(0xFFF4F4F8), "surface-lowest" to lowest,
        "container" to Color(0xFFEEEEF4), "container-high" to Color(0xFFE6E6EE), "container-highest" to Color(0xFFDCDCE6),
        "primary" to base.primary, "on-primary" to base.onPrimary,
        "primary-container" to base.primaryContainer, "on-primary-container" to base.onPrimaryContainer,
        "inverse-primary" to base.inversePrimary, "tint" to mix(base.primary, surface, .07f),
        "tonal" to Color(0xFFE2E4F0), "on-tonal" to Color(0xFF3A3D52),
        "ok" to base.ok, "warn" to base.warn, "error" to base.error,
        "text" to Color(0xFF1C1D24), "text-2" to Color(0xFF45475A), "text-3" to Color(0xFF66697D), "outline" to Color(0xFF8A8D9E),
        "warn-container" to base.warnContainer, "on-warn-container" to base.onWarnContainer,
        "ok-container" to base.okContainer, "on-ok-container" to base.onOkContainer,
        "error-container" to base.errorContainer, "on-error-container" to base.onErrorContainer,
        "on-warn" to base.onWarn, "on-error" to base.onError, "on-ok" to base.onOk,
    )
    return Tokens(m, base.tints)
}

/** Material You needs Android 12 (the wallpaper colors); older phones get Catppuccin. */
val dynamicColors get() = Build.VERSION.SDK_INT >= 31

fun themeTokens(ctx: Context, name: String, dark: Boolean, accent: String?, custom: JSONObject? = null, flavor: String = "mocha"): Tokens = when {
    name == CUSTOM_THEME && custom != null -> customTokens(custom, dark) ?: fixedTokens(ctx, "catppuccin", dark, accent, flavor)
    name == "oled" -> oledTokens(fixedTokens(ctx, "catppuccin", dark, accent, flavor), dark)
    name == "material-you" && dynamicColors -> materialTokens(ctx, if (dark) dynamicDarkColorScheme(ctx) else dynamicLightColorScheme(ctx), dark)
    else -> fixedTokens(ctx, if (name in THEMES && name != "material-you") name else "catppuccin", dark, accent, flavor)
}

/** Active theme primary ARGB for system notifications outside Compose. */
fun notificationAccent(ctx: Context): Int = runCatching {
    val prefs = Prefs(ctx)
    val dark = when (prefs.themeMode) {
        "dark" -> true
        "light" -> false
        else -> (ctx.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES
    }
    themeTokens(ctx, prefs.theme, dark, prefs.accent, prefs.customTheme, prefs.flavor).primary.toArgb()
}.getOrElse { MOCHA.primary.toArgb() }

/** The wallpaper's seed for Material You, as the web page rebuilds it: Android's primary key color (accent tone 50), whose hue is the seed's.
 * Null before Android 12. */
fun wallpaperSeed(ctx: Context): String? =
    if (dynamicColors) hexOf(Color(ctx.getColor(android.R.color.system_accent1_500))) else null

fun schemeOf(t: Tokens, dark: Boolean): ColorScheme {
    val base = if (dark) darkColorScheme() else lightColorScheme()
    val secondary = mix(t.primary, t.text2, 0.45f)
    return base.copy(
        primary = t.primary, onPrimary = t.onPrimary, primaryContainer = t.primaryContainer, onPrimaryContainer = t.onPrimaryContainer,
        inversePrimary = t.inversePrimary,
        secondary = secondary, onSecondary = onTone(secondary), secondaryContainer = t.tonal, onSecondaryContainer = t.onTonal,
        tertiary = t.warn, onTertiary = t.onWarn, tertiaryContainer = t.warnContainer, onTertiaryContainer = t.onWarnContainer,
        background = t.surface, onBackground = t.text, surface = t.surface, onSurface = t.text, onSurfaceVariant = t.text2,
        surfaceVariant = t.containerHigh, surfaceTint = t.primary,
        surfaceDim = t.surfaceLowest, surfaceBright = t.containerHighest, scrim = Color.Black,
        surfaceContainerLowest = t.surfaceLowest, surfaceContainerLow = t.surfaceLow, surfaceContainer = t.container,
        surfaceContainerHigh = t.containerHigh, surfaceContainerHighest = t.containerHighest,
        inverseSurface = t.text, inverseOnSurface = t.surface,
        outline = t.outline, outlineVariant = t.containerHighest,
        error = t.error, onError = t.onError, errorContainer = t.errorContainer, onErrorContainer = t.onErrorContainer,
    )
}
