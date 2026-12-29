package com.hisamiowo.seimei

import android.media.AudioManager
import org.json.*

interface Element {
    val cls: String?
    val text: String?
    val desc: String?
    val id: String?
    val bounds: IntArray
    val visible: Boolean
    val clickable: Boolean
    val longClickable: Boolean
    val scrollable: Boolean
    val editable: Boolean
    val checkable: Boolean
    val checked: Boolean
    val focused: Boolean
    val password: Boolean
    val enabled: Boolean

    fun children(): List<Element>
}

object WatchTree {
    const val MAX = 400

    fun allowed(uid: Int) = uid == 0 || uid == 2000

    fun flatten(e: Element, depth: Int, refs: MutableList<Element>, nodes: JSONArray) {
        if (!e.visible || refs.size >= MAX) return
        val kept = keep(e)
        if (kept) {
            refs.add(e)
            nodes.put(node(e, refs.size, depth))
        }
        for (c in e.children()) flatten(c, if (kept) depth + 1 else depth, refs, nodes)
    }

    fun keep(e: Element) =
        !e.text.isNullOrBlank() ||
            !e.desc.isNullOrBlank() ||
            !e.id.isNullOrBlank() ||
            e.clickable ||
            e.longClickable ||
            e.scrollable ||
            e.editable ||
            e.checkable

    // A password field's text never leaves the watch.
    fun node(e: Element, ref: Int, depth: Int): JSONObject {
        val o = JSONObject().put("ref", ref).put("depth", depth).put("cls", short(e.cls))
        if (!e.password && !e.text.isNullOrBlank()) o.put("text", e.text)
        if (!e.desc.isNullOrBlank()) o.put("desc", e.desc)
        val id = e.id?.substringAfter(":id/")
        if (!id.isNullOrBlank()) o.put("id", id)
        val flags = JSONArray()
        for ((on, name) in
            listOf(
                e.clickable to "click",
                e.longClickable to "long",
                e.scrollable to "scroll",
                e.editable to "edit",
                e.checkable to "check",
                e.checked to "checked",
                e.focused to "focused",
                e.password to "password",
                !e.enabled to "disabled",
            )) if (on) flags.put(name)
        if (flags.length() > 0) o.put("flags", flags)
        val b = e.bounds
        return o.put("at", JSONArray().put((b[0] + b[2]) / 2).put((b[1] + b[3]) / 2))
    }

    fun short(cls: String?) = cls?.substringAfterLast('.').orEmpty().ifEmpty { "View" }

    fun name(e: Element): String {
        val t =
            if (e.password) null
            else e.text?.takeIf { it.isNotBlank() } ?: e.desc?.takeIf { it.isNotBlank() }
        return if (t == null) short(e.cls) else "${short(e.cls)} \"${t.take(60)}\""
    }

    fun forward(direction: String): Boolean? =
        when (direction) {
            "up",
            "left" -> true
            "down",
            "right" -> false
            else -> null
        }

    val STREAMS =
        linkedMapOf(
            "music" to AudioManager.STREAM_MUSIC,
            "alarm" to AudioManager.STREAM_ALARM,
            "ring" to AudioManager.STREAM_RING,
            "notification" to AudioManager.STREAM_NOTIFICATION,
            "call" to AudioManager.STREAM_VOICE_CALL,
        )

    fun adjust(change: String): Int? =
        when (change) {
            "raise" -> AudioManager.ADJUST_RAISE
            "lower" -> AudioManager.ADJUST_LOWER
            "mute" -> AudioManager.ADJUST_MUTE
            "unmute" -> AudioManager.ADJUST_UNMUTE
            else -> null
        }
}
