package com.hisamiowo.seimei

import android.app.Activity
import android.app.KeyguardManager
import android.content.Context
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricManager.Authenticators.BIOMETRIC_STRONG
import android.hardware.biometrics.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import android.hardware.biometrics.BiometricPrompt
import android.os.CancellationSignal
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import java.security.GeneralSecurityException
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.Signature
import java.security.spec.ECGenParameterSpec
import java.util.Base64
import org.json.JSONObject
import kotlin.coroutines.resume
import kotlin.coroutines.suspendCoroutine

const val DEFAULT_BRAND = "seimei"

fun normalizeBrand(raw: String?): String {
    val clean = (raw ?: "").filter { !it.isISOControl() }.trim().take(60)
    return clean.ifEmpty { DEFAULT_BRAND }
}

/** What the app remembers between launches. The login token is never stored. */
class Prefs(ctx: Context) {
    private val p = ctx.getSharedPreferences("seimei", Context.MODE_PRIVATE)

    var brand: String
        get() = normalizeBrand(p.getString("brand", null))
        set(v) = p.edit().putString("brand", normalizeBrand(v)).apply()
    var server: String
        get() = p.getString("server", null) ?: BuildConfig.SERVER
        set(v) = p.edit().putString("server", v).apply()
    var device: String?
        get() = p.getString("device", null)
        set(v) = p.edit().putString("device", v).apply()
    /** What unlocks the device key. Pairings from before this setting kept a boolean: true for the fingerprint. */
    var keyGuard: KeyGuard
        get() = KeyGuard.of(p.getString("keyGuard", null), p.getBoolean("keyAuth", true))
        set(v) = p.edit().putString("keyGuard", v.pref).remove("keyAuth").apply()
    /** The Usage tab's harness: "all" or a harness key from api/usage's by_harness. */
    var usageHarness: String
        get() = p.getString("usageHarness", null) ?: "all"
        set(v) = p.edit().putString("usageHarness", v).apply()
    /** Raw JSON of the server's `[theme]` config; null when the server sets no theme. */
    var serverThemeJson: String?
        get() = p.getString("serverTheme", null)
        set(v) = p.edit().putString("serverTheme", v).apply()
    val serverTheme: JSONObject?
        get() = parseServerTheme(serverThemeJson)
    val customTheme: JSONObject?
        get() = serverTheme?.optJSONObject("custom")
    /** The theme: one of THEMES or CUSTOM_THEME; falls back to the server's default preset before Catppuccin. */
    var theme: String
        get() {
            val raw = p.getString("theme", null) ?: serverTheme?.optString("preset")?.ifEmpty { null } ?: "catppuccin"
            return if (raw == CUSTOM_THEME && customTheme == null) "catppuccin" else raw
        }
        set(v) = p.edit().putString("theme", v).apply()
    /** Light or dark: "system", "light" or "dark"; falls back to the server's default mode before system. */
    var themeMode: String
        get() = p.getString("themeMode", null) ?: serverTheme?.optString("mode")?.ifEmpty { null } ?: "system"
        set(v) = p.edit().putString("themeMode", v).apply()
    /** Catppuccin's accent; falls back to the server's default accent before mauve. */
    var accent: String?
        get() = p.getString("accent", null) ?: serverTheme?.optString("accent")?.ifEmpty { null }
        set(v) = p.edit().putString("accent", v).apply()
    /** The wallpaper seed last sent to the server, so it is sent again only when the wallpaper changes. */
    var seedSent: String?
        get() = p.getString("seedSent", null)
        set(v) = p.edit().putString("seedSent", v).apply()
    var draft: String
        get() = p.getString("draft", "") ?: ""
        set(v) = p.edit().putString("draft", v).apply()
    /** The Firebase token, kept for the next login to hand to the server. */
    var pushToken: String?
        get() = p.getString("pushToken", null)
        set(v) = p.edit().putString("pushToken", v).apply()
    /** The push app's endpoint and keys (UnifiedPush), as JSON for the server; null before it gave one. */
    var upEndpoint: String?
        get() = p.getString("upEndpoint", null)
        set(v) = p.edit().putString("upEndpoint", v).apply()
    /** The background connection's secret: it opens only the push stream, so it may wait here for a reboot. */
    var listenSecret: String?
        get() = p.getString("listenSecret", null)
        set(v) = p.edit().putString("listenSecret", v).apply()
    /** Without a push app: keep the background connection (the user may turn it off). */
    var listen: Boolean
        get() = p.getBoolean("listen", true)
        set(v) = p.edit().putBoolean("listen", v).apply()
    var askedNotifications: Boolean
        get() = p.getBoolean("askedNotifications", false)
        set(v) = p.edit().putBoolean("askedNotifications", v).apply()
    /** server file id -> the copy saved in Downloads, so a second tap opens it. */
    var saved: String
        get() = p.getString("saved", "{}") ?: "{}"
        set(v) = p.edit().putString("saved", v).apply()
    /** session id -> the last activity time the user has looked at, for "new reply" marks. */
    var seen: String
        get() = p.getString("seen", "{}") ?: "{}"
        set(v) = p.edit().putString("seen", v).apply()
    /** Task board sections opened or shut by hand: project name -> open. */
    var boardOpen: String
        get() = p.getString("boardOpen", "{}") ?: "{}"
        set(v) = p.edit().putString("boardOpen", v).apply()
    /** How fast the voice partner talks (Voice.SPEEDS); null for the server's default. */
    var voiceSpeed: Double?
        get() = p.getString("voiceSpeed", null)?.toDoubleOrNull()?.takeIf { it in Voice.SPEEDS }
        set(v) = p.edit().putString("voiceSpeed", v?.toString()).apply()
    /** The echo the last voice call learned on this phone, in dB (Barge). */
    var voiceEcho: Double?
        get() = p.getString("voiceEcho", null)?.toDoubleOrNull()
        set(v) = p.edit().putString("voiceEcho", v?.toString()).apply()
}

