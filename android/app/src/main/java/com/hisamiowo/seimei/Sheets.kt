package com.hisamiowo.seimei

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import org.json.JSONObject

@Composable
fun SecretsSheet(vm: Seimei, done: () -> Unit) {
  var round by remember { mutableIntStateOf(0) }
  val r by produceState<JSONObject?>(null, round) { value = runCatching { vm.api.get("api/secrets") }.getOrNull() }
  var asking by remember { mutableStateOf<String?>(null) }
  SheetScaffold(done, "Secrets") {
    Text("Secrets requested by agents are stored in private files on the server and never posted to chat.",
      style = Type.bodyMedium, color = Tk.text3
    )
    val all = r?.optJSONArray("secrets").objects()
    if (r == null)
      Box(Modifier.fillMaxWidth().padding(vertical = 16.dp), contentAlignment = Alignment.Center) {
        Loader(36.dp, contained = false)
      }
    else if (all.isEmpty())
      Text(
        "No secrets saved yet. When an agent asks for a key or token, a secret card appears in Chat and saves it here.",
        style = Type.bodyMedium,
        color = Tk.text3
      )
    else
      GroupedColumn(
        all.map { s ->
          val name = s.str("name")
          GroupRow(name) { shape ->
            ListRow(shape, bg = Tk.containerHigh,
              padding = PaddingValues(start = 16.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
              trailing = { TextButton({ asking = name }) { Text("Delete") } }
            ) {
              Text(s.str("label").let { if (it.isEmpty()) name else "$it ($name)" }, style = Type.bodyLarge,
                fontWeight = FontWeight.Medium, color = Tk.text, maxLines = 2, overflow = TextOverflow.Ellipsis
              )
              val from = s.str("by").let { if (it.isEmpty()) "" else " from $it" }
              Text("Given ${whenText(s.optDouble("t"))}$from", style = Type.bodySmall, color = Tk.text3)
            }
          }
        }
      )
  }
  asking?.let { name ->
    AlertDialog(
      onDismissRequest = { asking = null },
      title = { Text("Delete $name?") },
      text = {
        Text(
          "Deletes the secret file. Running plugins keep cached values until ${vm.brand} " +
            "restarts. Revoke it with the provider if compromised."
        )
      },
      confirmButton = {
        TextButton({
          asking = null
          vm.deleteSecret(name) { round++ }
        }) {
          Text("Delete", color = Colors.error)
        }
      },
      dismissButton = { TextButton({ asking = null }) { Text("Cancel") } }
    )
  }
}

fun auditWhat(c: JSONObject): String {
  val raw = c.str("input")
  val inp = runCatching { JSONObject(raw) }.getOrNull() ?: return raw
  for (k in
    listOf("command", "file_path", "path", "pattern", "url", "query", "description", "prompt", "to", "task", "worker",
      "session"
    )) {
    val v = inp.opt(k)
    if (v is String && v.isNotBlank()) return v.trim().lineSequence().first()
  }
  return if (raw == "{}") "" else raw
}

private val MCP_PREFIX_RE = Regex("^mcp__.+?__")

private data class AuditRow(val time: String, val who: String, val tool: String, val failed: Boolean, val what: String)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ActivitySheet(vm: Seimei, done: () -> Unit) {
  val grouped by
    produceState<List<Pair<String, List<AuditRow>>>?>(null) {
      val calls = runCatching { vm.api.get("api/audit?limit=300") }.getOrNull()?.optJSONArray("calls").objects()
      value =
        calls
          .groupBy { dayOf(it.optDouble("t")) }
          .values
          .map { day ->
            dayLabel(day.first().optDouble("t")) to
              day.map { c ->
                AuditRow(clock(c.optDouble("t")), c.str("who").let { if (it == "seimei") vm.brand else it },
                  c.str("tool").replace(MCP_PREFIX_RE, ""), c.optBoolean("failed"), auditWhat(c)
                )
              }
          }
    }
  SheetScaffold(done, "Activity log") {
    val days = grouped
    if (days == null)
      Box(Modifier.fillMaxWidth().padding(vertical = 16.dp), contentAlignment = Alignment.Center) {
        Loader(36.dp, contained = false)
      }
    else if (days.isEmpty()) Text("No activity yet.", style = Type.bodyMedium, color = Tk.text3)
    else
      for ((label, rows) in days) Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        GroupTitle(label, Palette.text2, start = 0.dp, end = 0.dp, top = 12.dp, bottom = 4.dp)
        for ((i, c) in rows.withIndex()) Column(
          Modifier.fillMaxWidth()
            .clip(segment(i, rows.size))
            .background(Tk.containerHigh)
            .padding(horizontal = 16.dp, vertical = 12.dp),
          verticalArrangement = Arrangement.spacedBy(4.dp)
        ) {
          FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), itemVerticalAlignment = Alignment.CenterVertically
          ) {
            Text(c.time, style = Type.labelMedium.copy(fontFeatureSettings = "tnum"), color = Tk.text3)
            Text(c.who, style = Type.bodyMedium, fontWeight = FontWeight.Medium, color = Tk.text)
            Text(c.tool, style = Type.bodyMedium, color = Tk.text2)
            if (c.failed)
              Text("Failed", style = Type.labelMedium, fontWeight = FontWeight.Medium, color = Tk.error)
          }
          if (c.what.isNotEmpty())
            Text(c.what, style = Type.bodySmall.copy(fontFamily = FontFamily.Monospace), color = Tk.text3, maxLines = 1,
              overflow = TextOverflow.Ellipsis
            )
        }
      }
  }
}
