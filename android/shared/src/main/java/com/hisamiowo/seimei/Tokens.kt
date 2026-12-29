package com.hisamiowo.seimei

import android.content.Context
import android.content.res.Configuration.UI_MODE_NIGHT_MASK
import android.content.res.Configuration.UI_MODE_NIGHT_YES
import android.os.Build
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import org.json.JSONObject

val THEMES = listOf("catppuccin", "rose-pine", "gruvbox", "nord", "material-you")
const val CUSTOM_THEME = "custom"

fun availableThemes(custom: JSONObject?): List<String> =
    if (custom != null) listOf(CUSTOM_THEME) + THEMES else THEMES

fun parseServerTheme(raw: String?): JSONObject? =
    raw?.takeIf { it.isNotBlank() }?.let { runCatching { JSONObject(it) }.getOrNull() }

private val KEYS =
    ("surface surface-low surface-lowest container container-high container-highest " +
            "primary on-primary primary-container on-primary-container inverse-primary " +
            "tint tonal on-tonal ok warn error text text-2 text-3 outline " +
            "warn-container on-warn-container ok-container on-ok-container " +
            "error-container on-error-container on-warn on-error on-ok")
        .split(' ')

private fun tokens(values: List<Color>, tints: List<Color>): Tokens =
    Tokens(KEYS.zip(values).toMap(), tints)

private fun colors(s: String): List<Color> =
    s.trim().split(Regex("\\s+")).map { Color(0xFF000000 or it.toLong(16)) }

private fun palette(hex: String, tints: List<Color> = emptyList()): Tokens =
    tokens(colors(hex), tints)

class Tokens(m: Map<String, Color>, val tints: List<Color>) {
    private val m = m.withDefault { Color.Magenta }

    private fun c(k: String) = m.getValue(k)

    val surface = c("surface")
    val surfaceLow = c("surface-low")
    val surfaceLowest = c("surface-lowest")
    val container = c("container")
    val containerHigh = c("container-high")
    val containerHighest = c("container-highest")
    val primary = c("primary")
    val onPrimary = c("on-primary")
    val primaryContainer = c("primary-container")
    val onPrimaryContainer = c("on-primary-container")
    val inversePrimary = c("inverse-primary")
    val tint = c("tint")
    val tonal = c("tonal")
    val onTonal = c("on-tonal")
    val ok = c("ok")
    val warn = c("warn")
    val error = c("error")
    val text = c("text")
    val text2 = c("text-2")
    val text3 = c("text-3")
    val outline = c("outline")
    val warnContainer = c("warn-container")
    val onWarnContainer = c("on-warn-container")
    val okContainer = c("ok-container")
    val onOkContainer = c("on-ok-container")
    val errorContainer = c("error-container")
    val onErrorContainer = c("on-error-container")
    val onWarn = c("on-warn")
    val onError = m["on-error"] ?: onTone(error)
    val onOk = m["on-ok"] ?: onTone(ok)
}

private fun srgbLin(c: Float): Double =
    if (c <= 0.04045f) c / 12.92 else Math.pow((c + 0.055) / 1.055, 2.4)

fun onTone(c: Color): Color {
    val lum = 0.2126 * srgbLin(c.red) + 0.7152 * srgbLin(c.green) + 0.0722 * srgbLin(c.blue)
    return if (lum > 0.179) mix(c, Color.Black, 0.14f) else Color.White
}

fun themeDisplayName(ctx: Context, name: String): String =
    runCatching { themeFile(ctx, name).optString("name").ifEmpty { null } }.getOrNull()
        ?: name.replace('-', ' ').replaceFirstChar { it.uppercase() }

fun hex(s: String): Color = Color(("FF" + s.removePrefix("#")).toLong(16))

fun hexOf(c: Color): String = "#%06x".format(c.toArgb() and 0xFFFFFF)

/** t of a, the rest b: the rule contrib/themes.py and theme.js use. */
fun mix(a: Color, b: Color, t: Float) =
    Color(
        a.red * t + b.red * (1 - t),
        a.green * t + b.green * (1 - t),
        a.blue * t + b.blue * (1 - t),
    )

private val files = mutableMapOf<String, JSONObject>()

