package com.hisamiowo.seimei

import org.junit.Assert.*
import org.junit.Test

class KeyGuardTest {
    @Test
    fun picksTheStrongestWayThePhoneHas() {
        val cases =
            listOf(
                Triple(true, true, KeyGuard.Fingerprint),
                Triple(true, false, KeyGuard.Fingerprint),
                Triple(false, true, KeyGuard.ScreenLock),
                Triple(false, false, KeyGuard.Open),
            )
        for ((bio, lock, want) in cases) assertEquals(want, KeyGuard.pick(bio, lock))
    }

    @Test
    fun readsPairingsFromBeforeTheGuard() {
        val cases =
            listOf(
                Triple(null, true, KeyGuard.Fingerprint),
                Triple(null, false, KeyGuard.Open),
                Triple("screen", true, KeyGuard.ScreenLock),
                Triple("unknown", true, KeyGuard.Fingerprint),
            )
        for ((pref, legacy, want) in cases) assertEquals(want, KeyGuard.of(pref, legacy))
        for (g in KeyGuard.entries) assertEquals(g, KeyGuard.of(g.pref, false))
        assertEquals(KeyGuard.entries.size, KeyGuard.entries.map { it.pref }.toSet().size)
    }

    @Test
    fun onlyAFingerprintKeyTalksOfBiometrics() {
        assertEquals("Use fingerprint", KeyGuard.Fingerprint.button)
        assertEquals("Use screen lock", KeyGuard.ScreenLock.button)
        assertTrue("biometrics" in KeyGuard.Fingerprint.invalidated.lowercase())
        for (g in listOf(KeyGuard.ScreenLock, KeyGuard.Open)) {
            assertFalse("fingerprint" in g.button.lowercase())
            assertFalse("fingerprint" in g.invalidated.lowercase())
        }
    }
}
