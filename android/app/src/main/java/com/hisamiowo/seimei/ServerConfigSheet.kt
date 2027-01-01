package com.hisamiowo.seimei

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import java.io.IOException
import kotlinx.coroutines.launch
import org.json.*

private val BUILTIN_PLUGINS = listOf("desktop", "browser", "music", "queue", "watch", "peers")
private val THEME_PRESETS = listOf("catppuccin", "rose-pine", "gruvbox", "nord", "material-you", "oled")
private val THEME_MODES = listOf("system", "light", "dark")
private val CONFIG_EFFORTS = listOf("") + EFFORTS
private val PERM_MODES = listOf("default", "acceptEdits", "plan", "auto", "dontAsk", "bypassPermissions")
private val WORKER_PERMS = listOf("auto" to "Auto", "bypass" to "Bypass", "ask" to "Ask")
private val MODEL_TIERS = listOf("opus", "sonnet", "haiku", "fable")
private val CONTEXT_SIZES = listOf("200k", "256k", "400k", "1m")

private data class FieldSpec(val path: String, val label: String, val placeholder: String = "",
  val kind: String = "text", val options: List<String> = emptyList(), val labelOf: (String) -> String = { it },
  val default: String = ""
)

private fun text(path: String, label: String, placeholder: String = "", default: String = "") =
  FieldSpec(path, label, placeholder, default = default)

private fun toggle(path: String, label: String, default: String = "false") =
  FieldSpec(path, label, kind = "toggle", default = default)

private fun chip(path: String, label: String, options: List<String>, default: String,
  labelOf: (String) -> String = { it }
) = FieldSpec(path, label, kind = "chip", options = options, labelOf = labelOf, default = default)

private val SERVER_FIELDS =
  listOf(
    text("server.name", "Brand name", "seimei"),
    text("server.port", "Port", "8417", "8417"),
    text("server.origin", "Origin", "https://example.org"),
    text("server.adb", "Watch ADB port (0 to disable)", "5590", "5590"),
    text("host.about", "Host description", "computer", "computer"),
    text("sessions.terminal", "Session terminal", "auto"),
    toggle("server.web", "Serve web & phone API", "true"),
    chip("theme.preset", "Theme preset", THEME_PRESETS, "catppuccin"),
    chip("theme.mode", "Default mode", THEME_MODES, "system"),
    text("theme.accent", "Accent", "mauve")
  )

private val HARNESS_FIELDS =
  listOf(
    FieldSpec("dispatcher.harness", "Dispatcher harness", kind = "harness"),
    FieldSpec("workers.harness", "Default worker harness", kind = "harness"),
    text("dispatcher.model", "Dispatcher model", "Uses work model"),
    chip("dispatcher.effort", "Reasoning effort", CONFIG_EFFORTS, "", { it.ifEmpty { "Default" } }),
    text("dispatcher.cwd", "Working directory", "~", "~"),
    chip("models.work", "Work model", MODEL_TIERS, "opus"),
    chip("models.routine", "Routine model", MODEL_TIERS, "sonnet"),
    chip("models.quick", "Quick model", MODEL_TIERS, "haiku"),
    chip("models.context", "Max context", CONTEXT_SIZES, "1m"),
    chip("approvals.dispatcher", "Dispatcher approvals", PERM_MODES, "default", { MODE_LABEL[it] ?: it }),
    chip("workers.permissions", "Worker permissions", WORKER_PERMS.map { it.first }, "auto",
      { p -> WORKER_PERMS.firstOrNull { it.first == p }?.second ?: p }
    )
  )

private val VOICE_FIELDS =
  listOf(text("asr.model", "Dictation model", "microsoft/mai-transcribe-2"),
    text("asr.language", "Dictation language", "en", "en"), toggle("asr.zdr", "Zero-data-retention providers only"),
    toggle("voice.on", "Enable voice calls"), text("voice.audio_speed", "Voice speed (0.5-1.5)", "1.0", "1.0"),
    text("voice.default_language", "Voice language", "en", "en"), text("voice.tts_voice", "TTS voice", "bram")
  )

private val PLUGIN_FIELDS = listOf(text("plugins.extra", "External plugins (comma-separated)"))

private val ALL_FIELDS = SERVER_FIELDS + HARNESS_FIELDS + VOICE_FIELDS + PLUGIN_FIELDS

