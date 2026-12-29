package com.hisamiowo.seimei

import org.json.JSONArray
import org.json.JSONObject
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId

/** One row of the chat, built from logged events (a port of the web page's Renderer). */
sealed interface Item {
    val key: String

    data class Day(override val key: String, val t: Double) : Item
    /** anchor: the message this one answers, when something sits between them.
     * reply: the event id that "Reply in chat" answers (a message of seimei's in the trajectory), 0 for none.
     * thread and threadName: the side thread a message of the user's came from.
     * sender: who wrote a user turn that is not the user's ("seimei" in a thread). offer: seimei offers to take this reply to a side thread. voiced: said in a voice call, the user's words or seimei's reply to them: a small wave marks it. */
    data class Msg(override val key: String, val role: String, val text: String, val images: List<String>, val t: Double,
                   val files: List<FileRef> = emptyList(), val anchor: Anchor? = null, val reply: Long = 0,
                   val thread: String = "", val threadName: String = "", val sender: String = "", val offer: Boolean = false,
                   val voiced: Boolean = false, val local: List<LocalRef> = emptyList(),
                   val fromWorker: String = "", val fromName: String = "", val peerHop: Int = 0, val peerCap: Int = 0) : Item
    /** A run of trajectory events, as one line in the chat; goto is the key of the first one. */
    data class Fold(override val key: String, val text: String, val goto: String) : Item
    /** What started a dispatcher turn in the trajectory: "after app-tester finished". */
    data class Trig(override val key: String, val text: String) : Item
    data class Note(override val key: String, val text: String, val level: String, val n: Int = 1, val t: Double = 0.0) : Item
    data class Activity(override val key: String, val steps: List<ActivityStep>) : Item {
        /** Tool calls in this activity, in order. */
        val calls: List<Call> get() = steps.mapNotNull { (it as? ActivityStep.Tool)?.call }
    }
    data class Worker(
        override val key: String, val event: String, val name: String, val worker: String,
        val text: String, val model: String, val cwd: String, val effort: String = "",
        /** An "asks" card that something later settled: "Answered", "Done" (the user marked it) or "Closed". */
        val settled: String? = null,
    ) : Item
    /** A card: Approve/Deny from seimei's own tools and plugins, or (with options) a permission prompt of the agent's.
     * expires is 0 for a shikigami's permission card, which waits. done is the approval_done event once settled.
     * secret is set on a secret card, whose value goes in its own POST. */
    data class Approval(
        override val key: String, val aid: String, val who: String, val action: String, val target: String,
        val detail: String, val expires: Double, val outcome: String?,
        val options: List<Opt> = emptyList(), val sub: String = "", val subagent: Boolean = false, val done: Done? = null,
        val secret: Secret? = null,
    ) : Item
    /** w and h: the picture's size from the server (0 when unknown), so its space is kept before it loads.
     * from and worker: the shikigami or session that showed it, empty for seimei's own. */
    data class Shown(override val key: String, val file: String, val caption: String, val w: Int = 0, val h: Int = 0,
        val from: String = "", val worker: String = "") : Item
    /** A file seimei, a shikigami or a session handed over to download. */
    data class Sent(override val key: String, val file: FileRef, val caption: String, val t: Double = 0.0,
        val from: String = "", val worker: String = "") : Item
    /** An interactive HTML or SVG artifact shown as a collapsed preview card. */
    data class Artifact(override val key: String, val artifact: ArtifactRef, val t: Double = 0.0,
        val from: String = "", val worker: String = "") : Item
    /** A peer-to-peer or shared-channel message hop between shikigami. */
    data class Hop(
        override val key: String, val from: String, val to: String, val text: String,
        val channel: String = "", val isChannel: Boolean = false,
        val recipients: List<String> = emptyList(), val hop: Int = 0, val cap: Int = 0,
        val rotated: Boolean = false,
    ) : Item
}

/** One choice on a permission card: kind once, rule, dir, mode or deny; a rule option carries its rule and where. */
data class Opt(val id: String, val label: String, val kind: String, val rule: String, val where: String, val broad: Boolean)

/** What a secret card asks for: the file name it is saved as, what it is and why; replaces when that name has a value. */
data class Secret(val name: String, val label: String, val reason: String, val multiline: Boolean, val replaces: Boolean)

/** How a card was settled: what was picked (a rule), the note sent with a deny, "chat" when a message settled it. */
data class Done(val outcome: String, val chosen: String, val note: String, val by: String)

/** What the next message answers: an event id, the composer's quote and the lane the event shows in. */
data class ReplyTo(val id: Long, val text: String, val lane: String)