fun themeFile(ctx: Context, name: String): JSONObject =
    files.getOrPut(name) {
        JSONObject(ctx.assets.open("$name.json").bufferedReader().use { it.readText() })
    }

private fun tokensOf(o: JSONObject): Tokens {
    val m = mutableMapOf<String, Color>()
    for (k in o.keys()) (o.opt(k) as? String)?.takeIf { it.startsWith("#") }?.let { m[k] = hex(it) }
    val t = o.optJSONArray("tints")
    return Tokens(m, List(t?.length() ?: 0) { hex(t!!.getString(it)) })
}

val CATPPUCCIN_FLAVORS =
    listOf("mocha" to "Mocha", "macchiato" to "Macchiato", "frappe" to "Frappe")

fun fixedTokens(
    ctx: Context,
    name: String,
    dark: Boolean,
    accent: String?,
    flavor: String = "mocha",
): Tokens {
    val f = themeFile(ctx, name)
    val side = if (dark) "dark" else "light"
    val o = JSONObject(f.getJSONObject(side).toString())
    val acc =
        f.optJSONObject("accents")
            ?.optJSONObject(side)
            ?.optJSONObject(accent ?: f.optString("accent"))
    if (acc != null) for (k in acc.keys()) o.put(k, acc.getString(k))
    if (name == "catppuccin" && dark)
        f.optJSONObject("flavors")?.optJSONObject(flavor)?.let { fl ->
            for (k in fl.keys()) if (k != "label") o.put(k, fl.getString(k))
        }
    return tokensOf(o)
}

fun customTokens(custom: JSONObject, dark: Boolean): Tokens? {
    val side = custom.optJSONObject(if (dark) "dark" else "light") ?: return null
    return runCatching { tokensOf(side) }.getOrNull()
}

val MOCHA =
    palette(
        """
        181825 11111b 11111b 1e1e2e 26273a 313244 cba6f7 11111b 38304f f2e8ff
        7028d9 211e30 313244 e4e8ff a6e3a1 fab387 f38ba8 cdd6f4 bac2de a6adc8
        7f849c 3d3032 ffe0c8 283735 cef6c9 402533 ffd4df 11111b 11111b 11111b
        """
            .trimIndent(),
        colors("89b4fa a6e3a1 94e2d5 cba6f7 f5c2e7 b4befe f9e2af 74c7ec eba0ac fab387"),
    )
val LocalTokens = staticCompositionLocalOf { MOCHA }

fun oledTokens(base: Tokens, dark: Boolean): Tokens =
    palette(
        if (dark)
            """
            000000 000000 000000 121218 1b1b24 252530 cba6f7 000000 282338 efe2ff
            7028d9 100d14 1e1e29 e4e6f5 a6e3a1 fab387 f38ba8 f0f2fa c2c6d8 9297ad
            5f6378 2d2018 ffdcc4 1e291d c8f3c3 311c22 ffd0dc 000000 000000 000000
            """
                .trimIndent()
        else
            """
            ffffff f5f5fa ececf3 f3f3f8 e8e8f0 dcdce6 8839ef ffffff dfd4f4 4b1f83
            c9a6f8 f7f1fe e2e4f0 3a3d52 2f801f b54205 be0d33 1c1d24 45475a 5d6075
            76798c f1ddd4 7f3206 d6e6d9 205016 ebd1db 69081c ffffff ffffff ffffff
            """
                .trimIndent(),
        base.tints,
    )

/** Material You needs Android 12 (the wallpaper colors); older phones get Catppuccin. */
val dynamicColors
    get() = Build.VERSION.SDK_INT >= 31

