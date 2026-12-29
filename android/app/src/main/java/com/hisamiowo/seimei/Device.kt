package com.hisamiowo.seimei

import android.content.Context

/** What the app remembers between launches. The login token is never stored. */
class Prefs(ctx: Context) : BasePrefs(ctx, BuildConfig.SERVER) {
    /**
     * What unlocks the device key. Pairings from before this setting kept a boolean: true for the fingerprint.
     */
    var keyGuard: KeyGuard
        get() = KeyGuard.of(str("keyGuard"), p.getBoolean("keyAuth", true))
        set(v) = p.edit().putString("keyGuard", v.pref).remove("keyAuth").apply()

    var seedSent: String?
        get() = str("seedSent")
        set(v) = put("seedSent", v)

    var upEndpoint: String?
        get() = str("upEndpoint")
        set(v) = put("upEndpoint", v)

    var listenSecret: String?
        get() = str("listenSecret")
        set(v) = put("listenSecret", v)

    var listen: Boolean
        get() = p.getBoolean("listen", true)
        set(v) = p.edit().putBoolean("listen", v).apply()

    var askedNotifications: Boolean
        get() = p.getBoolean("askedNotifications", false)
        set(v) = p.edit().putBoolean("askedNotifications", v).apply()

    /** server file id -> the copy saved in Downloads, so a second tap opens it. */
    var saved: String
        get() = str("saved", "{}")
        set(v) = put("saved", v)

    /** Task board sections opened or shut by hand: project name -> open. */
    var boardOpen: String
        get() = str("boardOpen", "{}")
        set(v) = put("boardOpen", v)
}
