package com.hisamiowo.seimei

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.IOException
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

// ---------- server config sheet: view, validate and save non-secret config.toml sections ----------

private data class AgentEntry(
    val name: String,
    val command: String,
    val args: String,
    val protocol: String,
    val model: String,
    val models: String,
)

private data class ConfigDraft(
    // [server] & [host] & [sessions]
    val serverName: String = "",
    val serverPort: String = "8417",
    val serverOrigin: String = "",
    val serverAdb: String = "5590",
    val serverWeb: Boolean = true,
    val hostAbout: String = "computer",
    val sessionsTerminal: String = "",
    // [theme]
    val themePreset: String = "catppuccin",
    val themeMode: String = "system",
    val themeAccent: String = "",
    val themePrimary: String = "",
    val themeSeed: String = "",
    val themeName: String = "",
    // [dispatcher], [models], [approvals], [workers]
    val dispHarness: String = "",
    val dispModel: String = "",
    val dispEffort: String = "",
    val dispCwd: String = "~",
    val dispCompactWindow: String = "400000",
    val modelWork: String = "opus",
    val modelRoutine: String = "sonnet",
    val modelQuick: String = "haiku",
    val modelContext: String = "1m",
    val approvalDispatcher: String = "default",
    val approvalShikigami: String = "default",
    val workerHarness: String = "",
    // [agents]
    val agents: List<AgentEntry> = emptyList(),
    // [plugins]
    val pluginsEnabled: Set<String> = emptySet(),
    val extraPlugins: String = "",
    // [asr]
    val asrModel: String = "",
    val asrFallback: String = "",
    val asrLanguage: String = "en",
    val asrVocabMax: String = "100",
    val asrZdr: Boolean = false,
    val asrSrcChat: Boolean = true,
    val asrSrcNames: Boolean = true,
    val asrSrcBoard: Boolean = true,
    val asrSrcWindow: Boolean = true,
    val asrSrcDraft: Boolean = true,
    val asrSrcAuto: Boolean = true,
    // [voice]
    val voiceOn: Boolean = false,
    val voiceEngine: String = "phonic",
    val voiceId: String = "",
    val voiceTurnTaking: String = "eager",
    val voiceIntelligence: String = "standard",
    val voiceSpeed: String = "1.0",
    val voiceLanguage: String = "en",
    val voiceIdle: String = "300",
    val voiceTtsModel: String = "",
    val voiceTtsVoice: String = "",
    val voiceHeygenVoice: String = "",
    val voiceTtsFallback: Boolean = true,
)

private val BUILTIN_PLUGINS = listOf("desktop", "browser", "music", "queue", "watch")
private val THEME_PRESETS = listOf("catppuccin", "rose-pine", "gruvbox", "nord", "material-you", "oled")
private val THEME_MODES = listOf("system", "light", "dark")
private val CONFIG_EFFORTS = listOf("", "low", "medium", "high", "xhigh", "max")
private val PERM_MODES = listOf("default", "acceptEdits", "plan", "auto", "dontAsk", "bypassPermissions")
private val MODEL_TIERS = listOf("opus", "sonnet", "haiku", "fable")
private val CONTEXT_SIZES = listOf("200k", "256k", "400k", "1m")

private fun JSONArray?.stringList(): List<String> {
    if (this == null) return emptyList()
    return (0 until length()).mapNotNull { i -> optString(i).takeIf { it.isNotEmpty() } }
}

