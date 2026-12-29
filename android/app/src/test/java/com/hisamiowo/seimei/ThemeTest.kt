package com.hisamiowo.seimei

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ThemeTest {
    @Test fun existingDarkThemesStayUnchanged() {
        val cs = schemeOf(MOCHA, dark = true)
        assertEquals(MOCHA.surface, cs.background)
        assertEquals(MOCHA.surface, cs.surface)
        assertEquals(MOCHA.surfaceLow, cs.surfaceContainerLow)
        assertEquals(MOCHA.warnContainer, cs.tertiaryContainer)
        assertEquals(MOCHA.onWarnContainer, cs.onTertiaryContainer)
        assertEquals(MOCHA.primary, cs.surfaceTint)
        assertEquals(MOCHA.surfaceLowest, cs.surfaceDim)
        assertEquals(MOCHA.containerHighest, cs.surfaceBright)
        assertEquals(Color(0xFF242535), cs.surfaceContainer)
        assertEquals(Color(0xFF2B2B3D), cs.surfaceContainerHigh)
        assertEquals(Color(0xFF313244), cs.surfaceContainerHighest)
        assertEquals(Color(0xFF11111B), cs.onPrimary)
    }

    @Test fun oledThemeUsesTrueBlackBaseAndMonotonicElevation() {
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
