package com.hisamiowo.seimei

import java.io.IOException
import org.json.*
import org.junit.Assert.*
import org.junit.Test

class BaseModelTest {
  private fun obj(vararg kv: Pair<String, Any>) = JSONObject().apply { kv.forEach { put(it.first, it.second) } }

  private fun ev(id: Long, text: String = "m$id") =
    obj("type" to "assistant", "text" to text, "t" to 1_800_000_000.0, "id" to id)

  @Test
  fun normalizeBrandStripsControlsAndFallsBack() {
    assertEquals(DEFAULT_BRAND, normalizeBrand(null))
    assertEquals(DEFAULT_BRAND, normalizeBrand("   \n\t  "))
    assertEquals("agent", normalizeBrand("  a\u0007gent\n "))
    assertEquals("a".repeat(60), normalizeBrand("a".repeat(80)))
  }

  @Test
  fun mergedOverridesKeysWithoutMutatingOriginal() {
    val a = obj("id" to "w1", "state" to "running", "name" to "alpha")
    val b = obj("state" to "done", "summary" to "ok")
    val m = a.merged(b)
    assertEquals("running", a.getString("state"))
    assertEquals("w1", m.getString("id"))
    assertEquals("done", m.getString("state"))
    assertEquals("alpha", m.getString("name"))
    assertEquals("ok", m.getString("summary"))
  }

  @Test
  fun errorOfExtractsServerMessageOrFallsBack() {
    assertEquals("bad token", errorOf(HttpError(401, """{"error":"bad token"}""")))
    assertEquals("Request failed (HTTP 502).", errorOf(HttpError(502, "gateway")))
    assertEquals("Can't reach server.", errorOf(IOException("timeout")))
  }

  @Test
  fun pageRepairsOutOfOrderWorkerEvents() {
    val pg = Page("worker", "w1")
    assertTrue(pg.take(listOf(ev(1), ev(3)), reset = true))
    assertEquals(3L, pg.last)
    assertTrue(pg.take(listOf(ev(2)), reset = false))
    assertEquals(listOf(1L, 2L, 3L), pg.raw.map { it.getLong("id") })
    assertEquals(listOf("e1", "e2", "e3"), pg.items.filterIsInstance<Item.Msg>().map { it.key })
    assertFalse(pg.take(listOf(ev(2)), reset = false))
  }

  @Test
  fun pageReconcilesSentBubblesOnResetByCidAndText() {
    val pg = Page("worker", "w1")
    pg.sent.add(Pending("cid-1", "hi"))
    pg.sent.add(Pending("cid-2", "plain"))
    val u1 = JSONObject("""{"type":"user","text":"hi","cid":"cid-1","t":1800000000.0,"id":10}""")
    val u2 = JSONObject("""{"type":"user","text":"plain","t":1800000001.0,"id":11}""")
    assertTrue(pg.take(listOf(u1, u2), reset = true))
    assertTrue(pg.sent.isEmpty())
  }

  @Test
  fun sessionShapeMatchesWeb() {
    assertEquals(5, Store.SESSION_SHAPE)
  }

  @Test
  fun pageIncrementalUpdatesAndBoundsRawEvents() {
    val pg = Page("worker", "w1")
    assertTrue(pg.take((1L..420L).map { ev(it, "msg-$it") }, reset = true))
    assertEquals(Store.PAGE_KEEP, pg.raw.size)
    assertEquals(420L, pg.last)
    assertTrue(pg.take(listOf(ev(420L, "msg-420-updated")), reset = false))
    assertEquals("msg-420-updated", pg.raw.last().getString("text"))
    assertEquals(Store.PAGE_KEEP, pg.raw.size)
    assertTrue(pg.take(listOf(ev(421L, "msg-421")), reset = false))
    assertEquals(Store.PAGE_KEEP, pg.raw.size)
    assertEquals(421L, pg.last)
    assertTrue(pg.take(listOf(ev(421L, "msg-421-final")), reset = false))
    assertEquals("msg-421-final", pg.raw.last().getString("text"))
  }

  @Test
  fun rowsStayBoundedOnALongSession() {
    val pg = Page("worker", "w")
    pg.take((1L..1000L).map(::ev), reset = true)
    fun msgs() = pg.items.filterIsInstance<Item.Msg>()
    assertEquals((601L..1000L).map { "e$it" }, msgs().map { it.key })
    for (id in 1001L..3000L) {
      pg.take(listOf(ev(id)), reset = false)
      assertTrue(msgs().size <= Store.PAGE_KEEP * 3 / 2)
      assertEquals("e$id", msgs().last().key)
    }
    assertEquals(Store.PAGE_KEEP, pg.raw.size)
    assertEquals(3000L, pg.last)
  }

  @Test
  fun parsePanelsConvertsWatchesPanelToLegacyRows() {
    val raw =
      JSONArray(
        """[{"id":"watches","title":"Watches","badge":"1","sections":[{"id":"time","title":"Timers","items":[{"id":"w1","title":"Check deploy","subtitle":"seimei","active":false,"meta":{"group":"time","at":1700000000,"every":"1d","running":false},"actions":[{"id":"remove","label":"Remove","style":"danger"}]}]}]}]"""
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

  @Test
  fun agentProjectPrefersWorkspaceThenProjectThenGeneral() {
    val inProject =
      fromWorker(obj("id" to "w1", "name" to "a", "state" to "running", "project" to "kernels", "workspace_name" to "Motion"))
    assertEquals("Motion", agentProject(inProject))
    val inFolder = fromWorker(obj("id" to "w2", "name" to "b", "state" to "done", "project" to "kernels"))
    assertEquals("kernels", agentProject(inFolder))
    val plain = fromWorker(obj("id" to "w3", "name" to "c", "state" to "done"))
    assertEquals("General", agentProject(plain))
  }
}