internal fun parseDraft(cfg: JSONObject): Map<String, String> {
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
  val agents = cfg.optJSONObject("agents")
  if (agents != null) {
    for (name in agents.keys()) {
      val a = agents.optJSONObject(name) ?: continue
      val pre = "agents.$name."
      out[pre + "label"] = a.optString("label", "")
      out[pre + "model"] = a.optString("model", "")
      out[pre + "default_effort"] = a.optString("default_effort", "")
      out[pre + "account_command"] = a.optString("account_command", "")
      out[pre + "protocol"] = a.optString("protocol", "")
      out[pre + "command"] = a.optString("command", "")
      out[pre + "usage_command"] =
        a.optJSONArray("usage_command")?.strList()?.joinToString(" ") ?: a.optString("usage_command", "")
      out[pre + "models"] = a.optJSONArray("models")?.strList()?.joinToString(", ") ?: ""
      out[pre + "efforts"] = a.optJSONArray("efforts")?.strList()?.joinToString(", ") ?: ""
    }
  }
  return out
}

internal fun buildPayload(d: Map<String, String>, baseCfg: JSONObject): Result<JSONObject> {
  val port =
    d["server.port"].orEmpty().trim().toIntOrNull()
      ?: return Result.failure(IllegalArgumentException("Server port must be a number."))
  val adb =
    d["server.adb"].orEmpty().trim().toIntOrNull()
      ?: return Result.failure(IllegalArgumentException("Watch ADB port must be a number."))
  val speed =
    d["voice.audio_speed"].orEmpty().trim().toDoubleOrNull()
      ?: return Result.failure(IllegalArgumentException("Voice speed must be a number."))
  val enabled = buildList {
    for (p in BUILTIN_PLUGINS) if (p in d["plugins.enabled"].orEmpty().split(",")) add(p)
    for (x in d["plugins.extra"].orEmpty().split(",").map { it.trim() }.filter { it.isNotEmpty() }) if (x !in this)
      add(x)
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
      Triple("voice", "tts_voice", d["voice.tts_voice"].orEmpty().trim())
    )
  val root = JSONObject(baseCfg.toString())
  root.remove("agents")
  for ((key, group) in pairs.groupBy { it.first }) {
    val base = baseCfg.optJSONObject(key) ?: JSONObject()
    root.put(key, base.copyWith(*group.map { it.second to it.third }.toTypedArray()))
  }
  val agents = JSONObject()
  val baseAgents = baseCfg.optJSONObject("agents")
  if (baseAgents != null) {
    for (name in baseAgents.keys()) {
      val source = baseAgents.optJSONObject(name) ?: continue
      val clean = JSONObject(source.toString())
      // Drop effective view defaults so untouched entries keep their original TOML shape.
      if (clean.optString("label").isEmpty()) clean.remove("label")
      if (clean.optString("command").isEmpty()) clean.remove("command")
      if (clean.optString("model").isEmpty()) clean.remove("model")
      if (clean.optString("default_effort").isEmpty()) clean.remove("default_effort")
      val proto = clean.optString("protocol")
      if (proto.isEmpty() || proto == "acp") clean.remove("protocol")
      if (clean.optJSONArray("args")?.length() == 0) clean.remove("args")
      if (clean.optJSONArray("models")?.length() == 0) clean.remove("models")
      if (clean.optJSONArray("efforts")?.length() == 0) clean.remove("efforts")
      if (clean.opt("usage") == true) clean.remove("usage")
      if (clean.length() > 0) agents.put(name, clean)
    }
  }
  val original = parseDraft(baseCfg)
  for (key in d.keys.filter { it.startsWith("agents.") && d[it] != original[it] }) {
    val rest = key.removePrefix("agents.")
    val (name, field) = rest.substringBeforeLast(".") to rest.substringAfterLast(".")
    if (name.isEmpty() || field.isEmpty()) continue
    val obj = JSONObject(agents.optJSONObject(name)?.toString() ?: "{}")
    val raw = d[key].orEmpty().trim()
    when (field) {
      "models", "efforts" ->
        obj.put(field, JSONArray(raw.split(",").map { it.trim() }.filter { it.isNotEmpty() }))
      else -> obj.put(field, raw)
    }
    agents.put(name, obj)
  }
  if (agents.length() > 0) root.put("agents", agents)
  return Result.success(JSONObject().put("config", root))
}