private val CARD_VERB = mapOf("done" to "finished", "failed" to "failed", "asking" to "asks")
private val LEAD_MARK = Regex("^[#>*\\-\\s]+")
private val WHITESPACE = Regex("\\s+")
private val HOME_PREFIX = Regex("^/home/[^/]+")

/** A row the user can reply to (seimei's messages, report, question and approval cards), as the reply; else null. */
fun Item.quote(lane: String): ReplyTo? {
    val id = key.removePrefix("e").toLongOrNull() ?: return null
    return when (this) {
        is Item.Msg -> if (role == "assistant") ReplyTo(id, text, lane) else null
        is Item.Worker -> CARD_VERB[event]?.let { verb ->
            ReplyTo(id, "$name $verb: ${(text.lineSequence().firstOrNull { it.isNotBlank() } ?: "").replace(LEAD_MARK, "").trim()}", lane)
        }
        is Item.Approval -> ReplyTo(id, "$who wants to $target", lane)
        else -> null
    }
}

/** A chip quoting another message; a tap goes to it (lane "c": the chat, "t": the trajectory). */
data class Anchor(val text: String, val goto: String, val lane: String)

fun anchorText(text: String) = text.replace(WHITESPACE, " ").trim().let { if (it.length > 60) it.take(60) + "…" else it }

/** Events in lane "t" happened on their own (events.rs): the trajectory gets them whole, the chat a fold line. */
fun JSONObject.inTraj() = str("lane") == "t"

/** Shikigami id -> its open "asks" card, wherever it was drawn: a report in the trajectory settles a card in the chat. */
class Asks : HashMap<String, Pair<Chat, Int>>()

private val ENDED = mapOf("done" to "finished", "failed" to "failed", "stopped" to "was stopped", "interrupted" to "was interrupted")

/** A file stored on the server (uploads.rs), downloaded only when tapped. */
data class FileRef(val id: String, val name: String, val size: Long, val kind: String)

fun JSONObject.fileRef(id: String = str("id")) = FileRef(id, str("name"), optLong("size"), str("kind"))

/** An interactive HTML or SVG artifact stored on the server (artifacts.rs), loaded only when opened. */
data class ArtifactRef(val id: String, val title: String, val kind: String, val size: Long, val url: String)

/** A file a session's prompt attached from the host, opened through api/local; no path when the server denies it, size -1 when unknown. */
data class LocalRef(val path: String, val name: String, val size: Long, val kind: String)

fun JSONObject.localRef() = LocalRef(str("path"), str("name"), optLong("size", -1), str("kind"))

/** The server deletes files after this long (uploads.rs KEEP_DAYS); older chips show as expired. */
const val KEEP_SECONDS = 30 * 86400.0

fun expired(t: Double, now: Double = System.currentTimeMillis() / 1000.0) = t > 0 && now - t > KEEP_SECONDS

fun sizeText(n: Long) = if (n >= 1 shl 20) "%.1f MB".format(n / 1048576.0) else "${maxOf(1L, Math.round(n / 1024.0))} KB"

/** One step inside a collapsed activity group: a tool call, thinking block, or quiet worker update. */
sealed interface ActivityStep {
    data class Tool(val call: Call) : ActivityStep
    data class Thought(val text: String) : ActivityStep
    data class WorkerNote(val worker: Item.Worker) : ActivityStep
}

data class Call(val id: String, val name: String, val summary: String, val running: Boolean = true,
                val error: Boolean = false, val out: String = "", val command: String = "")

/** A system line repeated within this many seconds counts up on the first one instead of showing again. */
const val REPEAT = 900.0

/** Seconds after a card settles in which trajectory events get no fold line under it, as on the web. */
const val AFTER_CARD = 300.0

fun dayOf(t: Double, zone: ZoneId = ZoneId.systemDefault()): LocalDate =
    Instant.ofEpochMilli((t * 1000).toLong()).atZone(zone).toLocalDate()

fun JSONObject.str(k: String) = optString(k, "").let { if (it == "null") "" else it }

fun JSONArray?.objects(): List<JSONObject> = if (this == null) emptyList() else List(length()) { getJSONObject(it) }

/** Numeric event id encoded in an item key (`"e123"` -> `123L`), or `0L` for synthetic/string keys. */
fun eventIdOf(item: Item): Long =
    if (item.key.startsWith("e")) item.key.substring(1).toLongOrNull() ?: 0L else 0L

/** Highest numeric event id present in [rows], or `0L` if none. */
fun maxEventId(rows: List<Item>): Long = rows.maxOfOrNull(::eventIdOf) ?: 0L

/** Count of persisted rows with numeric id strictly greater than [sinceId] (includes hoisted replies, ignores older history prepends). */
fun missedSince(rows: List<Item>, sinceId: Long): Int = rows.count { eventIdOf(it) > sinceId }

