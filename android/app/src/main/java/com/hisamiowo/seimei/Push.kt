package com.hisamiowo.seimei

import android.app.*
import android.content.*
import android.graphics.drawable.Icon
import android.os.Build
import com.hisamiowo.seimei.shared.R
import java.io.IOException
import kotlinx.coroutines.*
import org.json.JSONObject

class SeimeiApp : Application() {
    override fun onCreate() {
        super.onCreate()
        Push.start(this)
    }
}

private fun action(ctx: Context, label: String, pi: PendingIntent, auth: Boolean = true) =
    Notification.Action.Builder(Icon.createWithResource(ctx, R.drawable.ic_notify), label, pi)
        .apply { if (auth) setAuthenticationRequired(true) }

private fun broadcast(
    ctx: Context,
    code: Int,
    intent: Intent,
    mutable: Boolean = false,
): PendingIntent =
    PendingIntent.getBroadcast(
        ctx,
        code,
        intent,
        (if (mutable) PendingIntent.FLAG_MUTABLE else PendingIntent.FLAG_IMMUTABLE) or
            PendingIntent.FLAG_UPDATE_CURRENT,
    )

object Push {
    val CHANNELS =
        listOf(
            Triple("approval", "Approvals", NotificationManager.IMPORTANCE_HIGH),
            Triple("listen", "Background connection", NotificationManager.IMPORTANCE_MIN),
            Triple("quiet", "Quiet pings", NotificationManager.IMPORTANCE_LOW),
            Triple("ping", "Pings", NotificationManager.IMPORTANCE_DEFAULT),
            Triple("urgent", "Urgent", NotificationManager.IMPORTANCE_HIGH),
            Triple("call", "Voice calls", NotificationManager.IMPORTANCE_LOW),
        )

    fun brand(ctx: Context): String = Prefs(ctx).brand

    fun about(brand: String): Map<String, String> =
        mapOf(
            "approval" to "Tool and action approval requests",
            "quiet" to "Silent notifications",
            "ping" to "Messages from $brand",
            "urgent" to "Urgent alerts",
            "listen" to "Active while $brand maintains a background connection",
            "call" to "Active during voice calls, with mute and hang up controls",
        )

    @Volatile var visible = false
    @Volatile var onChat = true
    @Volatile var live: Api? = null
    @Volatile var lockAt = Long.MAX_VALUE

    fun session(): Api? = live?.takeIf { System.currentTimeMillis() < lockAt }

    fun syncChannels(ctx: Context) {
        val nm = ctx.getSystemService(NotificationManager::class.java)
        val desc = about(brand(ctx))
        for ((id, name, importance) in CHANNELS) nm.createNotificationChannel(
            NotificationChannel(id, name, importance).apply { description = desc[id] }
        )
    }

    fun start(ctx: Context) {
        syncChannels(ctx)
        Delivery.start(ctx)
    }

    fun clear(ctx: Context) = ctx.getSystemService(NotificationManager::class.java).cancelAll()

    fun cancel(ctx: Context, tag: String) =
        ctx.getSystemService(NotificationManager::class.java).cancel(tag, 0)

