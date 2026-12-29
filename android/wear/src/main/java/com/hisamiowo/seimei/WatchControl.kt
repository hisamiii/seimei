package com.hisamiowo.seimei

import android.accessibilityservice.*
import android.app.KeyguardManager
import android.graphics.*
import android.media.AudioManager
import android.net.*
import android.os.*
import android.util.Log
import android.view.accessibility.*
import android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction
import java.io.IOException
import java.util.concurrent.*
import org.json.*

/**
 * The watch plugin's hands on the watch (docs/plugins.md): the elements on the screen, acting on them, their text and the volume. It answers one JSON line per connection on the abstract socket
 * "seimei_watch", which the server reaches with `adb forward`. Only adb's shell may ask: any app could connect to the socket, but none runs as the shell.
 */
class WatchControl : AccessibilityService() {
    companion object {
        const val SOCKET = "seimei_watch"
    }

    private var server: LocalServerSocket? = null
    @Volatile private var running = false
    /** The elements of the latest tree, by ref - 1. Only the socket's thread uses them. */
    private var refs = mutableListOf<Element>()

    private class Node(val info: AccessibilityNodeInfo) : Element {
        override val cls
            get() = info.className?.toString()

        override val text
            get() = info.text?.toString()

        override val desc
            get() = info.contentDescription?.toString()

        override val id: String?
            get() = info.viewIdResourceName

        override val bounds: IntArray
            get() =
                Rect()
                    .also { info.getBoundsInScreen(it) }
                    .let { intArrayOf(it.left, it.top, it.right, it.bottom) }

        override val visible
            get() = info.isVisibleToUser

        override val clickable
            get() = info.isClickable

        override val longClickable
            get() = info.isLongClickable

        override val scrollable
            get() = info.isScrollable

        override val editable
            get() = info.isEditable

        override val checkable
            get() = info.isCheckable

        @Suppress("DEPRECATION")
        override val checked
            get() = info.isChecked

        override val focused
            get() = info.isFocused

        override val password
            get() = info.isPassword

        override val enabled
            get() = info.isEnabled

        override fun children() =
            (0 until info.childCount).mapNotNull { info.getChild(it)?.let(::Node) }
    }

    override fun onServiceConnected() {
        running = true
        Thread(::serve, "seimei watch control").start()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}

    override fun onInterrupt() {}

    override fun onDestroy() {
        running = false
        server?.close()
        // close() does not wake a waiting accept(): a connection of its own does.
        Thread {
            try {
                LocalSocket().use { it.connect(LocalSocketAddress(SOCKET)) }
            } catch (e: IOException) {}
        }
            .start()
        super.onDestroy()
    }

    private fun serve() {
        val s =
            try {
                LocalServerSocket(SOCKET)
            } catch (e: IOException) {
                Log.w("seimei", "watch control: cannot listen on $SOCKET: $e")
                return
            }
        server = s
        while (running) {
            val conn =
                try {
                    s.accept()
                } catch (e: IOException) {
                    break
                }
            conn.use { answer(it) }
        }
    }

    private fun answer(conn: LocalSocket) {
        try {
            if (!WatchTree.allowed(conn.peerCredentials.uid)) {
                Log.w("seimei", "watch control: refused uid ${conn.peerCredentials.uid}")
                return
            }
            conn.soTimeout = 10_000
            val line = conn.inputStream.bufferedReader().readLine() ?: return
            val reply =
                try {
                    JSONObject().put("result", handle(JSONObject(line)))
                } catch (e: Exception) {
                    JSONObject().put("error", e.message ?: e.toString())
                }
            conn.outputStream.write("$reply\n".toByteArray())
            conn.outputStream.flush()
        } catch (e: IOException) {
            Log.w("seimei", "watch control: $e")
        }
    }

    private fun handle(req: JSONObject): Any =
        when (req.str("cmd")) {
            "tree" -> tree()
            "click" -> click(element(req.getInt("ref")), req.optBoolean("long"))
            "scroll" -> scroll(element(req.getInt("ref")), req.str("direction"))
            "set_text" ->
                setText(
                    if (req.has("ref")) element(req.getInt("ref")) else focused(),
                    req.str("text"),
                    req.optBoolean("enter"),
                )
            "volume" -> volume(req)
            else -> throw IllegalArgumentException("no such request: ${req.str("cmd")}")
        }

    private fun tree(): JSONObject {
        val found = mutableListOf<Element>()
        val wins = JSONArray()
        for (w in windows.sortedByDescending { it.layer }) {
            val root = w.root ?: continue
            val nodes = JSONArray()
            WatchTree.flatten(Node(root), 0, found, nodes)
            val o =
                JSONObject()
                    .put("package", root.packageName?.toString().orEmpty())
                    .put("active", w.isActive)
                    .put("nodes", nodes)
            w.title?.let { o.put("title", it.toString()) }
            wins.put(o)
        }
        refs = found
        return JSONObject()
            .put("screen", getSystemService(PowerManager::class.java).isInteractive)
            .put("locked", getSystemService(KeyguardManager::class.java).isKeyguardLocked)
            .put("windows", wins)
    }

