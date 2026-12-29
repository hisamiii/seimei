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

    @Test fun pageIncrementalUpdatesAndBoundsRawEvents() {
        val pg = Page("worker", "w1")
        val initial = (1L..420L).map { ev(it, "msg-$it") }
        assertTrue(pg.take(initial, reset = true))
        assertEquals(Store.PAGE_KEEP, pg.raw.size)
        assertEquals(420L, pg.last)
        // Updating an existing streaming event by id replaces in place without growing raw.
        assertTrue(pg.take(listOf(ev(420L, "msg-420-updated")), reset = false))
        assertEquals("msg-420-updated", pg.raw.last().getString("text"))
        assertEquals(Store.PAGE_KEEP, pg.raw.size)
        // Appending past PAGE_KEEP keeps raw bounded and still resolves updated ids cleanly.
        assertTrue(pg.take(listOf(ev(421L, "msg-421")), reset = false))
        assertEquals(Store.PAGE_KEEP, pg.raw.size)
        assertEquals(421L, pg.last)
        assertTrue(pg.take(listOf(ev(421L, "msg-421-final")), reset = false))
        assertEquals("msg-421-final", pg.raw.last().getString("text"))
    }

    @Test fun parsePanelsConvertsWatchesPanelToLegacyRows() {
        val raw = org.json.JSONArray(
            """[{"id":"watches","title":"Watches","badge":"1","sections":[{"id":"time","title":"Timers","items":[{"id":"w1","title":"Check deploy","subtitle":"seimei","active":false,"meta":{"group":"time","at":1700000000,"every":"1d","running":false},"actions":[{"id":"remove","label":"Remove","style":"danger"}]}]}]}]""",
        )
        val panels = parsePanels(raw)
        assertEquals(1, panels.size)
        assertEquals("watches", panels[0].id)
        assertEquals(1, panels[0].itemCount)
        val rows = watchesFromPanel(panels[0])
        assertEquals(1, rows.size)
        assertEquals("w1", rows[0].str("id"))
        assertEquals("Check deploy", rows[0].str("title"))
        assertEquals("time", rows[0].str("group"))
        assertEquals("1d", rows[0].str("every"))
    }
}
