package com.hisamiowo.seimei

import androidx.compose.ui.graphics.toArgb
import androidx.concurrent.futures.CallbackToFutureAdapter
import androidx.wear.protolayout.ActionBuilders
import androidx.wear.protolayout.ColorBuilders.argb
import androidx.wear.protolayout.DimensionBuilders.dp
import androidx.wear.protolayout.DimensionBuilders.expand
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
  override fun onTileRequest(requestParams: RequestBuilders.TileRequest): ListenableFuture<TileBuilders.Tile> {
    if (requestParams.currentState.lastClickableId == TOGGLE) {
      if (Caffeine.on) Caffeine.stop(this) else Caffeine.start(this, Caffeine.minutes(this))
    }
    val on = Caffeine.on
    val tk =
      runCatching {
          val p = Prefs(this)
          resolveTheme(this, p.theme, true, custom = p.customTheme)
        }
        .getOrElse { MOCHA }
    val large = requestParams.deviceConfiguration.screenWidthDp >= 225
    val buttonSize = if (large) 112f else 96f
    val button =
      LayoutElementBuilders.Box.Builder()
        .setWidth(dp(buttonSize))
        .setHeight(dp(buttonSize))
        .setHorizontalAlignment(LayoutElementBuilders.HORIZONTAL_ALIGN_CENTER)
        .setVerticalAlignment(LayoutElementBuilders.VERTICAL_ALIGN_CENTER)
        .setModifiers(mods(bg(if (on) tk.warn.toArgb() else tk.containerHigh.toArgb(), buttonSize / 2f), TOGGLE))
        .addContent(
          text(
            if (on) "${Caffeine.minutesLeft()} min" else "Off", 20f,
            if (on) tk.onWarn.toArgb() else tk.text.toArgb(), LayoutElementBuilders.FONT_WEIGHT_MEDIUM
          )
        )
        .build()
    val content =
      LayoutElementBuilders.Column.Builder()
        .setHorizontalAlignment(LayoutElementBuilders.HORIZONTAL_ALIGN_CENTER)
        .addContent(text("Caffeine", 14f, tk.text2.toArgb(), LayoutElementBuilders.FONT_WEIGHT_MEDIUM))
        .addContent(LayoutElementBuilders.Spacer.Builder().setHeight(dp(6f)).build())
        .addContent(button)
        .addContent(LayoutElementBuilders.Spacer.Builder().setHeight(dp(6f)).build())
        .addContent(text(if (on) "Tap to turn off" else "Tap for ${Caffeine.minutes(this)} min", 12f,
          tk.text2.toArgb()
        )
        )
        .build()
    val layout =
      LayoutElementBuilders.Box.Builder()
        .setWidth(expand())
        .setHeight(expand())
        .setHorizontalAlignment(LayoutElementBuilders.HORIZONTAL_ALIGN_CENTER)
        .setVerticalAlignment(LayoutElementBuilders.VERTICAL_ALIGN_CENTER)
        .setModifiers(mods(bg(android.graphics.Color.BLACK), pad = 16f))
        .addContent(content)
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
  override fun onTileResourcesRequest(requestParams: RequestBuilders.ResourcesRequest
  ): ListenableFuture<ResourceBuilders.Resources> =
    done(ResourceBuilders.Resources.Builder().setVersion(RESOURCES).build())

  private fun bg(color: Int, corner: Float? = null) =
    ModifiersBuilders.Background.Builder()
      .setColor(argb(color))
      .apply { if (corner != null) setCorner(ModifiersBuilders.Corner.Builder().setRadius(dp(corner)).build()) }
      .build()

  private fun mods(bg: ModifiersBuilders.Background, click: String? = null, pad: Float? = null) =
    ModifiersBuilders.Modifiers.Builder()
      .setBackground(bg)
      .apply {
        if (pad != null)
          setPadding(ModifiersBuilders.Padding.Builder().setAll(dp(pad)).build())
        if (click != null)
          setClickable(
            ModifiersBuilders.Clickable.Builder()
              .setId(click)
              .setOnClick(ActionBuilders.LoadAction.Builder().build())
              .build()
          )
      }
      .build()

  private fun text(s: String, size: Float, color: Int,
    weight: Int = LayoutElementBuilders.FONT_WEIGHT_NORMAL
  ) =
    LayoutElementBuilders.Text.Builder()
      .setText(s)
      .setFontStyle(
        LayoutElementBuilders.FontStyle.Builder().setSize(sp(size)).setColor(argb(color)).setWeight(weight).build()
      )
      .setMultilineAlignment(LayoutElementBuilders.TEXT_ALIGN_CENTER)
      .build()

  private fun <T : Any> done(value: T): ListenableFuture<T> = CallbackToFutureAdapter.getFuture { it.set(value) }

  private companion object {
    const val TOGGLE = "toggle"
    const val RESOURCES = "1"
  }
}
