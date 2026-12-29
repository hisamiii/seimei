package com.hisamiowo.seimei

import okhttp3.HttpUrl.Companion.toHttpUrlOrNull

sealed interface Address {
    data class Ok(val url: String) : Address {
        val shown
            get() = url.substringAfter("://")
    }

    data class Bad(val why: String) : Address
}

const val HTTPS_ONLY = "Server address must use HTTPS."

// The origin in what the user typed: https:// unless given, no path, no login; must match the server's configured origin.
// Plain http only reaches this phone's own localhost (the tests, through adb reverse).
fun address(typed: String): Address {
    val t = typed.trim()
    if (t.isEmpty()) return Address.Bad("Enter a server address.")
    val u =
        (if ("://" in t) t else "https://$t").toHttpUrlOrNull()
            ?: return Address.Bad("Enter a valid server address.")
    if (u.scheme == "http" && u.host !in setOf("localhost", "127.0.0.1"))
        return Address.Bad(HTTPS_ONLY)
    val origin =
        u.newBuilder().username("").password("").encodedPath("/").query(null).fragment(null).build()
    return Address.Ok(origin.toString().trimEnd('/'))
}
