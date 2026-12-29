package com.hisamiowo.seimei

import android.app.Notification
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.IBinder
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/** Shared voice-call host state for phone and Wear OS foreground services. */
open class CallServiceHost(
    private val serviceClass: Class<out BaseCallService>,
    private val soft: Boolean = false,
    private val trackLevels: Boolean = true,
) : VoiceCall.Host {
    companion object {
        const val ID = 9
        const val MUTE = "mute"
        const val HANG_UP = "hang-up"
    }

    /** The call that runs now, if any. */
    var call by mutableStateOf<VoiceCall?>(null)
        private set

    /** What the call has to tell the user, for the app to show once. */
    var told by mutableStateOf<String?>(null)
    private var app: Context? = null

    /** Starts a call: the microphone first, then the foreground service. */
    protected fun startWith(ctx: Context, api: Api, speed: Double?, echo: Double?): Boolean {
        if (call != null) return true
        val c = VoiceCall(ctx.applicationContext, api, speed, Barge.learned(echo), this, soft = soft)
        c.trackLevels = trackLevels
        if (!c.start()) {
            told = "Couldn't open the microphone"
            return false
        }
        app = ctx.applicationContext
        call = c
        ctx.startForegroundService(Intent(ctx, serviceClass))
        return true
    }

    override fun tell(text: String) {
        told = text
    }

    override fun ended(call: VoiceCall, why: String) {
        if (this.call !== call) return
        // Cleared first so UI never outlives its call; the service observes null and calls stopSelf().
        this.call = null
        if (why.isNotEmpty()) told = why
        app?.let { saveEcho(it, call.echo) }
    }

    protected open fun saveEcho(ctx: Context, echo: Double) {}
}

/** Shared foreground service lifecycle for active voice calls. */
abstract class BaseCallService : Service() {
    protected abstract val host: CallServiceHost
    protected abstract val foregroundTypes: Int

    private val scope = MainScope()
    protected val since = System.currentTimeMillis()
    private var foreground = false

    protected open fun onCreateChannel(nm: NotificationManager) {}
    protected abstract fun notice(): Notification

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        val nm = getSystemService(NotificationManager::class.java)
        onCreateChannel(nm)
        scope.launch {
            snapshotFlow { host.call?.let { it.label to it.muted } }.collect {
                if (it != null) nm.notify(CallServiceHost.ID, notice())
                else if (foreground) stopSelf()
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // Foreground first, every time: a service started for the foreground must say so even when the call is already over.
        startForeground(CallServiceHost.ID, notice(), foregroundTypes)
        foreground = true
        when (intent?.action) {
            CallServiceHost.MUTE -> host.call?.toggleMute()
            CallServiceHost.HANG_UP -> host.call?.hangUp()
        }
        if (host.call == null) stopSelf()
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }
}
