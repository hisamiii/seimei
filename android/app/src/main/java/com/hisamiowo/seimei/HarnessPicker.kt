package com.hisamiowo.seimei

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.*
import androidx.compose.foundation.shape.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import java.net.URLEncoder

fun harnessMonogram(label: String): String {
  val clean =
    label.trim().removePrefix("acp:").filter { it.isLetterOrDigit() || it == ' ' || it == '-' || it == '_' || it == '.' }
  val parts = clean.split(Regex("[\\s._-]+")).filter { it.isNotEmpty() }
  val out =
    if (parts.size > 1) parts.take(2).joinToString("") { it.first().uppercase() }
    else clean.take(2).uppercase()
  return out.ifEmpty { "?" }
}

fun effortLabel(v: String): String =
  when (v) {
    "medium" -> "Med"
    "xhigh" -> "XHigh"
    else -> v.replaceFirstChar { it.uppercase() }
  }

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun HarnessChip(label: String, on: Boolean, onClick: () -> Unit) {
  val view = LocalView.current
  val still = reducedMotion()
  val r by
    animateDpAsState(if (on) 20.dp else 12.dp, if (still) snap<Dp>() else ExpressiveMotion.fastSpatial(), label = "hchipR")
  Box(
    Modifier.heightIn(min = 48.dp)
      .clip(RoundedCornerShape(r))
      .background(if (on) Colors.primary else Colors.surfaceContainer)
      .selectable(selected = on, role = Role.RadioButton) {
        if (!on) Haptics.segment(view)
        onClick()
      }
      .padding(horizontal = 14.dp, vertical = 8.dp),
    contentAlignment = Alignment.Center
  ) {
    Text(label, style = Type.labelLarge, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium,
      color = if (on) Colors.onPrimary else Colors.onSurface, maxLines = 1
    )
  }
}

