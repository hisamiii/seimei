package com.hisamiowo.seimei

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.unit.*
import java.io.IOException
import kotlinx.coroutines.launch
import org.json.*

private val BUILTIN_PLUGINS = listOf("desktop", "browser", "music", "queue", "watch", "peers")
private val THEME_PRESETS =
    listOf("catppuccin", "rose-pine", "gruvbox", "nord", "material-you", "oled")
private val THEME_MODES = listOf("system", "light", "dark")
private val CONFIG_EFFORTS = listOf("") + EFFORTS
private val PERM_MODES =
    listOf("default", "acceptEdits", "plan", "auto", "dontAsk", "bypassPermissions")
private val WORKER_PERMS = listOf("auto" to "Auto", "bypass" to "Bypass", "ask" to "Ask")
private val MODEL_TIERS = listOf("opus", "sonnet", "haiku", "fable")
private val CONTEXT_SIZES = listOf("200k", "256k", "400k", "1m")

private data class FieldSpec(
    val path: String,
    val label: String,
    val placeholder: String = "",
    val kind: String = "text",
    val options: List<String> = emptyList(),
    val labelOf: (String) -> String = { it },
    val default: String = "",
)

private fun text(path: String, label: String, placeholder: String = "", default: String = "") =
    FieldSpec(path, label, placeholder, default = default)

private fun toggle(path: String, label: String, default: String = "false") =
    FieldSpec(path, label, kind = "toggle", default = default)

private fun chip(
    path: String,
    label: String,
    options: List<String>,
    default: String,
    labelOf: (String) -> String = { it },
) = FieldSpec(path, label, kind = "chip", options = options, labelOf = labelOf, default = default)

private val SERVER_FIELDS =
    listOf(
        text("server.name", "Brand name", "seimei"),
        text("server.port", "Port", "8417", "8417"),
        text("server.origin", "Origin", "https://..."),
        text("server.adb", "Watch ADB port (0 to disable)", "5590", "5590"),
        text("host.about", "Host description", "computer", "computer"),
        text("sessions.terminal", "Session terminal", "auto"),
        toggle("server.web", "Serve web & phone API", "true"),
        chip("theme.preset", "Theme preset", THEME_PRESETS, "catppuccin"),
        chip("theme.mode", "Default mode", THEME_MODES, "system"),
        text("theme.accent", "Accent", "mauve"),
    )

private val HARNESS_FIELDS =
    listOf(
        FieldSpec("dispatcher.harness", "Dispatcher harness", kind = "harness"),
        FieldSpec("workers.harness", "Default worker harness", kind = "harness"),
        text("dispatcher.model", "Dispatcher model", "Uses work model"),
        chip(
            "dispatcher.effort",
            "Reasoning effort",
            CONFIG_EFFORTS,
            "",
            { it.ifEmpty { "Default" } },
        ),
        text("dispatcher.cwd", "Working directory", "~", "~"),
        chip("models.work", "Work model", MODEL_TIERS, "opus"),
        chip("models.routine", "Routine model", MODEL_TIERS, "sonnet"),
        chip("models.quick", "Quick model", MODEL_TIERS, "haiku"),
        chip("models.context", "Max context", CONTEXT_SIZES, "1m"),
        chip(
            "approvals.dispatcher",
            "Dispatcher approvals",
            PERM_MODES,
            "default",
            { MODE_LABEL[it] ?: it },
        ),
        chip(
            "workers.permissions",
            "Worker permissions",
            WORKER_PERMS.map { it.first },
            "auto",
            { p -> WORKER_PERMS.firstOrNull { it.first == p }?.second ?: p },
        ),
    )

private val VOICE_FIELDS =
    listOf(
        text("asr.model", "Dictation model", "microsoft/mai-transcribe-2"),
        text("asr.language", "Dictation language", "en", "en"),
        toggle("asr.zdr", "Zero-data-retention providers only"),
        toggle("voice.on", "Enable voice calls"),
        text("voice.audio_speed", "Voice speed (0.5-1.5)", "1.0", "1.0"),
        text("voice.default_language", "Voice language", "en", "en"),
        text("voice.tts_voice", "TTS voice", "bram"),
    )

