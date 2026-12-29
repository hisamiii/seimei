package com.hisamiowo.seimei

import android.content.Context
import org.json.JSONObject

/** Themes offered in the phone's picker: the shared ones plus pure-black OLED. */
val APP_THEMES = THEMES + "oled"

fun appAvailableThemes(custom: JSONObject?): List<String> =
    if (custom != null) listOf(CUSTOM_THEME) + APP_THEMES else APP_THEMES

fun themeTokens(
    ctx: Context,
    name: String,
    dark: Boolean,
    accent: String?,
    custom: JSONObject? = null,
    flavor: String = "mocha",
): Tokens = resolveTheme(ctx, name, dark, accent, custom, flavor, materialYou = true)

/** Active theme primary ARGB for system notifications outside Compose. */
fun notificationAccent(ctx: Context): Int = notificationAccent(ctx, Prefs(ctx))
