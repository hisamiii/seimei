package com.hisamiowo.seimei

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PageTest {
    private fun ev(id: Long) = JSONObject().put("type", "assistant").put("text", "m$id").put("t", 1_800_000_000.0).put("id", id)

    private fun msgs(pg: Page) = pg.items.filterIsInstance<Item.Msg>().map { it.key }

    @Test fun rowsStayBoundedOnALongSession() {
        val pg = Page("worker", "w")
        // A long worker's whole log on first open: only the events the page keeps are drawn.
        pg.take((1L..1000L).map(::ev), reset = true)
        assertEquals((601L..1000L).map { "e$it" }, msgs(pg))
        // Then one event at a time, as the stream brings them.
        for (id in 1001L..3000L) {
            pg.take(listOf(ev(id)), reset = false)
            assertTrue(msgs(pg).size <= Store.PAGE_KEEP * 3 / 2)
            assertEquals("e$id", msgs(pg).last())
        }
        assertEquals(Store.PAGE_KEEP, pg.raw.size)
        assertEquals(3000L, pg.last)
    }
}
