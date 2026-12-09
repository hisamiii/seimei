package com.hisamiowo.seimei

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.TextButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONObject

// Consume upward bottom-overscroll and post-fling velocity before it reaches ModalBottomSheet.
// Otherwise M3 settles the Expanded anchor with an underdamped spring, stretching and bouncing the sheet.
internal fun sheetBottomScrollGuard(): NestedScrollConnection = object : NestedScrollConnection {
    override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset =
        if (available.y < 0f) Offset(0f, available.y) else Offset.Zero

    override suspend fun onPostFling(consumed: Velocity, available: Velocity): Velocity =
        if (available.y < 0f) Velocity(0f, available.y) else Velocity.Zero
}

/** The web's sheet: 28 corners, a 32 x 4 handle, 20 padding, the title at 22, a 14 gap, at most 88% tall. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Sheet(onDismiss: () -> Unit, title: String, content: @Composable ColumnScope.() -> Unit) {
    val cs = MaterialTheme.colorScheme
    val tall = LocalConfiguration.current.screenHeightDp.dp * .844f - 28.dp
    ModalBottomSheet(onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), containerColor = cs.surfaceContainer,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        dragHandle = { Box(Modifier.padding(top = 16.dp, bottom = 8.dp).size(32.dp, 4.dp).clip(RoundedCornerShape(2.dp)).background(cs.outline)) }) {
        Column(Modifier.fillMaxWidth().heightIn(max = tall).nestedScroll(remember { sheetBottomScrollGuard() })
            .verticalScroll(rememberScrollState()).navigationBarsPadding()
            .padding(start = 20.dp, end = 20.dp, top = 6.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Text(title, fontSize = 22.sp, lineHeight = 28.sp, fontWeight = FontWeight.Medium)
            content()
        }
    }
}

/** Menu, then Secrets: each secret given on a card, by label and name, when and from where, with Delete. Never a value. */
@Composable
fun SecretsSheet(vm: Seimei, done: () -> Unit) {
    var round by remember { mutableIntStateOf(0) }
    val r by produceState<JSONObject?>(null, round) { value = runCatching { vm.api.get("api/secrets") }.getOrNull() }
    var asking by remember { mutableStateOf<String?>(null) }
    val tk = LocalTokens.current
    Sheet(done, "Secrets") {
        Text("An agent asks for a token, password or key on a card; the value goes to a file your agents use by path, never to the chat",
            fontSize = 14.sp, lineHeight = 20.sp, color = tk.text3)
        val all = r?.optJSONArray("secrets").objects()
        if (r == null) Text("Loading…", fontSize = 14.sp, color = tk.text3)
        else if (all.isEmpty()) Text("None yet", fontSize = 14.sp, color = tk.text3)
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            for ((i, s) in all.withIndex()) {
                Row(Modifier.fillMaxWidth().clip(segment(i, all.size)).background(tk.containerHigh).padding(start = 16.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        val name = s.str("name")
                        Text(s.str("label").let { if (it.isEmpty()) name else "$it ($name)" }, fontSize = 15.sp, lineHeight = 20.sp,
                            fontWeight = FontWeight.Medium, color = tk.text, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        val from = s.str("by").let { if (it.isEmpty()) "" else " from $it" }
                        Text("Given ${whenText(s.optDouble("t"))}$from", fontSize = 13.sp, lineHeight = 18.sp, color = tk.text3)
                    }
                    TextButton({ asking = s.str("name") }) { Text("Delete") }
                }
            }
        }
    }
    asking?.let { name ->
        AlertDialog(
            onDismissRequest = { asking = null },
            title = { Text("Delete $name?") },
            text = { Text("The file is removed. A plugin that read it keeps it until ${vm.brand} restarts; revoke it at its service if it may have leaked") },
            confirmButton = {
                TextButton({
                    asking = null
                    vm.deleteSecret(name) { round++ }
                }) { Text("Delete") }
            },
            dismissButton = { TextButton({ asking = null }) { Text("Cancel") } },
        )
    }
}

/** What a call touched, from its input: the command, the file, the pattern... (the web's auditWhat). */
fun auditWhat(c: JSONObject): String {
    val raw = c.str("input")
    val inp = runCatching { JSONObject(raw) }.getOrNull() ?: return raw
    for (k in listOf("command", "file_path", "path", "pattern", "url", "query", "description", "prompt", "to", "task", "worker", "session")) {
        val v = inp.opt(k)
        if (v is String && v.isNotBlank()) return v.trim().lineSequence().first()
    }
    return if (raw == "{}") "" else raw
}

private val MCP_PREFIX_RE = Regex("^mcp__.+?__")

private data class AuditRow(val time: String, val who: String, val tool: String, val failed: Boolean, val what: String)

/** Menu, then Activity log: every tool call of seimei and the shikigami, newest first, a day at a time, one segmented list a day. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ActivitySheet(vm: Seimei, done: () -> Unit) {
    val grouped by produceState<List<Pair<String, List<AuditRow>>>?>(null) {
        val r = runCatching { vm.api.get("api/audit?limit=300") }.getOrNull()
        val calls = r?.optJSONArray("calls").objects()
        value = calls.groupBy { dayOf(it.optDouble("t")) }.values.map { day ->
            dayLabel(day.first().optDouble("t")) to day.map { c ->
                AuditRow(
                    time = clock(c.optDouble("t")),
                    who = c.str("who").let { if (it == "seimei") vm.brand else it },
                    tool = c.str("tool").replace(MCP_PREFIX_RE, ""),
                    failed = c.optBoolean("failed"),
                    what = auditWhat(c),
                )
            }
        }
    }
    val tk = LocalTokens.current
    Sheet(done, "Activity log") {
        val days = grouped
        if (days == null) Text("Loading…", fontSize = 14.sp, color = tk.text3)
        else if (days.isEmpty()) Text("Nothing yet", fontSize = 14.sp, color = tk.text3)
        else for ((label, rows) in days) {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(label, Modifier.padding(top = 12.dp, bottom = 4.dp), fontSize = 14.sp, lineHeight = 22.sp,
                    fontWeight = FontWeight.SemiBold, color = tk.text2)
                for ((i, c) in rows.withIndex()) {
                    Column(Modifier.fillMaxWidth().clip(segment(i, rows.size)).background(tk.containerHigh)
                        .padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), itemVerticalAlignment = Alignment.CenterVertically) {
                            Text(c.time, fontSize = 12.sp, lineHeight = 20.sp, color = tk.text3, style = TNUM)
                            Text(c.who, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = tk.text)
                            Text(c.tool, fontSize = 14.sp, lineHeight = 20.sp, color = tk.text2)
                            if (c.failed) Text("Failed", fontSize = 12.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, color = tk.error)
                        }
                        if (c.what.isNotEmpty()) Text(c.what, fontFamily = FontFamily.Monospace, fontSize = 14.sp, lineHeight = 20.sp, color = tk.text3,
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        }
    }
}
