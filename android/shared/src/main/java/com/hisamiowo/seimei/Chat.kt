package com.hisamiowo.seimei

import java.time.*
import org.json.JSONObject

sealed interface Item {
    val key: String

    data class Day(override val key: String, val t: Double) : Item

    data class Msg(
        override val key: String,
        val role: String,
        val text: String,
        val images: List<String>,
        val t: Double,
        val files: List<FileRef> = emptyList(),
        val anchor: Anchor? = null,
        val reply: Long = 0,
        val thread: String = "",
        val threadName: String = "",
        val sender: String = "",
        val offer: Boolean = false,
        val voiced: Boolean = false,
        val local: List<LocalRef> = emptyList(),
        val fromWorker: String = "",
        val fromName: String = "",
        val peerHop: Int = 0,
        val peerCap: Int = 0,
    ) : Item

    data class Fold(override val key: String, val text: String, val goto: String) : Item

    data class Trig(override val key: String, val text: String) : Item

    data class Note(
        override val key: String,
        val text: String,
        val level: String,
        val n: Int = 1,
        val t: Double = 0.0,
    ) : Item

    data class Activity(override val key: String, val steps: List<ActivityStep>) : Item {
        val calls: List<Call>
            get() = steps.mapNotNull { (it as? ActivityStep.Tool)?.call }
    }

    data class Worker(
        override val key: String,
        val event: String,
        val name: String,
        val worker: String,
        val text: String,
        val model: String,
        val cwd: String,
        val effort: String = "",
        val settled: String? = null,
    ) : Item

    data class Approval(
        override val key: String,
        val aid: String,
        val who: String,
        val action: String,
        val target: String,
        val detail: String,
        val expires: Double,
        val outcome: String?,
        val options: List<Opt> = emptyList(),
        val sub: String = "",
        val subagent: Boolean = false,
        val done: Done? = null,
        val secret: Secret? = null,
    ) : Item

    data class Shown(
        override val key: String,
        val file: String,
        val caption: String,
        val w: Int = 0,
        val h: Int = 0,
        val from: String = "",
        val worker: String = "",
    ) : Item

    data class Sent(
        override val key: String,
        val file: FileRef,
        val caption: String,
        val t: Double = 0.0,
        val from: String = "",
        val worker: String = "",
    ) : Item

    data class Artifact(
        override val key: String,
        val artifact: ArtifactRef,
        val t: Double = 0.0,
        val from: String = "",
        val worker: String = "",
    ) : Item

    data class Hop(
        override val key: String,
        val from: String,
        val to: String,
        val text: String,
        val channel: String = "",
        val isChannel: Boolean = false,
        val recipients: List<String> = emptyList(),
        val hop: Int = 0,
        val cap: Int = 0,
        val rotated: Boolean = false,
    ) : Item
}

data class Opt(
    val id: String,
    val label: String,
    val kind: String,
    val rule: String,
    val where: String,
    val broad: Boolean,
)

data class Secret(
    val name: String,
    val label: String,
    val reason: String,
    val multiline: Boolean,
    val replaces: Boolean,
)

data class Done(val outcome: String, val chosen: String, val note: String, val by: String)

data class ReplyTo(val id: Long, val text: String, val lane: String)

private val CARD_VERB = mapOf("done" to "finished", "failed" to "failed", "asking" to "asks")
private val LEAD_MARK = Regex("^[#>*\\-\\s]+")
private val WHITESPACE = Regex("\\s+")
private val HOME_PREFIX = Regex("^/home/[^/]+")

fun Item.quote(lane: String): ReplyTo? {
    val id = key.removePrefix("e").toLongOrNull() ?: return null
    return when (this) {
        is Item.Msg -> if (role == "assistant") ReplyTo(id, text, lane) else null
        is Item.Worker ->
            CARD_VERB[event]?.let {
                val first =
                    (text.lineSequence().firstOrNull { l -> l.isNotBlank() } ?: "")
                        .replace(LEAD_MARK, "")
                        .trim()
                ReplyTo(id, "$name $it: $first", lane)
            }
        is Item.Approval -> ReplyTo(id, "$who wants to $target", lane)
        else -> null
    }
}

