package com.hisamiowo.seimei

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log
import java.io.IOException
import kotlin.coroutines.resume
import kotlinx.coroutines.*
import org.json.JSONObject
import org.unifiedpush.android.connector.*
import org.unifiedpush.android.connector.data.*

/**
 * Notifications without Google: a UnifiedPush app gives an endpoint, else the background connection
 * (Listen).
 */
object Delivery {
    const val available = true
    const val FOSS = true
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    @Volatile private var api: Api? = null

    fun pushApps(ctx: Context): List<String> = UnifiedPush.getDistributors(ctx)

    fun current(ctx: Context): String? =
        UnifiedPush.getAckDistributor(ctx)
            ?: UnifiedPush.getSavedDistributor(ctx)
            ?: pushApps(ctx).firstOrNull()

    fun label(ctx: Context, pkg: String?): String =
        pkg?.let { p ->
            val pm = ctx.packageManager
            runCatching { pm.getApplicationLabel(pm.getApplicationInfo(p, 0)).toString() }
                .getOrDefault(p)
        } ?: "none"

    fun pick(ctx: Context, pkg: String) {
        if (pkg == current(ctx)) return
        UnifiedPush.unregister(ctx, INSTANCE_DEFAULT)
        UnifiedPush.saveDistributor(ctx, pkg)
    }

    fun route(ctx: Context, prefs: Prefs): Route {
        val app = current(ctx)
        return when {
            app != null ->
                label(ctx, app).let { Route("Through $it", "End-to-end encrypted", true) }
            prefs.listen ->
                Route(
                    "Using background connection",
                    "${Push.brand(ctx)} keeps its own connection open. Installing a push app saves battery.",
                    false,
                )
            else ->
                Route(
                    "Notifications off",
                    "Install a push app, or enable the background connection.",
                    false,
                )
        }
    }

    fun start(ctx: Context) {
        if (listening(ctx)) Listen.start(ctx)
    }

    fun listening(ctx: Context): Boolean {
        val prefs = Prefs(ctx)
        return prefs.listen &&
            prefs.listenSecret != null &&
            prefs.device != null &&
            pushApps(ctx).isEmpty()
    }

    suspend fun register(ctx: Context, api: Api, prefs: Prefs) {
        this.api = api
        if (pushApps(ctx).isNotEmpty()) {
            Listen.stop(ctx)
            prefs.listenSecret = null
            prefs.upEndpoint?.let { send(api, it) }
            val vapid = api.get("api/devices/push").str("vapid").ifEmpty { null }
            withContext(Dispatchers.Main) {
                val ok = suspendCancellableCoroutine { c ->
                    UnifiedPush.tryUseCurrentOrDefaultDistributor(ctx) { c.resume(it) }
                }
                if (!ok) UnifiedPush.saveDistributor(ctx, pushApps(ctx).first())
                UnifiedPush.register(ctx, INSTANCE_DEFAULT, "seimei", vapid)
            }
        } else if (prefs.listen) {
            prefs.upEndpoint = null
            prefs.listenSecret =
                api.post("api/devices/push", JSONObject().put("ws", true)).str("ws")
            Listen.start(ctx)
        } else {
            Listen.stop(ctx)
            prefs.listenSecret = null
            prefs.upEndpoint = null
            api.post("api/devices/push", JSONObject())
        }
    }

    private suspend fun send(api: Api, endpoint: String) {
        api.post("api/devices/push", JSONObject().put("up", JSONObject(endpoint)))
    }

    fun endpoint(ctx: Context, endpoint: String) {
        Prefs(ctx).upEndpoint = endpoint
        val api = api ?: return
        scope.launch {
            try {
                send(api, endpoint)
            } catch (e: IOException) {
                Log.w("seimei", "could not hand the server the push endpoint: $e")
            }
        }
    }

    fun forget(ctx: Context, prefs: Prefs) {
        api = null
        Listen.stop(ctx)
        prefs.listenSecret = null
        prefs.upEndpoint = null
        if (pushApps(ctx).isNotEmpty()) UnifiedPush.unregister(ctx, INSTANCE_DEFAULT)
    }
}

/**
 * The push app's side: endpoints and messages (decrypted by the connector with this phone's Web
 * Push keys).
 */
class UpService : PushService() {
    override fun onNewEndpoint(endpoint: PushEndpoint, instance: String) {
        val keys =
            endpoint.pubKeySet
                ?: run {
                    Log.w("seimei", "the push app gave an endpoint without keys")
                    return
                }
        Delivery.endpoint(
            this,
            JSONObject()
                .put("endpoint", endpoint.url)
                .put("p256dh", keys.pubKey)
                .put("auth", keys.auth)
                .toString(),
        )
    }

    override fun onMessage(message: PushMessage, instance: String) {
        if (!message.decrypted) {
            Log.w("seimei", "dropped a push that was not encrypted for this phone")
            return
        }
        val json = JSONObject(String(message.content))
        Push.show(this, json.keys().asSequence().associateWith { json.str(it) })
    }

    override fun onRegistrationFailed(reason: FailedReason, instance: String) {
        Log.w("seimei", "push app registration failed: $reason")
        Prefs(this).upEndpoint = null
    }

    override fun onUnregistered(instance: String) {
        Prefs(this).upEndpoint = null
    }
}

/** After a reboot or an update, the background connection comes back on its own. */
class Boot : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        if (
            intent.action in
                setOf(Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED) &&
                Delivery.listening(ctx)
        )
            Listen.start(ctx)
    }
}