private fun parseDraft(cfg: JSONObject): ConfigDraft {
    val srv = cfg.optJSONObject("server") ?: JSONObject()
    val host = cfg.optJSONObject("host") ?: JSONObject()
    val sess = cfg.optJSONObject("sessions") ?: JSONObject()
    val th = cfg.optJSONObject("theme") ?: JSONObject()
    val disp = cfg.optJSONObject("dispatcher") ?: JSONObject()
    val models = cfg.optJSONObject("models") ?: JSONObject()
    val appr = cfg.optJSONObject("approvals") ?: JSONObject()
    val workers = cfg.optJSONObject("workers") ?: JSONObject()
    val agentsObj = cfg.optJSONObject("agents") ?: JSONObject()
    val pluginsObj = cfg.optJSONObject("plugins") ?: JSONObject()
    val asr = cfg.optJSONObject("asr") ?: JSONObject()
    val asrSrc = asr.optJSONObject("sources") ?: JSONObject()
    val voice = cfg.optJSONObject("voice") ?: JSONObject()

    val agents = buildList {
        for (name in agentsObj.keys().asSequence().sorted()) {
            val a = agentsObj.optJSONObject(name) ?: continue
            add(
                AgentEntry(
                    name = name,
                    command = a.optString("command", ""),
                    args = a.optJSONArray("args").stringList().joinToString(" "),
                    protocol = a.optString("protocol", "acp"),
                    model = a.optString("model", ""),
                    models = a.optJSONArray("models").stringList().joinToString(", "),
                ),
            )
        }
    }
    val allPlugins = pluginsObj.optJSONArray("enabled").stringList()
    val builtinSet = allPlugins.filter { it in BUILTIN_PLUGINS }.toSet()
    val extras = allPlugins.filter { it !in BUILTIN_PLUGINS }.joinToString(", ")

    return ConfigDraft(
        serverName = srv.optString("name", ""),
        serverPort = srv.optInt("port", 8417).toString(),
        serverOrigin = srv.optString("origin", ""),
        serverAdb = srv.optInt("adb", 5590).toString(),
        serverWeb = srv.optBoolean("web", true),
        hostAbout = host.optString("about", "computer"),
        sessionsTerminal = sess.optString("terminal", ""),
        themePreset = th.optString("preset", "catppuccin"),
        themeMode = th.optString("mode", "system"),
        themeAccent = th.optString("accent", ""),
        themePrimary = th.optString("primary", ""),
        themeSeed = th.optString("seed", ""),
        themeName = th.optString("name", ""),
        dispHarness = disp.optString("harness", ""),
        dispModel = disp.optString("model", ""),
        dispEffort = disp.optString("effort", ""),
        dispCwd = disp.optString("cwd", "~"),
        dispCompactWindow = disp.optLong("compact_window", 400000L).toString(),
        modelWork = models.optString("work", "opus"),
        modelRoutine = models.optString("routine", "sonnet"),
        modelQuick = models.optString("quick", "haiku"),
        modelContext = models.optString("context", "1m"),
        approvalDispatcher = appr.optString("dispatcher", "default"),
        approvalShikigami = appr.optString("shikigami", "default"),
        workerHarness = workers.optString("harness", ""),
        agents = agents,
        pluginsEnabled = builtinSet,
        extraPlugins = extras,
        asrModel = asr.optString("model", ""),
        asrFallback = asr.optString("fallback", ""),
        asrLanguage = asr.optString("language", "en"),
        asrVocabMax = asr.optInt("vocab_max", 100).toString(),
        asrZdr = asr.optBoolean("zdr", false),
        asrSrcChat = asrSrc.optBoolean("chat", true),
        asrSrcNames = asrSrc.optBoolean("names", true),
        asrSrcBoard = asrSrc.optBoolean("board", true),
        asrSrcWindow = asrSrc.optBoolean("window", true),
        asrSrcDraft = asrSrc.optBoolean("draft", true),
        asrSrcAuto = asrSrc.optBoolean("auto", true),
        voiceOn = voice.optBoolean("on", false),
        voiceEngine = voice.optString("engine", "phonic"),
        voiceId = voice.optString("voice", ""),
        voiceTurnTaking = voice.optString("turn_taking", "eager"),
        voiceIntelligence = voice.optString("intelligence_level", "standard"),
        voiceSpeed = voice.optDouble("audio_speed", 1.0).toString(),
        voiceLanguage = voice.optString("default_language", "en"),
        voiceIdle = voice.optLong("idle", 300L).toString(),
        voiceTtsModel = voice.optString("tts_model", ""),
        voiceTtsVoice = voice.optString("tts_voice", ""),
        voiceHeygenVoice = voice.optString("heygen_voice", ""),
        voiceTtsFallback = voice.optBoolean("tts_fallback", true),
    )
}

