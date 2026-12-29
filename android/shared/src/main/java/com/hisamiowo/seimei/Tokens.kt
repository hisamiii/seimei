package com.hisamiowo.seimei

import android.content.Context
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import org.json.JSONObject

// ---------- themes: the web page's token files (web/themes, bundled as assets), as Compose colors ----------

val THEMES = listOf("catppuccin", "rose-pine", "gruvbox", "nord", "material-you")
const val CUSTOM_THEME = "custom"

fun availableThemes(custom: JSONObject?): List<String> =
    if (custom != null) listOf(CUSTOM_THEME) + THEMES else THEMES

fun parseServerTheme(raw: String?): JSONObject? =
    raw?.takeIf { it.isNotBlank() }?.let { runCatching { JSONObject(it) }.getOrNull() }

/** One side (dark or light) of a theme: the same tokens the web page sets as CSS variables. */
class Tokens(m: Map<String, Color>, val tints: List<Color>) {
    private val m = m.withDefault { Color.Magenta }
    val surface = this.m.getValue("surface"); val surfaceLow = this.m.getValue("surface-low"); val surfaceLowest = this.m.getValue("surface-lowest")
    val container = this.m.getValue("container"); val containerHigh = this.m.getValue("container-high")
    val containerHighest = this.m.getValue("container-highest")
    val primary = this.m.getValue("primary"); val onPrimary = this.m.getValue("on-primary")
    val primaryContainer = this.m.getValue("primary-container"); val onPrimaryContainer = this.m.getValue("on-primary-container")
    val inversePrimary = this.m.getValue("inverse-primary"); val tint = this.m.getValue("tint")
    val tonal = this.m.getValue("tonal"); val onTonal = this.m.getValue("on-tonal")
    val ok = this.m.getValue("ok"); val warn = this.m.getValue("warn"); val error = this.m.getValue("error")
    val text = this.m.getValue("text"); val text2 = this.m.getValue("text-2"); val text3 = this.m.getValue("text-3")
    val outline = this.m.getValue("outline")
    val warnContainer = this.m.getValue("warn-container"); val onWarnContainer = this.m.getValue("on-warn-container")
    val okContainer = this.m.getValue("ok-container"); val onOkContainer = this.m.getValue("on-ok-container")
    val errorContainer = this.m.getValue("error-container"); val onErrorContainer = this.m.getValue("on-error-container")
    val onWarn = this.m.getValue("on-warn")
    val onError = m["on-error"] ?: onTone(error)
    val onOk = m["on-ok"] ?: onTone(ok)
}

private fun srgbLin(c: Float): Double = if (c <= 0.04045f) c / 12.92 else Math.pow((c + 0.055) / 1.055, 2.4)

/** Contrasting foreground color for a solid semantic fill (error, ok, secondary). */
fun onTone(c: Color): Color {
    val lum = 0.2126 * srgbLin(c.red) + 0.7152 * srgbLin(c.green) + 0.0722 * srgbLin(c.blue)
    return if (lum > 0.179) mix(c, Color.Black, 0.14f) else Color.White
}

/** Display name from the bundled theme JSON, falling back to a readable label. */
fun themeDisplayName(ctx: Context, name: String): String =
    runCatching { themeFile(ctx, name).optString("name").ifEmpty { null } }.getOrNull()
        ?: name.replace('-', ' ').replaceFirstChar { it.uppercase() }

fun hex(s: String): Color = Color(("FF" + s.removePrefix("#")).toLong(16))
fun hexOf(c: Color): String = "#%06x".format(c.toArgb() and 0xFFFFFF)

/** t of a, the rest b: the rule contrib/themes.py and theme.js use. */
fun mix(a: Color, b: Color, t: Float) = Color(a.red * t + b.red * (1 - t), a.green * t + b.green * (1 - t), a.blue * t + b.blue * (1 - t))

private val files = mutableMapOf<String, JSONObject>()
fun themeFile(ctx: Context, name: String): JSONObject =
    files.getOrPut(name) { JSONObject(ctx.assets.open("$name.json").bufferedReader().use { it.readText() }) }

private fun tokensOf(o: JSONObject): Tokens {
    val m = mutableMapOf<String, Color>()
    for (k in o.keys()) (o.opt(k) as? String)?.takeIf { it.startsWith("#") }?.let { m[k] = hex(it) }
    val t = o.optJSONArray("tints")
    return Tokens(m, List(t?.length() ?: 0) { hex(t!!.getString(it)) })
}

