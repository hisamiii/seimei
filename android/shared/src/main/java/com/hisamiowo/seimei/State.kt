package com.hisamiowo.seimei
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
fun <T> dx(v:T)=mutableStateOf(v)
class Follow{var on by dx(true)}
@Composable
fun rememberFollow(state:LazyListState,newest:Any?,sent:I,force:B=false,enabled:B=true,near:Dp=48.dp):Follow{
val f=remember{Follow()}
val gf=with(LocalDensity.current){near.toPx()}
LaunchedEffect(state){
snapshotFlow{Triple(state.isScrollInProgress,state.firstVisibleItemIndex,state.firstVisibleItemScrollOffset)}
.collect{(moving,i,off)->if(moving)f.on=i==0&&off<gf}}
LaunchedEffect(newest){if(enabled&&(f.on||force)){state.scrollToItem(0)
f.on=true}}
var seen by remember{dx(sent)}
LaunchedEffect(sent){if(sent>seen)f.on=true
if(sent>seen)state.scrollToItem(0)
seen=sent}
return f}
abstract class b8{val a0=Al<()->U>()
fun <T> state(v:T,reset:B=true):MutableState<T> =dx(v).also{s->if(reset)a0+={s.value=v}}
fun <T> de():SnapshotStateList<T> =mutableStateListOf<T>().also{l->a0+={l.clear()}}
fun reset(){for(r in a0)r()}}
class hu:b8(){val online=state(false)
val connected=state(false)
val busy=state(false)
val harness=state("")
val live=state("")
val liveLane=state("c")
val bu=state(0L)
val awaySince=state<Long?>(null)}
class hy:b8(){val items=state<Li<Item>>(el())
val trail=state<Li<Item>>(el())
val waiting=state(0)
val pending=de<Pending>()
val sent=state(0)
val draft=state("")
val unread=state(0)
val focus=state<Long?>(null)
val replyTo=state<ReplyTo?>(null)
val lane=state("c")
val lifted=state(false)}
class hx:b8(){val workers=state<Li<J>>(el())
val sessions=state<Li<J>>(el())
val threads=state<Li<J>>(el())
val threadsArchived=state(0)
val allThreads=state<Li<J>?>(null)
val seen=state(J())
val allWorkers=state<Li<J>?>(null)}
class hv:b8(){val usage=state<J?>(null)
val cost=state<J?>(null)
val costRefreshing=state(false)
val usageToday=state<J?>(null)
val usageHarness=state("all")}
class BoardState:b8(){val board=state<J?>(null)
val boardOpen=state(J())
val taskArch=state<Li<J>>(el())
val taskArchOpen=state(false)
val taskArchQuery=state("")}
class SearchState:b8(){val query=state("")
val hits=state<Li<J>>(el())
val searched=state("")
val more=state(false)
val searching=state(false)}
class hw:b8(){val theme=state(ih)
val customTheme=state<J?>(null)
val brand=state(DEFAULT_BRAND)
val themeMode=state("system")
val accent=state<S?>(null)
val flavor=state("mocha")}
class AuthState<P>(initialPhase:P):b8(){val phase=state(initialPhase,reset=false)
val authBusy=state(false)
val authError=state<S?>(null)
val pairServer=state<S?>(null,reset=false)
val serverError=state<S?>(null)
val lastServer=state("",reset=false)
val loggedOut=state(false)}
class UpdateState<R>:b8(){val release=state<R?>(null)
val checking=state(false)
val installAllowed=state(false)
val about=state(false)}
class FileState<P,A>:b8(){val saving=state(setOf<S>())
val savedIds=state(setOf<S>())
val picturesSaved=state(setOf<S>())
val picturesSaving=state(setOf<S>())
val localPreview=state<P?>(null)
val localImageViewer=state<S?>(null)
val openArtifact=state<A?>(null)}
class i0:b8(){val row=state(J())
val items=state<Li<Item>>(el())
val ask=state<J?>(null)
val live=state<J?>(null)
val reach=state<S?>(null)
val via=state<S?>(null)
val note=state<S?>(null)
val draft=state("")
val files=state<Li<Attachment.Doc>>(el())
val details=state(false)
val stopping=state(false)
val metrics=state<J?>(null)
val sent=de<Pending>()}