class Chat(private val zone: ZoneId = ZoneId.systemDefault(), private val lane: String = "c", private val asks: Asks = Asks()) {
    val items = ArrayList<Item>()
    /** Texts of messages by event id, for anchors and "Reply in chat". */
    val said = HashMap<Long, String>()
    // Chat: the open fold line and what it names, the user's last message, and whether something sits after it.
    private var fold = -1
    private val reports = ArrayList<String>()
    private val notesSeen = ArrayList<String>()
    private var lastUser = 0L
    private var between = false
    // Recent user message anchors so a late reply from an earlier turn renders before the next user message.
    private class UserMark(val id: Long, val startIdx: Int, val prevUser: Long, var prevBetween: Boolean)
    private val users = ArrayList<UserMark>()
    private var maxAnsweredRe = 0L
    // Trajectory: the dispatcher turn being drawn.
    private var turn = 0L
    private var from = 0L
    private var day: LocalDate? = null
    private var activity = -1
    private val tools = HashMap<String, Int>()
    private val notes = HashMap<String, Int>()
    private val approvals = HashMap<String, Int>()
    private val outcomes = HashMap<String, Done>()
    private val doneAt = HashMap<String, Double>()
    /** The approval card drawn last, if nothing came after it, and when it settled (0 while it waits). */
    private var card: Pair<String, Double>? = null
    /** Where each message sits in items, by event id: an offer marks the reply it is about. */
    private val msgAt = HashMap<Long, Int>()
    private var seq = 0
    /** The user's spoken messages in a voice call, by event id: seimei's replies to them carry the wave too. */
    private val spoken = HashSet<Long>()

    val waiting get() = approvals.keys.count { it !in outcomes }

    /** What the last item says happened ("dev finished"): a trigger line right after it that repeats it is left out, as on the web. */
    private var lastSaid: String? = null

    private fun put(item: Item): Int {
        items.add(item)
        lastSaid = null
        card = null
        return items.size - 1
    }

    private fun hoistTarget(re: Long): UserMark? {
        if (lane != "c" || re <= 0L) return null
        val u = users.firstOrNull { it.id > re } ?: return null
        return if (maxAnsweredRe < u.id && u.startIdx in 0..items.size) u else null
    }

    /** Placement of the streaming live bubble in a reversed list (`items.asReversed()`): -1 for bottom, 0 for above pending, or k > 0 for hoisted right above the target user row. */
    fun liveInsertIndex(re: Long, hasPending: Boolean): Int {
        if (lane != "c" || re <= 0L) return -1
        val u = hoistTarget(re)
        if (u != null) return items.size - u.startIdx
        return if (hasPending && lastUser == re) 0 else -1
    }

    private fun insertAt(idx: Int, item: Item): Int {
        items.add(idx, item)
        if (fold >= idx) fold++
        if (activity >= idx) activity++
        for (k in tools.keys.toList()) tools[k]?.let { if (it >= idx) tools[k] = it + 1 }
        for (k in notes.keys.toList()) notes[k]?.let { if (it >= idx) notes[k] = it + 1 }
        for (k in approvals.keys.toList()) approvals[k]?.let { if (it >= idx) approvals[k] = it + 1 }
        for (k in msgAt.keys.toList()) msgAt[k]?.let { if (it >= idx) msgAt[k] = it + 1 }
        for (k in asks.keys.toList()) asks[k]?.let { (owner, i) ->
            if (owner === this && i >= idx) asks[k] = owner to (i + 1)
        }
        val shifted = users.map { u -> if (u.startIdx >= idx) UserMark(u.id, u.startIdx + 1, u.prevUser, u.prevBetween) else u }
        users.clear()
        users.addAll(shifted)
        return idx
    }

    private fun trig(key: String, why: String) {
        if (why.isNotEmpty() && why == lastSaid) return
        put(Item.Trig(key, if (why.isEmpty()) "on its own" else "after $why"))
    }

    private fun note(text: String, level: String, t: Double, key: String) {
        val i = notes[text]
        val seen = i?.let { items[it] as? Item.Note }
        if (seen != null && t - seen.t < REPEAT) {
            items[i] = seen.copy(n = seen.n + 1, t = if (t > 0) t else seen.t)
            return
        }
        notes[text] = put(Item.Note(key, text, level, 1, t))
    }

    /** A local line (like a failed send) that is not in the log. */
    fun local(text: String, level: String = "error") {
        activity = -1
        put(Item.Note("local${seq++}", text, level))
    }

    private fun keyOf(ev: JSONObject) = when (val id = ev.opt("id")) {
        // The event log numbers events; a session's transcript names them by uuid.
        is Number -> "e${id.toLong()}"
        is String -> "s$id"
        else -> "x${seq++}"
    }

