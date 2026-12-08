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
    }

    @Test fun oledThemeUsesTrueBlackSurfacesAndElevatedContainers() {
        assertTrue("oled" in APP_THEMES)
        val t = oledTokens(MOCHA, dark = true)
        val cs = schemeOf(t, dark = true)
        assertEquals(Color.Black, cs.background)
        assertEquals(Color.Black, cs.surface)
        assertEquals(Color.Black, cs.surfaceContainerLow)
        assertNotEquals(Color.Black, cs.surfaceContainerLowest)
        assertNotEquals(Color.Black, cs.surfaceContainer)
        assertNotEquals(Color.Black, cs.surfaceContainerHigh)
        assertEquals(MOCHA.primary, cs.primary)
    }
}
