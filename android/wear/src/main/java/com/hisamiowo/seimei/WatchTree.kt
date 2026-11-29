package com.hisamiowo.seimei

import android.media.AudioManager
import org.json.JSONArray
import org.json.JSONObject

/** What the tree needs of an element on the screen: an AccessibilityNodeInfo on the watch, a fake in the tests. */
interface Element {
    val cls: String?
    val text: String?
    val desc: String?
    val id: String?
    /** left, top, right, bottom in screen pixels. */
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

/** The watch's elements as the watch plugin's ui_tree reads them (plugins/watch), and the rules its other requests follow. */
object WatchTree {
    /** Elements per tree: the link to the server may be the phone's bluetooth. */
    const val MAX = 400

    /** adb's shell and root: adb forwards the plugin's socket as one of these, and no app runs as them. */
    fun allowed(uid: Int) = uid == 0 || uid == 2000

    /**
     * Adds the elements under [e] that show something or do something to [nodes], with [refs] in the same order: an element's ref is its place there, from 1.
     * An element that does neither is left out, and its children take its depth.
     */
    fun flatten(e: Element, depth: Int, refs: MutableList<Element>, nodes: JSONArray) {
        if (!e.visible || refs.size >= MAX) return
        val kept = keep(e)
        if (kept) {
            refs.add(e)
            nodes.put(node(e, refs.size, depth))
        }
        for (c in e.children()) flatten(c, if (kept) depth + 1 else depth, refs, nodes)
    }

    fun keep(e: Element) = !e.text.isNullOrBlank() || !e.desc.isNullOrBlank() || !e.id.isNullOrBlank() ||
        e.clickable || e.longClickable || e.scrollable || e.editable || e.checkable

    /** One element as the plugin reads it. A password field's text never leaves the watch. */
    fun node(e: Element, ref: Int, depth: Int): JSONObject {
        val o = JSONObject().put("ref", ref).put("depth", depth).put("cls", short(e.cls))
        if (!e.password && !e.text.isNullOrBlank()) o.put("text", e.text)
        if (!e.desc.isNullOrBlank()) o.put("desc", e.desc)
        val id = e.id?.substringAfter(":id/")
        if (!id.isNullOrBlank()) o.put("id", id)
        val flags = JSONArray()
        for ((on, name) in listOf(
            e.clickable to "click", e.longClickable to "long", e.scrollable to "scroll", e.editable to "edit",
            e.checkable to "check", e.checked to "checked", e.focused to "focused", e.password to "password", !e.enabled to "disabled",
        )) if (on) flags.put(name)
        if (flags.length() > 0) o.put("flags", flags)
        val b = e.bounds
        return o.put("at", JSONArray().put((b[0] + b[2]) / 2).put((b[1] + b[3]) / 2))
    }

    /** android.widget.Button as Button. */
    fun short(cls: String?) = cls?.substringAfterLast('.').orEmpty().ifEmpty { "View" }

    /** An element's name in a reply: its class and text. */
    fun name(e: Element): String {
        val t = if (e.password) null else e.text?.takeIf { it.isNotBlank() } ?: e.desc?.takeIf { it.isNotBlank() }
        return if (t == null) short(e.cls) else "${short(e.cls)} \"${t.take(60)}\""
    }

    /** A finger's direction as the way an element scrolls: up and left show what comes next. */
    fun forward(direction: String): Boolean? = when (direction) {
        "up", "left" -> true
        "down", "right" -> false
        else -> null
    }

    /** The streams the volume request names, in the order its reply lists them. */
    val STREAMS = linkedMapOf(
        "music" to AudioManager.STREAM_MUSIC,
        "alarm" to AudioManager.STREAM_ALARM,
        "ring" to AudioManager.STREAM_RING,
        "notification" to AudioManager.STREAM_NOTIFICATION,
        "call" to AudioManager.STREAM_VOICE_CALL,
    )

    fun adjust(change: String): Int? = when (change) {
        "raise" -> AudioManager.ADJUST_RAISE
        "lower" -> AudioManager.ADJUST_LOWER
        "mute" -> AudioManager.ADJUST_MUTE
        "unmute" -> AudioManager.ADJUST_UNMUTE
        else -> null
    }
}
