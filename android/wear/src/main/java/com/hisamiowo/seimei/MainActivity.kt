package com.hisamiowo.seimei

import android.content.Intent
import android.os.Bundle
import androidx.activity.*
import androidx.activity.compose.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.*
import androidx.wear.compose.foundation.*
import androidx.wear.compose.material3.*
import kotlinx.coroutines.delay

class MainActivity : ComponentActivity() {
    companion object {
        const val CALL = "com.hisamiowo.seimei.CALL"
    }

    private val vm: Model by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        lifecycle.addObserver(
            object : DefaultLifecycleObserver {
                override fun onStart(owner: LifecycleOwner) = vm.onStart()

                override fun onStop(owner: LifecycleOwner) = vm.onStop()
            }
        )
        take(intent)
        setContent {
            // Watching ambient mode makes the app own its look there: pure black OLED-safe summary, no animations.
            CompositionLocalProvider(
                LocalAmbientModeManager provides rememberAmbientModeManager()
            ) {
                val amb = ambient()
                LaunchedEffect(amb) { vm.onAmbient(amb) }
                WearTheme(vm.theme, vm.customTheme) {
                    val t = LocalT.current
                    if (amb) AmbientScreen(vm)
                    else
                        AppScaffold(
                            containerColor = Color.Black,
                            timeText = {
                                TimeText(contentPadding = PaddingValues(top = 6.dp)) { time ->
                                    timeTextCurvedText(
                                        time,
                                        CurvedTextStyle(
                                            color = t.text2,
                                            fontSize = SMALL,
                                            fontWeight = FontWeight.Medium,
                                            fontFamily = Sans,
                                        ),
                                    )
                                }
                            },
                        ) {
                            Box(Modifier.fillMaxSize()) {
                                if (vm.phase == Phase.Pair) PairScreen(vm) else Nav(vm)
                                if (vm.phase == Phase.Ready)
                                    Rim(vm, usageArc = vm.stack.last() != Screen.Usage)
                                Snack(vm)
                            }
                        }
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        take(intent)
    }

    /**
     * The call's ongoing activity, the quick button, the assist gesture or a voice command opens the chat.
     */
    private fun take(intent: Intent?) {
        val talk = intent?.component?.className?.endsWith(".Talk") == true
        if ((intent?.action == CALL || talk) && vm.phase == Phase.Ready) {
            vm.go(Screen.Home)
            vm.homePage = 0
            if (talk && CallService.call == null) vm.callNow = true
            return
        }
        val voice =
            intent?.action == Intent.ACTION_ASSIST ||
                intent?.action == Intent.ACTION_VOICE_COMMAND ||
                intent?.component?.className?.endsWith(".Voice") == true
        if (!voice || vm.phase != Phase.Ready) return
        vm.go(Screen.Home)
        vm.homePage = 0
        vm.dictateNow = true
    }
}

/**
 * OLED-safe ambient display: pure black background, low-OPR muted text, zero filled blocks or animations.
 */
@Composable
private fun AmbientScreen(vm: Model) {
    val dim = Color(0xFF8C8C8C)
    val waiting = vm.waiting + vm.agents().count { it.state == "ask" }
    val status =
        when {
            CallService.call != null -> "Voice call active"
            waiting > 0 -> "$waiting waiting"
            vm.busy -> "Working"
            !vm.online -> "Offline"
            else -> "Ready"
        }
    Box(Modifier.fillMaxSize().background(Color.Black)) {
        TimeText(contentPadding = PaddingValues(top = 6.dp)) { time ->
            timeTextCurvedText(
                time,
                CurvedTextStyle(
                    color = dim,
                    fontSize = SMALL,
                    fontWeight = FontWeight.Normal,
                    fontFamily = Sans,
                ),
            )
        }
        Column(
            Modifier.align(Alignment.Center).padding(horizontal = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            T(
                vm.brand,
                size = TITLE,
                color = dim,
                weight = FontWeight.Normal,
                lines = 1,
                align = TextAlign.Center,
            )
            Box(
                Modifier.border(1.dp, dim.copy(alpha = 0.6f), CircleShape)
                    .padding(horizontal = 12.dp, vertical = 4.dp),
                contentAlignment = Alignment.Center,
            ) {
                T(status, size = SMALL, color = dim, lines = 1, align = TextAlign.Center)
            }
        }
    }
}

@Composable
private fun Nav(vm: Model) {
    val stack = vm.stack
    BackHandler(stack.size > 1 || vm.homePage != 0) {
        if (stack.size > 1) vm.back() else vm.homePage = 0
    }
    if (stack.size == 1) return Show(vm, stack.last())
    val state = rememberSwipeToDismissBoxState()
    BasicSwipeToDismissBox(
        onDismissed = vm::back,
        state = state,
        backgroundKey = stack[stack.size - 2],
        contentKey = stack.last(),
    ) { background ->
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            Show(vm, if (background) stack[stack.size - 2] else stack.last())
        }
    }
}

@Composable
private fun Show(vm: Model, s: Screen) =
    when (s) {
        Screen.Home -> Home(vm)
        Screen.Drawer -> Drawer(vm)
        Screen.Agents -> Agents(vm)
        Screen.Threads -> Threads(vm)
        Screen.Watches -> Watches(vm)
        Screen.Files -> Files(vm)
        Screen.Usage -> Usage(vm)
        Screen.Settings -> SettingsScreen(vm)
        is Screen.Agent ->
            vm.page?.takeIf { it.kind == s.kind && it.id == s.id }?.let { AgentPage(vm, it) }
                ?: Box(Modifier.fillMaxSize())
    }

@Composable
private fun Snack(vm: Model) {
    LaunchedEffect(CallService.told) {
        CallService.told?.let { vm.tell(it, null) }
        CallService.told = null
    }
    val text = vm.snack ?: return
    val t = LocalT.current
    LaunchedEffect(text) {
        delay(3500)
        vm.snack = null
    }
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.BottomCenter) {
        Box(
            Modifier.padding(bottom = 52.dp)
                .widthIn(max = 160.dp)
                .heightIn(min = 48.dp)
                .clip(RoundedCornerShape(16.dp))
                .background(t.containerHighest)
                .clickable {
                    vm.snack = null
                    vm.retry?.invoke()
                    vm.retry = null
                }
                .padding(horizontal = 12.dp, vertical = 8.dp),
            contentAlignment = Alignment.Center,
        ) {
            T(
                text + if (vm.retry != null) ". Tap to retry" else "",
                size = SMALL,
                color = t.text,
                lines = 3,
                align = TextAlign.Center,
            )
        }
    }
}