private fun buildPayload(d: ConfigDraft): Result<JSONObject> {
    val port = d.serverPort.trim().toIntOrNull() ?: return Result.failure(IllegalArgumentException("[server] port must be a number"))
    val adb = d.serverAdb.trim().toIntOrNull() ?: return Result.failure(IllegalArgumentException("[server] adb must be a number"))
    val compact = d.dispCompactWindow.trim().toLongOrNull()
        ?: return Result.failure(IllegalArgumentException("[dispatcher] compact_window must be a number"))
    val vocabMax = d.asrVocabMax.trim().toIntOrNull() ?: return Result.failure(IllegalArgumentException("[asr] vocab_max must be a number"))
    val voiceSpeed = d.voiceSpeed.trim().toDoubleOrNull()
        ?: return Result.failure(IllegalArgumentException("[voice] audio_speed must be a number"))
    val voiceIdle = d.voiceIdle.trim().toLongOrNull() ?: return Result.failure(IllegalArgumentException("[voice] idle must be a number"))

    val agentsJson = JSONObject()
    for (a in d.agents) {
        val name = a.name.trim()
        if (name.isEmpty()) return Result.failure(IllegalArgumentException("agent name is required"))
        val argsArr = JSONArray(a.args.trim().split(Regex("\\s+")).filter { it.isNotEmpty() })
        val modelsArr = JSONArray(a.models.split(",").map { it.trim() }.filter { it.isNotEmpty() })
        agentsJson.put(
            name,
            JSONObject()
                .put("command", a.command.trim())
                .put("args", argsArr)
                .put("protocol", a.protocol.trim().ifEmpty { "acp" })
                .put("model", a.model.trim())
                .put("models", modelsArr),
        )
    }

    val enabledList = buildList {
        for (p in BUILTIN_PLUGINS) if (p in d.pluginsEnabled) add(p)
        for (extra in d.extraPlugins.split(",").map { it.trim() }.filter { it.isNotEmpty() }) {
            if (extra !in this) add(extra)
        }
    }

    val root = JSONObject()
        .put(
            "server",
            JSONObject()
                .put("port", port)
                .put("origin", d.serverOrigin.trim())
                .put("name", d.serverName.trim())
                .put("web", d.serverWeb)
                .put("adb", adb),
        )
        .put("host", JSONObject().put("about", d.hostAbout.trim()))
        .put("sessions", JSONObject().put("terminal", d.sessionsTerminal.trim()))
        .put(
            "theme",
            JSONObject()
                .put("preset", d.themePreset)
                .put("mode", d.themeMode)
                .put("accent", d.themeAccent.trim())
                .put("primary", d.themePrimary.trim())
                .put("seed", d.themeSeed.trim())
                .put("name", d.themeName.trim()),
        )
        .put(
            "dispatcher",
            JSONObject()
                .put("harness", d.dispHarness.trim())
                .put("model", d.dispModel.trim())
                .put("effort", d.dispEffort)
                .put("cwd", d.dispCwd.trim())
                .put("compact_window", compact),
        )
        .put(
            "models",
            JSONObject()
                .put("work", d.modelWork)
                .put("routine", d.modelRoutine)
                .put("quick", d.modelQuick)
                .put("context", d.modelContext),
        )
        .put(
            "approvals",
            JSONObject()
                .put("dispatcher", d.approvalDispatcher)
                .put("shikigami", d.approvalShikigami),
        )
        .put("workers", JSONObject().put("harness", d.workerHarness.trim()))
        .put("agents", agentsJson)
        .put("plugins", JSONObject().put("enabled", JSONArray(enabledList)))
        .put(
            "asr",
            JSONObject()
                .put("model", d.asrModel.trim())
                .put("fallback", d.asrFallback.trim())
                .put("language", d.asrLanguage.trim())
                .put("vocab_max", vocabMax)
                .put("zdr", d.asrZdr)
                .put(
                    "sources",
                    JSONObject()
                        .put("chat", d.asrSrcChat)
                        .put("names", d.asrSrcNames)
                        .put("board", d.asrSrcBoard)
                        .put("window", d.asrSrcWindow)
                        .put("draft", d.asrSrcDraft)
                        .put("auto", d.asrSrcAuto),
                ),
        )
        .put(
            "voice",
            JSONObject()
                .put("on", d.voiceOn)
                .put("engine", d.voiceEngine)
                .put("voice", d.voiceId.trim())
                .put("turn_taking", d.voiceTurnTaking)
                .put("intelligence_level", d.voiceIntelligence)
                .put("audio_speed", voiceSpeed)
                .put("default_language", d.voiceLanguage.trim())
                .put("idle", voiceIdle)
                .put("tts_model", d.voiceTtsModel.trim())
                .put("tts_voice", d.voiceTtsVoice.trim())
                .put("heygen_voice", d.voiceHeygenVoice.trim())
                .put("tts_fallback", d.voiceTtsFallback),
        )
    return Result.success(JSONObject().put("config", root))
}