    private fun daily(t: Double) {
        if (t > 0) {
            val d = dayOf(t, zone)
            if (d != day) {
                day = d
                put(Item.Day("d$d-${seq++}", t))
            }
        }
    }

    private fun settle(i: Int, word: String) {
        (items[i] as? Item.Worker)?.let { items[i] = it.copy(settled = word) }
    }

    /** An event of the trajectory, seen from the chat: one line per run, naming the shikigami reports first.
     * A run with nothing to name (seimei handling the user's sessions on its own, say) leaves no line: the trajectory has it. */
    fun fold(ev: JSONObject) {
        val type = ev.str("type")
        if (type == "tool_result" || type == "approval_done") return
        // What a settled card set off right after it stays in the trajectory: the card's state line says enough.
        card?.let { (_, done) -> if (done > 0 && ev.optDouble("t", 0.0) - done <= AFTER_CARD) return }
        val label = when (type) {
            "worker" -> "${ev.str("name")} ${ENDED[ev.str("event")] ?: ev.str("event")}"
            "peer_message" -> "${ev.str("from_name").ifEmpty { ev.str("from_worker") }} → ${ev.str("to_name").ifEmpty { ev.str("to_worker") }}"
            "channel_message" -> "${ev.str("from_name").ifEmpty { ev.str("from_worker") }} → #${ev.str("channel")}"
            "system" -> noteText(ev).removeSuffix(".")
            "rate_limit" -> limitText(ev)
            // A reply of the user's turn that seimei marked trajectory:.
            "assistant" -> if (ev.optLong("re") > 0) "a reply to you" else ""
            else -> ""
        }
        if (label.isEmpty() && fold < 0) return
        daily(ev.optDouble("t", 0.0).let { if (it.isNaN()) 0.0 else it })
        val key = keyOf(ev)
        if (fold < 0) {
            reports.clear()
            notesSeen.clear()
            fold = put(Item.Fold("f$key", "", key))
            activity = -1
            between = true
        }
        val list = if (type == "worker") reports else notesSeen
        if (label.isNotEmpty() && label !in list) list.add(label)
        val all = reports + notesSeen
        val shown = all.take(maxOf(1, minOf(3, reports.size)))
        val text = shown.joinToString(", ") + if (all.size > shown.size) "${if (shown.size > 1) "," else ""} and ${all.size - shown.size} more" else ""
        items[fold] = (items[fold] as Item.Fold).copy(text = text)
    }

