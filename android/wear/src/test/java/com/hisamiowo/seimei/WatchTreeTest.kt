package com.hisamiowo.seimei

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class WatchTreeTest {
    private class Fake(
        override val cls: String? = "android.widget.FrameLayout",
        override val text: String? = null,
        override val desc: String? = null,
        override val id: String? = null,
        override val bounds: IntArray = intArrayOf(0, 0, 450, 450),
        override val visible: Boolean = true,
        override val clickable: Boolean = false,
        override val longClickable: Boolean = false,
        override val scrollable: Boolean = false,
        override val editable: Boolean = false,
        override val checkable: Boolean = false,
        override val checked: Boolean = false,
        override val focused: Boolean = false,
        override val password: Boolean = false,
        override val enabled: Boolean = true,
        val kids: List<Fake> = emptyList(),
    ) : Element {
        override fun children(): List<Element> = kids
    }

    private val send =
        Fake(
            "android.widget.Button",
            text = "Send",
            id = "com.example.chat:id/send",
            clickable = true,
            bounds = intArrayOf(100, 350, 350, 410),
        )
    private val pin =
        Fake(
            "android.widget.EditText",
            text = "1234",
            password = true,
            editable = true,
            focused = true,
        )
    private val screen =
        Fake(
            kids =
                listOf(
                    Fake(
                        scrollable = true,
                        kids =
                            listOf(
                                Fake("android.widget.TextView", text = "lunch?"),
                                Fake(visible = false, text = "hidden"),
                            ),
                    ),
                    Fake(kids = listOf(send, pin)),
                )
        )

    private fun flatten(e: Element): Pair<MutableList<Element>, JSONArray> {
        val refs = mutableListOf<Element>()
        val nodes = JSONArray()
        WatchTree.flatten(e, 0, refs, nodes)
        return refs to nodes
    }

    @Test
    fun keeps_what_shows_or_acts_and_numbers_it() {
        val (refs, nodes) = flatten(screen)
        assertEquals(4, refs.size)
        assertSame(send, refs[2])
        val want =
            listOf(
                """{"ref":1,"depth":0,"cls":"FrameLayout","flags":["scroll"],"at":[225,225]}""",
                """{"ref":2,"depth":1,"cls":"TextView","text":"lunch?","at":[225,225]}""",
                """{"ref":3,"depth":0,"cls":"Button","text":"Send","id":"send","flags":["click"],"at":[225,380]}""",
                """{"ref":4,"depth":0,"cls":"EditText","flags":["edit","focused","password"],"at":[225,225]}""",
            )
        assertEquals(want.size, nodes.length())
        for ((i, w) in want.withIndex()) assertEquals(
            fields(JSONObject(w)),
            fields(nodes.getJSONObject(i)),
        )
    }

    private fun fields(o: JSONObject) = o.keys().asSequence().associateWith { o.get(it).toString() }

    @Test
    fun a_password_never_shows() {
        assertFalse(WatchTree.node(pin, 1, 0).has("text"))
        assertEquals("EditText", WatchTree.name(pin))
        assertEquals("Button \"Send\"", WatchTree.name(send))
    }

    @Test
    fun stops_at_the_cap() {
        val (refs, _) = flatten(Fake(kids = List(WatchTree.MAX + 50) { Fake(text = "row $it") }))
        assertEquals(WatchTree.MAX, refs.size)
    }

    @Test
    fun only_adb_may_ask() {
        for ((uid, want) in listOf(2000 to true, 0 to true, 10123 to false, 1000 to false)) {
            assertEquals(want, WatchTree.allowed(uid))
        }
    }

    @Test
    fun directions_and_volume_words() {
        assertEquals(true, WatchTree.forward("up"))
        assertEquals(false, WatchTree.forward("right"))
        assertNull(WatchTree.forward("sideways"))
        assertEquals(
            listOf("music", "alarm", "ring", "notification", "call"),
            WatchTree.STREAMS.keys.toList(),
        )
        assertNull(WatchTree.adjust("louder"))
        assertEquals("View", WatchTree.short(null))
    }
}