fun materialTokens(ctx: Context, cs: ColorScheme, dark: Boolean): Tokens {
    val side = themeFile(ctx, "material-you").getJSONObject(if (dark) "dark" else "light")
    val ok = hex(side.getString("ok"))
    val warn = hex(side.getString("warn"))
    val on = { c: Color -> if (dark) mix(c, Color.White, .46f) else mix(c, Color.Black, .5f) }
    val box = { c: Color -> if (dark) mix(c, cs.surface, .18f) else mix(c, cs.surface, .14f) }
    val values =
        listOf(
            cs.surface,
            cs.surfaceContainerLow,
            cs.surfaceContainerLowest,
            cs.surfaceContainer,
            cs.surfaceContainerHigh,
            cs.surfaceContainerHighest,
            cs.primary,
            cs.onPrimary,
            cs.primaryContainer,
            cs.onPrimaryContainer,
            cs.inversePrimary,
            mix(cs.primary, cs.surface, .07f),
            cs.secondaryContainer,
            cs.onSecondaryContainer,
            ok,
            warn,
            cs.error,
            cs.onSurface,
            cs.onSurfaceVariant,
            mix(cs.onSurfaceVariant, cs.surface, .78f),
            cs.outline,
            box(warn),
            on(warn),
            box(ok),
            on(ok),
            cs.errorContainer,
            cs.onErrorContainer,
            if (dark) mix(warn, Color.Black, .22f) else Color.White,
            cs.onError,
            onTone(ok),
        )
    val t = side.getJSONArray("tints")
    return tokens(values, List(t.length()) { hex(t.getString(it)) })
}

fun resolveTheme(
    ctx: Context,
    name: String,
    dark: Boolean,
    accent: String? = null,
    custom: JSONObject? = null,
    flavor: String = "mocha",
    materialYou: Boolean = true,
): Tokens =
    when {
        name == CUSTOM_THEME && custom != null ->
            customTokens(custom, dark) ?: fixedTokens(ctx, "catppuccin", dark, accent, flavor)
        name == "oled" -> oledTokens(fixedTokens(ctx, "catppuccin", dark, accent, flavor), dark)
        name == "material-you" && materialYou && dynamicColors ->
            materialTokens(
                ctx,
                if (dark) dynamicDarkColorScheme(ctx) else dynamicLightColorScheme(ctx),
                dark,
            )
        else ->
            fixedTokens(
                ctx,
                if (name in THEMES && name != "material-you") name else "catppuccin",
                dark,
                accent,
                flavor,
            )
    }

fun notificationAccent(ctx: Context, prefs: BasePrefs): Int = runCatching {
    val dark =
        when (prefs.themeMode) {
            "dark" -> true
            "light" -> false
            else -> (ctx.resources.configuration.uiMode and UI_MODE_NIGHT_MASK) == UI_MODE_NIGHT_YES
        }
    resolveTheme(
            ctx,
            prefs.theme,
            dark,
            prefs.accent,
            prefs.customTheme,
            prefs.flavor,
            prefs.allowMaterialYou,
        )
        .primary
        .toArgb()
}
    .getOrElse { MOCHA.primary.toArgb() }

fun wallpaperSeed(ctx: Context): String? =
    if (dynamicColors) hexOf(Color(ctx.getColor(android.R.color.system_accent1_500))) else null

fun schemeOf(t: Tokens, dark: Boolean): ColorScheme {
    val base = if (dark) darkColorScheme() else lightColorScheme()
    val secondary = mix(t.primary, t.text2, 0.45f)
    return base.copy(
        primary = t.primary,
        onPrimary = t.onPrimary,
        primaryContainer = t.primaryContainer,
        onPrimaryContainer = t.onPrimaryContainer,
        inversePrimary = t.inversePrimary,
        secondary = secondary,
        onSecondary = onTone(secondary),
        secondaryContainer = t.tonal,
        onSecondaryContainer = t.onTonal,
        tertiary = t.warn,
        onTertiary = t.onWarn,
        tertiaryContainer = t.warnContainer,
        onTertiaryContainer = t.onWarnContainer,
        background = t.surface,
        onBackground = t.text,
        surface = t.surface,
        onSurface = t.text,
        onSurfaceVariant = t.text2,
        surfaceVariant = t.containerHigh,
        surfaceTint = t.primary,
        surfaceDim = t.surfaceLowest,
        surfaceBright = t.containerHighest,
        scrim = Color.Black,
        surfaceContainerLowest = t.surfaceLowest,
        surfaceContainerLow = t.surfaceLow,
        surfaceContainer = t.container,
        surfaceContainerHigh = t.containerHigh,
        surfaceContainerHighest = t.containerHighest,
        inverseSurface = t.text,
        inverseOnSurface = t.surface,
        outline = t.outline,
        outlineVariant = t.containerHighest,
        error = t.error,
        onError = t.onError,
        errorContainer = t.errorContainer,
        onErrorContainer = t.onErrorContainer,
    )
}
