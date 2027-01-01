package com.hisamiowo.seimei

import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import java.time.LocalDate
import java.time.format.DateTimeFormatter
import org.json.JSONObject

val ACTIVE = setOf("running", "starting", "asking")
val PEACH: Color
  @Composable get() = Tk.warn
val MAUVE: Color
  @Composable get() = Tk.primary

fun atTime(t: Double): String =
  if (dayOf(t) == LocalDate.now()) "at ${clock(t)}"
  else "on ${dayOf(t).format(DateTimeFormatter.ofPattern("d MMM"))} at ${clock(t)}"

fun due(t: Double): String {
  if (t <= 0 || t.isNaN()) return ""
  if (dayOf(t) == LocalDate.now()) return clock(t)
  return dayOf(t).dayOfWeek.getDisplayName(java.time.format.TextStyle.SHORT, java.util.Locale.getDefault()) +
    " " +
    clock(t)
}

val WATCH_GROUPS =
  listOf("time" to "Timers", "exits" to "When it exits", "reboot" to "After reboot", "ping" to "Pings")

fun stateText(w: JSONObject): String {
  val at = atTime(w.optDouble("updated", 0.0))
  val since = at.removePrefix("at ").removePrefix("on ")
  return when (w.str("state")) {
    "queued" -> "Queued"
    "blocked" -> "Blocked $at"
    "starting" -> "Starting"
    "running" -> "Working since $since"
    "asking" -> "Needs you"
    "done" -> "Finished $at"
    "failed" -> "Failed $at"
    "stopped" -> "Stopped $at"
    "interrupted" -> "Interrupted $at"
    "laptop" -> "In a terminal on the server since $since"
    "released" -> "Your session since $since"
    else -> w.str("state")
  }
}

fun String.cap() = replaceFirstChar { it.uppercase() }

fun workerLine(w: JSONObject): String {
  val d = w.optJSONObject("doing") ?: return if (w.str("state") == "starting") "Starting" else ""
  val text = d.str("text")
  if (text.isNotEmpty()) return text
  val summary = d.str("summary")
  if (d.str("name") == "Bash" && summary.isNotEmpty()) return summary
  val what = doingPhrase(d.str("name")).cap()
  return if (summary.isNotEmpty()) "$what: $summary" else what
}

fun sessionLine(d: JSONObject?): String {
  d ?: return ""
  val bash = d.str("tool") == "Bash"
  val what = if (bash) d.str("what") else "${doingPhrase(d.str("tool"))}: ${d.str("what")}"
  val since = d.optDouble("since", 0.0)
  return (if (bash) what else what.cap()) + if (since > 0) " ${elapsed(since).substringBefore(' ')}" else ""
}

fun short(t: Double): String {
  val s = maxOf(0.0, System.currentTimeMillis() / 1000.0 - t)
  return if (s < 60) "now"
  else if (s < 3600) "${(s / 60).toInt()}m" else if (s < 86400) "${(s / 3600).toInt()}h" else "${(s / 86400).toInt()}d"
}

fun whenText(t: Double): String =
  if (dayOf(t) == LocalDate.now()) clock(t) else dayOf(t).format(DateTimeFormatter.ofPattern("d MMM"))

@Composable fun tint(project: String): Color = tintOf(project, Tk)

fun tintOf(project: String, t: Tokens): Color {
  if (project.isEmpty()) return t.text3
  val h = project.fold(0L) { h, c -> (h * 31 + c.code) and 0xFFFFFFFFL }
  return t.tints[(h % t.tints.size).toInt()]
}

data class Agent(
  val kind: String,
  val id: String,
  val name: String,
  val project: String,
  val context: Int?,
  val state: String,
  val since: Double,
  val line: String,
  val fresh: Boolean = false,
  val bad: Boolean = false,
  val end: String = "",
  val archived: Boolean = false,
  val quiet: Boolean = false,
  val find: List<String> = emptyList(),
  val icon: ImageVector? = null,
  val sent: Int = 0,
  val peers: List<String> = emptyList(),
  val untitled: Boolean = false,
  val card: String = "",
  val cohort: String = "",
  val workspaceId: String = "",
  val workspaceName: String = "",
  val workerCount: Int = 0,
  val activeWorkers: Int = 0,
  val parentId: String = "",
  val threadId: String = "",
  val role: String = "",
  val cwd: String = "",
  val summary: String = "",
  val question: String = ""
)

fun agentProject(a: Agent): String = a.workspaceName.ifEmpty { a.project }.ifEmpty { "General" }

private val RAW_SESSION_NAME = Regex("^(?:(vibe|dsh) [0-9a-f]{6,}|pid \\d+)$", RegexOption.IGNORE_CASE)

