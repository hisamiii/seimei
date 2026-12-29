package com.hisamiowo.seimei

import androidx.compose.ui.graphics.toArgb
import androidx.concurrent.futures.CallbackToFutureAdapter
import androidx.wear.protolayout.ActionBuilders
import androidx.wear.protolayout.ColorBuilders.argb
import androidx.wear.protolayout.DimensionBuilders.dp
import androidx.wear.protolayout.DimensionBuilders.sp
import androidx.wear.protolayout.LayoutElementBuilders
import androidx.wear.protolayout.ModifiersBuilders
import androidx.wear.protolayout.ResourceBuilders
import androidx.wear.protolayout.TimelineBuilders
import androidx.wear.tiles.RequestBuilders
import androidx.wear.tiles.TileBuilders
import androidx.wear.tiles.TileService
import com.google.common.util.concurrent.ListenableFuture

class CaffeineTile : TileService() {
    override fun onTileRequest(
        requestParams: RequestBuilders.TileRequest
    ): ListenableFuture<TileBuilders.Tile> {
        if (requestParams.currentState.lastClickableId == TOGGLE) {
            if (Caffeine.on) Caffeine.stop(this) else Caffeine.start(this, Caffeine.minutes(this))
        }
        val on = Caffeine.on
        val tk = runCatching {
            val p = Prefs(this)
            resolveTheme(this, p.theme, true, custom = p.customTheme, materialYou = false)
        }
            .getOrElse { MOCHA }
        val button =
            LayoutElementBuilders.Box.Builder()
                .setWidth(dp(96f))
                .setHeight(dp(96f))
                .setModifiers(
                    mods(
                        bg(if (on) tk.warn.toArgb() else tk.containerHigh.toArgb(), 48f),
                        TOGGLE,
                    )
                )
                .addContent(
                    text(
                        if (on) "${Caffeine.minutesLeft()} min" else "Off",
                        20f,
                        if (on) tk.onWarn.toArgb() else tk.text.toArgb(),
                    )
                )
                .build()
        val layout =
            LayoutElementBuilders.Column.Builder()
                .setModifiers(mods(bg(android.graphics.Color.BLACK)))
                .addContent(text("Caffeine", 16f, tk.text2.toArgb()))
                .addContent(button)
                .addContent(
                    text(
                        if (on) "Tap to turn off" else "Tap for ${Caffeine.minutes(this)} min",
                        13f,
                        tk.text2.toArgb(),
                    )
                )
                .build()
        val tile =
            TileBuilders.Tile.Builder()
                .setResourcesVersion(RESOURCES)
                .setFreshnessIntervalMillis(if (on) 60_000L else 0L)
                .setTileTimeline(TimelineBuilders.Timeline.fromLayoutElement(layout))
                .build()
        return done(tile)
    }

    @Deprecated("The tiles library still calls it")
    override fun onTileResourcesRequest(
        requestParams: RequestBuilders.ResourcesRequest
    ): ListenableFuture<ResourceBuilders.Resources> =
        done(ResourceBuilders.Resources.Builder().setVersion(RESOURCES).build())

    private fun bg(color: Int, corner: Float? = null) =
        ModifiersBuilders.Background.Builder()
            .setColor(argb(color))
            .apply {
                if (corner != null)
                    setCorner(ModifiersBuilders.Corner.Builder().setRadius(dp(corner)).build())
            }
            .build()

    private fun mods(bg: ModifiersBuilders.Background, click: String? = null) =
        ModifiersBuilders.Modifiers.Builder()
            .setBackground(bg)
            .apply {
                if (click != null)
                    setClickable(
                        ModifiersBuilders.Clickable.Builder()
                            .setId(click)
                            .setOnClick(ActionBuilders.LoadAction.Builder().build())
                            .build()
                    )
            }
            .build()

    private fun text(s: String, size: Float, color: Int) =
        LayoutElementBuilders.Text.Builder()
            .setText(s)
            .setFontStyle(
                LayoutElementBuilders.FontStyle.Builder()
                    .setSize(sp(size))
                    .setColor(argb(color))
                    .build()
            )
            .build()

    private fun <T : Any> done(value: T): ListenableFuture<T> = CallbackToFutureAdapter.getFuture {
        it.set(value)
    }

    private companion object {
        const val TOGGLE = "toggle"
        const val RESOURCES = "1"
    }
}