data class Anchor(val text: String, val goto: String, val lane: String)

fun anchorText(text: String) =
    text.replace(WHITESPACE, " ").trim().let { if (it.length > 60) it.take(60) + "…" else it }

fun JSONObject.inTraj() = str("lane") == "t"

class Asks : HashMap<String, Pair<Chat, Int>>()

private val ENDED =
    mapOf(
        "done" to "finished",
        "failed" to "failed",
        "stopped" to "was stopped",
        "interrupted" to "was interrupted",
    )

data class FileRef(val id: String, val name: String, val size: Long, val kind: String)

fun JSONObject.fileRef(id: String = str("id")) =
    FileRef(id, str("name"), optLong("size"), str("kind"))

data class ArtifactRef(
    val id: String,
    val title: String,
    val kind: String,
    val size: Long,
    val url: String,
)

data class LocalRef(val path: String, val name: String, val size: Long, val kind: String)

fun JSONObject.localRef() = LocalRef(str("path"), str("name"), optLong("size", -1), str("kind"))

const val KEEP_SECONDS = 30 * 86400.0

fun expired(t: Double, now: Double = System.currentTimeMillis() / 1000.0) =
    t > 0 && now - t > KEEP_SECONDS

fun sizeText(n: Long) =
    if (n >= 1 shl 20) "%.1f MB".format(n / 1048576.0)
    else "${maxOf(1L, Math.round(n / 1024.0))} KB"

sealed interface ActivityStep {
    data class Tool(val call: Call) : ActivityStep

    data class Thought(val text: String) : ActivityStep

    data class WorkerNote(val worker: Item.Worker) : ActivityStep

    data class HopNote(val hop: Item.Hop) : ActivityStep
}

data class Call(
    val id: String,
    val name: String,
    val summary: String,
    val running: Boolean = true,
    val error: Boolean = false,
    val out: String = "",
    val command: String = "",
)

const val REPEAT = 900.0
const val AFTER_CARD = 300.0

fun dayOf(t: Double, zone: ZoneId = ZoneId.systemDefault()): LocalDate =
    Instant.ofEpochMilli((t * 1000).toLong()).atZone(zone).toLocalDate()

fun eventIdOf(item: Item): Long =
    if (item.key.startsWith("e")) item.key.substring(1).toLongOrNull() ?: 0L else 0L

fun maxEventId(rows: List<Item>): Long = rows.maxOfOrNull(::eventIdOf) ?: 0L

fun missedSince(rows: List<Item>, sinceId: Long): Int = rows.count { eventIdOf(it) > sinceId }

private fun JSONObject.num(k: String) = optDouble(k, 0.0).let { if (it.isNaN()) 0.0 else it }

private fun JSONObject.fromName() = str("from_name").ifEmpty { str("from_worker") }

private fun JSONObject.toName() = str("to_name").ifEmpty { str("to_worker") }