private val PLUGIN_FIELDS = listOf(text("plugins.extra", "External plugins (comma-separated)"))

private val ALL_FIELDS = SERVER_FIELDS + HARNESS_FIELDS + VOICE_FIELDS + PLUGIN_FIELDS

private fun parseDraft(cfg: JSONObject): Map<String, String> {
    val r = JsonReader(cfg)
    val out = mutableMapOf<String, String>()
    val readers = mutableMapOf<String, JsonReader>()
    for (f in ALL_FIELDS) {
        val (sec, key) = f.path.split(".")
        val o = readers.getOrPut(sec) { JsonReader(r.obj(sec)) }
        out[f.path] =
            when (f.kind) {
                "toggle" -> o.bool(key, f.default == "true").toString()
                else -> o.str(key, f.default)
            }
    }
    val plugins = r.obj("plugins").optJSONArray("enabled").strList()
    out["plugins.enabled"] = plugins.filter { it in BUILTIN_PLUGINS }.joinToString(",")
    out["plugins.extra"] = plugins.filter { it !in BUILTIN_PLUGINS }.joinToString(", ")
    if (out["workers.permissions"].isNullOrEmpty()) {
        val appr = JsonReader(r.obj("approvals"))
        out["workers.permissions"] =
            when (appr.str("shikigami", "auto")) {
                "bypassPermissions" -> "bypass"
                "default" -> "ask"
                else -> "auto"
            }
    }
    out["dispatcher.harness"] = out["dispatcher.harness"].orEmpty().removePrefix("acp:")
    out["workers.harness"] = out["workers.harness"].orEmpty().removePrefix("acp:")
    return out
}

private fun buildPayload(d: Map<String, String>, baseCfg: JSONObject): Result<JSONObject> {
    val port =
        d["server.port"].orEmpty().trim().toIntOrNull()
            ?: return Result.failure(IllegalArgumentException("[server] port must be a number"))
    val adb =
        d["server.adb"].orEmpty().trim().toIntOrNull()
            ?: return Result.failure(IllegalArgumentException("[server] adb must be a number"))
    val speed =
        d["voice.audio_speed"].orEmpty().trim().toDoubleOrNull()
            ?: return Result.failure(
                IllegalArgumentException("[voice] audio_speed must be a number")
            )
    val enabled = buildList {
        for (p in BUILTIN_PLUGINS) if (p in d["plugins.enabled"].orEmpty().split(",")) add(p)
        for (x in
            d["plugins.extra"]
                .orEmpty()
                .split(",")
                .map { it.trim() }
                .filter { it.isNotEmpty() }) if (x !in this) add(x)
    }
    val pairs =
        listOf(
            Triple("server", "port", port),
            Triple("server", "origin", d["server.origin"].orEmpty().trim()),
            Triple("server", "name", d["server.name"].orEmpty().trim()),
            Triple("server", "web", d["server.web"] == "true"),
            Triple("server", "adb", adb),
            Triple("host", "about", d["host.about"].orEmpty().trim()),
            Triple("sessions", "terminal", d["sessions.terminal"].orEmpty().trim()),
            Triple("theme", "preset", d["theme.preset"].orEmpty()),
            Triple("theme", "mode", d["theme.mode"].orEmpty()),
            Triple("theme", "accent", d["theme.accent"].orEmpty().trim()),
            Triple("dispatcher", "harness", d["dispatcher.harness"].orEmpty().trim()),
            Triple("dispatcher", "model", d["dispatcher.model"].orEmpty().trim()),
            Triple("dispatcher", "effort", d["dispatcher.effort"].orEmpty()),
            Triple("dispatcher", "cwd", d["dispatcher.cwd"].orEmpty().trim()),
            Triple("models", "work", d["models.work"].orEmpty()),
            Triple("models", "routine", d["models.routine"].orEmpty()),
            Triple("models", "quick", d["models.quick"].orEmpty()),
            Triple("models", "context", d["models.context"].orEmpty()),
            Triple("approvals", "dispatcher", d["approvals.dispatcher"].orEmpty()),
            Triple("workers", "harness", d["workers.harness"].orEmpty().trim()),
            Triple("workers", "permissions", d["workers.permissions"].orEmpty()),
            Triple("plugins", "enabled", JSONArray(enabled)),
            Triple("asr", "model", d["asr.model"].orEmpty().trim()),
            Triple("asr", "language", d["asr.language"].orEmpty().trim()),
            Triple("asr", "zdr", d["asr.zdr"] == "true"),
            Triple("voice", "on", d["voice.on"] == "true"),
            Triple("voice", "audio_speed", speed),
            Triple("voice", "default_language", d["voice.default_language"].orEmpty().trim()),
            Triple("voice", "tts_voice", d["voice.tts_voice"].orEmpty().trim()),
        )
    val root = JSONObject(baseCfg.toString())
    for ((key, group) in pairs.groupBy { it.first }) {
        val base = baseCfg.optJSONObject(key) ?: JSONObject()
        root.put(key, base.copyWith(*group.map { it.second to it.third }.toTypedArray()))
    }
    return Result.success(JSONObject().put("config", root))
}