    fun add(ev: JSONObject) {
        val type = ev.str("type")
        val t = ev.optDouble("t", 0.0).let { if (it.isNaN()) 0.0 else it }
        val key = keyOf(ev)
        if (type == "approval_done") {
            val aid = ev.str("aid")
            val done = Done(ev.str("outcome"), ev.str("chosen"), ev.str("note"), ev.str("by"))
            outcomes[aid] = done
            doneAt[aid] = if (t > 0) t else System.currentTimeMillis() / 1000.0
            if (card?.first == aid) card = aid to doneAt.getValue(aid)
            approvals[aid]?.let { i -> items[i] = (items[i] as Item.Approval).copy(outcome = done.outcome, done = done) }
            return
        }
        if (type == "offer") {
            msgAt[ev.optLong("re")]?.let { i -> (items[i] as? Item.Msg)?.let { items[i] = it.copy(offer = true) } }
            return
        }
        val id = ev.optLong("id")
        val re = ev.optLong("re")
        val hoist = if (type == "assistant" && !ev.optBoolean("re_pin") && re > 0L) hoistTarget(re) else null
        if (type != "tool_result" && hoist == null) fold = -1
        if (hoist == null) daily(t)
        // Each dispatcher turn in the trajectory opens with what started it.
        val turnId = ev.optLong("turn")
        if (lane == "t" && turnId > 0 && turnId != turn && type != "tool_result") {
            turn = turnId
            activity = -1
            trig("g$key", ev.str("why"))
        } else if (lane == "t" && turnId == 0L) turn = 0
        // The part of an event turn that came to the chat (a picture, a reply for the user) says what started it.
        val fromId = ev.optLong("from")
        if (lane == "c" && hoist == null && fromId > 0 && fromId != from && type != "tool_result") {
            from = fromId
            activity = -1
            trig("from$key", ev.str("why"))
        } else if (lane == "c" && hoist == null && fromId == 0L) from = 0
        // The summoned card already says it; a question shows as its own card (as on the web).
        if (type == "tool" && ev.str("name") in setOf("mcp__seimei__summon", "AskUserQuestion", "mcp__seimei__ask")) return
        if (type == "tool") {
            val call = Call(ev.str("tool_id"), ev.str("name"), ev.str("summary"), command = ev.str("command"))
            val step = ActivityStep.Tool(call)
            if (activity < 0) activity = put(Item.Activity(key, listOf(step)))
            else {
                val a = items[activity] as Item.Activity
                items[activity] = a.copy(steps = a.steps + step)
            }
            tools[call.id] = activity
            return
        }
        if (type == "tool_result") {
            val i = tools[ev.str("tool_id")] ?: return
            val a = items[i] as Item.Activity
            val tid = ev.str("tool_id")
            items[i] = a.copy(steps = a.steps.map { step ->
                val c = (step as? ActivityStep.Tool)?.call
                if (c != null && c.id == tid && c.running) {
                    val text = ev.str("text")
                    val out = if (text.isNotEmpty() || c.command.isNotEmpty()) text else "No output"
                    ActivityStep.Tool(c.copy(running = false, error = ev.optBoolean("error"), out = out))
                } else step
            })
            return
        }
        if (type == "update" || type == "reasoning") {
            val text = ev.str("text").trim()
            if (text.isEmpty()) return
            val step = ActivityStep.Thought(text)
            if (activity < 0) activity = put(Item.Activity(key, listOf(step)))
            else {
                val a = items[activity] as Item.Activity
                items[activity] = a.copy(steps = a.steps + step)
            }
            return
        }
        if (hoist == null) activity = -1
        // A voice call flows into the chat like typed messages, with a wave: no card, no summary.
        if (type == "voice_end" || type == "voice_summary") return
        // A Phonic call's own lines, from before direct calls: the user's words and the partner's, as messages.
        if (type == "voice") return add(JSONObject(ev.toString()).put("type", if (ev.str("who") == "user") "user" else "assistant").put("voice", true))
        if (type == "user" && ev.str("from_worker").isNotEmpty()) {
            val ch = ev.str("channel")
            val isChan = ch.isNotEmpty()
            val from = ev.str("from_name").ifEmpty { ev.str("from_worker") }
            val body = PEER_HDR_RE.replaceFirst(ev.str("text"), "")
            put(Item.Hop(key, from, if (isChan) "#$ch" else "peer", body, channel = ch, isChannel = isChan,
                hop = ev.optInt("peer_hop"), cap = ev.optInt("peer_cap")))
            return
        }
        if (type == "user" || type == "assistant") {
            if (id > 0) said[id] = ev.str("text")
            val anchor = when {
                type == "user" && ev.str("quote").isNotEmpty() ->
                    Anchor(anchorText(ev.str("quote")), "e${ev.optLong("quote_id")}", ev.str("quote_lane").ifEmpty { "t" })
                hoist != null ->
                    if ((re != hoist.prevUser || hoist.prevBetween) && (said.containsKey(re) || ev.str("re_text").isNotEmpty()))
                        Anchor(anchorText(said[re] ?: ev.str("re_text")), "e$re", "c")
                    else null
                // A reply far from what it answers says which message that was.
                // re_pin: seimei named the message (re:), so the chip shows even right after it.
                type == "assistant" && re > 0 && (ev.optBoolean("re_pin") || re != lastUser || between)
                    && (said.containsKey(re) || ev.str("re_text").isNotEmpty()) ->
                    Anchor(anchorText(said[re] ?: ev.str("re_text")), "e$re", "c")
                else -> null
            }
            val userStart = if (type == "user") items.size else -1
            if (type == "user") {
                if (lane == "c" && id > 0L) {
                    users.add(UserMark(id, userStart, lastUser, between))
                    if (users.size > 64) users.removeAt(0)
                }
                lastUser = id
                between = false
            } else if (hoist != null) {
                if (re > maxAnsweredRe) maxAnsweredRe = re
                hoist.prevBetween = false
            } else {
                if (re > maxAnsweredRe) maxAnsweredRe = re
                if (anchor != null) between = false
            }
            if (type == "user" && ev.optBoolean("voice")) spoken.add(id)
            val voiced = ev.optBoolean("voice") || (type == "assistant" && re in spoken)
            val imgs = ev.optJSONArray("images")
            val files = ev.optJSONArray("files")
            val local = ev.optJSONArray("attachments").objects().map { it.localRef() }
            val fromWorker = ev.str("from_worker")
            val fromName = ev.str("from_name")
            val peerHop = ev.optInt("peer_hop")
            val peerCap = ev.optInt("peer_cap")
            val rawText = ev.str("text")
            val bodyText = if (fromWorker.isNotEmpty()) PEER_PREFIX.replaceFirst(rawText, "") else rawText
            val msg = Item.Msg(key, type, bodyText, List(imgs?.length() ?: 0) { imgs!!.getString(it) }, t,
                List(files?.length() ?: 0) { files!!.getJSONObject(it).fileRef() }, anchor,
                if (lane == "t" && type == "assistant") id else 0,
                thread = ev.str("thread"), threadName = ev.str("thread_name"),
                // "from" is a number on seimei's events (the turn's trigger), a name on a thread's
                sender = (ev.opt("from") as? String).orEmpty(), voiced = voiced, local = local,
                fromWorker = fromWorker, fromName = fromName, peerHop = peerHop, peerCap = peerCap)
            val at = if (hoist != null) insertAt(hoist.startIdx, msg) else put(msg)
            if (id > 0) msgAt[id] = at
            return
        }
        // What the turn itself shows (lane c: a summoned card, a picture) does not come between.
        if (ev.str("lane") != "c") between = true
        when (type) {
            "system" -> note(noteText(ev), ev.str("level"), t, key)
            "peer_message" -> put(Item.Hop(
                key,
                ev.str("from_name").ifEmpty { ev.str("from_worker") },
                ev.str("to_name").ifEmpty { ev.str("to_worker") },
                ev.str("text"),
                channel = ev.str("channel"),
                isChannel = false,
                hop = ev.optInt("hop"),
                cap = ev.optInt("cap"),
                rotated = ev.optBoolean("rotated"),
            ))
            "channel_message" -> {
                val ch = ev.str("channel")
                val arr = ev.optJSONArray("recipients")
                val recs = if (arr != null) List(arr.length()) { arr.optString(it) }.filter { it.isNotEmpty() } else emptyList()
                put(Item.Hop(
                    key,
                    ev.str("from_name").ifEmpty { ev.str("from_worker") },
                    "#$ch",
                    ev.str("text"),
                    channel = ch,
                    isChannel = true,
                    recipients = recs,
                    hop = ev.optInt("hop"),
                    cap = ev.optInt("cap"),
                ))
            }
            "worker" -> {
                val event = ev.str("event")
                val wid = ev.str("worker")
                if (event != "summoned") asks.remove(wid)?.let { (owner, i) ->
                    owner.settle(i, when {
                        event == "settled" && ev.str("by") == "user" -> "Done"
                        event in setOf("replied", "done", "settled") -> "Answered"
                        else -> "Closed"
                    })
                }
                if (event == "replied" || event == "settled") {
                    Unit
                } else if (event in WORKER_CARDS) {
                    if (event == "asking") asks[wid] = this to items.size
                    put(Item.Worker(key, event, ev.str("name"), ev.str("worker"), ev.str("text"), ev.str("model"), ev.str("cwd"),
                        ev.str("effort")))
                    lastSaid = "${ev.str("name")} ${ENDED[event] ?: event}"
                } else {
                    val what = if (event == "stopped") "was stopped" else "was interrupted by a restart"
                    put(Item.Note(key, "${ev.str("name")} $what", ""))
                }
            }
            "image" -> put(Item.Shown(key, ev.str("file"), ev.str("caption"), ev.optInt("w"), ev.optInt("h"), ev.str("from"), ev.str("worker")))
            // "file", not "id": the event log numbers every event with its own id.
            "file" -> put(Item.Sent(key, ev.fileRef(ev.str("file")), ev.str("caption"), t, ev.str("from"), ev.str("worker")))
            "artifact" -> {
                val aid = ev.str("artifact").ifEmpty { ev.str("url").substringAfterLast('/') }
                val url = ev.str("url").ifEmpty { "/api/artifacts/$aid" }
                put(Item.Artifact(key, ArtifactRef(aid, ev.str("title"), ev.str("kind"), ev.optLong("size"), url), t, ev.str("from"), ev.str("worker")))
            }
            "approval" -> {
                val aid = ev.str("aid")
                approvals[aid] = put(Item.Approval(key, aid, ev.str("who"), ev.str("action"), ev.str("target"),
                    ev.str("detail"), ev.optDouble("expires", 0.0).let { if (it.isNaN()) 0.0 else it }, outcomes[aid]?.outcome,
                    ev.optJSONArray("options")?.let { a -> (0 until a.length()).map { a.getJSONObject(it) }.map { o ->
                        Opt(o.str("id"), o.str("label"), o.str("kind"), o.str("rule"), o.str("where").ifEmpty { o.str("sub") }, o.optBoolean("broad")) } }
                        ?: emptyList(),
                    ev.str("sub"), ev.optBoolean("subagent"), outcomes[aid],
                    ev.optJSONObject("secret")?.let { s ->
                        Secret(s.str("name"), s.str("label"), s.str("reason"), s.optBoolean("multiline"), s.optBoolean("replaces")) }))
                card = aid to (doneAt[aid] ?: 0.0)
            }
            "rate_limit" -> put(Item.Note(key, limitText(ev), if (ev.str("status") == "rejected") "error" else "warn"))
        }
    }

