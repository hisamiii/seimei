package com.hisamiowo.seimei

import android.app.*
import android.app.Notification.BigTextStyle
import android.app.Notification.CATEGORY_MESSAGE
import android.app.Notification.CATEGORY_REMINDER
import android.content.Context
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricManager.Authenticators.*
import android.hardware.biometrics.BiometricPrompt
import android.hardware.biometrics.BiometricPrompt.*
import android.os.CancellationSignal
import android.security.keystore.*
import android.security.keystore.KeyProperties.*
import com.google.firebase.*
import com.google.firebase.messaging.FirebaseMessaging
import com.hisamiowo.seimei.shared.R
import java.security.*
import java.security.spec.ECGenParameterSpec
import java.util.Base64
import kotlin.coroutines.*
import kotlinx.coroutines.suspendCancellableCoroutine
import org.json.JSONObject

val b64url: Base64.Encoder = Base64.getUrlEncoder().withoutPadding()

enum class KeyGuard(val pref: String, val button: String, val invalidated: String) {
    Fingerprint("fingerprint", "Use fingerprint", "Biometrics changed. Pair this device again."),
    ScreenLock("screen", "Use screen lock", "Screen lock was removed. Pair this device again."),
    Open("open", "Unlock", "Device key is missing. Pair this device again.");

    companion object {
        fun pick(strongBiometric: Boolean, screenLock: Boolean) =
            if (strongBiometric) Fingerprint else if (screenLock) ScreenLock else Open

        fun of(pref: String?, legacyAuth: Boolean) =
            entries.firstOrNull { it.pref == pref } ?: if (legacyAuth) Fingerprint else Open
    }
}

fun keyGuard(ctx: Context): KeyGuard =
    KeyGuard.pick(
        ctx.getSystemService(BiometricManager::class.java).canAuthenticate(BIOMETRIC_STRONG) ==
            BiometricManager.BIOMETRIC_SUCCESS,
        ctx.getSystemService(KeyguardManager::class.java).isDeviceSecure,
    )

const val SCREEN_LOCK_SECONDS = 15

object DeviceKey {
    private const val ALIAS = "seimei-device"
    val LOGIN = "seimei device login\n".toByteArray()

    private fun store() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    fun exists() = store().containsAlias(ALIAS)

    fun delete() {
        store().deleteEntry(ALIAS)
    }

    fun create(guard: KeyGuard?): String {
        delete()
        val spec =
            KeyGenParameterSpec.Builder(ALIAS, PURPOSE_SIGN)
                .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                .setDigests(DIGEST_SHA256)
                .apply {
                    if (guard == KeyGuard.Fingerprint || guard == KeyGuard.ScreenLock)
                        setUserAuthenticationRequired(true)
                    when (guard) {
                        KeyGuard.Fingerprint -> {
                            setUserAuthenticationParameters(0, AUTH_BIOMETRIC_STRONG)
                            setInvalidatedByBiometricEnrollment(true)
                        }
                        KeyGuard.ScreenLock ->
                            setUserAuthenticationParameters(
                                SCREEN_LOCK_SECONDS,
                                AUTH_DEVICE_CREDENTIAL,
                            )
                        KeyGuard.Open -> {}
                        null -> setUnlockedDeviceRequired(true)
                    }
                }
                .build()
        val gen = KeyPairGenerator.getInstance(KEY_ALGORITHM_EC, "AndroidKeyStore")
        gen.initialize(spec)
        return b64url.encodeToString(gen.generateKeyPair().public.encoded)
    }

    fun signer(): Signature =
        Signature.getInstance("SHA256withECDSA").apply {
            val key =
                store().getKey(ALIAS, null) as? PrivateKey
                    ?: throw KeyPermanentlyInvalidatedException("key missing")
            initSign(key)
        }

    fun sign(signer: Signature, nonce: String): String {
        signer.update(LOGIN + nonce.toByteArray())
        return b64url.encodeToString(signer.sign())
    }

    fun sign(nonce: String): String = sign(signer(), nonce)
}

sealed interface Unlock {
    data class Ok(val signer: Signature) : Unlock

    data object Cancelled : Unlock

    data class Failed(val why: String) : Unlock
}

