package com.hisamiowo.seimei

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import kotlinx.coroutines.delay
import org.json.JSONObject

private const val WAIT_MS = 250L

private sealed interface FileRow {
  val key: String

  data class Day(val label: String, override val key: String) : FileRow

  data class Pics(val items: List<JSONObject>, override val key: String) : FileRow

  data class Doc(val item: JSONObject, override val key: String) : FileRow
}

@Composable
fun SearchTab(vm: Seimei) {
  var zoom by remember { mutableStateOf<String?>(null) }
  val list = rememberLazyListState()
  LaunchedEffect(list) { snapshotFlow { list.canScrollBackward }.collect { vm.lifted = it } }
  LaunchedEffect(vm.searchQuery, vm.searchMode) {
    if (vm.searchMode != "messages") return@LaunchedEffect
    val q = vm.searchQuery.trim()
    if (q != vm.searched) {
      delay(WAIT_MS)
      vm.search(q)
    }
  }
  val days = vm.searchHits.groupBy { dayOf(it.optDouble("t")) }
  val qLower = vm.searchQuery.trim().lowercase()
  val gallery = vm.gallery
  val fileRows =
    remember(gallery, qLower) {
      val items =
        (gallery ?: emptyList()).filter { it ->
          qLower.isEmpty() ||
            listOf(it.str("name"), it.str("file"), it.str("caption"), it.str("from")).any { s ->
              s.lowercase().contains(qLower)
            }
        }
      buildList {
        for ((dayKey, day) in items.groupBy { dayOf(it.optDouble("t")) }) {
          add(FileRow.Day(dayLabel(day.first().optDouble("t")), "day:$dayKey"))
          val (images, files) = day.partition { it.str("type") == "image" }
          images.chunked(2).forEachIndexed { idx, row ->
            add(FileRow.Pics(row, "pics:$dayKey:$idx"))
          }
          files.forEachIndexed { idx, f ->
            add(FileRow.Doc(f, "doc:$dayKey:$idx:${f.str("file")}:${f.optDouble("t")}"))
          }
        }
      }
    }
  LazyColumn(Modifier.fillMaxSize(), state = list,
    contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp)
  ) {
    item("mode") {
      ConnectedButtonGroup(
        listOf("messages" to "Messages", "files" to "Files"),
        vm.searchMode,
        {
          vm.searchMode = it
          if (it == "files" && vm.gallery == null) vm.loadGallery()
        },
        Modifier.padding(top = 8.dp, bottom = 4.dp), height = 40.dp
      )
    }
    item("field") {
      TextField(
        vm.searchQuery,
        { vm.searchQuery = it },
        Modifier.fillMaxWidth().padding(top = 4.dp, bottom = 8.dp),
        singleLine = true,
        placeholder = { Text(if (vm.searchMode == "files") "Filter files" else "Search") },
        leadingIcon = { Icon(Icons.search, null, Modifier.size(20.dp)) },
        trailingIcon = {
          if (vm.searchQuery.isNotEmpty())
            IconButton({ vm.searchQuery = "" }) { Icon(Icons.close, "Clear search", Modifier.size(18.dp)) }
        },
        shape = RoundedCornerShape(24.dp),
        colors = fieldColors()
      )
    }
    if (vm.searchMode == "files") {
      if (gallery == null) {
        item("f-load") {
          Box(Modifier.fillMaxWidth().padding(top = 64.dp), contentAlignment = Alignment.Center) { Loader(40.dp) }
        }
      } else if (gallery.isEmpty()) {
        item("f-empty") {
          Box(Modifier.fillMaxWidth().padding(top = 48.dp)) {
            EmptyState(Icons.files, "No files yet", "Images and files shared in chat appear here.")
          }
        }
      } else if (fileRows.isEmpty()) {
        item("f-none") {
          Box(Modifier.fillMaxWidth().padding(top = 48.dp)) {
            EmptyState(Icons.files, "No matching files", "Nothing found for \"${vm.searchQuery.trim()}\".")
          }
        }
      } else {
        items(fileRows, key = { it.key }) { entry ->
          when (entry) {
            is FileRow.Day ->
              GroupTitle(entry.label, Palette.text2, start = 4.dp, end = 4.dp, top = 8.dp, bottom = 4.dp)
            is FileRow.Pics ->
              Row(Modifier.padding(bottom = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for (im in entry.items) {
                  val name = im.str("file")
                  val cap = im.str("caption").ifEmpty { im.str("name").ifEmpty { name } }
                  Column(
                    Modifier.weight(1f)
                      .clip(RoundedCornerShape(16.dp))
                      .background(Colors.surfaceContainer)
                      .clickable { zoom = name }
                  ) {
                    Picture(vm, name, Modifier.fillMaxWidth().aspectRatio(16f / 10f), crop = true)
                    Text(cap, Modifier.padding(horizontal = 10.dp, vertical = 6.dp), style = Type.labelSmall,
                      color = Palette.text2, maxLines = 1, overflow = TextOverflow.Ellipsis
                    )
                  }
                }
              }
            is FileRow.Doc -> {
              val f = entry.item
              Column(Modifier.padding(bottom = 6.dp)) {
                FileChip(vm, FileRef(f.str("file"), f.str("name"), f.optLong("bytes"), f.str("kind")),
                  Modifier.fillMaxWidth(), expired = expired(f.optDouble("t"))
                )
                val from = f.str("from")
                if (from.isNotEmpty())
                  Text(from, Modifier.padding(start = 12.dp, top = 2.dp), style = Type.bodySmall, color = Palette.text3)
              }
            }
          }
        }
      }
    } else {
      for ((day, hits) in days) {
        item("d$day") { GroupTitle(dayLabel(hits.first().optDouble("t")), Palette.text2, trailing = "${hits.size}") }
        grouped(
          "h$day",
          hits.map { h ->
            GroupRow("${h.str("in")}-${h.str("log")}-${h.optLong("id")}") { s ->
              HitRow(h, s, vm.brand) { vm.openHit(h) }
            }
          }
        )
      }
      if (vm.searchMore)
        item("more") {
          Box(Modifier.fillMaxWidth().padding(top = 12.dp), contentAlignment = Alignment.Center) {
            FilledTonalButton({ vm.search(vm.searched, more = true) }) { Text("Older matches") }
          }
        }
      if (vm.searchHits.isEmpty())
        item("none") {
          val pending = vm.searching || vm.searchQuery.trim() != vm.searched
          val first = vm.searched.isEmpty() && vm.searchQuery.trim().isEmpty()
          if (pending)
            Box(Modifier.fillMaxWidth().padding(top = 64.dp), contentAlignment = Alignment.Center) {
              Loader(36.dp, contained = false)
            }
          else
            Box(Modifier.fillMaxWidth().padding(top = 48.dp)) {
              EmptyState(
                Icons.search,
                if (first) "Search your history" else "No matches",
                if (first) "Search messages, projects, and agents"
                else "All search terms must appear in the same message."
              )
            }
        }
    }
  }
  zoom?.let { Zoom(vm, it) { zoom = null } }
}