    private fun element(ref: Int): Node {
        val e =
            refs.getOrNull(ref - 1) as Node?
                ?: throw IllegalArgumentException("No element [$ref]: read ui_tree again.")
        if (!e.info.refresh() || !e.info.isVisibleToUser)
            throw IllegalStateException("Element [$ref] is gone: read ui_tree again.")
        return e
    }

    private fun focused(): Node =
        Node(
            findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
                ?: throw IllegalStateException("No field has the focus: pass a ref.")
        )

    private fun up(e: Node, test: (Node) -> Boolean): Node? {
        var n: Node? = e
        repeat(6) {
            val cur = n ?: return null
            if (test(cur)) return cur
            n = cur.info.parent?.let(::Node)
        }
        return null
    }

    private fun click(e: Node, long: Boolean): String {
        val target = up(e) { if (long) it.longClickable else it.clickable }
        val action =
            if (long) AccessibilityNodeInfo.ACTION_LONG_CLICK
            else AccessibilityNodeInfo.ACTION_CLICK
        if (target != null && target.info.performAction(action))
            return "${if (long) "Long-clicked" else "Clicked"} ${WatchTree.name(target)}."
        val b = e.bounds
        val (x, y) = (b[0] + b[2]) / 2f to (b[1] + b[3]) / 2f
        if (!tap(x, y, if (long) 800L else 50L))
            throw IllegalStateException("The tap on ${WatchTree.name(e)} did not go through.")
        return "Tapped ${WatchTree.name(e)} at ${x.toInt()},${y.toInt()}."
    }

    private fun tap(x: Float, y: Float, ms: Long): Boolean {
        val stroke = GestureDescription.StrokeDescription(Path().apply { moveTo(x, y) }, 0, ms)
        val done = CountDownLatch(1)
        var ok = false
        val sent =
            dispatchGesture(
                GestureDescription.Builder().addStroke(stroke).build(),
                object : GestureResultCallback() {
                    override fun onCompleted(g: GestureDescription?) {
                        ok = true
                        done.countDown()
                    }

                    override fun onCancelled(g: GestureDescription?) {
                        done.countDown()
                    }
                },
                null,
            )
        return sent && done.await(ms + 2000, TimeUnit.MILLISECONDS) && ok
    }

    private fun scroll(e: Node, direction: String): String {
        val forward =
            WatchTree.forward(direction)
                ?: throw IllegalArgumentException("direction is up, down, left or right")
        val target =
            up(e) { it.scrollable }
                ?: throw IllegalStateException("${WatchTree.name(e)} does not scroll.")
        val action =
            if (forward) AccessibilityNodeInfo.ACTION_SCROLL_FORWARD
            else AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD
        if (!target.info.performAction(action))
            return "${WatchTree.name(target)} does not scroll further that way."
        return "Scrolled ${WatchTree.name(target)} ${if (forward) "forward" else "back"}."
    }

    private fun setText(e: Node, text: String, enter: Boolean): String {
        // The user's passwords and PINs are theirs to type.
        if (e.password) throw IllegalStateException("That is a password field: the user fills it.")
        if (!e.editable) throw IllegalStateException("${WatchTree.name(e)} is not a text field.")
        val args =
            Bundle().apply {
                putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text)
            }
        if (!e.info.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args))
            throw IllegalStateException("${WatchTree.name(e)} refused the text.")
        val name = WatchTree.short(e.cls)
        if (!enter) return "Set the text of $name."
        if (!e.info.performAction(AccessibilityAction.ACTION_IME_ENTER.id))
            return "Set the text of $name; it has no enter."
        return "Set the text of $name and pressed enter."
    }

    private fun volume(req: JSONObject): JSONObject {
        val audio = getSystemService(AudioManager::class.java)
        val name = req.str("stream", "music")
        val stream =
            WatchTree.STREAMS[name]
                ?: throw IllegalArgumentException(
                    "stream is one of ${WatchTree.STREAMS.keys.joinToString()}"
                )
        try {
            if (req.has("set")) {
                val level =
                    req.getInt("set")
                        .coerceIn(
                            audio.getStreamMinVolume(stream),
                            audio.getStreamMaxVolume(stream),
                        )
                audio.setStreamVolume(stream, level, 0)
            }
            if (req.has("change")) {
                val dir =
                    WatchTree.adjust(req.str("change"))
                        ?: throw IllegalArgumentException("change is raise, lower, mute or unmute")
                audio.adjustStreamVolume(stream, dir, 0)
            }
        } catch (e: SecurityException) {
            throw IllegalStateException("The watch keeps the $name volume: ${e.message}")
        }
        val streams = JSONArray()
        for ((n, s) in WatchTree.STREAMS) streams.put(
            JSONObject()
                .put("stream", n)
                .put("level", audio.getStreamVolume(s))
                .put("min", audio.getStreamMinVolume(s))
                .put("max", audio.getStreamMaxVolume(s))
                .put("muted", audio.isStreamMute(s))
        )
        return JSONObject().put("streams", streams)
    }
}
