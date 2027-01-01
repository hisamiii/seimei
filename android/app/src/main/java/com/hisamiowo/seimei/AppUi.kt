package com.hisamiowo.seimei

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.*
import androidx.activity.*
import androidx.activity.compose.*
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.*
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.text.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.*
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.input.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import androidx.core.content.IntentCompat
import androidx.lifecycle.*
import com.hisamiowo.seimei.shared.R
import kotlinx.coroutines.*

private val Base = Typography()
val SeimeiType =
  Typography(
    displayLarge = Base.displayLarge.copy(fontFamily = Sans, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.5).sp),
    displayMedium = Base.displayMedium.copy(fontFamily = Sans, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.4).sp),
    displaySmall = Base.displaySmall.copy(fontFamily = Sans, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.3).sp),
    headlineLarge = Base.headlineLarge.copy(fontFamily = Sans, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.25).sp),
    headlineMedium = Base.headlineMedium.copy(fontFamily = Sans, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.2).sp),
    headlineSmall = Base.headlineSmall.copy(fontFamily = Sans, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.1).sp),
    titleLarge = Base.titleLarge.copy(fontFamily = Sans, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.15).sp),
    titleMedium = Base.titleMedium.copy(fontFamily = Sans, fontWeight = FontWeight.SemiBold),
    titleSmall = Base.titleSmall.copy(fontFamily = Sans, fontWeight = FontWeight.SemiBold),
    bodyLarge = Base.bodyLarge.copy(fontFamily = Sans),
    bodyMedium = Base.bodyMedium.copy(fontFamily = Sans),
    bodySmall = Base.bodySmall.copy(fontFamily = Sans),
    labelLarge = Base.labelLarge.copy(fontFamily = Sans, fontWeight = FontWeight.Medium),
    labelMedium = Base.labelMedium.copy(fontFamily = Sans, fontWeight = FontWeight.Medium),
    labelSmall = Base.labelSmall.copy(fontFamily = Sans, fontWeight = FontWeight.Medium)
  )
val TNUM: TextStyle
  @Composable get() = LocalTextStyle.current.copy(fontFeatureSettings = "tnum")

@Composable
fun isDark(mode: String) =
  when (mode) {
    "dark" -> true
    "light" -> false
    else -> isSystemInDarkTheme()
  }

val SeimeiShapes =
  Shapes(extraSmall = RoundedCornerShape(4.dp), small = RoundedCornerShape(8.dp), medium = RoundedCornerShape(16.dp),
    large = RoundedCornerShape(20.dp), extraLarge = RoundedCornerShape(28.dp)
  )

@Composable
fun SeimeiTheme(theme: String, mode: String, accent: String?, custom: org.json.JSONObject? = null,
  flavor: String = "mocha", content: @Composable () -> Unit
) {
  val ctx = LocalContext.current
  val dark = isDark(mode)
  val t = remember(theme, dark, accent, custom, flavor) { themeTokens(ctx, theme, dark, accent, custom, flavor) }
  val scheme = remember(t, dark) { schemeOf(t, dark) }
  CompositionLocalProvider(LocalTokens provides t, LocalExtra provides Extra(t.ok, t.warn, t.text2, t.text3)) {
    MaterialTheme(colorScheme = scheme, shapes = SeimeiShapes, typography = SeimeiType, content = content)
  }
}