private fun sectionShape(i: Int, n: Int, open: Int): Shape {
    if (open < 0) return segment(i, n)
    val top = if (i == 0 || i == open || i == open + 1) 16.dp else 4.dp
    val bottom = if (i == n - 1 || i == open || i == open - 1) 16.dp else 4.dp
    return RoundedCornerShape(top, top, bottom, bottom)
}

private fun needsMetaRefresh(changed: List<String>) = changed.any {
    it == "theme" ||
        it.startsWith("theme.") ||
        it.startsWith("agents") ||
        it.startsWith("dispatcher")
}

@Composable
private fun Fields(
    fields: List<FieldSpec>,
    draft: Map<String, String>,
    onDraft: (Map<String, String>) -> Unit,
    harnessChoices: List<Pair<String, String>> = emptyList(),
) {
    for (f in fields) {
        val value = draft[f.path].orEmpty()
        val set = { v: String -> onDraft(draft + (f.path to v)) }
        when (f.kind) {
            "toggle" -> ToggleRow(f.label, value == "true") { set(it.toString()) }
            "chip" -> ChipRow(f.label, f.options, value, f.labelOf, set)
            "harness" ->
                if (harnessChoices.size > 1) {
                    val ids = harnessChoices.map { it.first }
                    ChipRow(
                        f.label,
                        ids,
                        value,
                        { id -> harnessChoices.firstOrNull { it.first == id }?.second ?: id },
                        set,
                    )
                } else FormField(f.label, value, set, "default")
            else -> FormField(f.label, value, set, f.placeholder)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PluginsField(draft: Map<String, String>, onDraft: (Map<String, String>) -> Unit) {
    val enabled = draft["plugins.enabled"].orEmpty().split(",").filter { it.isNotEmpty() }
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        for (p in BUILTIN_PLUGINS) {
            FilterChip(
                selected = p in enabled,
                onClick = {
                    val next = if (p in enabled) enabled - p else enabled + p
                    onDraft(draft + ("plugins.enabled" to next.joinToString(",")))
                },
                label = { Text(p) },
            )
        }
    }
    Fields(PLUGIN_FIELDS, draft, onDraft)
}

@Composable
private fun Footer(
    dirty: Boolean,
    saving: Boolean,
    onReload: () -> Unit,
    onSave: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.End,
    ) {
        if (dirty)
            Text(
                "Unsaved changes",
                Modifier.weight(1f),
                style = MaterialTheme.typography.labelMedium,
                color = LocalTokens.current.warn,
            )
        TextButton(onReload, enabled = !saving, modifier = Modifier.heightIn(min = 48.dp)) {
            Text("Reload")
        }
        Spacer(Modifier.width(8.dp))
        Button(onSave, enabled = dirty && !saving, modifier = Modifier.heightIn(min = 48.dp)) {
            Text(if (saving) "Saving…" else "Save")
        }
    }
}

@Composable
fun ServerConfigSheet(vm: Seimei, done: () -> Unit) {
    val tk = LocalTokens.current
    val cs = MaterialTheme.colorScheme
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
    var baseCfg by remember { mutableStateOf(JSONObject()) }
    var draft by remember { mutableStateOf(emptyMap<String, String>()) }
    var loadedDraft by remember { mutableStateOf(emptyMap<String, String>()) }
    var rawToml by remember { mutableStateOf("") }
    var loadedToml by remember { mutableStateOf("") }
    var configPath by remember { mutableStateOf("") }
    var redactedCount by remember { mutableIntStateOf(0) }
    var openSection by remember { mutableStateOf("server") }
    var confirm by remember { mutableStateOf<(() -> Unit)?>(null) }
    val dirty =
        !loading &&
            loadError == null &&
            (if (mode == "toml") rawToml != loadedToml else draft != loadedDraft)
    val requestDismiss = { if (dirty) confirm = { done() } else done() }
    fun applyConfig(res: JSONObject) {
        val cfg = res.optJSONObject("config") ?: JSONObject()
        val parsed = parseDraft(cfg)
        val toml = res.str("toml")
        baseCfg = cfg
        draft = parsed
        loadedDraft = parsed
        rawToml = toml
        loadedToml = toml
    }
    LaunchedEffect(reloadRound) {
        loading = true
        loadError = null
        try {
            val res = vm.api.get("api/config")
            applyConfig(res)
            val meta = res.obj("meta")
            configPath = meta.str("config_path")
            redactedCount = meta.optJSONArray("redacted")?.length() ?: 0
        } catch (e: IOException) {
            loadError = errorOf(e)
        } finally {
            loading = false
        }
    }
    fun save() {
        saveError = null
        savedLive = false
        val body =
            if (mode == "toml") JSONObject().put("toml", rawToml)
            else
                buildPayload(draft, baseCfg).getOrElse {
                    saveError = it.message ?: "Invalid configuration"
                    return
                }
        scope.launch {
            saving = true
            try {
                val res = vm.api.put("api/config", body)
                applyConfig(res)
                val changed = res.optJSONArray("changed").strList()
                changedKeys = changed
                if (res.optBoolean("restart_required", false)) restartRequired = true
                else savedLive = true
                if (needsMetaRefresh(changed)) vm.refreshServerMeta()
            } catch (e: IOException) {
                saveError = errorOf(e)
            } finally {
                saving = false
            }
        }
    }
    val harnessChoices =
        remember(vm.harnesses) {
            listOf("" to "Default") +
                vm.harnesses.entries.map { (id, caps) -> id to caps.label.ifEmpty { id.cap() } }
        }
    SheetScaffold(
        onDismiss = requestDismiss,
        title = "Server config",
        footer =
            if (!loading && loadError == null)
                ({
                    Footer(
                        dirty,
                        saving,
                        {
                            saveError = null
                            savedLive = false
                            reloadRound++
                        },
                        { save() },
                    )
                })
            else null,
    ) {
        if (configPath.isNotEmpty())
            Text(
                configPath,
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                color = tk.text3,
            )
        val secretNote =
            if (redactedCount > 0)
                "$redactedCount secret ${if (redactedCount == 1) "field stays" else "fields stay"} " +
                    "on disk and are never shown or overwritten here."
            else "Secret files and keys are never shown or modified here."
        Text(secretNote, style = MaterialTheme.typography.bodySmall, color = tk.text3)
        if (restartRequired)
            Banner(
                tk.warnContainer,
                tk.onWarnContainer,
                "Restart required",
                if (changedKeys.isEmpty()) "Saved. Restart the server to apply changes."
                else
                    "Saved (${changedKeys.joinToString(", ")}). Restart the server to apply changes.",
            )
        else if (savedLive)
            Banner(
                tk.okContainer,
                tk.onOkContainer,
                if (changedKeys.isEmpty()) "No changes to save" else "Saved and applied live",
            )
        saveError?.let { Banner(tk.errorContainer, tk.onErrorContainer, it) }
        if (loading)
            Box(
                Modifier.fillMaxWidth().padding(vertical = 20.dp),
                contentAlignment = Alignment.Center,
            ) {
                Loader(36.dp, contained = false)
            }
        else if (loadError != null) {
            Text(
                loadError ?: "Could not load config",
                style = MaterialTheme.typography.bodyMedium,
                color = cs.error,
            )
            OutlinedButton({ reloadRound++ }) { Text("Retry") }
        } else {
            ConnectedButtonGroup(
                listOf("form" to "Sections", "toml" to "Source"),
                mode,
                { next ->
                    if (next != mode) {
                        if (dirty)
                            confirm = {
                                saveError = null
                                mode = next
                            }
                        else {
                            saveError = null
                            mode = next
                        }
                    }
                },
            )
            if (mode == "toml") {
                Text(
                    "Non-secret sections. Comments and secrets on disk stay untouched.",
                    style = MaterialTheme.typography.bodySmall,
                    color = tk.text3,
                )
                FormField("config.toml", rawToml, { rawToml = it }, mono = true, lines = 12)
            } else {
                val sections =
                    listOf(
                        "server" to "Server & theme",
                        "harnesses" to "Harnesses & permissions",
                        "plugins" to "Plugins",
                        "voice" to "Dictation & voice",
                    )
                val openIdx = sections.indexOfFirst { it.first == openSection }
                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    sections.forEachIndexed { i, (key, title) ->
                        ConfigSection(
                            title,
                            openSection == key,
                            sectionShape(i, sections.size, openIdx),
                            { openSection = if (openSection == key) "" else key },
                        ) {
                            when (key) {
                                "server" -> Fields(SERVER_FIELDS, draft, { draft = it })
                                "harnesses" ->
                                    Fields(HARNESS_FIELDS, draft, { draft = it }, harnessChoices)
                                "plugins" -> PluginsField(draft) { draft = it }
                                else -> Fields(VOICE_FIELDS, draft, { draft = it })
                            }
                        }
                    }
                }
            }
        }
    }
    confirm?.let { action ->
        AlertDialog(
            onDismissRequest = { confirm = null },
            title = { Text("Discard unsaved changes?") },
            text = { Text("You have unsaved configuration changes.") },
            confirmButton = {
                TextButton({
                    confirm = null
                    action()
                }) {
                    Text("Discard", color = cs.error)
                }
            },
            dismissButton = { TextButton({ confirm = null }) { Text("Keep editing") } },
        )
    }
}

