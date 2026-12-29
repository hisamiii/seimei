package com.hisamiowo.seimei

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class NumbersTest {
    @Test
    fun pctFormatsWholeAndFractionalNumbers() {
        checkTable(
            listOf(
                0.0 to "0%",
                -0.05 to "0%",
                0.00001 to "0%",
                0.004 to "0.4%",
                0.0045 to "0.45%",
                0.015 to "1.5%",
                0.10 to "10%",
                0.137 to "13.7%",
                0.18 to "18%",
                0.42 to "42%",
                0.426 to "42.6%",
                1.0 to "100%",
            ),
            ::pct,
        )
    }

    @Test
    fun spanFormatsCompactDurations() {
        checkTable(
            listOf(
                0.0 to "0s",
                12.0 to "12s",
                60.0 to "1m",
                40 * 60.0 to "40m",
                2 * 3600.0 to "2h",
                65 * 60.0 to "1h 5m",
                112 * 60.0 to "1h 52m",
                3 * 86400.0 to "3d",
            ),
            ::span,
        )
    }

    @Test
    fun resetTextUsesCompactDurations() {
        val nowMs = 1_800_000_000_000L
        for ((mins, want) in listOf(40 to "40m", 120 to "2h", 112 to "1h 52m", 3 * 1440 to "3d")) {
            assertTrue(resetText((nowMs + mins * 60_000L) / 1000.0, nowMs).endsWith(", in $want"))
        }
    }

    @Test
    fun modelNameStripsVendorPrefix() {
        checkTable(
            listOf(
                "vendor-opus-4-5" to "Opus 4.5",
                "acme-sonnet-4" to "Sonnet 4",
                "gemini-2.5-pro" to "Gemini-2.5-pro",
            ),
            ::modelName,
        )
    }

    @Test
    fun fmtModelAndFmtDurMatchServer() {
        checkTable(
            listOf(
                "vendor-opus-4-6-high" to "Opus 4.6",
                "gemini-4-neon-high" to "Gemini 4 Neon",
                "gpt-5.3-codex" to "GPT-5.3 Codex",
                "gpt-oss-120b" to "GPT-OSS 120B",
            ),
            ::fmtModel,
        )
        checkTable(
            listOf(
                0.0 to "1s",
                45.0 to "45s",
                12 * 60.0 to "12m",
                135 * 60.0 to "2h 15m",
                (14 * 60 + 20) * 60.0 to "14h",
                51 * 3600.0 to "2d 3h",
            ),
            ::fmtDur,
        )
        assertEquals("Since midnight", sinceDayLabel(0.0))
        assertEquals("", sinceDateLabel(0.0))
    }

    @Test
    fun primaryUsageWindowFallsBackToPrimaryPool() {
        val monthlyOnly =
            JSONObject(
                """{"pools":[{"primary":true,"windows":[{"key":"seven_day","utilization":0.35}]}]}"""
            )
        assertEquals("seven_day", primaryUsageWindow(monthlyOnly)?.optString("key"))
    }

    @Test
    fun usageWindowsPreservesGenericPoolOrderAndAccountsFallback() {
        val custom =
            JSONObject(
                """{"source":"command","pools":[{"primary":true,"windows":[{"key":"monthly","label":"Monthly Budget","utilization":0.4},{"key":"daily","label":"Daily","utilization":0.1},{"key":"weekly","label":"Weekly","utilization":0.25}]}]}"""
            )
        assertEquals(
            listOf("Monthly Budget", "Daily", "Weekly"),
            usageWindows(custom).map { it.second },
        )
        val acctOnly =
            JSONObject(
                """{"accounts":[{"name":"work","windows":[{"key":"budget","utilization":0.62}]}]}"""
            )
        assertEquals("budget", primaryUsageWindow(acctOnly)?.optString("key"))
    }
}