@Composable
private fun sectionShape(i: Int, n: Int, open: Int): Shape {
  val targetTop = if (open < 0) (if (i == 0) 16.dp else 4.dp) else if (i == 0 || i == open || i == open + 1) 16.dp else 4.dp
  val targetBot =
    if (open < 0) (if (i == n - 1) 16.dp else 4.dp) else if (i == n - 1 || i == open || i == open - 1) 16.dp else 4.dp
  val spec = if (reducedMotion()) snap<Dp>() else ExpressiveMotion.fastSpatial()
  val top by animateDpAsState(targetTop, spec, label = "cfgTop")
  val bottom by animateDpAsState(targetBot, spec, label = "cfgBot")
  return RoundedCornerShape(top, top, bottom, bottom)
}

private fun needsMetaRefresh(changed: List<String>) =
  changed.any { it == "theme" || it.startsWith("theme.") || it.startsWith("agents") || it.startsWith("dispatcher") }

@Composable
private fun Fields(fields: List<FieldSpec>, draft: Map<String, String>, onDraft: (Map<String, String>) -> Unit,
  harnessChoices: List<Pair<String, String>> = emptyList(), vm: Seimei? = null
) {
  for (f in fields) {
    val value = draft[f.path].orEmpty()
    val set = { v: String -> onDraft(draft + (f.path to v)) }
    when (f.kind) {
      "toggle" -> ToggleRow(f.label, value == "true") { set(it.toString()) }
      "chip" -> ChipRow(f.label, f.options, value, f.labelOf, set)
      "harness" ->
        if (vm != null) {
          val current = value.ifEmpty { vm.defaultHarness.ifEmpty { vm.harnesses.keys.firstOrNull().orEmpty() } }
          val dispatcher = f.path == "dispatcher.harness"
          val pickHarness = { id: String ->
            if (dispatcher) {
              val caps = vm.harnesses[id]
              val models = caps?.models.orEmpty()
              val nextModel =
                caps?.defaultModel?.takeIf { it.isNotEmpty() && it in models } ?: models.firstOrNull().orEmpty()
              val efforts = if (caps?.effort == false) emptyList() else caps?.efforts.orEmpty().ifEmpty { EFFORTS }
              val nextEffort =
                caps?.defaultEffort?.takeIf { it.isNotEmpty() && it in efforts } ?: efforts.firstOrNull().orEmpty()
              onDraft(
                draft + mapOf(
                  f.path to id,
                  "dispatcher.model" to nextModel,
                  "dispatcher.effort" to nextEffort
                )
              )
            } else set(id)
          }
          Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(f.label, style = Type.labelMedium, color = Palette.text3)
            HarnessPicker(
              vm, current, pickHarness,
              model = if (dispatcher) draft["dispatcher.model"].orEmpty() else "",
              onModel = if (dispatcher) ({ m -> onDraft(draft + ("dispatcher.model" to m)) }) else null,
              effort = if (dispatcher) draft["dispatcher.effort"].orEmpty() else "",
              onEffort = if (dispatcher) ({ e -> onDraft(draft + ("dispatcher.effort" to e)) }) else null,
              showCascade = dispatcher, ariaLabel = f.label
            )
          }
        } else if (harnessChoices.size > 1) {
          val ids = harnessChoices.map { it.first }.filter { it.isNotEmpty() }
          ChipRow(f.label, ids, value, { id -> harnessChoices.firstOrNull { it.first == id }?.second ?: id }, set)
        } else FormField(f.label, value, set, "default")
      else -> FormField(f.label, value, set, f.placeholder)
    }
  }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun AgentsConfigFields(baseCfg: JSONObject, draft: Map<String, String>, onDraft: (Map<String, String>) -> Unit) {
  val agents = baseCfg.optJSONObject("agents") ?: return
  val names = agents.keys().asSequence().toList().sorted()
  if (names.isEmpty()) return
  Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
    Text("Agents", style = Type.labelLarge, color = Palette.text2)
    for (name in names) {
      val cfg = agents.optJSONObject(name) ?: continue
      val models = cfg.optJSONArray("models")?.strList().orEmpty()
      val efforts = cfg.optJSONArray("efforts")?.strList().orEmpty()
      val pre = "agents.$name."
      val label = draft[pre + "label"].orEmpty().ifEmpty { name }
      val set = { k: String, v: String -> onDraft(draft + (pre + k to v)) }
      var transportOpen by remember(name) { mutableStateOf(false) }
      Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Colors.surfaceContainerHigh)
          .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)
      ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
          Text(label.removePrefix("acp:"), Modifier.weight(1f), style = Type.titleSmall,
            fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis
          )
          Text(name, style = Type.labelSmall, color = Palette.text3, maxLines = 1)
        }
        FormField("Label", draft[pre + "label"].orEmpty(), { set("label", it) })
        if (models.isNotEmpty()) {
          Text("Model", style = Type.labelMedium, color = Palette.text3)
          FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            val current = draft[pre + "model"].orEmpty().ifEmpty { models.first() }
            for (m in models) HarnessChip(m, m == current) { set("model", m) }
          }
        }
        if (efforts.isNotEmpty()) {
          Text("Effort", style = Type.labelMedium, color = Palette.text3)
          FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            val current = draft[pre + "default_effort"].orEmpty().ifEmpty { efforts.first() }
            for (e in efforts) HarnessChip(effortLabel(e), e == current) { set("default_effort", e) }
          }
        }
        FormField("Account helper", draft[pre + "account_command"].orEmpty(), { set("account_command", it) },
          placeholder = "account_command"
        )
        if (draft[pre + "account_command"].orEmpty().isNotEmpty())
          Text("Account cascade: Auto (best quota) or a named account from account_command",
            style = Type.labelSmall, color = Palette.text3
          )
        SheetToggleHeader("Transport", transportOpen) { transportOpen = !transportOpen }
        if (transportOpen) {
          FormField("Protocol", draft[pre + "protocol"].orEmpty(), { set("protocol", it) })
          FormField("Command", draft[pre + "command"].orEmpty(), { set("command", it) }, mono = true)
        }
      }
    }
  }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PluginsField(draft: Map<String, String>, onDraft: (Map<String, String>) -> Unit) {
  val cs = Colors
  val still = reducedMotion()
  val cornerSpec = if (still) snap<Dp>() else ExpressiveMotion.fastSpatial()
  val colorSpec = if (still) snap<Color>() else ExpressiveMotion.fastEffects()
  val enabled = draft["plugins.enabled"].orEmpty().split(",").filter { it.isNotEmpty() }
  FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
    for (p in BUILTIN_PLUGINS) {
      val on = p in enabled
      val src = remember { MutableInteractionSource() }
      val pressed by src.collectIsPressedAsState()
      val r by animateDpAsState(if (pressed) 8.dp else if (on) 20.dp else 12.dp, cornerSpec, label = "plugR")
      val bg by animateColorAsState(if (on) cs.primaryContainer else cs.surfaceContainer, colorSpec, label = "plugBg")
      val fg by animateColorAsState(if (on) cs.onPrimaryContainer else cs.onSurfaceVariant, colorSpec, label = "plugFg")
      Box(
        Modifier.heightIn(min = 48.dp)
          .clip(RoundedCornerShape(r))
          .background(bg)
          .clickable(interactionSource = src, indication = LocalIndication.current) {
            val next = if (on) enabled - p else enabled + p
            onDraft(draft + ("plugins.enabled" to next.joinToString(",")))
          }
          .padding(horizontal = 14.dp, vertical = 8.dp),
        contentAlignment = Alignment.Center
      ) {
        Text(p, style = Type.labelLarge, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium, color = fg)
      }
    }
  }
  Fields(PLUGIN_FIELDS, draft, onDraft)
}