    fun show(ctx: Context, d: Map<String, String>) {
        val nm = ctx.getSystemService(NotificationManager::class.java)
        val kind =
            NotificationCore.kind(d, CHANNELS.map { it.first }.toSet())?.let {
                if (it == "listen" || it == "call") "ping" else it
            } ?: return
        val tag = d["tag"] ?: kind
        if (d["cancel"] == "1") return nm.cancel(tag, 0)
        if (!NotificationCore.shouldShow(d, visible, onChat, tag)) return
        val open =
            PendingIntent.getActivity(
                ctx,
                tag.hashCode(),
                Intent(ctx, MainActivity::class.java)
                    .putExtra("tab", d["tab"] ?: "chat")
                    .putExtra("event", d["event"])
                    .putExtra("thread", d["thread"])
                    .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
        val brand = brand(ctx)
        val title = d["title"].orEmpty().ifEmpty { brand }
        val body: CharSequence =
            d["body"].orEmpty().let {
                if (kind != "approval" || d["plain"] == "1") it
                else
                    android.text.SpannableString(it).apply {
                        setSpan(android.text.style.TypefaceSpan("monospace"), 0, length, 0)
                    }
            }
        val color = accent(ctx)
        val public = NotificationCore.publicVersion(ctx, kind, brand, color)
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
                .setPublicVersion(public)
        val aid = d["aid"]
        val unlocked = Build.VERSION.SDK_INT >= 31 && session() != null
        if (aid != null && unlocked) {
            val perm = d["perm"] == "1"
            val acts =
                listOfNotNull(
                    Triple(false, "Deny", if (perm) "deny" else null),
                    Triple(true, "Allow", if (perm) "once" else null),
                    d["always"]?.let { Triple(true, "Always allow", it) },
                )
            for ((approve, label, option) in acts) {
                val pi =
                    broadcast(
                        ctx,
                        (aid + label).hashCode(),
                        Intent(ctx, Decide::class.java)
                            .putExtra("aid", aid)
                            .putExtra("approve", approve)
                            .putExtra("option", option),
                    )
                n.addAction(action(ctx, label, pi).build())
            }
            if (d["always"] == null) {
                val plan = d["plan"] == "1"
                val input =
                    RemoteInput.Builder(Decide.NOTE)
                        .setLabel(if (plan) "What to change in the plan" else "Note for the agent")
                        .build()
                val pi =
                    broadcast(
                        ctx,
                        (aid + "note").hashCode(),
                        Intent(ctx, Decide::class.java)
                            .putExtra("aid", aid)
                            .putExtra("approve", false)
                            .putExtra("option", if (perm) "deny" else null),
                        mutable = true,
                    )
                n.addAction(
                    action(ctx, if (plan) "Keep planning" else "Deny with note", pi)
                        .addRemoteInput(input)
                        .setAllowGeneratedReplies(false)
                        .build()
                )
            }
        }
        val thread = d["thread"]?.takeIf { tag.startsWith("thread:") }
        if ((tag == "reply" || thread != null) && unlocked) {
            val input =
                RemoteInput.Builder(Reply.KEY)
                    .setLabel(if (thread != null) "Reply to $title" else "Reply to $brand")
                    .build()
            val pi =
                broadcast(
                    ctx,
                    tag.hashCode(),
                    Intent(ctx, Reply::class.java).putExtra("thread", thread).putExtra("tag", tag),
                    mutable = true,
                )
            n.addAction(
                action(ctx, "Reply", pi)
                    .addRemoteInput(input)
                    .setAllowGeneratedReplies(false)
                    .build()
            )
            n.addAction(action(ctx, "Open", open, auth = false).build())
        }
        nm.notify(tag, 0, n.build())
        if (d["group"] != null) summary(ctx, d["group"]!!, kind)
    }

    private fun summary(ctx: Context, group: String, kind: String) {
        val nm = ctx.getSystemService(NotificationManager::class.java)
        val n = nm.activeNotifications.count { it.notification.group == group && it.tag != group }
        if (n < 2) return nm.cancel(group, 0)
        val title = if (group == "approvals") "$n approvals" else "$n from ${brand(ctx)}"
        nm.notify(
            group,
            0,
            Notification.Builder(ctx, kind)
                .setSmallIcon(R.drawable.ic_notify)
                .setColor(accent(ctx))
                .setContentTitle(title)
                .setGroup(group)
                .setGroupSummary(true)
                .setOnlyAlertOnce(true)
                .setAutoCancel(true)
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .build(),
        )
    }

    fun openToAnswer(ctx: Context, aid: String, title: String, body: String) =
        show(
            ctx,
            mapOf(
                "kind" to "approval",
                "tag" to "approval:$aid",
                "group" to "approvals",
                "title" to title,
                "body" to body,
                "tab" to "chat",
            ),
        )

    fun settled(ctx: Context, aid: String) {
        ctx.getSystemService(NotificationManager::class.java).cancel("approval:$aid", 0)
        summary(ctx, "approvals", "approval")
    }

    fun accent(ctx: Context): Int = notificationAccent(ctx)
}

class Decide : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        val aid = intent.getStringExtra("aid") ?: return
        val approve = intent.getBooleanExtra("approve", false)
        val api =
            Push.session()
                ?: return Push.openToAnswer(
                    ctx,
                    aid,
                    "Couldn't send your answer",
                    "The app is locked. Tap to answer",
                )
        val body = JSONObject().put("decision", if (approve) "approve" else "deny")
        intent.getStringExtra("option")?.let { body.put("option", it) }
        RemoteInput.getResultsFromIntent(intent)
            ?.getCharSequence(NOTE)
            ?.toString()
            ?.trim()
            ?.takeIf { it.isNotEmpty() }
            ?.let { body.put("note", it) }
        val done = goAsync()
        CoroutineScope(Dispatchers.IO).launch {
            try {
                api.post("api/approvals/$aid", body)
                Push.settled(ctx, aid)
            } catch (e: HttpError) {
                if (e.code == 409) Push.settled(ctx, aid)
                else Push.openToAnswer(ctx, aid, "Couldn't send your answer", "Tap to try again")
            } catch (e: IOException) {
                Push.openToAnswer(
                    ctx,
                    aid,
                    "Couldn't send your answer",
                    "Couldn't reach the server. Tap to answer",
                )
            } finally {
                done.finish()
            }
        }
    }

    companion object {
        const val NOTE = "note"
    }
}

class Reply : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        val text =
            RemoteInput.getResultsFromIntent(intent)
                ?.getCharSequence(KEY)
                ?.toString()
                ?.trim()
                .orEmpty()
        if (text.isEmpty()) return
        val api = Push.session()
        val thread = intent.getStringExtra("thread")
        val tag = intent.getStringExtra("tag") ?: "reply"
        val done = goAsync()
        CoroutineScope(Dispatchers.IO).launch {
            val sent =
                try {
                    if (thread != null)
                        api?.post("api/threads/$thread/send", JSONObject().put("text", text)) !=
                            null
                    else
                        api?.post(
                            "api/send",
                            JSONObject()
                                .put("text", text)
                                .put("cid", java.util.UUID.randomUUID().toString())
                                .put("images", org.json.JSONArray()),
                        ) != null
                } catch (e: IOException) {
                    false
                }
            val nm = ctx.getSystemService(NotificationManager::class.java)
            nm.notify(
                tag,
                0,
                Notification.Builder(ctx, "ping")
                    .setSmallIcon(R.drawable.ic_notify)
                    .setColor(Push.accent(ctx))
                    .setContentTitle(if (sent) "Sent" else "Couldn't send")
                    .setContentText(text)
                    .setStyle(Notification.BigTextStyle().bigText(text))
                    .setOnlyAlertOnce(true)
                    .setAutoCancel(true)
                    .setTimeoutAfter(if (sent) 8_000 else 0)
                    .setVisibility(Notification.VISIBILITY_PRIVATE)
                    .build(),
            )
            done.finish()
        }
    }

    companion object {
        const val KEY = "reply"
    }
}
