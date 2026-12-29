package com.hisamiowo.seimei

import android.app.Service
import android.content.Intent
import android.os.IBinder
import android.provider.Settings
import android.util.Log

class QuickButton : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val event = intent?.getIntExtra("ACTION_KEY_EVENT", -1) ?: -1
        val count = intent?.getIntExtra("ACTION_KEY_COUNT", 0) ?: 0
        val double =
            Settings.Global.getInt(contentResolver, "setting_action_button_start_method", 0) == 1
        if (if (double) event == MULTI && count == 2 else event == PRESS)
            runCatching {
                startActivity(
                    Intent()
                        .setClassName(this, "com.hisamiowo.seimei.Talk")
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                )
            }
                .onFailure { Log.w("seimei", "quick button: cannot open the call: $it") }
        stopSelf(startId)
        return START_NOT_STICKY
    }

    private companion object {
        const val PRESS = 2
        const val MULTI = 5
    }
}
