package com.hisamiowo.seimei

import android.app.*
import android.content.*
import android.content.pm.ServiceInfo
import androidx.core.app.NotificationCompat
import androidx.wear.ongoing.*
import com.hisamiowo.seimei.shared.R

class CallService : BaseCallService() {
    companion object : CallServiceHost(CallService::class.java, soft = true, trackLevels = false) {
        fun start(ctx: Context, api: Api, speed: Double?): Boolean =
            startWith(ctx, api, speed, Prefs(ctx).voiceEcho)

        override fun saveEcho(ctx: Context, echo: Double) {
            Prefs(ctx).voiceEcho = echo
        }
    }

    override val host: CallServiceHost
        get() = Companion

    override val foregroundTypes: Int
        get() =
            ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE or
                ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK

    override fun onCreateChannel(nm: NotificationManager) {
        nm.createNotificationChannel(
            NotificationChannel("call", "Voice call", NotificationManager.IMPORTANCE_LOW)
        )
    }

    override fun notice(): Notification {
        val open =
            PendingIntent.getActivity(
                this,
                0,
                Intent(this, MainActivity::class.java).setAction(MainActivity.CALL),
                PendingIntent.FLAG_IMMUTABLE,
            )
        val b =
            NotificationCompat.Builder(this, "call")
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle(CallNotice.TITLE)
                .setContentText(call?.label ?: "")
                .setContentIntent(open)
                .setOngoing(true)
                .setCategory(NotificationCompat.CATEGORY_CALL)
                .setWhen(since)
                .setShowWhen(true)
                .setUsesChronometer(true)
        CallNotice.actions(call?.muted == true).forEachIndexed { i, (label, what) ->
            b.addAction(
                NotificationCompat.Action(
                    R.drawable.ic_notify,
                    label,
                    PendingIntent.getService(
                        this,
                        i + 1,
                        Intent(this, CallService::class.java).setAction(what),
                        PendingIntent.FLAG_IMMUTABLE,
                    ),
                )
            )
        }
        OngoingActivity.Builder(this, CallServiceHost.ID, b)
            .setStaticIcon(R.drawable.ic_notify)
            .setTouchIntent(open)
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setStatus(
                Status.Builder()
                    .addTemplate("#time#")
                    .addPart("time", Status.StopwatchPart(since))
                    .build()
            )
            .build()
            .apply(this)
        return b.build()
    }
}