    companion object {
        val WORKER_CARDS = setOf("summoned", "done", "failed", "asking")
        private val PEER_PREFIX = Regex("^\\[from (?:peer|#)[^\\]]+\\]\\s*\\n?")
        private val PEER_HDR_RE = Regex("^\\[from (?:peer|#)[^\\]]*\\]\\n?")
    }
}

fun limitText(ev: JSONObject): String {
    val name = mapOf("five_hour" to "5-hour", "seven_day" to "Weekly")[ev.str("window")] ?: ev.str("window")
    val status = ev.str("status")
    // A warning comes when usage runs ahead of pace for the window, at any level, so it says how much is used.
    val used = if (ev.has("utilization") && !ev.isNull("utilization"))
        "${pct(ev.optDouble("utilization"))} used, " else ""
    val what = when (status) {
        "rejected" -> "limit reached"
        "allowed" -> "limit cleared"
        else -> "${used}ahead of pace"
    }
    val resets = ev.optDouble("resets_at", 0.0)
    return "$name $what" + if (resets > 0 && status != "allowed") ", resets ${resetsAt(resets)}" else ""
}

/** "16:00" today, "thu 16:00" on another day. */
fun resetsAt(t: Double): String {
    val at = Instant.ofEpochMilli((t * 1000).toLong()).atZone(ZoneId.systemDefault())
    if (at.toLocalDate() == java.time.LocalDate.now()) return clock(t)
    return at.dayOfWeek.getDisplayName(java.time.format.TextStyle.SHORT, java.util.Locale.ENGLISH).lowercase() +
        " " + clock(t)
}