class MainActivity : ComponentActivity() {
  private val vm: Seimei by viewModels()

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    enableEdgeToEdge()
    lifecycle.addObserver(
      object : DefaultLifecycleObserver {
        override fun onStart(owner: LifecycleOwner) = vm.onStart()

        override fun onStop(owner: LifecycleOwner) = vm.onStop()
      }
    )
    openTab(intent)
    if (savedInstanceState == null) takeShare(intent)
    setContent {
      SeimeiTheme(vm.theme, vm.themeMode, vm.accent, vm.customTheme, vm.flavor) {
        val dark = isDark(vm.themeMode)
        LaunchedEffect(dark) {
          val clear = android.graphics.Color.TRANSPARENT
          val style = if (dark) SystemBarStyle.dark(clear) else SystemBarStyle.light(clear, clear)
          enableEdgeToEdge(style, style)
        }
        Surface(Modifier.fillMaxSize(), color = Colors.surface) {
          when (vm.phase) {
            Phase.Pair -> if (vm.pairServer == null) ServerScreen(vm) else PairScreen(vm, this)
            Phase.Locked -> LockScreen(vm, this)
            Phase.Ready -> AppScreen(vm)
          }
        }
      }
    }
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    openTab(intent)
    takeShare(intent)
  }

  private fun takeShare(intent: Intent?) {
    intent ?: return
    if (intent.action != Intent.ACTION_SEND && intent.action != Intent.ACTION_SEND_MULTIPLE) return
    val uris =
      if (intent.action == Intent.ACTION_SEND)
        listOfNotNull(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java))
      else IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
    val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString().orEmpty()
    val subject = intent.getStringExtra(Intent.EXTRA_SUBJECT).orEmpty()
    val body = if (subject.isNotBlank() && !text.contains(subject)) "$subject\n$text".trim() else text
    intent.action = null
    if (body.isNotBlank() || uris.isNotEmpty()) vm.share(Shared(body, uris))
  }

  private fun openTab(intent: Intent?) {
    intent ?: return
    intent.getStringExtra("tab")?.takeIf { it in TABS }?.let { vm.show(it) }
    intent.getStringExtra("thread")?.takeIf { it.isNotEmpty() }?.let { vm.openThread(it) }
    intent.removeExtra("thread")
    intent.getStringExtra("event")?.toLongOrNull()?.let {
      if (vm.tab == "tasks") vm.show("chat")
      vm.focus = it
    }
    intent.removeExtra("tab")
    intent.removeExtra("event")
  }
}

@Composable
fun Glyph(size: Dp) {
  Box(Modifier.size(size), contentAlignment = Alignment.Center) {
    Icon(painterResource(R.drawable.ic_seimei_monochrome), null, Modifier.requiredSize(size * 1.8f),
      tint = Colors.onPrimaryContainer
    )
  }
}

@Composable
fun Mark(size: Int = 72) {
  Box(Modifier.size(size.dp).clip(RoundedCornerShape(20.dp)).background(Colors.primaryContainer),
    contentAlignment = Alignment.Center
  ) {
    Glyph((size * 0.6f).dp)
  }
}

@Composable
fun FirstRun(title: String, line: String, content: @Composable ColumnScope.() -> Unit) {
  Column(
    Modifier.fillMaxSize()
      .safeDrawingPadding()
      .imePadding()
      .verticalScroll(rememberScrollState())
      .padding(horizontal = 24.dp),
    horizontalAlignment = Alignment.CenterHorizontally
  ) {
    Spacer(Modifier.height(56.dp))
    Mark()
    Spacer(Modifier.height(20.dp))
    Text(title, style = Type.headlineSmall)
    Spacer(Modifier.height(8.dp))
    Text(line, color = Palette.text3, textAlign = TextAlign.Center, style = Type.bodyMedium)
    Spacer(Modifier.height(28.dp))
    content()
    Spacer(Modifier.height(24.dp))
  }
}

@Composable
fun ServerScreen(vm: Seimei) {
  var typed by remember { mutableStateOf(vm.lastServer.removePrefix("https://")) }
  FirstRun("Server address", "In the web app, open Settings, then Phone app.") {
    TextField(
      typed,
      {
        typed = it.trim()
        vm.serverError = null
      },
      label = { Text("Address") },
      singleLine = true,
      isError = vm.serverError != null,
      supportingText = vm.serverError?.let { { Text(it) } },
      keyboardOptions =
        KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false, imeAction = ImeAction.Go),
      keyboardActions = KeyboardActions(onGo = { vm.checkServer(typed) }),
      shape = RoundedCornerShape(16.dp),
      colors = fieldColors(),
      modifier = Modifier.fillMaxWidth()
    )
    Spacer(Modifier.height(16.dp))
    Button({ vm.checkServer(typed) }, enabled = !vm.authBusy && typed.isNotBlank(),
      modifier = Modifier.fillMaxWidth().height(56.dp)
    ) {
      BusyLabel("Continue", vm.authBusy, fontSize = 16.sp)
    }
  }
}

@Composable
private fun PairField(value: String, onChange: (String) -> Unit, label: String,
  visual: VisualTransformation = VisualTransformation.None, textStyle: TextStyle? = null,
  keyboardOptions: KeyboardOptions = KeyboardOptions.Default
) {
  TextField(value, onChange, label = { Text(label) }, singleLine = true, visualTransformation = visual,
    textStyle = textStyle ?: LocalTextStyle.current, keyboardOptions = keyboardOptions,
    shape = RoundedCornerShape(16.dp), colors = fieldColors(), modifier = Modifier.fillMaxWidth()
  )
}

