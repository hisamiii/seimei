package com.hisamiowo.seimei

import android.app.*
import android.content.*
import android.graphics.drawable.Icon
import androidx.compose.ui.graphics.toArgb
import com.google.firebase.messaging.*
import com.hisamiowo.seimei.shared.R
import com.hisamiowo.seimei.wear.BuildConfig
import kotlinx.coroutines.*
import org.json.JSONObject

class WearApp : Application() {
    override fun onCreate() {
        super.onCreate()
        Notify.start(this)
        Caffeine.restore(this)
    }
}

/**
 * Notifications through Firebase, as the phone app's fcm build gets them; Wear OS has Google Play services.
 */
object Notify {
    private val CHANNELS =
        listOf(
            Triple("approval", "Approvals", NotificationManager.IMPORTANCE_HIGH),
            Triple("quiet", "Quiet pings", NotificationManager.IMPORTANCE_LOW),
            Triple("ping", "Pings", NotificationManager.IMPORTANCE_DEFAULT),
            Triple("urgent", "Urgent", NotificationManager.IMPORTANCE_HIGH),
        )
    val available
        get() = FcmCore.available(BuildConfig.FCM_APP)

    @Volatile var visible = false
    @Volatile var onChat = true

    fun start(ctx: Context) {
        val nm = ctx.getSystemService(NotificationManager::class.java)
        for ((id, name, importance) in CHANNELS) nm.createNotificationChannel(
            NotificationChannel(id, name, importance)
        )
        FcmCore.start(
            ctx,
            BuildConfig.FCM_APP,
            BuildConfig.FCM_KEY,
            BuildConfig.FCM_PROJECT,
            BuildConfig.FCM_SENDER,
        )
    }

    suspend fun register(ctx: Context, api: Api, prefs: Prefs) =
        FcmCore.register(ctx, api, prefs, BuildConfig.FCM_APP)

    fun clear(ctx: Context) = ctx.getSystemService(NotificationManager::class.java).cancelAll()

    fun settled(ctx: Context, aid: String) =
        ctx.getSystemService(NotificationManager::class.java).cancel("approval:$aid", 0)

    /**
     * One of the server's data messages as a notification: one per tag, replaced by later ones, withdrawn on cancel.
     */
    fun show(ctx: Context, d: Map<String, String>) {
        val nm = ctx.getSystemService(NotificationManager::class.java)
        val kind = NotificationCore.kind(d, CHANNELS.map { it.first }.toSet()) ?: return
        val tag = d["tag"] ?: kind
        if (d["cancel"] == "1") return nm.cancel(tag, 0)
        if (!NotificationCore.shouldShow(d, visible, onChat, tag)) return
        val open =
            PendingIntent.getActivity(
                ctx,
                tag.hashCode(),
                Intent(ctx, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
        val body = d["body"].orEmpty()
        val brand = Prefs(ctx).brand
        val title = d["title"].orEmpty().ifEmpty { brand }
        val color = accent(ctx)
        val n =
            NotificationCore.builder(
                    ctx,
                    kind,
                    tag,
                    title,
                    body,
                    open,
                    color,
                    d["alert"] == "1",
                    d["group"],
                )
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(NotificationCore.publicVersion(ctx, kind, brand, color))
        val aid = d["aid"]
        if (aid != null) {
            val perm = d["perm"] == "1"
            for ((approve, label) in listOf(false to "Deny", true to "Allow")) {
                val pi =
                    PendingIntent.getBroadcast(
                        ctx,
                        (aid + label).hashCode(),
                        Intent(ctx, Decide::class.java)
                            .putExtra("aid", aid)
                            .putExtra("approve", approve)
                            .putExtra(
                                "option",
                                if (!perm) null else if (approve) "once" else "deny",
                            ),
                        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                    )
                n.addAction(
                    Notification.Action.Builder(
                            Icon.createWithResource(ctx, R.drawable.ic_notify),
                            label,
                            pi,
                        )
                        .build()
                )
            }
        }
        nm.notify(tag, 0, n.build())
    }

    private fun accent(ctx: Context): Int = runCatching {
        val p = Prefs(ctx)
        resolveTheme(ctx, p.theme, true, custom = p.customTheme, materialYou = false)
            .primary
            .toArgb()
    }
        .getOrElse { MOCHA.primary.toArgb() }
}

class FcmService : FirebaseMessagingService() {
    override fun onNewToken(token: String) {
        Prefs(this).pushToken = token
    }

    override fun onMessageReceived(msg: RemoteMessage) {
        val d = msg.data
        if (d["kind"] == "adb") d["id"]?.let { AdbRelay.wake(this, it) } else Notify.show(this, d)
    }
}

/**
 * Allow or Deny on a card's notification: the watch's key signs in (unlocked only) and settles that one card.
 */
class Decide : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        val aid = intent.getStringExtra("aid") ?: return
        val body =
            JSONObject()
                .put(
                    "decision",
                    if (intent.getBooleanExtra("approve", false)) "approve" else "deny",
                )
        intent.getStringExtra("option")?.let { body.put("option", it) }
        val done = goAsync()
        CoroutineScope(Dispatchers.IO).launch {
            try {
                Session.login(ctx).post("api/approvals/$aid", body)
                Notify.settled(ctx, aid)
            } catch (e: Exception) {
                if (e is HttpError && e.code == 409) Notify.settled(ctx, aid) else again(ctx, aid)
            } finally {
                done.finish()
            }
        }
    }

    private fun again(ctx: Context, aid: String) =
        Notify.show(
            ctx,
            mapOf(
                "kind" to "approval",
                "tag" to "approval:$aid",
                "title" to "Couldn't send your answer",
                "body" to "Tap to answer in ${Prefs(ctx).brand}",
                "test" to "1",
            ),
        )
}
