package com.hisamiowo.seimei

import java.io.File
import java.io.IOException
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

/**
 * Conversations kept on the phone: raw events and where to go on from, app-private and never backed up.
 */
class Store(dir: File) {
    private val root = File(dir, "conversations")

    fun read(key: String): JSONObject? =
        try {
            JSONObject(File(root, "$key.json").readText())
        } catch (_: IOException) {
            null
        } catch (_: JSONException) {
            null
        }

    /**
     * Writes [data] whole (a crash mid-write leaves the old copy), then keeps only the newest
     * [PAGES] pages.
     */
    @Synchronized
    fun write(key: String, data: String) {
        val dest = File(root, "$key.json")
        val existed = dest.exists()
        try {
            root.mkdirs()
            val tmp = File(root, "$key.tmp")
            tmp.writeText(data)
            tmp.renameTo(dest)
        } catch (_: IOException) {
            return
        }
        if (!existed && key != CHAT && key != TASKS && key != OUTBOX) {
            val pages =
                root
                    .listFiles { f ->
                        f.name.endsWith(".json") &&
                            f.name != "$CHAT.json" &&
                            f.name != "$TASKS.json" &&
                            f.name != "$OUTBOX.json"
                    }
                    .orEmpty()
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
        const val TASKS = "tasks"
        const val OUTBOX = "outbox"
        const val CHAT_KEEP = 300
        const val PAGE_KEEP = 400
        const val SESSION_SHAPE = 5
        const val PAGES = 40

        fun pageKey(kind: String, id: String) = "$kind-$id"

        fun tail(events: List<JSONObject>, n: Int): JSONArray =
            JSONArray().also { a -> events.takeLast(n).forEach { a.put(it) } }

        /** What of [new] [have] does not hold yet; events without an id always count as new. */
        fun fresh(have: List<JSONObject>, new: List<JSONObject>): List<JSONObject> {
            val ids = have.mapNotNullTo(HashSet()) { it.opt("id")?.toString() }
            return new.filter { e -> e.opt("id")?.toString()?.let(ids::add) ?: true }
        }
    }
}