@Composable
fun PairScreen(vm: Seimei, activity: Activity) {
  var code by remember { mutableStateOf("") }
  var password by remember { mutableStateOf("") }
  var withPassword by remember { mutableStateOf(false) }
  var name by remember { mutableStateOf(Build.MODEL ?: "phone") }
  val line =
    if (withPassword) "Your password is never saved on this device."
    else "In the web app, open Settings, then Phone app and Pair a device."
  FirstRun("Pair this device", line) {
    ServerChip(vm)
    Spacer(Modifier.height(20.dp))
    if (withPassword)
      PairField(password, { password = it }, "Password", PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false)
      )
    else
      PairField(code, { v -> code = v.filter { it.isLetterOrDigit() }.take(8) }, "Code", CodeFormat,
        Type.headlineSmall.copy(fontFamily = FontFamily.Monospace, letterSpacing = 3.sp),
        KeyboardOptions(capitalization = KeyboardCapitalization.Characters, autoCorrectEnabled = false)
      )
    Spacer(Modifier.height(12.dp))
    FormField("Device name", name, { name = it.take(60) })
    vm.authError?.let {
      Spacer(Modifier.height(16.dp))
      Text(it, color = Colors.error, textAlign = TextAlign.Center, style = Type.bodyMedium)
    }
    Spacer(Modifier.height(24.dp))
    Button(
      onClick = {
        if (withPassword) vm.pair(activity, name, password = password) else vm.pair(activity, name, code = code)
      },
      enabled = !vm.authBusy && (if (withPassword) password.isNotEmpty() else code.length == 8),
      modifier = Modifier.fillMaxWidth().height(56.dp)
    ) {
      BusyLabel("Pair", vm.authBusy, fontSize = 16.sp)
    }
    TextButton({
      withPassword = !withPassword
      password = ""
      vm.authError = null
    }) {
      Text(if (withPassword) "Use code" else "Use password")
    }
  }
}

@Composable
fun ServerChip(vm: Seimei) {
  Row(
    Modifier.clip(CircleShape)
      .background(Colors.surfaceContainerHigh)
      .padding(start = 14.dp, end = 4.dp),
    verticalAlignment = Alignment.CenterVertically
  ) {
    Icon(Icons.web, null, Modifier.size(18.dp), tint = Colors.onSurfaceVariant)
    Spacer(Modifier.width(8.dp))
    Text(
      vm.pairServer.orEmpty().substringAfter("://"),
      fontSize = 14.sp,
      maxLines = 1,
      overflow = TextOverflow.Ellipsis,
      modifier = Modifier.weight(1f, fill = false)
    )
    TextButton({ vm.changeServer() }, enabled = !vm.authBusy) { Text("Change") }
  }
}

object CodeFormat : VisualTransformation {
  override fun filter(text: AnnotatedString): TransformedText {
    val raw = text.text.uppercase()
    val out = if (raw.length > 4) raw.take(4) + "-" + raw.drop(4) else raw
    return TransformedText(
      AnnotatedString(out),
      object : OffsetMapping {
        override fun originalToTransformed(offset: Int) = if (offset > 4) offset + 1 else offset

        override fun transformedToOriginal(offset: Int) = if (offset > 4) offset - 1 else offset
      }
    )
  }
}