val b64url: Base64.Encoder = Base64.getUrlEncoder().withoutPadding()

/** What unlocks the device key: the strongest way the phone has when it pairs. */
enum class KeyGuard(val pref: String, val button: String, val invalidated: String) {
    /** A fresh strong biometric for each signature: a stolen unlocked phone still cannot open seimei. */
    Fingerprint("fingerprint", "Use fingerprint", "A fingerprint was added or removed on this phone, so it needs pairing again"),
    /** The screen lock's PIN, pattern or password, entered at most SCREEN_LOCK_SECONDS before the signature. */
    ScreenLock("screen", "Use screen lock", "The screen lock of this phone was removed, so it needs pairing again"),
    /** Nothing: without a screen lock, whoever holds the device can use it anyway. The key still never leaves the keystore. */
    Open("open", "Unlock", "The key of this phone is gone, so it needs pairing again");

    companion object {
        fun pick(strongBiometric: Boolean, screenLock: Boolean) = when {
            strongBiometric -> Fingerprint
            screenLock -> ScreenLock
            else -> Open
        }

        fun of(pref: String?, legacyAuth: Boolean) = entries.firstOrNull { it.pref == pref } ?: if (legacyAuth) Fingerprint else Open
    }
}

/** The guard a key made now would get. A screen lock is what the keystore needs for a key that asks for one. */
fun keyGuard(ctx: Context): KeyGuard = KeyGuard.pick(
    ctx.getSystemService(BiometricManager::class.java).canAuthenticate(BIOMETRIC_STRONG) == BiometricManager.BIOMETRIC_SUCCESS,
    ctx.getSystemService(KeyguardManager::class.java).isDeviceSecure,
)

/** The screen lock prompt takes no CryptoObject here, so the key accepts a screen lock entered this many seconds before. */
const val SCREEN_LOCK_SECONDS = 15

/**
 * The phone's identity: an EC P-256 key in the Android keystore.
 * It never leaves the secure hardware; its KeyGuard says what unlocks it.
 */
object DeviceKey {
    private const val ALIAS = "seimei-device"
    val LOGIN = "seimei device login\n".toByteArray()

    private fun store() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    fun exists() = store().containsAlias(ALIAS)

    fun delete() {
        store().deleteEntry(ALIAS)
    }