/** Catppuccin surface ladders (Mocha, Macchiato, Frappe, Latte) with crust/mantle wells and high-contrast primary-on-crust. */
private val CATPPUCCIN_DARK_LADDER = mapOf(
    "mocha" to mapOf(
        "surface-lowest" to "#11111b", "surface-low" to "#181825", "surface" to "#1e1e2e",
        "container" to "#242535", "container-high" to "#2b2b3d", "container-highest" to "#313244",
        "text" to "#cdd6f4", "text-2" to "#bac2de", "text-3" to "#a6adc8", "outline" to "#6c7086",
        "on-primary" to "#11111b",
    ),
    "macchiato" to mapOf(
        "surface-lowest" to "#181926", "surface-low" to "#1e2030", "surface" to "#24273a",
        "container" to "#2a2d42", "container-high" to "#30344b", "container-highest" to "#363a4f",
        "text" to "#cad3f5", "text-2" to "#b8c0e0", "text-3" to "#a5adcb", "outline" to "#6e738d",
        "on-primary" to "#181926",
    ),
    "frappe" to mapOf(
        "surface-lowest" to "#232634", "surface-low" to "#292c3c", "surface" to "#303446",
        "container" to "#363a4e", "container-high" to "#3c4055", "container-highest" to "#414559",
        "text" to "#c6d0f5", "text-2" to "#b5bfe2", "text-3" to "#a5adce", "outline" to "#737994",
        "on-primary" to "#232634",
    ),
)

val CATPPUCCIN_FLAVORS = listOf("mocha" to "Mocha", "macchiato" to "Macchiato", "frappe" to "Frappe")

/** A fixed theme's side, with Catppuccin's accent and optional dark flavor (mocha, macchiato, frappe). */
fun fixedTokens(ctx: Context, name: String, dark: Boolean, accent: String?, flavor: String = "mocha"): Tokens {
    val f = themeFile(ctx, name)
    val side = if (dark) "dark" else "light"
    val o = JSONObject(f.getJSONObject(side).toString())
    val acc = f.optJSONObject("accents")?.optJSONObject(side)?.optJSONObject(accent ?: f.optString("accent"))
    if (acc != null) for (k in acc.keys()) o.put(k, acc.getString(k))
    if (name == "catppuccin" && dark) {
        val ladder = CATPPUCCIN_DARK_LADDER[flavor] ?: CATPPUCCIN_DARK_LADDER.getValue("mocha")
        for ((k, v) in ladder) o.put(k, v)
    }
    return tokensOf(o)
}

/** A server-configured custom theme's side, or null if malformed. */
fun customTokens(custom: JSONObject, dark: Boolean): Tokens? {
    val side = custom.optJSONObject(if (dark) "dark" else "light") ?: return null
    return runCatching { tokensOf(side) }.getOrNull()
}

/** Catppuccin Mocha with mauve-on-crust primary, the default before the files are read (previews, tests). */
val MOCHA = Tokens(mapOf(
    "surface" to 0xFF1E1E2E, "surface-low" to 0xFF181825, "surface-lowest" to 0xFF11111B, "container" to 0xFF242535,
    "container-high" to 0xFF2B2B3D, "container-highest" to 0xFF313244, "primary" to 0xFFCBA6F7, "on-primary" to 0xFF11111B,
    "primary-container" to 0xFF3D3552, "on-primary-container" to 0xFFECDCFF, "inverse-primary" to 0xFF7028D9, "tint" to 0xFF2A2633,
    "tonal" to 0xFF35384D, "on-tonal" to 0xFFDFE3FF, "ok" to 0xFFA6E3A1, "warn" to 0xFFFAB387, "error" to 0xFFF38BA8,
    "text" to 0xFFCDD6F4, "text-2" to 0xFFBAC2DE, "text-3" to 0xFFA6ADC8, "outline" to 0xFF6C7086,
    "warn-container" to 0xFF45393E, "on-warn-container" to 0xFFFFDCC4, "ok-container" to 0xFF364142, "on-ok-container" to 0xFFC8F3C3,
    "error-container" to 0xFF45293A, "on-error-container" to 0xFFFFD0DC, "on-warn" to 0xFF3B2313,
).mapValues { Color(it.value) }, listOf(0xFF89B4FA, 0xFFA6E3A1, 0xFF94E2D5, 0xFFCBA6F7, 0xFFF5C2E7, 0xFFB4BEFE, 0xFFF9E2AF, 0xFF74C7EC,
    0xFFEBA0AC, 0xFFFAB387).map { Color(it) })

val LocalTokens = staticCompositionLocalOf { MOCHA }
