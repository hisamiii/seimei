package com.hisamiowo.seimei

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ThemeTest {
    @Test
    fun existingDarkThemesStayUnchanged() {
        val cs = schemeOf(MOCHA, dark = true)
        checkTable(
            listOf(
                cs.background to MOCHA.surface,
                cs.surface to MOCHA.surface,
                cs.surfaceContainerLow to MOCHA.surfaceLow,
                cs.tertiaryContainer to MOCHA.warnContainer,
                cs.onTertiaryContainer to MOCHA.onWarnContainer,
                cs.surfaceTint to MOCHA.primary,
                cs.surfaceDim to MOCHA.surfaceLowest,
                cs.surfaceBright to MOCHA.containerHighest,
                cs.surfaceContainer to Color(0xFF1E1E2E),
                cs.surfaceContainerHigh to Color(0xFF26273A),
                cs.surfaceContainerHighest to Color(0xFF313244),
                cs.onPrimary to Color(0xFF11111B),
            )
        ) {
            it
        }
    }

    @Test
    fun oledThemeUsesTrueBlackBaseAndMonotonicElevation() {
        assertTrue("oled" in APP_THEMES)
        val t = oledTokens(MOCHA, dark = true)
        val cs = schemeOf(t, dark = true)
        assertEquals(Color.Black, cs.surfaceContainerLowest)
        assertNotEquals(Color.Black, cs.surfaceContainer)
        assertNotEquals(Color.Black, cs.surfaceContainerHigh)
        assertTrue(cs.surfaceContainerLowest.red <= cs.surfaceContainerLow.red)
        assertTrue(cs.surfaceContainerLow.red <= cs.surface.red)
        assertTrue(cs.surface.red < cs.surfaceContainer.red)
        assertTrue(cs.surfaceContainer.red < cs.surfaceContainerHigh.red)
        assertTrue(cs.surfaceContainerHigh.red < cs.surfaceContainerHighest.red)
        assertEquals(MOCHA.primary, cs.primary)
        assertEquals(t.onError, cs.onError)
    }
}
