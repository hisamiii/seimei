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

// Consume upward bottom-overscroll and post-fling velocity before it reaches ModalBottomSheet.
internal fun sheetBottomScrollGuard(): NestedScrollConnection =
    object : NestedScrollConnection {
        override fun onPostScroll(
            consumed: Offset,
            available: Offset,
            source: NestedScrollSource,
        ): Offset = if (available.y < 0f) Offset(0f, available.y) else Offset.Zero

        override suspend fun onPostFling(consumed: Velocity, available: Velocity): Velocity =
            if (available.y < 0f) Velocity(0f, available.y) else Velocity.Zero
    }

@Composable
fun Sheet(
    onDismiss: () -> Unit,
    title: String,
    titleAnnotated: AnnotatedString? = null,
    footer: (@Composable () -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) = SheetScaffold(onDismiss, title, titleAnnotated, footer, content)

@Composable
fun SecretsSheet(vm: Seimei, done: () -> Unit) {
    var round by remember { mutableIntStateOf(0) }
    val r by
        produceState<JSONObject?>(null, round) {
            value = runCatching { vm.api.get("api/secrets") }.getOrNull()
        }
    var asking by remember { mutableStateOf<String?>(null) }
    val tk = LocalTokens.current
    Sheet(done, "Secrets") {
        Text(
            "Secrets requested by agents are stored in private files on the server and never posted to chat.",
            style = MaterialTheme.typography.bodyMedium,
            color = tk.text3,
        )
        val all = r?.optJSONArray("secrets").objects()
        if (r == null)
            Box(
                Modifier.fillMaxWidth().padding(vertical = 16.dp),
                contentAlignment = Alignment.Center,
            ) {
                Loader(36.dp, contained = false)
            }
        else if (all.isEmpty())
            Text("None yet", style = MaterialTheme.typography.bodyMedium, color = tk.text3)
        else
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                for ((i, s) in all.withIndex()) {
                    val name = s.str("name")
                    ListRow(
                        segment(i, all.size),
                        bg = tk.containerHigh,
                        padding =
                            PaddingValues(start = 16.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
                        trailing = { TextButton({ asking = name }) { Text("Delete") } },
                    ) {
                        Text(
                            s.str("label").let { if (it.isEmpty()) name else "$it ($name)" },
                            style = MaterialTheme.typography.bodyLarge,
                            fontWeight = FontWeight.Medium,
                            color = tk.text,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                        val from = s.str("by").let { if (it.isEmpty()) "" else " from $it" }
                        Text(
                            "Given ${whenText(s.optDouble("t"))}$from",
                            style = MaterialTheme.typography.bodySmall,
                            color = tk.text3,
                        )
                    }
                }
            }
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
                    Text("Delete", color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = { TextButton({ asking = null }) { Text("Cancel") } },
        )
    }
}

fun auditWhat(c: JSONObject): String {
    val raw = c.str("input")
    val inp = runCatching { JSONObject(raw) }.getOrNull() ?: return raw
    for (k in
        listOf(
            "command",
            "file_path",
            "path",
            "pattern",
            "url",
            "query",
            "description",
            "prompt",
            "to",
            "task",
            "worker",
            "session",
        )) {
        val v = inp.opt(k)
        if (v is String && v.isNotBlank()) return v.trim().lineSequence().first()
    }
    return if (raw == "{}") "" else raw
}

private val MCP_PREFIX_RE = Regex("^mcp__.+?__")

private data class AuditRow(
    val time: String,
    val who: String,
    val tool: String,
    val failed: Boolean,
    val what: String,
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ActivitySheet(vm: Seimei, done: () -> Unit) {
    val grouped by
        produceState<List<Pair<String, List<AuditRow>>>?>(null) {
            val calls = runCatching {
                vm.api.get("api/audit?limit=300")
            }
                .getOrNull()
                ?.optJSONArray("calls")
                .objects()
            value =
                calls
                    .groupBy { dayOf(it.optDouble("t")) }
                    .values
                    .map { day ->
                        dayLabel(day.first().optDouble("t")) to
                            day.map { c ->
                                AuditRow(
                                    clock(c.optDouble("t")),
                                    c.str("who").let { if (it == "seimei") vm.brand else it },
                                    c.str("tool").replace(MCP_PREFIX_RE, ""),
                                    c.optBoolean("failed"),
                                    auditWhat(c),
                                )
                            }
                    }
        }
    val tk = LocalTokens.current
    Sheet(done, "Activity log") {
        val days = grouped
        if (days == null)
            Box(
                Modifier.fillMaxWidth().padding(vertical = 16.dp),
                contentAlignment = Alignment.Center,
            ) {
                Loader(36.dp, contained = false)
            }
        else if (days.isEmpty())
            Text("Nothing yet", style = MaterialTheme.typography.bodyMedium, color = tk.text3)
        else
            for ((label, rows) in days) Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    label,
                    Modifier.padding(top = 12.dp, bottom = 4.dp),
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = tk.text2,
                )
                for ((i, c) in rows.withIndex()) Column(
                    Modifier.fillMaxWidth()
                        .clip(segment(i, rows.size))
                        .background(tk.containerHigh)
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        itemVerticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            c.time,
                            style =
                                MaterialTheme.typography.labelMedium.copy(
                                    fontFeatureSettings = "tnum"
                                ),
                            color = tk.text3,
                        )
                        Text(
                            c.who,
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = FontWeight.Medium,
                            color = tk.text,
                        )
                        Text(c.tool, style = MaterialTheme.typography.bodyMedium, color = tk.text2)
                        if (c.failed)
                            Text(
                                "Failed",
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.Medium,
                                color = tk.error,
                            )
                    }
                    if (c.what.isNotEmpty())
                        Text(
                            c.what,
                            style =
                                MaterialTheme.typography.bodySmall.copy(
                                    fontFamily = FontFamily.Monospace
                                ),
                            color = tk.text3,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                }
            }
    }
}
