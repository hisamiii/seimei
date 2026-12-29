package com.hisamiowo.seimei

import java.io.File
import java.io.IOException
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

/**
 * Conversations kept on the phone, so the chat and every agent page show at once, even after a cold start, and fetch only what is new.
 * Each is a file of its raw events (the last [keep]) and where to go on from; the views draw from these as from the server.
 * App-private and never backed up; unpairing clears it.
 */
class Store(dir: File) {
    private val root = File(dir, "conversations")

    fun read(key: String): JSONObject? = try {
        JSONObject(File(root, "$key.json").readText())
    } catch (e: IOException) {
        null
    } catch (e: JSONException) {
        null
    }

    /** Writes [data] whole (a crash mid-write leaves the old copy), then keeps only the newest [PAGES] pages. One write at a time: two saves of a key share its tmp file. */
    @Synchronized
    fun write(key: String, data: String) {
        val dest = File(root, "$key.json")
        val existed = dest.exists()
        try {
            root.mkdirs()
            val tmp = File(root, "$key.tmp")
            tmp.writeText(data)
            tmp.renameTo(dest)
        } catch (e: IOException) {
            return
        }
        if (!existed && key != CHAT && key != TASKS && key != OUTBOX) {
            val pages = root.listFiles { f ->
                f.name.endsWith(".json") && f.name != "$CHAT.json" && f.name != "$TASKS.json" && f.name != "$OUTBOX.json"
            }.orEmpty()
            pages.sortedByDescending { it.lastModified() }.drop(PAGES).forEach { it.delete() }
        }
    }

    fun drop(key: String) {
        File(root, "$key.json").delete()
    }

    fun clear() {
        root.listFiles()?.forEach { it.delete() }
    }

    companion object {
        const val CHAT = "chat"
        /** The task board, whole, as the server last sent it. */
        const val TASKS = "tasks"
        /** Text-only queued outbound messages waiting for reconnect. */
        const val OUTBOX = "outbox"
        /** Events the chat keeps; older ones load from the server when scrolled to, as before. */
        const val CHAT_KEEP = 300
        /** Events a page keeps: what the server sends for a page at most. */
        const val PAGE_KEEP = 400
        /** What a session's timeline holds: a kept copy of another shape is read anew, so bump it with the web page's SHAPE. */
        const val SESSION_SHAPE = 5
        /** Agent pages kept, the most recently opened ones. */
        const val PAGES = 40

        fun pageKey(kind: String, id: String) = "$kind-$id"

        fun tail(events: List<JSONObject>, n: Int): JSONArray = JSONArray().also { a -> events.takeLast(n).forEach { a.put(it) } }

        /**
         * What of [new] [have] does not hold yet: an event whose id is already held is skipped, so a delta that overlaps the stream does no harm.
         * Events without an id (a session's tool results) always count as new.
         */
        fun fresh(have: List<JSONObject>, new: List<JSONObject>): List<JSONObject> {
            val ids = have.mapNotNullTo(HashSet()) { it.opt("id")?.toString() }
            return new.filter { e -> e.opt("id")?.toString()?.let(ids::add) ?: true }
        }
    }
}