// A server note's times in this device's clock: "clock" pairs each time with its text in the note.
fun noteText(ev: JSONObject): String {
    var text = ev.str("text")
    val pairs = ev.optJSONArray("clock") ?: return text
    for (i in 0 until pairs.length()) pairs.optJSONArray(i)?.let { text = text.replace(it.optString(1), clock(it.optDouble(0))) }
    return text
}

// The locale's short time, as the web page shows it ("6:13 PM" in English)

fun clock(t: Double): String =
    java.time.format.DateTimeFormatter.ofLocalizedTime(java.time.format.FormatStyle.SHORT)
        .format(Instant.ofEpochMilli((t * 1000).toLong()).atZone(ZoneId.systemDefault())).replace('\u202f', ' ')

fun plural(n: Int, one: String, many: String) = if (n == 1) one else "$n $many"

/** Map built-in plugin tool prefixes onto mcp__seimei__ for shared phrasing. */
private val PLUGIN_TOOL = Regex("^mcp__(desktop|browser|music|queue|watch)__")

/** "ran 3 commands", "read a file": what a group of tool calls did. */
fun phrase(tool: String, n: Int): String = phraseOf(PLUGIN_TOOL.replace(tool, "mcp__seimei__"), n)

private fun phraseOf(name: String, n: Int): String = when {
    name == "Bash" -> "ran ${plural(n, "a command", "commands")}"
    name == "Read" -> "read ${plural(n, "a file", "files")}"
    name in setOf("Edit", "Write", "MultiEdit", "NotebookEdit") -> "edited ${plural(n, "a file", "files")}"
    name in setOf("Grep", "Glob") -> if (n == 1) "searched the files" else "searched $n times"
    name == "WebSearch" -> "searched the web"
    name == "WebFetch" -> "opened ${plural(n, "a page", "pages")}"
    name in setOf("Agent", "Task") -> "started ${plural(n, "a subagent", "subagents")}"
    name in setOf("TodoWrite", "TaskCreate", "TaskUpdate", "TaskList", "TaskGet") -> "updated its steps"
    name == "ToolSearch" -> "loaded tools"
    name == "AskUserQuestion" || name == "mcp__seimei__ask" -> if (n == 1) "asked you a question" else "asked you $n questions"
    name == "mcp__seimei__workers" -> "checked the shikigami"
    name == "mcp__seimei__peek" -> if (n == 1) "checked a shikigami" else "checked shikigami $n times"
    name == "mcp__seimei__session_peek" -> if (n == 1) "checked a session" else "checked sessions $n times"
    name == "mcp__seimei__screenshot" -> if (n == 1) "took a screenshot" else "took $n screenshots"
    name == "mcp__seimei__message" -> if (n == 1) "messaged a shikigami" else "sent $n shikigami messages"
    name == "mcp__shikigami__message_peer" -> if (n == 1) "messaged a peer" else "sent $n peer messages"
    name == "mcp__shikigami__broadcast_channel" -> if (n == 1) "broadcast to a channel" else "sent $n channel broadcasts"
    name == "mcp__seimei__stop" -> "stopped a shikigami"
    name == "mcp__seimei__archive" -> if (n == 1) "archived a shikigami" else "archived $n shikigami"
    name == "mcp__seimei__show_image" -> if (n == 1) "showed you an image" else "showed you $n images"
    name == "mcp__seimei__send_file" -> if (n == 1) "sent you a file" else "sent you $n files"
    name == "mcp__seimei__show_artifact" -> if (n == 1) "showed you an artifact" else "showed you $n artifacts"
    name == "mcp__seimei__browser_tabs" -> "looked at your tabs"
    name == "mcp__seimei__browser_read" -> if (n == 1) "read a page" else "read $n page parts"
    name == "mcp__seimei__browser_open" -> if (n == 1) "opened a tab" else "opened $n tabs"
    name == "mcp__seimei__browser_switch" -> "switched tabs"
    name == "mcp__seimei__browser_close" -> "closed tabs"
    name == "mcp__seimei__browser_download" -> if (n == 1) "started a download" else "started $n downloads"
    name == "mcp__seimei__browser_downloads" -> "checked the downloads"
    else -> {
        val short = if (name.startsWith("mcp__")) name.split("__").last().replace('_', ' ') else name
        if (n == 1) "used $short" else "used $short $n times"
    }
}