@Composable
fun LockScreen(vm: Seimei, activity: Activity) {
  val guard = remember { vm.prefs.keyGuard }
  LaunchedEffect(Unit) { if (guard != KeyGuard.Open || !vm.loggedOut) vm.unlock(activity) }
  var password by remember { mutableStateOf("") }
  val login = { vm.passwordLogin(password) }
  Column(
    Modifier.fillMaxSize()
      .safeDrawingPadding()
      .imePadding()
      .verticalScroll(rememberScrollState())
      .padding(start = 26.dp, end = 26.dp, bottom = 24.dp),
    horizontalAlignment = Alignment.CenterHorizontally,
    verticalArrangement = Arrangement.spacedBy(14.dp, Alignment.Bottom)
  ) {
    Box(Modifier.size(40.dp), contentAlignment = Alignment.Center) {
      Icon(painterResource(R.drawable.ic_seimei_monochrome), null, Modifier.requiredSize(72.dp), tint = Colors.primary)
    }
    Text(vm.brand, style = Type.headlineMedium, fontWeight = FontWeight.Medium)
    Button({ vm.unlock(activity) }, enabled = !vm.authBusy, modifier = Modifier.fillMaxWidth().height(56.dp)) {
      Icon(if (guard == KeyGuard.Fingerprint) Icons.fingerprint else Icons.lock, null, Modifier.size(20.dp))
      Spacer(Modifier.width(8.dp))
      Text(guard.button, style = Type.titleMedium, fontWeight = FontWeight.SemiBold)
    }
    Text("or", style = Type.labelMedium, color = Tk.text3)
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
      BasicTextField(
        password,
        {
          password = it
          vm.authError = null
        },
        singleLine = true,
        textStyle = Type.bodyLarge.copy(color = Tk.text),
        cursorBrush = SolidColor(Colors.primary),
        visualTransformation = PasswordVisualTransformation(),
        keyboardOptions =
          KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false, imeAction = ImeAction.Go),
        keyboardActions = KeyboardActions(onGo = { login() }),
        modifier = Modifier.fillMaxWidth().height(56.dp).semantics { contentDescription = "Password" },
        decorationBox = { field ->
          Box(
            Modifier.clip(RoundedCornerShape(16.dp)).background(Colors.surfaceContainerHigh).padding(horizontal = 20.dp),
            contentAlignment = Alignment.CenterStart
          ) {
            if (password.isEmpty()) Text("Password", style = Type.bodyLarge, color = Tk.text3)
            field()
          }
        }
      )
      FilledTonalButton(login, enabled = !vm.authBusy, modifier = Modifier.fillMaxWidth().height(56.dp)) {
        Text("Log in", style = Type.titleMedium, fontWeight = FontWeight.Medium)
      }
    }
    vm.authError?.let {
      Text(it, color = Colors.error, textAlign = TextAlign.Center, style = Type.bodyMedium)
    }
  }
}

data class Status(val s: String, val text: String)

fun status(vm: Seimei): Status =
  when {
    !vm.online && vm.awaySince != null -> Status("away", "")
    !vm.online -> Status("connecting", "Connecting…")
    !vm.connected -> Status("starting", "Session starting…")
    vm.waiting > 0 -> Status("waiting", "")
    vm.busy -> Status("working", "Working")
    else -> Status("idle", "")
  }

val TABS = listOf("chat", "trajectory", "tasks", "search", "threads", "agents", "watches", "files", "usage", "settings")
val TITLES =
  mapOf("chat" to "seimei", "trajectory" to "Trajectory", "tasks" to "Tasks", "search" to "Search",
    "threads" to "Projects", "agents" to "Agents", "watches" to "Watches", "files" to "Files", "usage" to "Usage",
    "settings" to "Settings"
  )

private fun tabTransition(still: Boolean): ContentTransform =
  if (still) EnterTransition.None togetherWith ExitTransition.None
  else fadeIn(ExpressiveMotion.defaultEffects()) togetherWith fadeOut(ExpressiveMotion.fastEffects())