class Chat(
    private val zone: ZoneId = ZoneId.systemDefault(),
    private val lane: String = "c",
    private val asks: Asks = Asks(),
) {
    val items = ArrayList<Item>()
    val said = HashMap<Long, String>()
    private var fold = -1
    private val reports = ArrayList<String>()
    private val notesSeen = ArrayList<String>()
    private var lastUser = 0L
    private var between = false

    private class UserMark(
        val id: Long,
        var startIdx: Int,
        val prevUser: Long,
        var prevBetween: Boolean,
    )

    private val users = ArrayList<UserMark>()
    private var maxAnsweredRe = 0L
    private var turn = 0L
    private var from = 0L
    private var day: LocalDate? = null
    private var activity = -1
    private val tools = HashMap<String, Int>()
    private val notes = HashMap<String, Int>()
    private val approvals = HashMap<String, Int>()
    private val outcomes = HashMap<String, Done>()
    private val doneAt = HashMap<String, Double>()
    private var card: Pair<String, Double>? = null
    private val msgAt = HashMap<Long, Int>()
    private var seq = 0
    private val spoken = HashSet<Long>()
    private var lastSaid: String? = null
    val waiting
        get() = approvals.keys.count { it !in outcomes }

    private fun put(item: Item): Int {
        items.add(item)
        lastSaid = null
        card = null
        return items.size - 1
    }

    private fun hoistTarget(re: Long): UserMark? =
        if (lane != "c" || re <= 0L) null
        else
            users
                .firstOrNull { it.id > re }
                ?.takeIf { maxAnsweredRe < it.id && it.startIdx in 0..items.size }

    fun liveInsertIndex(re: Long, hasPending: Boolean): Int =
        if (lane != "c" || re <= 0L) -1
        else
            hoistTarget(re)?.let { items.size - it.startIdx }
                ?: if (hasPending && lastUser == re) 0 else -1

    private fun <K> shift(m: MutableMap<K, Int>, idx: Int) {
        for ((k, v) in m) if (v >= idx) m[k] = v + 1
    }

    private fun insertAt(idx: Int, item: Item): Int {
        items.add(idx, item)
        if (fold >= idx) fold++
        if (activity >= idx) activity++
        shift(tools, idx)
        shift(notes, idx)
        shift(approvals, idx)
        shift(msgAt, idx)
        for ((k, v) in asks) if (v.first === this && v.second >= idx)
            asks[k] = v.first to v.second + 1
        for (u in users) if (u.startIdx >= idx) u.startIdx++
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

    fun local(text: String, level: String = "error") {
        activity = -1
        put(Item.Note("local${seq++}", text, level))
    }

    private fun keyOf(ev: JSONObject) =
        when (val id = ev.opt("id")) {
            is Number -> "e${id.toLong()}"
            is String -> "s$id"
            else -> "x${seq++}"
        }

    private fun daily(t: Double) {
        if (!(t > 0)) return
        val d = dayOf(t, zone)
        if (d != day) {
            day = d
            put(Item.Day("d$d-${seq++}", t))
        }
    }

    private fun settle(i: Int, word: String) {
        (items[i] as? Item.Worker)?.let { items[i] = it.copy(settled = word) }
    }

    private fun addStep(key: String, step: ActivityStep) {
        if (activity < 0) activity = put(Item.Activity(key, listOf(step)))
        else {
            val a = items[activity] as Item.Activity
            items[activity] = a.copy(steps = a.steps + step)
        }
    }

    fun fold(ev: JSONObject) {
        val type = ev.str("type")
        if (type == "tool_result" || type == "approval_done") return
        card?.let { (_, done) ->
            if (done > 0 && ev.optDouble("t", 0.0) - done <= AFTER_CARD) return
        }
        val label =
            when (type) {
                "worker" -> "${ev.str("name")} ${ENDED[ev.str("event")] ?: ev.str("event")}"
                "peer_message" -> "${ev.fromName()} → ${ev.toName()}"
                "channel_message" -> "${ev.fromName()} → #${ev.str("channel")}"
                "system" -> noteText(ev).removeSuffix(".")
                "rate_limit" -> limitText(ev)
                "assistant" -> if (ev.optLong("re") > 0) "a reply to you" else ""
                else -> ""
            }
        if (label.isEmpty() && fold < 0) return
        daily(ev.num("t"))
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
        val text =
            shown.joinToString(", ") +
                if (all.size > shown.size)
                    "${if (shown.size > 1) "," else ""} and ${all.size - shown.size} more"
                else ""
        items[fold] = (items[fold] as Item.Fold).copy(text = text)
    }

    fun add(ev: JSONObject) {
        val type = ev.str("type")
        val t = ev.num("t")
        val key = keyOf(ev)
        if (type == "approval_done") {
            val aid = ev.str("aid")
            val done = Done(ev.str("outcome"), ev.str("chosen"), ev.str("note"), ev.str("by"))
            outcomes[aid] = done
            doneAt[aid] = if (t > 0) t else System.currentTimeMillis() / 1000.0
            if (card?.first == aid) card = aid to doneAt.getValue(aid)
            approvals[aid]?.let { i ->
                items[i] = (items[i] as Item.Approval).copy(outcome = done.outcome, done = done)
            }
            return
        }
        if (type == "offer") {
            msgAt[ev.optLong("re")]?.let { i ->
                (items[i] as? Item.Msg)?.let { items[i] = it.copy(offer = true) }
            }
            return
        }
        val id = ev.optLong("id")
        val re = ev.optLong("re")
        val hoist =
            if (type == "assistant" && !ev.optBoolean("re_pin") && re > 0L) hoistTarget(re)
            else null
        if (type != "tool_result" && hoist == null) fold = -1
        if (hoist == null) daily(t)
        val turnId = ev.optLong("turn")
        if (lane == "t" && turnId > 0 && turnId != turn && type != "tool_result") {
            turn = turnId
            activity = -1
            trig("g$key", ev.str("why"))
        } else if (lane == "t" && turnId == 0L) turn = 0
        val fromId = ev.optLong("from")
        if (lane == "c" && hoist == null && fromId > 0 && fromId != from && type != "tool_result") {
            from = fromId
            activity = -1
            trig("from$key", ev.str("why"))
        } else if (lane == "c" && hoist == null && fromId == 0L) from = 0
        if (
            type == "tool" &&
                ev.str("name") in
                    setOf("mcp__seimei__summon", "AskUserQuestion", "mcp__seimei__ask")
        )
            return
        if (type == "tool") {
            val call =
                Call(
                    ev.str("tool_id"),
                    ev.str("name"),
                    ev.str("summary"),
                    command = ev.str("command"),
                )
            addStep(key, ActivityStep.Tool(call))
            tools[call.id] = activity
            return
        }
        if (type == "tool_result") {
            val tid = ev.str("tool_id")
            val i = tools[tid] ?: return
            val a = items[i] as Item.Activity
            items[i] =
                a.copy(
                    steps =
                        a.steps.map { step ->
                            val c = (step as? ActivityStep.Tool)?.call
                            if (c != null && c.id == tid && c.running) {
                                val text = ev.str("text")
                                ActivityStep.Tool(
                                    c.copy(
                                        running = false,
                                        error = ev.optBoolean("error"),
                                        out =
                                            if (text.isNotEmpty() || c.command.isNotEmpty()) text
                                            else "No output",
                                    )
                                )
                            } else step
                        }
                )
            return
        }
        if (type == "update" || type == "reasoning") {
            val text = ev.str("text").trim()
            if (text.isEmpty()) return
            addStep(key, ActivityStep.Thought(text))
            return
        }
        if (hoist == null) activity = -1
        if (type == "voice_end" || type == "voice_summary") return
        if (type == "voice")
            return add(
                JSONObject(ev.toString())
                    .put("type", if (ev.str("who") == "user") "user" else "assistant")
                    .put("voice", true)
            )
        if (type == "user" && ev.str("from_worker").isNotEmpty()) {
            val ch = ev.str("channel")
            val isChan = ch.isNotEmpty()
            put(
                Item.Hop(
                    key,
                    ev.fromName(),
                    if (isChan) "#$ch" else "peer",
                    PEER_HDR_RE.replaceFirst(ev.str("text"), ""),
                    channel = ch,
                    isChannel = isChan,
                    hop = ev.optInt("peer_hop"),
                    cap = ev.optInt("peer_cap"),
                )
            )
            return
        }
        if (type == "user" || type == "assistant") {
            if (id > 0) said[id] = ev.str("text")
            val hasRe = said.containsKey(re) || ev.str("re_text").isNotEmpty()
            val reText = said[re] ?: ev.str("re_text")
            val anchor =
                when {
                    type == "user" && ev.str("quote").isNotEmpty() ->
                        Anchor(
                            anchorText(ev.str("quote")),
                            "e${ev.optLong("quote_id")}",
                            ev.str("quote_lane").ifEmpty { "t" },
                        )
                    hoist != null ->
                        if ((re != hoist.prevUser || hoist.prevBetween) && hasRe)
                            Anchor(anchorText(reText), "e$re", "c")
                        else null
                    type == "assistant" &&
                        re > 0 &&
                        (ev.optBoolean("re_pin") || re != lastUser || between) &&
                        hasRe -> Anchor(anchorText(reText), "e$re", "c")
                    else -> null
                }
            if (type == "user") {
                if (lane == "c" && id > 0L) {
                    users.add(UserMark(id, items.size, lastUser, between))
                    if (users.size > 64) users.removeAt(0)
                }
                lastUser = id
                between = false
            } else {
                if (re > maxAnsweredRe) maxAnsweredRe = re
                if (hoist != null) hoist.prevBetween = false
                else if (anchor != null) between = false
            }
            if (type == "user" && ev.optBoolean("voice")) spoken.add(id)
            val voiced = ev.optBoolean("voice") || (type == "assistant" && re in spoken)
            val imgs = ev.optJSONArray("images")
            val files = ev.optJSONArray("files")
            val local = ev.optJSONArray("attachments").objects().map { it.localRef() }
            val fromWorker = ev.str("from_worker")
            val rawText = ev.str("text")
            val bodyText =
                if (fromWorker.isNotEmpty()) PEER_PREFIX.replaceFirst(rawText, "") else rawText
            val msg =
                Item.Msg(
                    key,
                    type,
                    bodyText,
                    List(imgs?.length() ?: 0) { imgs!!.getString(it) },
                    t,
                    List(files?.length() ?: 0) { files!!.getJSONObject(it).fileRef() },
                    anchor,
                    if (lane == "t" && type == "assistant") id else 0,
                    thread = ev.str("thread"),
                    threadName = ev.str("thread_name"),
                    sender = (ev.opt("from") as? String).orEmpty(),
                    voiced = voiced,
                    local = local,
                    fromWorker = fromWorker,
                    fromName = ev.str("from_name"),
                    peerHop = ev.optInt("peer_hop"),
                    peerCap = ev.optInt("peer_cap"),
                )
            val at = if (hoist != null) insertAt(hoist.startIdx, msg) else put(msg)
            if (id > 0) msgAt[id] = at
            return
        }
        if (ev.str("lane") != "c") between = true
        when (type) {
            "system" -> note(noteText(ev), ev.str("level"), t, key)
            "peer_message" ->
                put(
                    Item.Hop(
                        key,
                        ev.fromName(),
                        ev.toName(),
                        ev.str("text"),
                        channel = ev.str("channel"),
                        isChannel = false,
                        hop = ev.optInt("hop"),
                        cap = ev.optInt("cap"),
                        rotated = ev.optBoolean("rotated"),
                    )
                )
            "channel_message" -> {
                val ch = ev.str("channel")
                put(
                    Item.Hop(
                        key,
                        ev.fromName(),
                        "#$ch",
                        ev.str("text"),
                        channel = ch,
                        isChannel = true,
                        recipients = JsonReader(ev).strList("recipients"),
                        hop = ev.optInt("hop"),
                        cap = ev.optInt("cap"),
                    )
                )
            }
            "worker" -> {
                val event = ev.str("event")
                val wid = ev.str("worker")
                if (event != "summoned")
                    asks.remove(wid)?.let { (owner, i) ->
                        owner.settle(
                            i,
                            when {
                                event == "settled" && ev.str("by") == "user" -> "Done"
                                event in setOf("replied", "done", "settled") -> "Answered"
                                else -> "Closed"
                            },
                        )
                    }
                if (event != "replied" && event != "settled") {
                    if (event in WORKER_CARDS) {
                        if (event == "asking") asks[wid] = this to items.size
                        put(
                            Item.Worker(
                                key,
                                event,
                                ev.str("name"),
                                ev.str("worker"),
                                ev.str("text"),
                                ev.str("model"),
                                ev.str("cwd"),
                                ev.str("effort"),
                            )
                        )
                        lastSaid = "${ev.str("name")} ${ENDED[event] ?: event}"
                    } else {
                        val what =
                            if (event == "stopped") "was stopped"
                            else "was interrupted by a restart"
                        put(Item.Note(key, "${ev.str("name")} $what", ""))
                    }
                }
            }
            "image" ->
                put(
                    Item.Shown(
                        key,
                        ev.str("file"),
                        ev.str("caption"),
                        ev.optInt("w"),
                        ev.optInt("h"),
                        ev.str("from"),
                        ev.str("worker"),
                    )
                )
            "file" ->
                put(
                    Item.Sent(
                        key,
                        ev.fileRef(ev.str("file")),
                        ev.str("caption"),
                        t,
                        ev.str("from"),
                        ev.str("worker"),
                    )
                )
            "artifact" -> {
                val aid = ev.str("artifact").ifEmpty { ev.str("url").substringAfterLast('/') }
                put(
                    Item.Artifact(
                        key,
                        ArtifactRef(
                            aid,
                            ev.str("title"),
                            ev.str("kind"),
                            ev.optLong("size"),
                            ev.str("url").ifEmpty { "/api/artifacts/$aid" },
                        ),
                        t,
                        ev.str("from"),
                        ev.str("worker"),
                    )
                )
            }
            "approval" -> {
                val aid = ev.str("aid")
                val opts =
                    ev.optJSONArray("options").objects().map { o ->
                        Opt(
                            o.str("id"),
                            o.str("label"),
                            o.str("kind"),
                            o.str("rule"),
                            o.str("where").ifEmpty { o.str("sub") },
                            o.optBoolean("broad"),
                        )
                    }
                val secret =
                    ev.optJSONObject("secret")?.let { s ->
                        Secret(
                            s.str("name"),
                            s.str("label"),
                            s.str("reason"),
                            s.optBoolean("multiline"),
                            s.optBoolean("replaces"),
                        )
                    }
                approvals[aid] =
                    put(
                        Item.Approval(
                            key,
                            aid,
                            ev.str("who"),
                            ev.str("action"),
                            ev.str("target"),
                            ev.str("detail"),
                            ev.num("expires"),
                            outcomes[aid]?.outcome,
                            opts,
                            ev.str("sub"),
                            ev.optBoolean("subagent"),
                            outcomes[aid],
                            secret,
                        )
                    )
                card = aid to (doneAt[aid] ?: 0.0)
            }
            "rate_limit" ->
                put(
                    Item.Note(
                        key,
                        limitText(ev),
                        if (ev.str("status") == "rejected") "error" else "warn",
                    )
                )
        }
    }

    companion object {
        val WORKER_CARDS = setOf("summoned", "done", "failed", "asking")
        private val PEER_PREFIX = Regex("^\\[from (?:peer|#)[^\\]]+\\]\\s*\\n?")
        private val PEER_HDR_RE = Regex("^\\[from (?:peer|#)[^\\]]*\\]\\n?")
    }
}

fun limitText(ev: JSONObject): String {
    val name =
        mapOf("five_hour" to "5-hour", "seven_day" to "Weekly")[ev.str("window")]
            ?: ev.str("window")
    val status = ev.str("status")
    val used =
        if (JsonReader(ev).has("utilization")) "${pct(ev.optDouble("utilization"))} used, " else ""
    val what =
        when (status) {
            "rejected" -> "limit reached"
            "allowed" -> "limit cleared"
            else -> "${used}ahead of pace"
        }
    val resets = ev.optDouble("resets_at", 0.0)
    return "$name $what" +
        if (resets > 0 && status != "allowed") ", resets ${resetsAt(resets)}" else ""
}

fun resetsAt(t: Double): String {
    val at = Instant.ofEpochMilli((t * 1000).toLong()).atZone(ZoneId.systemDefault())
    return if (at.toLocalDate() == LocalDate.now()) clock(t)
    else
        at.dayOfWeek
            .getDisplayName(java.time.format.TextStyle.SHORT, java.util.Locale.ENGLISH)
            .lowercase() + " " + clock(t)
}

fun noteText(ev: JSONObject): String {
    var text = ev.str("text")
    val pairs = ev.optJSONArray("clock") ?: return text
    for (i in 0 until pairs.length()) pairs.optJSONArray(i)?.let {
        text = text.replace(it.optString(1), clock(it.optDouble(0)))
    }
    return text
}

fun clock(t: Double): String =
    java.time.format.DateTimeFormatter.ofLocalizedTime(java.time.format.FormatStyle.SHORT)
        .format(Instant.ofEpochMilli((t * 1000).toLong()).atZone(ZoneId.systemDefault()))
        .replace('\u202f', ' ')

fun plural(n: Int, one: String, many: String) = if (n == 1) one else "$n $many"

private val PLUGIN_TOOL = Regex("^mcp__(desktop|browser|music|queue|watch)__")

fun phrase(tool: String, n: Int): String = phraseOf(PLUGIN_TOOL.replace(tool, "mcp__seimei__"), n)

private fun phraseOf(name: String, n: Int): String =
    when (name) {
        "Bash" -> "ran ${plural(n, "a command", "commands")}"
        "Read" -> "read ${plural(n, "a file", "files")}"
        "Edit",
        "Write",
        "MultiEdit",
        "NotebookEdit" -> "edited ${plural(n, "a file", "files")}"
        "Grep",
        "Glob" -> if (n == 1) "searched the files" else "searched $n times"
        "WebSearch" -> "searched the web"
        "WebFetch" -> "opened ${plural(n, "a page", "pages")}"
        "Agent",
        "Task" -> "started ${plural(n, "a subagent", "subagents")}"
        "TodoWrite",
        "TaskCreate",
        "TaskUpdate",
        "TaskList",
        "TaskGet" -> "updated its steps"
        "ToolSearch" -> "loaded tools"
        "AskUserQuestion",
        "mcp__seimei__ask" -> "asked you ${plural(n, "a question", "questions")}"
        "mcp__seimei__workers" -> "checked the shikigami"
        "mcp__seimei__peek" -> if (n == 1) "checked a shikigami" else "checked shikigami $n times"
        "mcp__seimei__session_peek" ->
            if (n == 1) "checked a session" else "checked sessions $n times"
        "mcp__seimei__screenshot" -> "took ${plural(n, "a screenshot", "screenshots")}"
        "mcp__seimei__message" ->
            if (n == 1) "messaged a shikigami" else "sent $n shikigami messages"
        "mcp__shikigami__message_peer" -> if (n == 1) "messaged a peer" else "sent $n peer messages"
        "mcp__shikigami__broadcast_channel" ->
            if (n == 1) "broadcast to a channel" else "sent $n channel broadcasts"
        "mcp__seimei__stop" -> "stopped a shikigami"
        "mcp__seimei__archive" -> "archived ${plural(n, "a shikigami", "shikigami")}"
        "mcp__seimei__show_image" -> "showed you ${plural(n, "an image", "images")}"
        "mcp__seimei__send_file" -> "sent you ${plural(n, "a file", "files")}"
        "mcp__seimei__show_artifact" -> "showed you ${plural(n, "an artifact", "artifacts")}"
        "mcp__seimei__browser_tabs" -> "looked at your tabs"
        "mcp__seimei__browser_read" -> if (n == 1) "read a page" else "read $n page parts"
        "mcp__seimei__browser_open" -> "opened ${plural(n, "a tab", "tabs")}"
        "mcp__seimei__browser_switch" -> "switched tabs"
        "mcp__seimei__browser_close" -> "closed tabs"
        "mcp__seimei__browser_download" -> "started ${plural(n, "a download", "downloads")}"
        "mcp__seimei__browser_downloads" -> "checked the downloads"
        else -> {
            val short =
                if (name.startsWith("mcp__")) name.split("__").last().replace('_', ' ') else name
            if (n == 1) "used $short" else "used $short $n times"
        }
    }

fun doingPhrase(name: String): String =
    when (name) {
        "Bash" -> "running a command"
        "Read" -> "reading a file"
        "Edit",
        "Write",
        "MultiEdit",
        "NotebookEdit" -> "editing a file"
        "Grep",
        "Glob" -> "searching the files"
        "WebSearch" -> "searching the web"
        "WebFetch" -> "opening a page"
        "Agent",
        "Task" -> "running a subagent"
        "mcp__shikigami__message_peer" -> "messaging a peer"
        "mcp__shikigami__broadcast_channel" -> "broadcasting to a channel"
        else ->
            "using " +
                if (name.startsWith("mcp__")) name.split("__").last().replace('_', ' ') else name
    }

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
    for (item in rows) when {
        item is Item.Fold || item is Item.Trig -> continue
        item is Item.Activity -> {
            if (quietKey == null) quietKey = item.key
            quietSteps.addAll(item.steps)
        }
        item is Item.Worker && item.event in setOf("summoned", "done", "failed") -> {
            if (quietKey == null) quietKey = item.key
            quietSteps.add(ActivityStep.WorkerNote(item))
        }
        item is Item.Hop -> {
            if (quietKey == null) quietKey = item.key
            quietSteps.add(ActivityStep.HopNote(item))
        }
        else -> {
            flushQuiet()
            out.add(item)
        }
    }
    flushQuiet()
    return out
}

