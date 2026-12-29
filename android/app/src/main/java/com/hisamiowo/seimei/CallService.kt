package com.hisamiowo.seimei

import android.app.Notification
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import com.hisamiowo.seimei.shared.R

/**
 * The voice call's foreground service: a microphone service, so the call goes on with the screen off and the app out of sight.
 */
class CallService : BaseCallService() {
    companion object : CallServiceHost(CallService::class.java) {
        fun start(ctx: Context, api: Api, speed: Double?): Boolean =
            startWith(ctx, api, speed, Prefs(ctx).voiceEcho)

        override fun saveEcho(ctx: Context, echo: Double) {
            Prefs(ctx).voiceEcho = echo
        }
    }

    override val host: CallServiceHost
        get() = Companion

    override val foregroundTypes: Int
        get() = ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE

    override fun notice(): Notification {
        val c = call
        val open =
            PendingIntent.getActivity(
                this,
                0,
                Intent(this, MainActivity::class.java),
                PendingIntent.FLAG_IMMUTABLE,
            )
        fun action(label: String, what: String, code: Int) =
            Notification.Action.Builder(
                    Icon.createWithResource(this, R.drawable.ic_notify),
                    label,
                    PendingIntent.getService(
                        this,
                        code,
                        Intent(this, CallService::class.java).setAction(what),
                        PendingIntent.FLAG_IMMUTABLE,
                    ),
                )
                .build()
        return Notification.Builder(this, "call")
            .setSmallIcon(R.drawable.ic_notify)
            .setColor(Push.accent(this))
            .setContentTitle(CallNotice.TITLE)
            .setContentText(c?.label ?: "")
            .setContentIntent(open)
            .setOngoing(true)
            .setCategory(Notification.CATEGORY_CALL)
            .setWhen(since)
            .setShowWhen(true)
            .setUsesChronometer(true)
            .apply {
                for ((label, what) in CallNotice.actions(c?.muted == true)) addAction(
                    action(label, what, if (what == CallServiceHost.MUTE) 1 else 2)
                )
            }
            .build()
    }
}