/** What a call that still runs does: "running a command". */
fun doingPhrase(name: String): String = when {
    name == "Bash" -> "running a command"
    name == "Read" -> "reading a file"
    name in setOf("Edit", "Write", "MultiEdit", "NotebookEdit") -> "editing a file"
    name in setOf("Grep", "Glob") -> "searching the files"
    name == "WebSearch" -> "searching the web"
    name == "WebFetch" -> "opening a page"
    name in setOf("Agent", "Task") -> "running a subagent"
    name == "mcp__shikigami__message_peer" -> "messaging a peer"
    name == "mcp__shikigami__broadcast_channel" -> "broadcasting to a channel"
    else -> "using " + if (name.startsWith("mcp__")) name.split("__").last().replace('_', ' ') else name
}

/** Default chat view: drops redundant trajectory fold/trigger lines and collapses contiguous tool/thought/worker-done runs into one quiet pill. */
fun compactChatItems(rows: List<Item>): List<Item> {
    val out = ArrayList<Item>(rows.size)
    var quietKey: String? = null
    val quietSteps = ArrayList<ActivityStep>()
    fun flushQuiet() {
        val k = quietKey ?: return
        out.add(Item.Activity(k, quietSteps.toList()))
        quietKey = null
        quietSteps.clear()
    }
    for (item in rows) {
        when {
            item is Item.Fold || item is Item.Trig -> continue
            item is Item.Activity -> {
                if (quietKey == null) quietKey = item.key
                quietSteps.addAll(item.steps)
            }
            item is Item.Worker && item.event in setOf("summoned", "done") -> {
                if (quietKey == null) quietKey = item.key
                quietSteps.add(ActivityStep.WorkerNote(item))
            }
            else -> {
                flushQuiet()
                out.add(item)
            }
        }
    }
    flushQuiet()
    return out
}

/** Label for an activity pill covering tools, thoughts, and folded worker updates. */
fun activityStepsLabel(steps: List<ActivityStep>, live: String? = null): String {
    val calls = steps.mapNotNull { (it as? ActivityStep.Tool)?.call }
    val workerNotes = steps.count { it is ActivityStep.WorkerNote }
    if (calls.isEmpty()) {
        return when {
            workerNotes > 0 -> plural(workerNotes, "1 agent update", "agent updates").cap()
            else -> "Thought"
        }
    }
    val base = activityLabel(calls, live)
    return if (workerNotes > 0) "$base, ${plural(workerNotes, "1 agent update", "agent updates")}" else base
}

/** The calls done so far, then the one still running (live, or not yet streaming) as what it does now. */
fun activityLabel(calls: List<Call>, live: String? = null): String {
    if (calls.isEmpty()) return "Thought"
    val now = live ?: calls.lastOrNull { it.running }?.id
    val counts = LinkedHashMap<String, Int>()
    for (c in calls) if (c.id != now) counts[c.name] = (counts[c.name] ?: 0) + 1
    val parts = counts.entries.map { phrase(it.key, it.value) } + listOfNotNull(calls.firstOrNull { it.id == now }?.let { doingPhrase(it.name) })
    return parts.joinToString(", ").replaceFirstChar { it.uppercase() }
}

/** How long something has run: 42s, 4m 12s, 1h 5m. */
fun elapsed(since: Double, now: Long = System.currentTimeMillis()): String {
    val s = maxOf(0L, (now / 1000.0 - since).toLong())
    return when {
        s < 60 -> "${s}s"
        s < 3600 -> "${s / 60}m ${s % 60}s"
        else -> "${s / 3600}h ${s % 3600 / 60}m"
    }
}

fun home(path: String) = path.replace(HOME_PREFIX, "~")