private fun pageTransition(still: Boolean, target: Page?): ContentTransform =
  if (still) EnterTransition.None togetherWith ExitTransition.None
  else if (target != null)
    (slideInHorizontally(ExpressiveMotion.defaultSpatial()) { it / 8 } +
      fadeIn(ExpressiveMotion.defaultEffects())) togetherWith fadeOut(ExpressiveMotion.fastEffects())
  else
    EnterTransition.None togetherWith
      (slideOutHorizontally(ExpressiveMotion.fastSpatial()) { it / 8 } + fadeOut(ExpressiveMotion.fastEffects()))

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AppScreen(vm: Seimei) {
  val drawer = rememberSideDrawer()
  val activity = LocalActivity.current
  val ime = WindowInsets.isImeVisible
  PredictiveBackHandler(vm.page == null && !drawer.isOpen && !ime) { events ->
    var left = false
    try {
      events.collect { e ->
        left = e.swipeEdge == BackEventCompat.EDGE_LEFT
        if (left) drawer.follow(e.touchX)
      }
      when {
        left -> drawer.open()
        vm.tab != "chat" -> vm.show("chat")
        else -> activity?.moveTaskToBack(true)
      }
    } catch (e: CancellationException) {
      if (left) drawer.close()
      throw e
    }
  }
  BackHandler(drawer.isOpen) { drawer.close() }
  val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
  val ctx = LocalContext.current
  LaunchedEffect(Unit) {
    if (
      Delivery.available &&
        !vm.prefs.askedNotifications &&
        ctx.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
    ) {
      vm.prefs.askedNotifications = true
      ask.launch(Manifest.permission.POST_NOTIFICATIONS)
    }
  }
  val snacks = remember { SnackbarHostState() }
  val snackScope = rememberCoroutineScope()
  LaunchedEffect(CallService.told) {
    CallService.told?.let { vm.tell(it, null) }
    CallService.told = null
  }
  LaunchedEffect(vm.snack) {
    val t = vm.snack ?: return@LaunchedEffect
    val undo = vm.undo
    val label = vm.snackAction
    vm.snack = null
    vm.undo = null
    vm.snackAction = "Undo"
    snackScope.launch {
      snacks.currentSnackbarData?.dismiss()
      val shown =
        snacks.showSnackbar(t, actionLabel = if (undo != null) label else null,
          duration = if (undo != null) SnackbarDuration.Indefinite else SnackbarDuration.Short
        )
      if (shown == SnackbarResult.ActionPerformed) undo?.invoke()
    }
  }
  LaunchedEffect(vm.tab, vm.page == null) { snacks.currentSnackbarData?.dismiss() }
  val still = reducedMotion()
  val pick: (() -> Unit) -> Unit = { run ->
    drawer.close()
    if (vm.page != null) vm.closePage()
    run()
  }
  LaunchedEffect(drawer.isOpen) { if (drawer.isOpen) vm.loadWatches() }
  val baseUriHandler = LocalUriHandler.current
  val uriHandler =
    remember(baseUriHandler, vm) {
      object : UriHandler {
        override fun openUri(uri: String) {
          if (uri.startsWith("file://")) vm.openLocalFile(uri) else baseUriHandler.openUri(uri)
        }
      }
    }
  CompositionLocalProvider(LocalSeimei provides vm, LocalUriHandler provides uriHandler) {
    SwipeDrawer(drawer, { DrawerSheet(vm, pick) }) {
      Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize().imePadding()) {
          Header(vm) { if (vm.page == null) drawer.open() }
          val bar = barColor(vm)
          val sheetCorner by
            animateDpAsState(if (vm.lifted && vm.page == null) 0.dp else 28.dp,
              if (still) snap() else ExpressiveMotion.fastSpatial(), label = "sheetCorner"
            )
          CompositionLocalProvider(LocalTabVisible provides (vm.page == null)) {
            Box(
              Modifier.weight(1f)
                .background(bar)
                .clip(RoundedCornerShape(topStart = sheetCorner, topEnd = sheetCorner))
                .background(Colors.surfaceContainerLow)
            ) {
              AnimatedContent(vm.tab, transitionSpec = { tabTransition(still) }, label = "tab") { tab ->
                when (tab) {
                  "chat" -> ChatTab(vm, "c")
                  "trajectory" -> ChatTab(vm, "t")
                  "tasks" -> TasksTab(vm)
                  "search" -> SearchTab(vm)
                  "threads" -> ThreadsTab(vm)
                  "agents" -> AgentsTab(vm)
                  "watches" -> WatchesTab(vm)
                  "files" -> FilesTab(vm)
                  "usage" -> UsageTab(vm)
                  "settings" -> SettingsTab(vm)
                }
              }
            }
          }
          val call = CallService.call
          val composing = vm.tab == "chat" || call != null
          Column(
            Modifier.onSizeChanged { vm.barPx = it.height }
              .background(Colors.surfaceContainerLow)
              .then(
                if (composing)
                  Modifier.clip(RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp))
                    .background(Colors.surfaceContainer)
                else Modifier
              )
          ) {
            if (call != null) CallBar(vm, call) else if (composing) Composer(vm)
            if (!WindowInsets.isImeVisible) Spacer(Modifier.navigationBarsPadding())
          }
        }
        AnimatedContent(vm.page, transitionSpec = { pageTransition(still, targetState) },
          contentKey = { it?.let { p -> p.kind + p.id } }, label = "page"
        ) { p ->
          if (p != null) AgentPage(vm, p)
        }
        Text(vm.said, Modifier.size(1.dp).alpha(0f).semantics { liveRegion = LiveRegionMode.Polite })
        val barDp = with(LocalDensity.current) { (if (vm.page != null) vm.pageBarPx else vm.barPx).toDp() }
        val above = barDp + 12.dp
        SnackbarHost(
          snacks,
          Modifier.align(Alignment.BottomCenter)
            .then(if (vm.page != null && !ime) Modifier.navigationBarsPadding() else Modifier)
            .imePadding()
            .padding(bottom = above)
        )
      }
    }
  }
  if (vm.about) AboutSheet(vm) { vm.about = false }
  vm.localPreview?.let { LocalFileSheet(vm, it) { vm.localPreview = null } }
  vm.localImageViewer?.let { LocalLightbox(vm, it) { vm.localImageViewer = null } }
  vm.openArtifact?.let { ArtifactSheet(vm, it) { vm.openArtifact = null } }
}