@Composable
private fun Banner(bg: Color, fg: Color, title: String, detail: String = "") {
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(bg).padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(
            title,
            style = MaterialTheme.typography.titleSmall,
            fontWeight = FontWeight.SemiBold,
            color = fg,
        )
        if (detail.isNotEmpty())
            Text(detail, style = MaterialTheme.typography.bodySmall, color = fg)
    }
}

@Composable
private fun ConfigSection(
    title: String,
    expanded: Boolean,
    shape: Shape,
    toggle: () -> Unit,
    content: @Composable () -> Unit,
) {
    val cs = MaterialTheme.colorScheme
    Column(Modifier.fillMaxWidth().clip(shape).background(cs.surfaceContainerHigh)) {
        ListRow(
            RoundedCornerShape(0.dp),
            bg = Color.Transparent,
            onClick = toggle,
            minHeight = 52.dp,
            padding = PaddingValues(horizontal = 16.dp, vertical = 14.dp),
            trailing = {
                Text(
                    if (expanded) "Hide" else "Edit",
                    style = MaterialTheme.typography.labelLarge,
                    color = cs.primary,
                )
            },
        ) {
            Text(
                title,
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.Medium,
                color = cs.onSurface,
            )
        }
        if (expanded)
            Column(
                Modifier.padding(start = 16.dp, end = 16.dp, bottom = 14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                content()
            }
    }
}
