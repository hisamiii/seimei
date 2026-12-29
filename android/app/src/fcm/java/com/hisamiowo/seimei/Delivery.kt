package com.hisamiowo.seimei

import android.content.Context
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage

/**
 * Notifications through Firebase Cloud Messaging, configured at build time (none means no notifications).
 */
object Delivery {
    val available
        get() = FcmCore.available(BuildConfig.FCM_APP)

    const val FOSS = false

    fun pushApps(ctx: Context): List<String> = emptyList()

    fun current(ctx: Context): String? = null

    fun label(ctx: Context, pkg: String?) = pkg ?: "none"

    fun pick(ctx: Context, pkg: String) {}

    fun route(ctx: Context, prefs: Prefs) = Route("Through Firebase", "", true)

    fun start(ctx: Context) =
        FcmCore.start(
            ctx,
            BuildConfig.FCM_APP,
            BuildConfig.FCM_KEY,
            BuildConfig.FCM_PROJECT,
            BuildConfig.FCM_SENDER,
        )

    suspend fun register(ctx: Context, api: Api, prefs: Prefs) =
        FcmCore.register(ctx, api, prefs, BuildConfig.FCM_APP)

    fun forget(ctx: Context, prefs: Prefs) {}
}

class Notify : FirebaseMessagingService() {
    override fun onNewToken(token: String) {
        // Sent to the server at the next login; the token alone opens nothing.
        Prefs(this).pushToken = token
    }

    override fun onMessageReceived(msg: RemoteMessage) = Push.show(this, msg.data)
}
