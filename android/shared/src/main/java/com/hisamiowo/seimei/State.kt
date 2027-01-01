package com.hisamiowo.seimei

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import org.json.JSONObject

class Follow {
  var on by mutableStateOf(true)
}

@Composable
fun rememberFollow(state: LazyListState, newest: Any?, sent: Int, force: Boolean = false, enabled: Boolean = true,
  near: Dp = 48.dp
): Follow {
  val f = remember { Follow() }
  val nearPx = with(LocalDensity.current) { near.toPx() }
  LaunchedEffect(state) {
    snapshotFlow {
      Triple(state.isScrollInProgress, state.firstVisibleItemIndex, state.firstVisibleItemScrollOffset)
    }
      .collect { (moving, i, off) -> if (moving) f.on = i == 0 && off < nearPx }
  }
  LaunchedEffect(newest) {
    if (enabled && (f.on || force)) {
      state.scrollToItem(0)
      f.on = true
    }
  }
  var seen by remember { mutableStateOf(sent) }
  LaunchedEffect(sent) {
    if (sent > seen) {
      f.on = true
      state.scrollToItem(0)
    }
    seen = sent
  }
  return f
}

abstract class StateHolder {
  private val resets = ArrayList<() -> Unit>()

  protected fun <T> state(v: T, reset: Boolean = true): MutableState<T> =
    mutableStateOf(v).also { s -> if (reset) resets += { s.value = v } }

  protected fun <T> listState(): SnapshotStateList<T> = mutableStateListOf<T>().also { l -> resets += { l.clear() } }

  fun reset() {
    for (r in resets) r()
  }
}

class ConnectionState : StateHolder() {
  val online = state(false)
  val connected = state(false)
  val busy = state(false)
  val harness = state("")
  val live = state("")
  val liveLane = state("c")
  val liveRe = state(0L)
  val awaySince = state<Long?>(null)
}

class ChatState : StateHolder() {
  val items = state<List<Item>>(emptyList())
  val trail = state<List<Item>>(emptyList())
  val waiting = state(0)
  val pending = listState<Pending>()
  val sent = state(0)
  val draft = state("")
  val commands = state<List<JSONObject>>(emptyList())
  val unread = state(0)
  val focus = state<Long?>(null)
  val replyTo = state<ReplyTo?>(null)
  val lane = state("c")
  val lifted = state(false)
}

class AgentState : StateHolder() {
  val workers = state<List<JSONObject>>(emptyList())
  val sessions = state<List<JSONObject>>(emptyList())
  val threads = state<List<JSONObject>>(emptyList())
  val threadsArchived = state(0)
  val allThreads = state<List<JSONObject>?>(null)
  val seen = state(JSONObject())
  val allWorkers = state<List<JSONObject>?>(null)
}

class UsageState : StateHolder() {
  val usage = state<JSONObject?>(null)
  val cost = state<JSONObject?>(null)
  val costRefreshing = state(false)
  val usageToday = state<JSONObject?>(null)
  val usageHarness = state("all")
}

class BoardState : StateHolder() {
  val board = state<JSONObject?>(null)
  val boardOpen = state(JSONObject())
  val taskArch = state<List<JSONObject>>(emptyList())
  val taskArchOpen = state(false)
  val taskArchQuery = state("")
}

class SearchState : StateHolder() {
  val query = state("")
  val hits = state<List<JSONObject>>(emptyList())
  val searched = state("")
  val more = state(false)
  val searching = state(false)
}

class ThemeState : StateHolder() {
  val theme = state("catppuccin")
  val customTheme = state<JSONObject?>(null)
  val brand = state(DEFAULT_BRAND)
  val themeMode = state("system")
  val accent = state<String?>(null)
  val flavor = state("mocha")
}

class AuthState<P>(initialPhase: P) : StateHolder() {
  val phase = state(initialPhase, reset = false)
  val authBusy = state(false)
  val authError = state<String?>(null)
  val pairServer = state<String?>(null, reset = false)
  val serverError = state<String?>(null)
  val lastServer = state("", reset = false)
  val loggedOut = state(false)
}

class UpdateState<R> : StateHolder() {
  val release = state<R?>(null)
  val checking = state(false)
  val installAllowed = state(false)
  val about = state(false)
}

class FileState<P, A> : StateHolder() {
  val saving = state(setOf<String>())
  val savedIds = state(setOf<String>())
  val picturesSaved = state(setOf<String>())
  val picturesSaving = state(setOf<String>())
  val localPreview = state<P?>(null)
  val localImageViewer = state<String?>(null)
  val openArtifact = state<A?>(null)
}

class PageState : StateHolder() {
  val row = state(JSONObject())
  val items = state<List<Item>>(emptyList())
  val ask = state<JSONObject?>(null)
  val live = state<JSONObject?>(null)
  val reach = state<String?>(null)
  val via = state<String?>(null)
  val note = state<String?>(null)
  val draft = state("")
  val files = state<List<Attachment.Doc>>(emptyList())
  val details = state(false)
  val stopping = state(false)
  val metrics = state<JSONObject?>(null)
  val sent = listState<Pending>()
}
