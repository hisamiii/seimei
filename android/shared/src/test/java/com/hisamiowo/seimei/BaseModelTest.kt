package com.hisamiowo.seimei

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException

class BaseModelTest {
    private fun ev(id: Long, text: String = "m$id") =
        JSONObject().put("type", "assistant").put("text", text).put("t", 1_800_000_000.0).put("id", id)

    @Test fun normalizeBrandStripsControlsAndFallsBack() {
        assertEquals(DEFAULT_BRAND, normalizeBrand(null))
        assertEquals(DEFAULT_BRAND, normalizeBrand("   \n\t  "))
        assertEquals("agent", normalizeBrand("  a\u0007gent\n "))
        assertEquals("a".repeat(60), normalizeBrand("a".repeat(80)))
    }

    @Test fun mergedOverridesKeysWithoutMutatingOriginal() {
        val a = JSONObject().put("id", "w1").put("state", "running").put("name", "alpha")
        val b = JSONObject().put("state", "done").put("summary", "ok")
        val m = a.merged(b)
        assertEquals("running", a.getString("state"))
        assertEquals("w1", m.getString("id"))
        assertEquals("done", m.getString("state"))
        assertEquals("alpha", m.getString("name"))
        assertEquals("ok", m.getString("summary"))
    }

    @Test fun errorOfExtractsServerMessageOrFallsBack() {
        assertEquals("bad token", errorOf(HttpError(401, """{"error":"bad token"}""")))
        assertEquals("Request failed (HTTP 502).", errorOf(HttpError(502, "gateway")))
        assertEquals("Can't reach server.", errorOf(IOException("timeout")))
    }

    @Test fun pageRepairsOutOfOrderWorkerEvents() {
        val pg = Page("worker", "w1")
        assertTrue(pg.take(listOf(ev(1), ev(3)), reset = true))
        assertEquals(3L, pg.last)
        assertTrue(pg.take(listOf(ev(2)), reset = false))
        assertEquals(listOf(1L, 2L, 3L), pg.raw.map { it.getLong("id") })
        assertEquals(listOf("e1", "e2", "e3"), pg.items.filterIsInstance<Item.Msg>().map { it.key })
        assertFalse(pg.take(listOf(ev(2)), reset = false))
    }

    @Test fun pageReconcilesSentBubblesOnResetByCidAndText() {
        val pg = Page("worker", "w1")
        pg.sent.add(Pending("cid-1", "hi"))
        pg.sent.add(Pending("cid-2", "plain"))
        val u1 = JSONObject().put("type", "user").put("text", "hi").put("cid", "cid-1").put("t", 1_800_000_000.0).put("id", 10L)
        val u2 = JSONObject().put("type", "user").put("text", "plain").put("t", 1_800_000_001.0).put("id", 11L)
        assertTrue(pg.take(listOf(u1, u2), reset = true))
        assertTrue(pg.sent.isEmpty())
    }

    @Test fun sessionShapeMatchesWeb() {
        assertEquals(5, Store.SESSION_SHAPE)
    }
}
