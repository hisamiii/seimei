package com.hisamiowo.seimei

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class KeyGuardTest {
    @Test fun picksTheStrongestWayThePhoneHas() {
        assertEquals(KeyGuard.Fingerprint, KeyGuard.pick(strongBiometric = true, screenLock = true))
        assertEquals(KeyGuard.Fingerprint, KeyGuard.pick(strongBiometric = true, screenLock = false))
        // A tablet or a player with a PIN but no fingerprint sensor.
        assertEquals(KeyGuard.ScreenLock, KeyGuard.pick(strongBiometric = false, screenLock = true))
        // A device without any screen lock still pairs.
        assertEquals(KeyGuard.Open, KeyGuard.pick(strongBiometric = false, screenLock = false))
    }

    @Test fun readsPairingsFromBeforeTheGuard() {
        assertEquals(KeyGuard.Fingerprint, KeyGuard.of(null, legacyAuth = true))
        assertEquals(KeyGuard.Open, KeyGuard.of(null, legacyAuth = false))
        assertEquals(KeyGuard.ScreenLock, KeyGuard.of("screen", legacyAuth = true))
        assertEquals(KeyGuard.Fingerprint, KeyGuard.of("unknown", legacyAuth = true))
        for (g in KeyGuard.entries) assertEquals(g, KeyGuard.of(g.pref, legacyAuth = false))
        assertEquals(KeyGuard.entries.size, KeyGuard.entries.map { it.pref }.toSet().size)
    }

    @Test fun onlyAFingerprintKeyTalksOfBiometrics() {
        assertEquals("Use fingerprint", KeyGuard.Fingerprint.button)
        assertEquals("Use screen lock", KeyGuard.ScreenLock.button)
        assertTrue("biometrics" in KeyGuard.Fingerprint.invalidated.lowercase())
        for (g in listOf(KeyGuard.ScreenLock, KeyGuard.Open)) {
            assertFalse("fingerprint" in g.button.lowercase())
            assertFalse("fingerprint" in g.invalidated.lowercase())
        }
    }
}