private suspend fun prompt(
    activity: Activity,
    brand: String,
    authenticators: Int,
    crypto: CryptoObject?,
    onOk: (AuthenticationResult) -> Unlock,
): Unlock = suspendCoroutine { cont ->
    var done = false
    val finish = { u: Unlock ->
        if (!done) {
            done = true
            cont.resume(u)
        }
    }
    val exec = activity.mainExecutor
    val builder = BiometricPrompt.Builder(activity).setTitle("Open $brand")
    builder.setAllowedAuthenticators(authenticators)
    if (crypto != null)
        builder.setNegativeButton("Cancel", exec) { _, _ -> finish(Unlock.Cancelled) }
    val prompt = builder.build()
    val cb =
        object : AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: AuthenticationResult) {
                finish(onOk(result))
            }

            override fun onAuthenticationError(code: Int, msg: CharSequence) {
                val cancelled =
                    code == BIOMETRIC_ERROR_USER_CANCELED || code == BIOMETRIC_ERROR_CANCELED
                finish(if (cancelled) Unlock.Cancelled else Unlock.Failed(msg.toString()))
            }
        }
    val signal = CancellationSignal()
    if (crypto != null) prompt.authenticate(crypto, signal, exec, cb)
    else prompt.authenticate(signal, exec, cb)
}

suspend fun fingerprint(
    activity: Activity,
    signer: Signature,
    brand: String = DEFAULT_BRAND,
): Unlock =
    prompt(activity, brand, BIOMETRIC_STRONG, CryptoObject(signer)) { result ->
        result.cryptoObject?.signature?.let { Unlock.Ok(it) }
            ?: Unlock.Failed("Biometric authentication didn't unlock the key.")
    }

suspend fun screenLock(activity: Activity, brand: String = DEFAULT_BRAND): Unlock =
    prompt(activity, brand, DEVICE_CREDENTIAL, null) {
        runCatching { Unlock.Ok(DeviceKey.signer()) }
            .getOrElse { Unlock.Failed("Screen lock didn't unlock the key.") }
    }

object NotificationCore {
    fun kind(d: Map<String, String>, known: Set<String>): String? =
        d["kind"]?.let { if (it in known) it else "ping" }

    fun shouldShow(
        d: Map<String, String>,
        visible: Boolean,
        onChat: Boolean,
        tag: String,
    ): Boolean = !(visible && d["test"] != "1" && (tag != "reply" || onChat))

    fun builder(
        ctx: Context,
        kind: String,
        tag: String,
        title: String,
        body: CharSequence,
        open: PendingIntent,
        color: Int,
        alert: Boolean,
        group: String?,
    ): Notification.Builder =
        Notification.Builder(ctx, kind).apply {
            setSmallIcon(R.drawable.ic_notify)
            setColor(color).setContentTitle(title).setContentText(body)
            setStyle(BigTextStyle().bigText(body))
            setContentIntent(open).setAutoCancel(true).setOnlyAlertOnce(!alert)
            setCategory(if (tag == "reply") CATEGORY_MESSAGE else CATEGORY_REMINDER)
            group?.let { setGroup(it) }
        }

    fun publicVersion(ctx: Context, kind: String, brand: String, color: Int): Notification {
        val title =
            when (kind) {
                "approval" -> "Approval waiting"
                "urgent" -> "$brand: urgent"
                else -> brand
            }
        return Notification.Builder(ctx, kind)
            .apply { setSmallIcon(R.drawable.ic_notify).setColor(color).setContentTitle(title) }
            .build()
    }
}

object CallNotice {
    const val TITLE = "Voice call"

    fun muteLabel(muted: Boolean) = if (muted) "Unmute" else "Mute"

    fun actions(muted: Boolean): List<Pair<String, String>> =
        listOf(muteLabel(muted) to CallServiceHost.MUTE, "Hang up" to CallServiceHost.HANG_UP)
}

object FcmCore {
    fun available(appId: String) = appId.isNotEmpty()

    fun start(ctx: Context, appId: String, key: String, project: String, sender: String) {
        if (!available(appId) || FirebaseApp.getApps(ctx).isNotEmpty()) return
        FirebaseApp.initializeApp(
            ctx,
            FirebaseOptions.Builder()
                .setApplicationId(appId)
                .setApiKey(key)
                .setProjectId(project)
                .setGcmSenderId(sender)
                .build(),
        )
    }

    suspend fun token(appId: String): String? {
        if (!available(appId)) return null
        return suspendCancellableCoroutine { c ->
            FirebaseMessaging.getInstance()
                .token
                .addOnSuccessListener { c.resume(it) }
                .addOnFailureListener { c.resume(null) }
        }
    }

    suspend fun register(ctx: Context, api: Api, prefs: BasePrefs, appId: String) {
        val token = token(appId) ?: prefs.pushToken ?: return
        prefs.pushToken = token
        api.post("api/devices/push", JSONObject().put("token", token))
    }
}
