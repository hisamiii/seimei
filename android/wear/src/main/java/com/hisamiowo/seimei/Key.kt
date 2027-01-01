package com.hisamiowo.seimei

import android.content.Context
import com.hisamiowo.seimei.wear.BuildConfig

/** What the watch remembers between launches. The login token is never stored. */
class Prefs(ctx: Context) : BasePrefs(ctx, BuildConfig.SERVER) {
  override val allowMaterialYou = false

  var wakeups: Boolean
    get() = p.getBoolean("wakeups", true)
    set(v) = p.edit().putBoolean("wakeups", v).apply()
}

/** The watch's identity: the shared device key, unlocked-device-only (a watch has no fingerprint). */
object WatchKey {
  fun exists() = DeviceKey.exists()

  fun delete() = DeviceKey.delete()

  fun create(): String = DeviceKey.create(null)

  fun sign(nonce: String): String = DeviceKey.sign(nonce)
}