fun activityStepsLabel(steps: List<ActivityStep>, live: String? = null): String {
    val calls = steps.mapNotNull { (it as? ActivityStep.Tool)?.call }
    val extra =
        listOfNotNull(
            steps
                .count { it is ActivityStep.WorkerNote }
                .takeIf { it > 0 }
                ?.let { plural(it, "1 agent update", "agent updates") },
            steps
                .count { it is ActivityStep.HopNote }
                .takeIf { it > 0 }
                ?.let { plural(it, "1 handoff", "handoffs") },
        )
    if (calls.isEmpty()) return extra.joinToString(", ").ifEmpty { "Thought" }.cap()
    val base = activityLabel(calls, live)
    return if (extra.isEmpty()) base else "$base, ${extra.joinToString(", ")}"
}

fun activityLabel(calls: List<Call>, live: String? = null): String {
    if (calls.isEmpty()) return "Thought"
    val now = live ?: calls.lastOrNull { it.running }?.id
    val counts = LinkedHashMap<String, Int>()
    for (c in calls) if (c.id != now) counts[c.name] = (counts[c.name] ?: 0) + 1
    return (counts.entries.map { phrase(it.key, it.value) } +
            listOfNotNull(calls.firstOrNull { it.id == now }?.let { doingPhrase(it.name) }))
        .joinToString(", ")
        .replaceFirstChar { it.uppercase() }
}

fun elapsed(since: Double, now: Long = System.currentTimeMillis()): String {
    val s = maxOf(0L, (now / 1000.0 - since).toLong())
    return if (s < 60) "${s}s"
    else if (s < 3600) "${s / 60}m ${s % 60}s" else "${s / 3600}h ${s % 3600 / 60}m"
}

fun home(path: String) = path.replace(HOME_PREFIX, "~")