private fun serverError(e: Throwable): String {
    if (e is HttpError) {
        val msg = runCatching { JSONObject(e.body).optString("error") }.getOrNull()
        if (!msg.isNullOrBlank()) return msg
        return "HTTP ${e.code}"
    }
    return e.message ?: "Request failed"
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ServerConfigSheet(vm: Seimei, done: () -> Unit) {
    val tk = LocalTokens.current
    val scope = rememberCoroutineScope()

    var reloadRound by remember { mutableIntStateOf(0) }
    var loading by remember { mutableStateOf(true) }
    var saving by remember { mutableStateOf(false) }
    var loadError by remember { mutableStateOf<String?>(null) }
    var saveError by remember { mutableStateOf<String?>(null) }
    var savedLive by remember { mutableStateOf(false) }
    var restartRequired by remember { mutableStateOf(false) }
    var changedKeys by remember { mutableStateOf<List<String>>(emptyList()) }

    var mode by remember { mutableStateOf("form") }
    var draft by remember { mutableStateOf(ConfigDraft()) }
    var rawToml by remember { mutableStateOf("") }
    var configPath by remember { mutableStateOf("") }
    var redactedCount by remember { mutableIntStateOf(0) }
    var openSection by remember { mutableStateOf("server") }

    LaunchedEffect(reloadRound) {
        loading = true
        loadError = null
        try {
            val res = vm.api.get("api/config")
            draft = parseDraft(res.optJSONObject("config") ?: JSONObject())
            rawToml = res.optString("toml", "")
            val meta = res.optJSONObject("meta") ?: JSONObject()
            configPath = meta.optString("config_path", "")
            redactedCount = meta.optJSONArray("redacted")?.length() ?: 0
        } catch (e: IOException) {
            loadError = serverError(e)
        } finally {
            loading = false
        }
    }

    fun save() {
        saveError = null
        savedLive = false
        val body = if (mode == "toml") {
            JSONObject().put("toml", rawToml)
        } else {
            val built = buildPayload(draft)
            if (built.isFailure) {
                saveError = built.exceptionOrNull()?.message ?: "Invalid configuration"
                return
            }
            built.getOrThrow()
        }
        scope.launch {
            saving = true
            try {
                val res = vm.api.put("api/config", body)
                draft = parseDraft(res.optJSONObject("config") ?: JSONObject())
                rawToml = res.optString("toml", "")
                val meta = res.optJSONObject("meta") ?: JSONObject()
                configPath = meta.optString("config_path", configPath)
                redactedCount = meta.optJSONArray("redacted")?.length() ?: redactedCount
                val changed = res.optJSONArray("changed").stringList()
                changedKeys = changed
                val needsRestart = res.optBoolean("restart_required", false)
                if (needsRestart) {
                    restartRequired = true
                } else {
                    savedLive = true
                }
                if (changed.any { it == "theme" || it.startsWith("theme.") }) {
                    vm.refreshServerMeta()
                }
            } catch (e: IOException) {
                saveError = serverError(e)
            } finally {
                saving = false
            }
        }
    }

    Sheet(done, "Server config") {
        if (configPath.isNotEmpty()) {
            Text(configPath, fontFamily = FontFamily.Monospace, fontSize = 12.sp, lineHeight = 16.sp, color = tk.text3)
        }
        val secretNote = if (redactedCount > 0) {
            "$redactedCount secret field(s) stay on disk and are never sent or overwritten here."
        } else {
            "Secret files and keys are never shown or modified here."
        }
        Text(secretNote, fontSize = 13.sp, lineHeight = 18.sp, color = tk.text3)

        if (restartRequired) {
            Column(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(tk.warnContainer).padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text("Restart required", fontSize = 14.sp, fontWeight = FontWeight.SemiBold, color = tk.onWarnContainer)
                val detail = if (changedKeys.isEmpty()) {
                    "Saved to config.toml. Restart the server to apply changes."
                } else {
                    "Saved (${changedKeys.joinToString(", ")}). Restart the server to apply changes."
                }
                Text(detail, fontSize = 13.sp, lineHeight = 18.sp, color = tk.onWarnContainer)
            }
        } else if (savedLive) {
            Column(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(tk.okContainer).padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    if (changedKeys.isEmpty()) "No changes to save" else "Saved and applied live",
                    fontSize = 14.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = tk.onOkContainer,
                )
            }
        }

        saveError?.let { err ->
            Column(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(tk.errorContainer).padding(14.dp),
            ) {
                Text(err, fontSize = 13.sp, lineHeight = 18.sp, color = tk.onErrorContainer)
            }
        }

        if (loading) {
            Text("Loading…", fontSize = 14.sp, color = tk.text3)
        } else if (loadError != null) {
            Text(loadError ?: "Could not load config", fontSize = 14.sp, color = tk.error)
            OutlinedButton({ reloadRound++ }) { Text("Retry") }
        } else {
            ConnectedButtonGroup(listOf("form" to "Form", "toml" to "Raw TOML"), mode, { mode = it })

            if (mode == "toml") {
                Text(
                    "Non-secret sections only. Comments and secret fields on disk are preserved.",
                    fontSize = 13.sp,
                    lineHeight = 18.sp,
                    color = tk.text3,
                )
                OutlinedTextField(
                    value = rawToml,
                    onValueChange = { rawToml = it },
                    modifier = Modifier.fillMaxWidth().heightIn(min = 240.dp),
                    textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    label = { Text("config.toml (sanitized)") },
                )
            } else {
                ConfigSection("Server & branding", openSection == "server", { openSection = if (openSection == "server") "" else "server" }) {
                    Field("Brand name", draft.serverName, { draft = draft.copy(serverName = it) }, "seimei")
                    Field("Port", draft.serverPort, { draft = draft.copy(serverPort = it) }, "8417")
                    Field("Origin", draft.serverOrigin, { draft = draft.copy(serverOrigin = it) }, "https://...")
                    Field("Watch adb port (0 = off)", draft.serverAdb, { draft = draft.copy(serverAdb = it) }, "5590")
                    Field("Host description ([host] about)", draft.hostAbout, { draft = draft.copy(hostAbout = it) }, "computer")
                    Field("Session terminal command", draft.sessionsTerminal, { draft = draft.copy(sessionsTerminal = it) }, "auto")
                    ToggleRow("Serve web & phone API", draft.serverWeb) { draft = draft.copy(serverWeb = it) }
                }

                ConfigSection("Theme (applies live)", openSection == "theme", { openSection = if (openSection == "theme") "" else "theme" }) {
                    ChipRow("Preset", THEME_PRESETS, draft.themePreset) { draft = draft.copy(themePreset = it) }
                    ChipRow("Default mode", THEME_MODES, draft.themeMode) { draft = draft.copy(themeMode = it) }
                    Field("Accent (name or #RRGGBB)", draft.themeAccent, { draft = draft.copy(themeAccent = it) }, "mauve")
                    Field("Primary hex (#RRGGBB)", draft.themePrimary, { draft = draft.copy(themePrimary = it) }, "#cba6f7")
                    Field("Material You seed (#RRGGBB)", draft.themeSeed, { draft = draft.copy(themeSeed = it) }, "#6750a4")
                    Field("Custom theme name", draft.themeName, { draft = draft.copy(themeName = it) }, "Custom")
                }

                ConfigSection("Dispatcher & models", openSection == "dispatcher", { openSection = if (openSection == "dispatcher") "" else "dispatcher" }) {
                    Field("Dispatcher harness", draft.dispHarness, { draft = draft.copy(dispHarness = it) }, "default or acp:<name>")
                    Field("Dispatcher model", draft.dispModel, { draft = draft.copy(dispModel = it) }, "uses [models] work")
                    ChipRow("Reasoning effort", CONFIG_EFFORTS, draft.dispEffort, labelOf = { it.ifEmpty { "default" } }) {
                        draft = draft.copy(dispEffort = it)
                    }
                    Field("Working directory (cwd)", draft.dispCwd, { draft = draft.copy(dispCwd = it) }, "~")
                    Field("Compact window (tokens)", draft.dispCompactWindow, { draft = draft.copy(dispCompactWindow = it) }, "400000")
                    ChipRow("Work model", MODEL_TIERS, draft.modelWork) { draft = draft.copy(modelWork = it) }
                    ChipRow("Routine model", MODEL_TIERS, draft.modelRoutine) { draft = draft.copy(modelRoutine = it) }
                    ChipRow("Quick model", MODEL_TIERS, draft.modelQuick) { draft = draft.copy(modelQuick = it) }
                    ChipRow("Max context", CONTEXT_SIZES, draft.modelContext) { draft = draft.copy(modelContext = it) }
                    ChipRow("Dispatcher approvals", PERM_MODES, draft.approvalDispatcher) { draft = draft.copy(approvalDispatcher = it) }
                    ChipRow("Shikigami ceiling", PERM_MODES, draft.approvalShikigami) { draft = draft.copy(approvalShikigami = it) }
                }

                ConfigSection("Agents & workers", openSection == "agents", { openSection = if (openSection == "agents") "" else "agents" }) {
                    Field("Default worker harness", draft.workerHarness, { draft = draft.copy(workerHarness = it) }, "default or acp:<name>")
                    for ((idx, agent) in draft.agents.withIndex()) {
                        Column(
                            Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(tk.container)
                                .padding(12.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                Text("[agents.${agent.name.ifEmpty { "new" }}]", Modifier.weight(1f), fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
                                TextButton({
                                    draft = draft.copy(agents = draft.agents.filterIndexed { i, _ -> i != idx })
                                }) { Text("Remove") }
                            }
                            Field("Name", agent.name, { v ->
                                draft = draft.copy(agents = draft.agents.mapIndexed { i, a -> if (i == idx) a.copy(name = v) else a })
                            }, "agent")
                            Field("Command", agent.command, { v ->
                                draft = draft.copy(agents = draft.agents.mapIndexed { i, a -> if (i == idx) a.copy(command = v) else a })
                            }, "dsh")
                            Field("Args (space-separated)", agent.args, { v ->
                                draft = draft.copy(agents = draft.agents.mapIndexed { i, a -> if (i == idx) a.copy(args = v) else a })
                            }, "--profile acp")
                            ChipRow("Protocol", listOf("acp", "codex"), agent.protocol) { v ->
                                draft = draft.copy(agents = draft.agents.mapIndexed { i, a -> if (i == idx) a.copy(protocol = v) else a })
                            }
                            Field("Default model", agent.model, { v ->
                                draft = draft.copy(agents = draft.agents.mapIndexed { i, a -> if (i == idx) a.copy(model = v) else a })
                            }, "")
                            Field("Models (comma-separated)", agent.models, { v ->
                                draft = draft.copy(agents = draft.agents.mapIndexed { i, a -> if (i == idx) a.copy(models = v) else a })
                            }, "")
                        }
                    }
                    OutlinedButton({
                        draft = draft.copy(agents = draft.agents + AgentEntry("", "", "", "acp", "", ""))
                    }) { Text("Add agent") }
                }

                ConfigSection("Plugins", openSection == "plugins", { openSection = if (openSection == "plugins") "" else "plugins" }) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        for (p in BUILTIN_PLUGINS) {
                            val selected = p in draft.pluginsEnabled
                            FilterChip(
                                selected = selected,
                                onClick = {
                                    val next = if (selected) draft.pluginsEnabled - p else draft.pluginsEnabled + p
                                    draft = draft.copy(pluginsEnabled = next)
                                },
                                label = { Text(p) },
                            )
                        }
                    }
                    Field("Extra external plugins (comma-separated)", draft.extraPlugins, { draft = draft.copy(extraPlugins = it) }, "")
                }

                ConfigSection("ASR & Voice", openSection == "asr_voice", { openSection = if (openSection == "asr_voice") "" else "asr_voice" }) {
                    Text("Dictation ([asr])", fontSize = 13.sp, fontWeight = FontWeight.SemiBold, color = tk.text2)
                    Field("Transcription model", draft.asrModel, { draft = draft.copy(asrModel = it) }, "microsoft/mai-transcribe-2")
                    Field("Fallback model", draft.asrFallback, { draft = draft.copy(asrFallback = it) }, "")
                    Field("Language", draft.asrLanguage, { draft = draft.copy(asrLanguage = it) }, "en")
                    Field("Vocab max (0-400)", draft.asrVocabMax, { draft = draft.copy(asrVocabMax = it) }, "100")
                    ToggleRow("Zero-data-retention providers (zdr)", draft.asrZdr) { draft = draft.copy(asrZdr = it) }
                    ToggleRow("Context: chat", draft.asrSrcChat) { draft = draft.copy(asrSrcChat = it) }
                    ToggleRow("Context: names", draft.asrSrcNames) { draft = draft.copy(asrSrcNames = it) }
                    ToggleRow("Context: board", draft.asrSrcBoard) { draft = draft.copy(asrSrcBoard = it) }
                    ToggleRow("Context: window", draft.asrSrcWindow) { draft = draft.copy(asrSrcWindow = it) }
                    ToggleRow("Context: draft", draft.asrSrcDraft) { draft = draft.copy(asrSrcDraft = it) }
                    ToggleRow("Context: auto", draft.asrSrcAuto) { draft = draft.copy(asrSrcAuto = it) }

                    Text("Voice calls ([voice])", Modifier.padding(top = 6.dp), fontSize = 13.sp, fontWeight = FontWeight.SemiBold, color = tk.text2)
                    ToggleRow("Enable voice mode", draft.voiceOn) { draft = draft.copy(voiceOn = it) }
                    ChipRow("Engine", listOf("phonic", "direct"), draft.voiceEngine) { draft = draft.copy(voiceEngine = it) }
                    Field("Voice id", draft.voiceId, { draft = draft.copy(voiceId = it) }, "")
                    ChipRow("Turn taking", listOf("eager", "patient"), draft.voiceTurnTaking) { draft = draft.copy(voiceTurnTaking = it) }
                    ChipRow("Intelligence", listOf("standard", "high"), draft.voiceIntelligence) { draft = draft.copy(voiceIntelligence = it) }
                    Field("Audio speed (0.5-1.5)", draft.voiceSpeed, { draft = draft.copy(voiceSpeed = it) }, "1.0")
                    Field("Default language", draft.voiceLanguage, { draft = draft.copy(voiceLanguage = it) }, "en")
                    Field("Idle timeout (s)", draft.voiceIdle, { draft = draft.copy(voiceIdle = it) }, "300")
                    Field("Direct TTS model", draft.voiceTtsModel, { draft = draft.copy(voiceTtsModel = it) }, "")
                    Field("Direct TTS voice", draft.voiceTtsVoice, { draft = draft.copy(voiceTtsVoice = it) }, "bram")
                    Field("HeyGen voice", draft.voiceHeygenVoice, { draft = draft.copy(voiceHeygenVoice = it) }, "")
                    ToggleRow("TTS fallback on OpenRouter", draft.voiceTtsFallback) { draft = draft.copy(voiceTtsFallback = it) }
                }
            }

            Row(Modifier.fillMaxWidth().padding(top = 4.dp), horizontalArrangement = Arrangement.End) {
                TextButton({
                    saveError = null
                    savedLive = false
                    reloadRound++
                }, enabled = !saving) { Text("Reload") }
                Spacer(Modifier.width(8.dp))
                Button({ save() }, enabled = !saving) {
                    Text(if (saving) "Saving…" else "Save")
                }
            }
        }
    }
}