@Composable
fun barColor(vm: Seimei): Color {
  val spec = if (reducedMotion()) snap<Color>() else ExpressiveMotion.defaultEffects()
  return animateColorAsState(if (vm.lifted && vm.page == null) Colors.surfaceContainer else Colors.surface, spec, label = "bar")
    .value
}

fun harnessLabel(harness: String): String? {
  val name = harness.trim().removePrefix("acp:")
  return if (name.isNotEmpty()) "on $name" else null
}

@Composable
fun Header(vm: Seimei, openDrawer: () -> Unit) {
  val st = status(vm)
  val (dot, text) =
    if (vm.tab == "chat") st.s to st.text
    else if (!vm.online && vm.awaySince != null) "away" to "Offline since ${clock(vm.awaySince!! / 1000.0)}"
    else "idle" to ""
  val showStatus = text.isNotEmpty() && !(vm.tab == "chat" && (dot == "idle" || dot == "working"))
  Row(
    Modifier.background(barColor(vm))
      .statusBarsPadding()
      .fillMaxWidth()
      .heightIn(min = 64.dp)
      .padding(horizontal = 4.dp),
    verticalAlignment = Alignment.CenterVertically
  ) {
    val count = drawerNewsCount(vm)
    val asking = agentCounts(vm).second > 0
    val hasUpdate = vm.release != null
    val menuDesc =
      when {
        count > 0 -> "Open menu, $count waiting"
        hasUpdate -> "Open menu, update available"
        else -> "Open menu"
      }
    IconButton(openDrawer, Modifier.size(48.dp)) {
      if (count > 0)
        BadgedBox(
          badge = {
            Badge(containerColor = if (asking) Tk.warn else Colors.primary,
              contentColor = if (asking) Tk.onWarn else Colors.onPrimary
            ) {
              Text(if (count > 99) "99+" else "$count", style = Type.labelSmall.copy(fontFeatureSettings = "tnum"))
            }
          }
        ) {
          Icon(Icons.menu, menuDesc)
        }
      else Icon(Icons.menu, menuDesc, tint = if (hasUpdate) Colors.primary else LocalContentColor.current)
    }
    Spacer(Modifier.width(4.dp))
    Column(Modifier.weight(1f)) {
      Text(if (vm.tab == "chat") vm.brand else TITLES[vm.tab]!!, style = Type.titleLarge, maxLines = 1,
        overflow = TextOverflow.Ellipsis
      )
      if (showStatus)
        Text(text, style = Type.bodySmall.copy(fontFeatureSettings = "tnum"), fontWeight = FontWeight.Medium,
          color = dotColor(dot), maxLines = 1, overflow = TextOverflow.Ellipsis
        )
    }
    if (vm.tab == "chat" && vm.voiceOn && CallService.call == null) HeaderTalkButton(vm)
    if (vm.tab == "chat" || vm.tab == "threads")
      IconButton({ vm.openDraft() }, Modifier.size(48.dp)) {
        Icon(Icons.compose, "New project", Modifier.size(22.dp))
      }
  }
}

@Composable
fun dotColor(s: String): Color =
  when (s) {
    "away" -> Colors.error
    "waiting" -> Palette.warn
    "working",
    "starting",
    "connecting" -> Colors.primary
    else -> Palette.ok
  }