@Composable
private fun Footer(dirty: Boolean, saving: Boolean, onReload: () -> Unit, onSave: () -> Unit) {
  Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.End
  ) {
    if (dirty)
      Text("Unsaved changes", Modifier.weight(1f), style = Type.labelMedium, color = Tk.warn)
    TextButton(onReload, enabled = !saving, modifier = Modifier.heightIn(min = 48.dp)) { Text("Reload") }
    Spacer(Modifier.width(8.dp))
    Button(onSave, enabled = dirty && !saving, modifier = Modifier.heightIn(min = 48.dp)) {
      Text(if (saving) "Saving…" else "Save")
    }
  }
}

@Composable
fun ServerConfigSheet(vm: Seimei, done: () -> Unit) {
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
  val dirty = !loading && loadError == null && (if (mode == "toml") rawToml != loadedToml else draft != loadedDraft)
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
          saveError = it.message ?: "Invalid configuration."
          return
        }
    scope.launch {
      saving = true
      try {
        val res = vm.api.put("api/config", body)
        applyConfig(res)
        val changed = res.optJSONArray("changed").strList()
        changedKeys = changed
        if (res.optBoolean("restart_required", false)) restartRequired = true else savedLive = true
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
      listOf("" to "Default") + vm.harnesses.entries.map { (id, caps) -> id to caps.label.ifEmpty { id.cap() } }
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
            { save() }
          )
        })
      else null
  ) {
    if (configPath.isNotEmpty())
      Text(configPath, style = Type.bodySmall.copy(fontFamily = FontFamily.Monospace), color = Tk.text3)
    val secretNote =
      if (redactedCount > 0)
        "$redactedCount secret ${if (redactedCount == 1) "field stays" else "fields stay"} " +
          "on disk and are never shown or overwritten here."
      else "Secret files and keys are never shown or modified here."
    Text(secretNote, style = Type.bodySmall, color = Tk.text3)
    if (restartRequired)
      Banner(
        Tk.warnContainer,
        Tk.onWarnContainer,
        "Restart required",
        if (changedKeys.isEmpty()) "Saved. Restart the server to apply changes."
        else "Saved (${changedKeys.joinToString(", ")}). Restart the server to apply changes."
      )
    else if (savedLive)
      Banner(Tk.okContainer, Tk.onOkContainer,
        if (changedKeys.isEmpty()) "No changes to save" else "Saved and applied live"
      )
    saveError?.let { Banner(Tk.errorContainer, Tk.onErrorContainer, it) }
    if (loading)
      Box(Modifier.fillMaxWidth().padding(vertical = 20.dp), contentAlignment = Alignment.Center) {
        Loader(36.dp, contained = false)
      }
    else if (loadError != null) {
      Text(loadError ?: "Couldn't load config.", style = Type.bodyMedium, color = Colors.error)
      FilledTonalButton({ reloadRound++ }, Modifier.heightIn(min = 48.dp)) { Text("Retry") }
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
        }
      )
      if (mode == "toml") {
        Text("Non-secret sections. Comments and secrets on disk stay untouched.", style = Type.bodySmall,
          color = Tk.text3
        )
        FormField("config.toml", rawToml, { rawToml = it }, mono = true, lines = 12)
      } else {
        val sections =
          listOf("server" to "Server & theme", "harnesses" to "Harnesses & permissions", "plugins" to "Plugins",
            "voice" to "Dictation & voice"
          )
        val openIdx = sections.indexOfFirst { it.first == openSection }
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
          sections.forEachIndexed { i, (key, title) ->
            ConfigSection(title, openSection == key, sectionShape(i, sections.size, openIdx),
              { openSection = if (openSection == key) "" else key }
            ) {
              when (key) {
                "server" -> Fields(SERVER_FIELDS, draft, { draft = it })
                "harnesses" -> Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                  Fields(HARNESS_FIELDS, draft, { draft = it }, harnessChoices, vm)
                  AgentsConfigFields(baseCfg, draft) { draft = it }
                }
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
          Text("Discard", color = Colors.error)
        }
      },
      dismissButton = { TextButton({ confirm = null }) { Text("Keep editing") } }
    )
  }
}