@Composable
private fun ConfigSection(title: String, expanded: Boolean, toggle: () -> Unit, content: @Composable () -> Unit) {
    val tk = LocalTokens.current
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(18.dp)).background(tk.containerHigh),
    ) {
        Row(
            Modifier.fillMaxWidth().clickable(onClick = toggle).padding(horizontal = 16.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(title, Modifier.weight(1f), fontSize = 15.sp, fontWeight = FontWeight.Medium, color = tk.text)
            Text(if (expanded) "Hide" else "Edit", fontSize = 13.sp, color = tk.primary)
        }
        if (expanded) {
            Column(Modifier.padding(start = 14.dp, end = 14.dp, bottom = 14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                content()
            }
        }
    }
}

@Composable
private fun Field(label: String, value: String, onChange: (String) -> Unit, placeholder: String) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        modifier = Modifier.fillMaxWidth(),
        singleLine = true,
        label = { Text(label) },
        placeholder = if (placeholder.isNotEmpty()) ({ Text(placeholder) }) else null,
    )
}

@Composable
private fun ToggleRow(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f), fontSize = 14.sp)
        Switch(checked = checked, onCheckedChange = onChange)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ChipRow(
    label: String,
    options: List<String>,
    selected: String,
    labelOf: (String) -> String = { it },
    onSelect: (String) -> Unit,
) {
    val tk = LocalTokens.current
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(label, fontSize = 13.sp, color = tk.text2)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            for (opt in options) {
                FilterChip(
                    selected = opt == selected,
                    onClick = { onSelect(opt) },
                    label = { Text(labelOf(opt)) },
                )
            }
        }
    }
}
