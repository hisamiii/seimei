package com.hisamiowo.seimei

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class NumbersTest {
    @Test fun pctFormatsWholeAndFractionalNumbers() {
        assertEquals("0%", pct(0.0))
        assertEquals("0%", pct(-0.05))
        assertEquals("0%", pct(0.00001))
        assertEquals("0.4%", pct(0.004))
        assertEquals("0.45%", pct(0.0045))
        assertEquals("1.5%", pct(0.015))
        assertEquals("10%", pct(0.10))
        assertEquals("13.7%", pct(0.137))
        assertEquals("18%", pct(0.18))
        assertEquals("42%", pct(0.42))
        assertEquals("42.6%", pct(0.426))
        assertEquals("100%", pct(1.0))
    }

    @Test fun spanFormatsCompactDurations() {
        assertEquals("0s", span(0.0))
        assertEquals("12s", span(12.0))
        assertEquals("1m", span(60.0))
        assertEquals("40m", span(40 * 60.0))
        assertEquals("2h", span(2 * 3600.0))
        assertEquals("1h 5m", span(65 * 60.0))
        assertEquals("1h 52m", span(112 * 60.0))
        assertEquals("3d", span(3 * 86400.0))
    }

    @Test fun resetTextUsesCompactDurations() {
        val nowMs = 1_800_000_000_000L
        assertTrue(resetText((nowMs + 40 * 60_000L) / 1000.0, nowMs).endsWith(", in 40m"))
        assertTrue(resetText((nowMs + 120 * 60_000L) / 1000.0, nowMs).endsWith(", in 2h"))
        assertTrue(resetText((nowMs + 112 * 60_000L) / 1000.0, nowMs).endsWith(", in 1h 52m"))
        assertTrue(resetText((nowMs + 3 * 86_400_000L) / 1000.0, nowMs).endsWith(", in 3d"))
    }

    @Test fun modelNameStripsVendorPrefix() {
        assertEquals("Opus 4.5", modelName("vendor-opus-4-5"))
        assertEquals("Sonnet 4", modelName("acme-sonnet-4"))
        assertEquals("Gemini-2.5-pro", modelName("gemini-2.5-pro"))
    }

    @Test fun fmtModelAndFmtDurMatchServer() {
        assertEquals("Opus 4.6", fmtModel("vendor-opus-4-6-high"))
        assertEquals("Gemini 4 Neon", fmtModel("gemini-4-neon-high"))
        assertEquals("GPT-5.3 Codex", fmtModel("gpt-5.3-codex"))
        assertEquals("GPT-OSS 120B", fmtModel("gpt-oss-120b"))
        assertEquals("1s", fmtDur(0.0))
        assertEquals("45s", fmtDur(45.0))
        assertEquals("12m", fmtDur(12 * 60.0))
        assertEquals("2h 15m", fmtDur(135 * 60.0))
        assertEquals("14h", fmtDur((14 * 60 + 20) * 60.0))
        assertEquals("2d 3h", fmtDur(51 * 3600.0))
        assertEquals("Since midnight", sinceDayLabel(0.0))
        assertEquals("", sinceDateLabel(0.0))
    }

    @Test fun primaryUsageWindowFallsBackToPrimaryPool() {
        val monthlyOnly = org.json.JSONObject().put(
            "pools",
            org.json.JSONArray().put(
                org.json.JSONObject().put("primary", true).put(
                    "windows",
                    org.json.JSONArray().put(org.json.JSONObject().put("key", "seven_day").put("utilization", 0.35)),
                ),
            ),
        )
        assertEquals("seven_day", primaryUsageWindow(monthlyOnly)?.optString("key"))
    }

    @Test fun usageWindowsPreservesGenericPoolOrderAndAccountsFallback() {
        val custom = org.json.JSONObject()
            .put("source", "command")
            .put(
                "pools",
                org.json.JSONArray().put(
                    org.json.JSONObject().put("primary", true).put(
                        "windows",
                        org.json.JSONArray()
                            .put(org.json.JSONObject().put("key", "monthly").put("label", "Monthly Budget").put("utilization", 0.4))
                            .put(org.json.JSONObject().put("key", "daily").put("label", "Daily").put("utilization", 0.1))
                            .put(org.json.JSONObject().put("key", "weekly").put("label", "Weekly").put("utilization", 0.25)),
                    ),
                ),
            )
        assertEquals(listOf("Monthly Budget", "Daily", "Weekly"), usageWindows(custom).map { it.second })

        val acctOnly = org.json.JSONObject().put(
            "accounts",
            org.json.JSONArray().put(
                org.json.JSONObject().put("name", "work").put(
                    "windows",
                    org.json.JSONArray().put(org.json.JSONObject().put("key", "budget").put("utilization", 0.62)),
                ),
            ),
        )
        assertEquals("budget", primaryUsageWindow(acctOnly)?.optString("key"))
    }
}