    /** Makes a new key and returns its public half (SPKI DER, base64url). */
    fun create(guard: KeyGuard): String {
        delete()
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_SIGN)
            .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
            .setDigests(KeyProperties.DIGEST_SHA256)
            .apply {
                when (guard) {
                    KeyGuard.Fingerprint -> {
                        setUserAuthenticationRequired(true)
                        setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
                        setInvalidatedByBiometricEnrollment(true)
                    }
                    KeyGuard.ScreenLock -> {
                        setUserAuthenticationRequired(true)
                        setUserAuthenticationParameters(SCREEN_LOCK_SECONDS, KeyProperties.AUTH_DEVICE_CREDENTIAL)
                    }
                    KeyGuard.Open -> {}
                }
            }
            .build()
        val gen = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore")
        gen.initialize(spec)
        return b64url.encodeToString(gen.generateKeyPair().public.encoded)
    }

    /**
     * A signer bound to the key. Throws KeyPermanentlyInvalidatedException after a new fingerprint or a removed screen lock.
     * A ScreenLock key throws UserNotAuthenticatedException until the screen lock was entered.
     */
    fun signer(): Signature = Signature.getInstance("SHA256withECDSA").apply {
        val key = store().getKey(ALIAS, null) as? PrivateKey
            ?: throw KeyPermanentlyInvalidatedException("key missing")
        initSign(key)
    }

    fun sign(signer: Signature, nonce: String): String {
        signer.update(LOGIN + nonce.toByteArray())
        return b64url.encodeToString(signer.sign())
    }
}

sealed interface Unlock {
    data class Ok(val signer: Signature) : Unlock
    data object Cancelled : Unlock
    data class Failed(val why: String) : Unlock
}

/** Shows the fingerprint prompt; a success unlocks the signer for exactly one signature. */
suspend fun fingerprint(activity: Activity, signer: Signature, brand: String = DEFAULT_BRAND): Unlock = suspendCoroutine { cont ->
    var done = false
    fun finish(u: Unlock) {
        if (!done) {
            done = true
            cont.resume(u)
        }
    }
    val exec = activity.mainExecutor
    val prompt = BiometricPrompt.Builder(activity)
        .setTitle("Open $brand")
        .setAllowedAuthenticators(BIOMETRIC_STRONG)
        .setNegativeButton("Cancel", exec) { _, _ -> finish(Unlock.Cancelled) }
        .build()
    prompt.authenticate(BiometricPrompt.CryptoObject(signer), CancellationSignal(), exec,
        object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                val s = result.cryptoObject?.signature
                finish(if (s != null) Unlock.Ok(s) else Unlock.Failed("The fingerprint didn't unlock the key"))
            }

            override fun onAuthenticationError(code: Int, msg: CharSequence) {
                val cancelled = code == BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED || code == BiometricPrompt.BIOMETRIC_ERROR_CANCELED
                finish(if (cancelled) Unlock.Cancelled else Unlock.Failed(msg.toString()))
            }
        })
}

/**
 * Shows the screen lock prompt; a success lets the key sign for SCREEN_LOCK_SECONDS.
 * The prompt has no Cancel button: Android does not allow one beside the screen lock, whose own screen has a back gesture.
 */
suspend fun screenLock(activity: Activity, brand: String = DEFAULT_BRAND): Unlock = suspendCoroutine { cont ->
    var done = false
    fun finish(u: Unlock) {
        if (!done) {
            done = true
            cont.resume(u)
        }
    }
    val prompt = BiometricPrompt.Builder(activity)
        .setTitle("Open $brand")
        .setAllowedAuthenticators(DEVICE_CREDENTIAL)
        .build()
    prompt.authenticate(CancellationSignal(), activity.mainExecutor,
        object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                finish(try {
                    Unlock.Ok(DeviceKey.signer())
                } catch (e: GeneralSecurityException) {
                    Unlock.Failed("The screen lock didn't unlock the key")
                })
            }

            override fun onAuthenticationError(code: Int, msg: CharSequence) {
                val cancelled = code == BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED || code == BiometricPrompt.BIOMETRIC_ERROR_CANCELED
                finish(if (cancelled) Unlock.Cancelled else Unlock.Failed(msg.toString()))
            }
        })
}