@Composable
private fun HarnessCard(id: String, label: String, selected: Boolean, sub: String, onClick: () -> Unit) {
  val view = LocalView.current
  val still = reducedMotion()
  val src = remember { MutableInteractionSource() }
  val pressed by src.collectIsPressedAsState()
  val cornerSpec = if (still) snap<Dp>() else ExpressiveMotion.fastSpatial()
  val colorSpec = if (still) snap<Color>() else ExpressiveMotion.fastEffects()
  val r by animateDpAsState(if (selected) 24.dp else if (pressed) 12.dp else 16.dp, cornerSpec, label = "hcardR")
  val bg by
    animateColorAsState(if (selected) Colors.primaryContainer else Colors.surfaceContainer, colorSpec, label = "hcardBg")
  val fg by
    animateColorAsState(if (selected) Colors.onPrimaryContainer else Colors.onSurface, colorSpec, label = "hcardFg")
  Row(
    Modifier.widthIn(min = 108.dp).heightIn(min = 56.dp)
      .clip(RoundedCornerShape(r))
      .background(bg)
      .clickable(interactionSource = src, indication = LocalIndication.current, role = Role.RadioButton,
        onClickLabel = label
      ) {
        if (!selected) {
          Haptics.segment(view)
          onClick()
        }
      }
      .semantics { this.selected = selected }
      .padding(horizontal = 12.dp, vertical = 8.dp),
    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)
  ) {
    Box(
      Modifier.size(28.dp).clip(RoundedCornerShape(8.dp))
        .background(if (selected) Colors.primary else Colors.surfaceContainerHigh),
      contentAlignment = Alignment.Center
    ) {
      Text(harnessMonogram(label), style = Type.labelSmall, fontWeight = FontWeight.Bold,
        color = if (selected) Colors.onPrimary else Palette.text2, maxLines = 1
      )
    }
    Column(Modifier.widthIn(max = 150.dp)) {
      Text(label.removePrefix("acp:"), style = Type.labelLarge, fontWeight = FontWeight.SemiBold, color = fg,
        maxLines = 1, overflow = TextOverflow.Ellipsis
      )
      Text(sub, style = Type.labelSmall, color = if (selected) fg.copy(alpha = .78f) else Palette.text3, maxLines = 1,
        overflow = TextOverflow.Ellipsis
      )
    }
  }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun HarnessPicker(
  vm: Seimei,
  harness: String,
  onHarness: (String) -> Unit,
  model: String = "",
  onModel: ((String) -> Unit)? = null,
  effort: String = "",
  onEffort: ((String) -> Unit)? = null,
  account: String = "auto",
  onAccount: ((String) -> Unit)? = null,
  options: List<Pair<String, String>> = emptyList(),
  showCascade: Boolean = true,
  modifier: Modifier = Modifier,
  ariaLabel: String = "Harness"
) {
  val view = LocalView.current
  val entries =
    if (options.isNotEmpty()) options
    else vm.harnesses.entries.map { (id, caps) -> id to caps.label.ifEmpty { id.cap() } }
  if (entries.isEmpty()) return
  val cleaned = harness.trim().removePrefix("acp:")
  val selectedId = entries.firstOrNull { it.first == cleaned }?.first ?: vm.defaultHarness.ifEmpty { entries.first().first }
  val caps = vm.harnesses[selectedId]
  val models = caps?.models.orEmpty()
  val efforts =
    when {
      caps == null || caps.effort == false -> emptyList()
      else -> caps.efforts.ifEmpty { EFFORTS }
    }
  var accounts by remember(selectedId) { mutableStateOf<List<Pair<String, String>>>(emptyList()) }
  LaunchedEffect(selectedId, caps?.account) {
    accounts = emptyList()
    if (caps?.account == true) {
      val encoded = URLEncoder.encode(selectedId, "UTF-8")
      val r = runCatching { vm.api.get("api/harnesses/$encoded/accounts") }.getOrNull()
      accounts =
        r?.optJSONArray("accounts").objects().map { a ->
          val id = a.str("id")
          id to a.str("label").ifEmpty { id }
        }.filter { it.first.isNotEmpty() }
    }
  }
  Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
    if (entries.size <= 3) {
      ConnectedButtonGroup(entries, selectedId, {
        if (it != selectedId) onHarness(it)
      }, height = 40.dp)
    } else {
      Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).semantics { contentDescription = ariaLabel },
        horizontalArrangement = Arrangement.spacedBy(8.dp)
      ) {
        for ((id, label) in entries) {
          val c = vm.harnesses[id]
          val sub =
            if (id == selectedId && model.isNotEmpty()) model
            else c?.defaultModel?.ifEmpty { null } ?: c?.models?.firstOrNull() ?: if (id == "claude") "opus" else "default"
          HarnessCard(id, label.ifEmpty { id.cap() }, id == selectedId, sub) { onHarness(id) }
        }
      }
    }
    if (showCascade) {
      val selectedModel =
        model.ifEmpty { caps?.defaultModel?.ifEmpty { null } ?: models.firstOrNull().orEmpty() }
      val selectedEffort =
        effort.ifEmpty { caps?.defaultEffort?.ifEmpty { null } ?: efforts.firstOrNull().orEmpty() }
      val cascade =
        models.isNotEmpty() || efforts.isNotEmpty() || caps?.account == true
      if (cascade)
        Column(
          Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Colors.surfaceContainerHigh)
            .padding(10.dp),
          verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
          if (models.isNotEmpty() && onModel != null) {
            Text("Model", style = Type.labelMedium, color = Palette.text3)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
              for (m in models)
                HarnessChip(m, m == selectedModel) { onModel(m) }
            }
          }
          if (efforts.isNotEmpty() && onEffort != null) {
            Text("Effort", style = Type.labelMedium, color = Palette.text3)
            ConnectedButtonGroup(efforts.map { it to effortLabel(it) }, selectedEffort, onEffort, height = 40.dp)
          }
          if (caps?.account == true && onAccount != null) {
            var open by remember { mutableStateOf(false) }
            val current = if (account.isEmpty() || account == "auto") "Auto (best quota)"
              else accounts.firstOrNull { it.first == account }?.second ?: account
            Text("Account", style = Type.labelMedium, color = Palette.text3)
            Box {
              Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp))
                  .background(Colors.surfaceContainer).clickable {
                    Haptics.segment(view)
                    open = true
                  }.padding(horizontal = 14.dp),
                verticalAlignment = Alignment.CenterVertically
              ) {
                Column(Modifier.weight(1f)) {
                  Text(current, style = Type.bodyMedium, fontWeight = FontWeight.Medium, color = Colors.onSurface,
                    maxLines = 1, overflow = TextOverflow.Ellipsis
                  )
                  Text(
                    if (accounts.isNotEmpty()) "${accounts.size} ${if (accounts.size == 1) "account" else "accounts"} from account_command"
                    else "account_command",
                    style = Type.labelSmall, color = Palette.text3, maxLines = 1, overflow = TextOverflow.Ellipsis
                  )
                }
                Icon(Icons.expand, null, Modifier.size(18.dp), tint = Palette.text3)
              }
              DropdownMenu(open, { open = false }) {
                DropdownMenuItem({ Text("Auto (best quota)") }, {
                  open = false
                  Haptics.segment(view)
                  onAccount("auto")
                })
                for ((id, label) in accounts)
                  DropdownMenuItem({ Text(label) }, {
                    open = false
                    Haptics.segment(view)
                    onAccount(id)
                  })
              }
            }
          }
        }
    }
  }
}