@Composable
private fun HitRow(h: JSONObject, shape: Shape, brand: String, onClick: () -> Unit) {
  val where = h.str("in")
  ListRow(
    shape,
    onClick = onClick,
    padding = PaddingValues(start = 10.dp, end = 16.dp, top = 10.dp, bottom = 10.dp),
    leading = {
      Box(
        Modifier.size(44.dp)
          .clip(CircleShape)
          .background(if (where == "chat") Colors.primaryContainer else Colors.surfaceContainerHigh),
        contentAlignment = Alignment.Center
      ) {
        if (where == "chat") Glyph(26.dp)
        else Icon(if (where == "thread") Icons.thread else Icons.agents, null, Modifier.size(20.dp), tint = Palette.text2)
      }
    }
  ) {
    Row(verticalAlignment = Alignment.CenterVertically) {
      Text(if (where == "chat") brand else h.str("name"), Modifier.weight(1f), style = Type.bodyLarge,
        fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis
      )
      val tag =
        when (where) {
          "thread" -> "Project"
          "worker" -> "Agent"
          else -> if (h.str("lane") == "t") "Trajectory" else ""
        }
      if (tag.isNotEmpty())
        Text(tag, Modifier.padding(start = 8.dp), style = Type.labelMedium, color = Palette.text3, maxLines = 1)
      Text(clock(h.optDouble("t")), Modifier.padding(start = 8.dp),
        style = Type.labelMedium.copy(fontFeatureSettings = "tnum"), color = Palette.text3
      )
    }
    val md = Markdown(MdColors(Colors.primary, Colors.surfaceContainerHigh))
    Text(
      buildAnnotatedString {
        if (h.str("type") == "user" || (h.str("type") == "voice" && h.str("who") == "user"))
          withStyle(SpanStyle(color = Palette.text2, fontWeight = FontWeight.Medium)) { append("You: ") }
        val parts = h.optJSONArray("parts") ?: return@buildAnnotatedString
        for (j in 0 until parts.length()) {
          val rendered = md.inline(parts.optString(j))
          if (j % 2 == 1)
            withStyle(SpanStyle(background = Colors.primary.copy(alpha = 0.3f), color = Colors.onSurface)) { append(rendered) }
          else append(rendered)
        }
      },
      style = Type.bodyMedium,
      color = Palette.text3,
      maxLines = 3,
      overflow = TextOverflow.Ellipsis
    )
  }
}