fun sessionDisplayName(raw: String, project: String, kind: String): Pair<String, Boolean> {
  if (!RAW_SESSION_NAME.matches(raw.trim())) return raw to false
  val label = kind.trim().ifEmpty { raw.trim().substringBefore(' ').lowercase() }.cap()
  return if (project.isNotEmpty()) "$project ($label)" to true else "Untitled $label" to true
}

fun JSONObject.context(): Int? = if (has("context") && !isNull("context")) optInt("context") else null

fun fromWorker(w: JSONObject): Agent {
  val st = w.str("state")
  val state =
    when (st) {
      "asking" -> "ask"
      in ACTIVE -> "work"
      "queued" -> "idle"
      else -> "done"
    }
  return Agent(
    "worker",
    w.str("id"),
    w.str("name"),
    w.str("project"),
    w.context(),
    state,
    w.optDouble("updated", 0.0),
    when (state) {
      "ask" -> w.str("question")
      "work" -> workerLine(w)
      else -> w.str("blocked_reason").ifEmpty { w.str("summary").ifEmpty { stateText(w) } }
    },
    bad = st == "failed" || st == "blocked",
    end = st,
    archived = w.optBoolean("archived"),
    quiet = w.optBoolean("quiet"),
    find =
      listOf(w.str("name"), w.str("task"), w.str("summary"), w.str("lock"), w.str("blocked_reason"),
        w.str("cohort"), w.str("workspace_name"),
        w.optJSONObject("now")?.let { "${it.str("id")} ${it.str("title")}" } ?: ""
      ),
    peers = JsonReader(w).strList("can_message"),
    card = w.str("card"),
    cohort = w.str("cohort"),
    workspaceId = w.str("workspace_id"),
    workspaceName = w.str("workspace_name"),
    parentId = w.str("parent_id"),
    threadId = w.str("thread_id"),
    role = w.str("role"),
    cwd = w.str("cwd"),
    summary = w.str("summary"),
    question = w.str("question")
  )
}

fun fromSession(s: JSONObject, seen: JSONObject): Agent {
  val q = s.optBoolean("question")
  val asking = q || s.str("status") == "waiting"
  val state = if (asking) "ask" else if (s.str("status") == "busy") "work" else "idle"
  val rawName = s.str("name")
  val project = s.str("project")
  val (displayName, rawFallback) = sessionDisplayName(rawName, project, s.str("kind"))
  val rawLine =
    when {
      q -> s.str("ask")
      asking -> s.str("waiting_text").ifEmpty { "Waiting on the server" }
      state == "work" -> sessionLine(s.optJSONObject("doing"))
      else -> s.str("line")
    }
  val untitledIdle = rawFallback && state == "idle" && rawLine.isEmpty()
  return Agent(
    "session",
    s.optLong("pid").toString(),
    displayName,
    project,
    s.context(),
    state,
    s.optDouble("since", 0.0),
    if (untitledIdle) "Idle in terminal" else rawLine,
    fresh =
      state == "idle" && !untitledIdle && s.optDouble("active", 0.0) > seen.optDouble(s.str("session_id"), 0.0) + 1,
    archived = s.optBoolean("archived"),
    find = listOf(displayName, rawName, project, rawLine),
    untitled = untitledIdle,
    threadId = s.str("thread_id"),
    cwd = s.str("cwd"),
    summary = s.str("line"),
    question = if (q) s.str("ask") else ""
  )
}

fun fromThread(t: JSONObject): Agent {
  val activeWorkers = t.optInt("active_workers")
  val workerCount = t.optInt("worker_count")
  val work = t.str("state") in setOf("running", "starting") || activeWorkers > 0
  val line =
    when {
      work -> t.optJSONObject("doing")?.let { workerLine(JSONObject().put("doing", it)) }?.ifEmpty { null }
        ?: if (activeWorkers > 0) "$activeWorkers/$workerCount active" else "Working"
      t.str("last").isNotEmpty() -> t.str("last")
      workerCount > 0 -> "$workerCount ${if (workerCount == 1) "agent" else "agents"}"
      else -> ""
    }
  return Agent("thread", t.str("id"), t.str("name"), "", t.context(), if (work) "work" else "idle",
    t.optDouble("updated", 0.0), line, fresh = t.optInt("unread") > 0, archived = t.optBoolean("archived"),
    find = listOf(t.str("name"), t.str("last"), t.str("quote")), icon = Icons.thread, sent = t.optInt("sent"),
    workerCount = workerCount, activeWorkers = activeWorkers
  )
}
