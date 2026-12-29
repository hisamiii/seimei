package com.hisamiowo.seimei

import java.io.File
import java.nio.file.Files
import org.junit.Assert.*
import org.junit.Test

class StoreTest {
    private fun tempStore(block: (Store, File) -> Unit) {
        val dir = Files.createTempDirectory("store").toFile()
        try {
            block(Store(dir), dir)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun freshSkipsWhatIsHeld() {
        val have = listOf(ev(1), ev(2), ev("u:0"))
        val got = Store.fresh(have, listOf(ev(2), ev(3), ev("u:0"), ev("u:1"), ev(null), ev(3)))
        assertEquals(listOf("3", "u:1", null), got.map { it.opt("id")?.toString() })
    }

    @Test
    fun pageMergesInPlaceAndKeepsTheBound() {
        val pg = Page("worker", "w")
        pg.take((1..10).map { ev(it.toLong()) }, reset = true)
        assertEquals(10L, pg.last)
        val chat = pg.chat
        pg.take((8..12).map { ev(it.toLong()) }, reset = false)
        assertTrue("a delta merges into the same chat", chat === pg.chat)
        assertEquals((1..12).map { it.toLong() }, pg.raw.map { it.getLong("id") })
        assertEquals(12L, pg.last)
        pg.take((13..(12 + Store.PAGE_KEEP)).map { ev(it.toLong()) }, reset = false)
        assertEquals(Store.PAGE_KEEP, pg.raw.size)
        assertEquals(12L + Store.PAGE_KEEP, pg.raw.last().getLong("id"))
        pg.take(listOf(ev(500L)), reset = true)
        assertEquals(listOf(500L), pg.raw.map { it.getLong("id") })
    }

    @Test
    fun pageUpdatesStreamingEventsInPlaceWithoutDuplicates() {
        val pg = Page("session", "99")
        val thought = { text: String ->
            obj("id" to "t1", "type" to "reasoning", "text" to text, "t" to 1_800_000_000.0)
        }
        pg.take(
            listOf(ev("u0", "user", "hi"), thought("thinking"), ev("a1", "assistant", "hel")),
            reset = true,
        )
        assertEquals(3, pg.raw.size)
        assertEquals(4, pg.items.size)
        fun update() = listOf(thought("thinking more"), ev("a1", "assistant", "hello world"))
        pg.take(update(), reset = false)
        assertEquals(3, pg.raw.size)
        assertEquals(4, pg.items.size)
        assertEquals(
            "thinking more",
            ((pg.items[2] as Item.Activity).steps.single() as ActivityStep.Thought).text,
        )
        assertEquals("hello world", (pg.items[3] as Item.Msg).text)
        val chat = pg.chat
        assertFalse(pg.take(update(), reset = false))
        assertFalse(pg.take(emptyList(), reset = false))
        assertTrue(chat === pg.chat)
        assertEquals(4, pg.items.size)
    }

    @Test
    fun savesOfOneKeyNeverMix() = tempStore { s, _ ->
        val texts = listOf("a".repeat(200_000), "b".repeat(100_000))
        val writers = texts.map { t ->
            Thread { repeat(50) { s.write(Store.CHAT, obj("t" to t).toString()) } }
        }
        writers.forEach { it.start() }
        writers.forEach { it.join() }
        assertTrue(s.read(Store.CHAT)!!.getString("t") in texts)
    }

    @Test
    fun keepsPagesBoundedAndClears() = tempStore { s, dir ->
        s.write(
            Store.CHAT,
            obj("events" to Store.tail((1..500).map { ev(it.toLong()) }, Store.CHAT_KEEP))
                .toString(),
        )
        assertEquals(Store.CHAT_KEEP, s.read(Store.CHAT)!!.getJSONArray("events").length())
        for (i in 0 until Store.PAGES + 5) {
            s.write(Store.pageKey("worker", "w$i"), obj("last" to i).toString())
            File(dir, "conversations/worker-w$i.json").setLastModified(1_000_000L * (i + 1))
        }
        s.write(Store.pageKey("worker", "new"), "{}")
        val pages = File(dir, "conversations").list()!!.filter { it.startsWith("worker-") }
        assertEquals(Store.PAGES, pages.size)
        assertTrue("the chat is never trimmed", s.read(Store.CHAT) != null)
        assertNull("the oldest pages go first", s.read("worker-w0"))
        s.clear()
        assertNull(s.read(Store.CHAT))
    }
}
