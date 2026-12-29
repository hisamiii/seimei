package com.hisamiowo.seimei

import org.junit.Assert.assertEquals
import org.junit.Test

class AddressTest {
    @Test
    fun origins() {
        checkTable(
            listOf(
                "seimei.example.org" to "https://seimei.example.org",
                "  Seimei.Example.org/ " to "https://seimei.example.org",
                "https://seimei.example.org/chat?x=1#y" to "https://seimei.example.org",
                "seimei.example.org:8443" to "https://seimei.example.org:8443",
                "https://seimei.example.org:443" to "https://seimei.example.org",
                "https://me:pw@seimei.example.org" to "https://seimei.example.org",
                "http://localhost:8431" to "http://localhost:8431",
                "http://127.0.0.1:8431/" to "http://127.0.0.1:8431",
            )
        ) {
            (address(it) as Address.Ok).url
        }
        assertEquals("seimei.example.org", (address("seimei.example.org") as Address.Ok).shown)
    }

    @Test
    fun refusals() {
        val bad: (String) -> Address = { Address.Bad(it) }
        checkTable(
            listOf(
                "http://192.168.1.20:8417" to bad(HTTPS_ONLY),
                "http://seimei.example.org" to bad(HTTPS_ONLY),
                "   " to bad("Enter a server address."),
                "ftp://seimei.example.org" to bad("Enter a valid server address."),
                "not a host" to bad("Enter a valid server address."),
            )
        ) {
            address(it)
        }
    }
}