@Composable
private fun Banner(bg: Color, fg: Color, title: String, detail: String = "") {
  Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(bg).padding(14.dp),
    verticalArrangement = Arrangement.spacedBy(2.dp)
  ) {
    Text(title, style = Type.titleSmall, fontWeight = FontWeight.SemiBold, color = fg)
    if (detail.isNotEmpty()) Text(detail, style = Type.bodySmall, color = fg)
  }
}

@Composable
private fun ConfigSection(title: String, expanded: Boolean, shape: Shape, toggle: () -> Unit,
  content: @Composable () -> Unit
) {
  val sizeSpec = if (reducedMotion()) snap<IntSize>() else ExpressiveMotion.defaultSpatial()
  val turn by
    animateFloatAsState(if (expanded) 180f else 0f,
      if (reducedMotion()) snap<Float>() else ExpressiveMotion.fastSpatial(), label = "cfgChev"
    )
  Column(Modifier.fillMaxWidth().clip(shape).background(Colors.surfaceContainerHigh).animateContentSize(sizeSpec)) {
    ListRow(
      RoundedCornerShape(0.dp),
      Modifier.semantics { heading() },
      bg = Color.Transparent,
      onClick = toggle,
      minHeight = 56.dp,
      padding = PaddingValues(horizontal = 16.dp, vertical = 14.dp),
      trailing = { Icon(Icons.expand, null, Modifier.size(20.dp).rotate(turn), tint = Palette.text3) }
    ) {
      Text(title, style = Type.titleSmall, fontWeight = FontWeight.Medium, color = Colors.onSurface)
    }
    if (expanded)
      Column(Modifier.padding(start = 16.dp, end = 16.dp, bottom = 14.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)
      ) {
        content()
      }
  }
}
