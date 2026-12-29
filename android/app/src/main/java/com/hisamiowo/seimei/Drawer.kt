package com.hisamiowo.seimei
import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.net.Uri
import android.os.*
import androidx.activity.*
import androidx.activity.compose.*
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.text.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.*
import androidx.compose.ui.layout.*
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
import org.json.*
import androidx.compose.runtime.LaunchedEffect as q
import androidx.compose.ui.Modifier as u
import androidx.compose.foundation.layout.Arrangement as y
import androidx.compose.ui.Alignment as z
import androidx.compose.foundation.rememberScrollState as A
import androidx.compose.foundation.text.KeyboardOptions as D
import androidx.compose.runtime.remember as E
import androidx.compose.ui.unit.TextUnit as F
val SeimeiType=Typography()
val SeimeiShapes=Shapes()
@Cp fun isDark(mode:S)=if(mode=="dark")true else if(mode=="light")false else isSystemInDarkTheme()
@Cp fun SeimeiTheme(a1:S,a2:S,a4:S?,a5:J?=null,a6:S="mocha",a7: Kf){ val G=LocalContext.current
val H=isDark(a2)
val t=E(a1,H,a4,a5,a6){themeTokens(G,a1,H,a4,a5,a6)}
val s=E(t,H){schemeOf(t,H)}
CompositionLocalProvider(LocalTokens provides t,LocalExtra provides Extra(t.ok,t.warn,t.text2,t.text3)){
MaterialTheme(s,SeimeiShapes,SeimeiType,a7)}}
class MainActivity:ComponentActivity(){ val iK:iO by viewModels()
override fun onCreate(a8:Bundle?){ super.onCreate(a8)
enableEdgeToEdge()
lifecycle.addObserver(object :DefaultLifecycleObserver{ override fun onStart(owner:LifecycleOwner)=iK.onStart()
override fun onStop(owner:LifecycleOwner)=iK.onStop()})
openTab(intent)
if(a8==null)takeShare(intent)
setContent{ SeimeiTheme(iK.theme,iK.themeMode,iK.accent,iK.customTheme,iK.flavor){ val G=isDark(iK.themeMode)
q(G){ val H=android.graphics.Color.TRANSPARENT
val N=if(G)SystemBarStyle.dark(H)else SystemBarStyle.light(H,H)
enableEdgeToEdge(N,N)}
Surface(Fs,color=SC){ when(iK.phase){ Phase.Pair->if(iK.iR==null)ServerScreen(iK)else PairScreen(iK,this)
Phase.Locked->LockScreen(iK,this)
Phase.Ready->AppScreen(iK)}}}}}
override fun onNewIntent(a9:I){ super.onNewIntent(a9)
openTab(a9)
takeShare(a9)}
fun takeShare(G:I?){ G?:return
if(G.action!=I.ACTION_SEND&&G.action!=I.ACTION_SEND_MULTIPLE)return
val H=if(G.action==I.ACTION_SEND)
listOfNotNull(IntentCompat.getParcelableExtra(G,I.EXTRA_STREAM,U::class.java))
else IntentCompat.getParcelableArrayListExtra(G,I.EXTRA_STREAM,U::class.java).orEmpty()
val N=G.getCharSequenceExtra(I.EXTRA_TEXT)?.toString().orEmpty()
val O=G.getStringExtra(I.EXTRA_SUBJECT).orEmpty()
val Q=if(O.isNotBlank()&&!N.contains(O))"$O\n$N".hC()else N
G.action=null
if(Q.isNotBlank()||H.nn())iK.hM(Shared(Q,H))}
fun openTab(G:I?){ G?:return
G.getStringExtra("tab")?.hA{it in TABS}?.fB{iK.show(it)}
G.getStringExtra("thread")?.hA{it.nn()}?.fB{iK.aS(it)}
G.removeExtra("thread")
G.getStringExtra("event")?.toLongOrNull()?.fB{ if(iK.dD=="tasks")iK.show("chat")
iK.focus=it}
G.removeExtra("tab")
G.removeExtra("event")}}
@Cp fun Glyph(ac:Dp){ Box(M.size(ac),AC){
Icon(painterResource(R.drawable.ic_seimei_monochrome),null,M.requiredSize(ac*1.8f),tint=OPC)}}
@Cp fun Mark(af:Int=72){ Box(M.size(af.dp),AC){Glyph((af*0.6f).dp)}}
@Cp fun da(G:S,H:S,N: @androidx.compose.runtime.Composable ColumnScope.()->Unit){
Col(Fs.safeDrawingPadding().imePadding().verticalScroll(A()),h=CH){ Mark()
Tx(G)
Tx(H)
N()}}
@Cp fun ServerScreen(iK:iO){ var G by ms(iK.iT.rp("https://"))
da("Server address","Find this in web settings under Phone app."){ OutlinedTextField(G,{ G=it.hC()
iK.iS=null},label={Tx("Address")},singleLine=true,isError=iK.iS!=null,
supportingText=iK.iS?.fB{{Tx(it)}},
keyboardOptions=D(keyboardType=KeyboardType.Uri,autoCorrectEnabled=false,
imeAction=ImeAction.Go),keyboardActions=KeyboardActions(onGo={iK.cS(G)}), modifier=Fw)
Button({iK.cS(G)},Fw.ht(56),enabled=!iK.iP&&G.isNotBlank()){
BusyLabel("Continue",iK.iP,fontSize=16.sp)}}}
@Cp
fun dd(G:S,H:Sf,N:S,O:VisualTransformation=VisualTransformation.None,
Q:TextStyle?=null,keyboardOptions:D=D.Default){
OutlinedTextField(G,H,label={Tx(N)},singleLine=true,visualTransformation=O,
textStyle=Q?:LocalTextStyle.current,keyboardOptions=keyboardOptions,modifier=Fw)}
@Cp fun PairScreen(iK:iO,aw:Activity){ var G by ms("")
var H by ms("")
var N by ms(false)
var O by ms(Build.MODEL?:"phone")
val Q=if(N)"Your password is never saved on this device." else "In web settings: Phone app, then Pair a device."
da("Pair this device",Q){ Rw(M,v=CV){
T1(iK.iR.orEmpty().substringAfter("://"),m=M.weight(1f,false))
TextButton({iK.eC()},enabled=!iK.iP){Tx("Change")}}
if(N)dd(H,{H=it},"Password",PasswordVisualTransformation(),
keyboardOptions=D(keyboardType=KeyboardType.Password,autoCorrectEnabled=false))
else dd(G,{v->G=v.bI{it.isLetterOrDigit()}.take(8)},"Code",
keyboardOptions=D(capitalization=KeyboardCapitalization.Characters,autoCorrectEnabled=false))
FormField("Device name",O,{O=it.take(60)})
iK.iQ?.fB{Tx(it)}
Button(onClick={ if(N)iK.pair(aw,O,password=H)else iK.pair(aw,O,code=G)
},enabled=!iK.iP&&(if(N)H.nn()else G.length==8),
modifier=Fw.ht(56)){BusyLabel("Pair",iK.iP,fontSize=16.sp)}
TextButton({ N=!N
H=""
iK.iQ=null}){Tx(if(N)"Use code" else "Use password")}}}
@Cp fun LockScreen(iK:iO,ax:Activity){ val G=E{iK.prefs.keyGuard}
q(Unit){if(G!=KeyGuard.Open||!iK.iU)iK.unlock(ax)}
var H by ms("")
val N={iK.dG(H)}
Col(Fs.safeDrawingPadding().imePadding().verticalScroll(A()),S14B,CH){ Tx(iK.brand)
Button({iK.unlock(ax)},Fw.ht(56),enabled=!iK.iP){ Tx(G.button)}
Tx("or")
OutlinedTextField(H,{ H=it
iK.iQ=null},Fw,placeholder={Tx("Password")},singleLine=true,
visualTransformation=PasswordVisualTransformation(),
keyboardOptions=D(keyboardType=KeyboardType.Password,autoCorrectEnabled=false,
imeAction=ImeAction.Go),keyboardActions=KeyboardActions(onGo={N()}))
FilledTonalButton(N,Fw.ht(56),enabled=!iK.iP){Tx("Log in")}
iK.iQ?.fB{Tx(it)}}}
data class Status(val s:S,val text:S)
fun status(iK:iO):Status=when{ !iK.online&&iK.awaySince!=null->Status("away","")
!iK.online->Status("connecting","Connecting…")
!iK.connected->Status("starting","Session starting…")
iK.waiting>0->Status("waiting","")
iK.busy->Status("working","Working") else ->Status("idle","")}
val TABS=fM("chat","trajectory","tasks","search","threads","agents","watches","files","usage","settings")
val TITLES=mapOf("chat" to "seimei","trajectory" to "Trajectory","tasks" to "Tasks","search" to "Search",
"threads" to "Side threads","agents" to "Agents","watches" to "Watches","files" to "Files","usage" to "Usage",
"settings" to "Settings")
@OptIn(ExperimentalLayoutApi::class)
@Cp fun AppScreen(iK:iO){ val G=rememberDrawerState(DrawerValue.Closed)
val H=iI()
val N=LocalActivity.current
val O=WindowInsets.isImeVisible
BackHandler(iK.page==null&&!G.isOpen){ when{ iK.dD!="chat"->iK.show("chat") else ->N?.moveTaskToBack(true)}}
BackHandler(G.isOpen){H.launch{G.close()}}
val Q=rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()){}
val V=LocalContext.current
q(Unit){ if(aC.available&&!iK.prefs.bD&&
V.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)!=PackageManager.PERMISSION_GRANTED){
iK.prefs.bD=true
Q.launch(Manifest.permission.POST_NOTIFICATIONS)}}
val W=E{SnackbarHostState()}
val X=iI()
q(CallService.told){ CallService.told?.fB{iK.tell(it,null)}
CallService.told=null}
q(iK.snack){ val t=iK.snack?:return@q
val Y=iK.eF
val Z=iK.aW
iK.snack=null
iK.eF=null
iK.aW="Undo"
X.launch{ W.currentSnackbarData?.dismiss()
val aa=W.showSnackbar(t,actionLabel=if(Y!=null)Z else null,
duration=if(Y!=null)SnackbarDuration.Indefinite else SnackbarDuration.Short)
if(aa==SnackbarResult.ActionPerformed)Y?.invoke()}}
val Y:(Fn)->Unit={Y->H.launch{G.close()}
if(iK.page!=null)iK.closePage()
Y()}
q(G.isOpen){if(G.isOpen)iK.loadWatches()}
val Z=LocalUriHandler.current
val ab=E(Z,iK){ object :UriHandler{ override fun openUri(ay:S){
if(ay.hQ("file://"))iK.bH(ay)else Z.openUri(ay)}}}
CompositionLocalProvider(bR provides iK,LocalUriHandler provides ab){
ModalNavigationDrawer(drawerState=G,gesturesEnabled=iK.page==null, drawerContent={DrawerSheet(iK,Y)}){ Box(Fs){
Col(Fs.imePadding()){ Header(iK){if(iK.page==null)H.launch{G.open ()}}
CompositionLocalProvider(LocalTabVisible provides(iK.page==null)){ Box(M.weight(1f).background(SCL)){ when(iK.dD){
"chat"->fH(iK,"c")
"trajectory"->fH(iK,"t")
"tasks"->gC(iK)
"search"->fP(iK)
"threads"->eZ(iK)
"agents"->fR(iK)
"watches"->WatchesTab(iK)
"files"->FilesTab(iK)
"usage"->gB(iK)
"settings"->SettingsTab(iK)}}}
val ag=CallService.call
val ai=iK.dD=="chat"||ag!=null
Col(M.onSizeChanged{iK.gP=it.height}.background(SCL)){ if(ag!=null)gM(iK)else if(ai)gD(iK)
if(!O)Spacer(M.navigationBarsPadding())}}
iK.page?.fB{fS(iK,it)}
Tx(iK.said,m=M.sz(1).alpha(0f).semantics{liveRegion=LiveRegionMode.Polite})
val aj=with(LocalDensity.current){(if(iK.page!=null)iK.dR else iK.gP).toDp()}
SnackbarHost(W,M.align(ABE).then(if(iK.page!=null&&!O)M.navigationBarsPadding()else M)
.imePadding().padding(PaddingValues(bottom=aj+12.dp)))}}}
if(iK.jC)fD(iK){iK.jC=false}
iK.jH?.fB{dC(iK,it){iK.jH=null}}
iK.jI?.fB{dM(iK,it){iK.jI=null}}
iK.jJ?.fB{dN(iK,it){iK.jJ=null}}}
fun harnessLabel(az:S):S?{ val G=az.hC().rp("acp:")
return if(G.nn())"on $G" else null}
@Cp fun Header(iK:iO,b0:Fn){ val G=status(iK)
val (H,N)=if(iK.dD=="chat")G.s to G.text
else if(!iK.online&&iK.awaySince!=null)"away" to "Offline since ${clock(iK.awaySince!! / 1000.0)}" else "idle" to ""
val O=N.nn()&&!(iK.dD=="chat"&&(H=="idle"||H=="working"))
Rw(M.background(C.surface).statusBarsPadding().fw().minH(64),v=CV){ val Q=dh(iK)
val V=eQ(iK).second>0
val W=iK.iZ!=null
val X=when{ Q>0->"Open menu, $Q waiting"
W->"Open menu, update available" else ->"Open menu"}
IconButton(b0,Z48){ Rw(M,v=CV){ Icon(IC.menu,X,tint=if(W)PRI else LocalContentColor.current)
if(Q>0)Tx(if(Q>99)"99+" else "$Q")}}
Col(M.weight(1f)){ T1(if(iK.dD=="chat")iK.brand else TITLES[iK.dD]!!)
if(O)Tx(N,max=1,ov=EL)}
if(iK.dD=="chat"&&iK.voiceOn&&CallService.call==null)cP(iK)
if(iK.dD=="chat"||iK.dD=="threads")IconButton({iK.bV()},Z48){
Icon(IC.compose,"New side thread",M.sz(22))}}}
@Cp fun de(s:S):Color=when(s){ "away"->ERR
"waiting"->PW
"working","starting","connecting"->PRI else ->POK}
val df=3
val dg=4
fun dh(ak:iO):Int{
val G=(ak.workers.map(::fromWorker)+ak.sessions.map{fromSession(it,ak.seen)}).bI{!it.archived}
return G.count{it.state=="ask"||it.bad}+ak.items.count{it is Item.Approval&&it.outcome==null}}
@Cp
fun di(G:S,H:B=false,N:Fn){ LR(bg=if(H)PC else SC,oc=N,h=56.dp){ T1(G)}}
@Cp fun dj(G:S,H:B,N:Fn){ LR(m=M.semantics{heading()},bg=if(H)PC else SC,oc=N,h=48.dp){Tx(G)}}
@Cp fun DrawerSheet(iK:iO,b6:(Fn)->Unit){ val G=if(iK.page==null)iK.dD else ""
ModalDrawerSheet(drawerContainerColor=SCL){ Col(M.weight(1f).verticalScroll(A())){
di(iK.brand,G=="chat"){b6{iK.show("chat")}}
for((H,N)in fM("Trajectory" to "trajectory","Tasks" to "tasks","Search" to "search")){
di(H,G==N){b6{iK.show(N)}}}
dj("Side threads",G=="threads"){b6{iK.show("threads")}}
for(t in iK.threads.take(df)){ val H=t.s("id")
di(t.s("name"),iK.page?.kind=="thread"&&iK.page?.id==H){b6{iK.aS(H)}}}
if(iK.threadsArchived>0)di("Archived"){ b6{ iK.show("threads")
iK.aE=true
iK.loadThreads()}}
dj("Agents",G=="agents"){b6{iK.show("agents")}}
val H=(iK.workers.bI{it.s("state")!="released"}.map(::fromWorker)+
iK.sessions.map{fromSession(it,iK.seen)}).bI{!it.archived}
val N=H.bI{!it.untitled}
val O=mapOf("ask" to 0,"work" to 1)
for(a in (if(N.nn())N else H).sortedWith(compareBy<Agent>{O[it.state]?:2}.thenByDescending{it.since}).take(dg)){
di(a.name,iK.page?.kind==a.kind&&iK.page?.id==a.id){b6{iK.open (a)}}}
di("Watches",G=="watches"){b6{iK.show("watches")}}
di("Files",G=="files"){b6{iK.show("files")}}}
Col(M.navigationBarsPadding()){ di("Usage",G=="usage"){b6{iK.show("usage")}}
di("Settings",G=="settings"){b6{iK.show("settings")}}}}}
@Cp fun WatchesTab(iK:iO){ var G by ms<J?>(null)
val H=A()
q(H){snapshotFlow{H.value>0}.collect{iK.lifted=it}}
if(iK.watches.bB())return EmptyState(IC.watch.getValue("time"),"No watches",
"Timers and active triggers appear here.")
Col(Fs.verticalScroll(H)){ for((g,N)in WATCH_GROUPS){ val O=iK.watches.bI{it.s("group")==g}
if(O.bB())continue
GroupTitle(N,P3)
for((i,w)in O.withIndex())dk(w,i,O.size){G=w}}}
G?.fB{w->SheetScaffold({G=null},w.s("title")){ LR(bg=CT,oc={ G=null
iK.eL(w.s("id"))}){ Tx("Remove")
Tx("${iK.brand} will be notified.")}}}}
@Cp fun dk(w:J,i:Int,n:Int,G:Fn){ val g=w.s("group")
val H=w.d("at").fB{if(it.isNaN())0.0 else it}
LR(segment(i,n),M,oc=G){ Rw(M,v=CV){ T1(w.s("title"),m=M.weight(1f))
val N=if(g=="time")due(H)else if(H>0&&g!="ping")short(H)else ""
if(N.nn())Tx(N)}
val N=if(g=="time")fM(w.s("sub"),if(H>0){ val N=H-now()/1000.0
if(N<=0)"due" else "in "+when{ N<3600->"${maxOf(1, Math.round(N / 60))}m"
N<86400->"${Math.round(N / 3600)}h" else ->"${Math.round(N / 86400)}d"}
}else "",w.s("every").fB{if(it.bB())"" else "every $it"}).bI{it.nn()}.hT(", ") else w.s("sub")
if(N.nn())T1(N)}}
sealed interface dl{ val key:S
data class Day(val label:S,override val key:S):dl
data class Pics(val j:Lst<S>,override val key:S):dl
data class Doc(val item:J,override val key:S):dl}
@Cp fun FilesTab(iK:iO){ var G by ms<S?>(null)
val H=hZ()
val N=iK.gallery
if(N==null){ Box(Fs,AC){Loader(40.dp)}
return}
if(N.bB())return EmptyState(IC.files,"No files yet","Images and files shared in chat appear here.")
val O=E(N){ iJ{ for((O,Q)in N.groupBy{dayOf(it.d("t"))}){
add(dl.Day(dayLabel(Q.first().d("t")),"day:$O"))
val (V,W)=Q.partition{it.s("type")=="image"}
V.chunked(3).forEachIndexed{X,Y->add(dl.Pics(Y.map{it.s("file")},"pics:$O:$X"))}
W.forEachIndexed{X,f->add(dl.Doc(f,"doc:$O:$X:${f.s("file")}:${f.d("t")}"))}}}}
LazyColumn(Fs,state=H,contentPadding=pv(16,0,16,24),verticalArrangement=S8){ items(O,key={it.key}){Q->
when(Q){ is dl.Day->Tx(Q.label,M)
is dl.Pics->Rw(M,S4){ for(an in Q.j)Box(M.weight(1f).aspectRatio(1f).clickable{G=an}){
dY(iK,an,Fs,crop=true)}
repeat(3-Q.j.size){Spacer(M.weight(1f))}}
is dl.Doc->{ val f=Q.item
Column{ cY(iK,FileRef(f.s("file"),f.s("name"),f.l("bytes"),f.s("kind")),Fw, expired=expired(f.d("t")))
val V=f.s("from")
if(V.nn())Tx(V)}}}}}
G?.fB{gS(iK,it){G=null}}}
data class dm(val label:S,val badge:S?=null,val run:Fn)
@Cp fun SettingsTab(iK:iO){ val G=A()
q(G){snapshotFlow{G.value>0}.collect{iK.lifted=it}}
var H by ms<S?>(null)
when(H){ "theme"->fA(iK){H=null}
"audit"->dO(iK){H=null}
"notif"->cD(iK){H=null}
"secrets"->eD(iK){H=null}
"config"->cK(iK){H=null}}
var N by ms(false)
val r=iK.iZ
val O=fM("Appearance" to fM(dm("Theme"){H="theme"}), "Server" to fM(dm("Server config"){H="config"},
dm("Activity log"){H="audit"}), "Device" to iJ{ if(aC.available)add(dm("Notifications"){ iK.bJ=null
H="notif"})
add(dm(if(r!=null)"Update to ${r.fF}" else "About ${iK.brand}", badge=if(r!=null)"Update available" else null){
iK.jC=true
iK.bE()})}, "Security" to fM(dm("Secrets"){H="secrets"}))
Col(Fs.verticalScroll(G)){ for((Q,V)in O){ GroupTitle(Q,T3)
GroupedColumn(V.map{W->GroupRow(W.label){s->LR(s,oc=W.run,t={if(W.badge!=null)Tx(W.badge)}){Tx(W.label)}}})
}
LR(oc={N=true}){Tx("Log out")}}
if(N)AlertDialog(onDismissRequest={N=false},title={Tx("Log out?")},
text={Tx("Locks this session on this device. You can sign back in with your device key or password.")},
confirmButton={ TextButton({ N=false
iK.gX()}){Tx("Log out",c=ERR)}},dismissButton={TextButton({N=false}){Tx("Cancel")}})}
typealias Cp=androidx.compose.runtime.Composable
val M=u
val K@Cp get ()=Tk
val CIR=CircleShape
val EL=TextOverflow.Ellipsis
val MONO=FontFamily.Monospace
val SB=FontWeight.SemiBold
val FM=FontWeight.Medium
val FN=FontWeight.Normal
val FB=FontWeight.Bold
val CV=z.CenterVertically
val AC=z.Center
val CH=z.CenterHorizontally
val ACS=z.CenterStart
val AB=z.Bottom
val AE=z.End
val AT=z.Top
val ABE=z.BottomEnd
val ABS=z.BottomStart
val TAC=TextAlign.Center
val TAE=TextAlign.End
val CT=Color.Transparent
val S2=y.spacedBy(2.dp)
val S4=y.spacedBy(4.dp)
val S6=y.spacedBy(6.dp)
val S8=y.spacedBy(8.dp)
val S10=y.spacedBy(10.dp)
val S12=y.spacedBy(12.dp)
val S14=y.spacedBy(14.dp)
val S24=y.spacedBy(24.dp)
val S14B=y.spacedBy(14.dp,z.Bottom)
val ARR_END=y.End
val C@Cp get ()=Colors
val P@Cp get ()=Palette
val SC@Cp get ()=C.surfaceContainer
val SCH@Cp get ()=C.surfaceContainerHigh
val SCL@Cp get ()=C.surfaceContainerLow
val SCHi@Cp get ()=C.surfaceContainerHighest
val PRI@Cp get ()=C.primary
val PC@Cp get ()=C.primaryContainer
val OPC@Cp get ()=C.onPrimaryContainer
val ONP@Cp get ()=C.onPrimary
val OS@Cp get ()=C.onSurface
val OSV@Cp get ()=C.onSurfaceVariant
val OSC@Cp get ()=C.onSecondaryContainer
val SEC@Cp get ()=C.secondaryContainer
val ERR@Cp get ()=C.error
val OEC@Cp get ()=C.onErrorContainer
val OV@Cp get ()=C.outlineVariant
val T3@Cp get ()=Tk.text3
val T2@Cp get ()=Tk.text2
val TX@Cp get ()=Tk.text
val TP@Cp get ()=Tk.primary
val TW@Cp get ()=Tk.warn
val OW@Cp get ()=Tk.onWarn
val WC@Cp get ()=Tk.warnContainer
val OWC@Cp get ()=Tk.onWarnContainer
val OKC@Cp get ()=Tk.okContainer
val OOKC@Cp get ()=Tk.onOkContainer
val TOK@Cp get ()=Tk.ok
val TE@Cp get ()=Tk.error
val KEC@Cp get ()=Tk.errorContainer
val KOEC@Cp get ()=Tk.onErrorContainer
val KH@Cp get ()=Tk.containerHigh
val KHH@Cp get ()=Tk.containerHighest
val P2@Cp get ()=P.text2
val P3@Cp get ()=P.text3
val POK@Cp get ()=P.ok
val PW@Cp get ()=P.warn
val TL@Cp get ()=Type.titleLarge
val TM@Cp get ()=Type.titleMedium
val TS@Cp get ()=Type.titleSmall
val BL@Cp get ()=Type.bodyLarge
val BM@Cp get ()=Type.bodyMedium
val BS@Cp get ()=Type.bodySmall
val LL@Cp get ()=Type.labelLarge
val LM@Cp get ()=Type.labelMedium
val LS@Cp get ()=Type.labelSmall
fun TextStyle.tn()=copy(fontFeatureSettings="tnum")
fun rc(n:Int)=RoundedCornerShape(n.dp)
fun rc(a:Int,b:Int,c:Int,d:Int)=RoundedCornerShape(a.dp,b.dp,c.dp,d.dp)
fun pv(s:Int=0,t:Int=s,e:Int=s,b:Int=t)=PaddingValues(s.dp,t.dp,e.dp,b.dp)
fun u.pad(s:Int=0,t:Int=s,e:Int=s,b:Int=t)=padding(s.dp,t.dp,e.dp,b.dp)
fun u.fw(f:Float)=fillMaxWidth(f)
fun u.fs()=fillMaxSize()
fun u.sz(n:Int)=size(n.dp)
fun u.wd(n:Int)=width(n.dp)
fun u.ht(n:Int)=height(n.dp)
fun u.minH(n:Int)=heightIn(min=n.dp)
fun u.maxH(n:Int)=heightIn(max=n.dp)
fun u.maxW(n:Int)=widthIn(max=n.dp)
fun u.cb(c:Color,s:Shape=R16)=clip(s).background(c)
@Cp fun LR(s:Shape=R16,m:u=M,bg:Color=SC,oc:(Fn)?=null,
h:Dp=64.dp,p:PaddingValues=pv(12,10),l:(Kf)?=null,
t:(@androidx.compose.runtime.Composable RowScope.()->Unit)?=null,c: @androidx.compose.runtime.Composable ColumnScope.()->Unit)=ListRow(s,m,bg,oc,h,p,l,t,c)
@Cp fun Gap(w:Int)=Spacer(M.wd(w))
@Cp fun GapH(h:Int)=Spacer(M.ht(h))
@Cp fun <T>ms(v:T)=E{hY(v)}
@Cp fun <T>msk(k:Any?,v:T)=E(k){hY(v)}
@Cp fun <T>mss(v:T)=rememberSaveable{hY(v)}
@Cp fun mi(v:Int)=E{mutableIntStateOf(v)}
fun J?.o(k:S)=this?.optJSONObject(k)
fun J?.a(k:S)=this?.optJSONArray(k)
fun J?.oaL(k:S)=this?.optJSONArray(k).objects()
fun J?.s(k:S)=this?.str(k).orEmpty()
fun J?.i(k:S)=this?.optInt(k)?:0
fun J?.l(k:S)=this?.optLong(k)?:0L
fun J?.b(k:S)=this?.optBoolean(k)?:false
fun J?.d(k:S)=this?.optDouble(k)?:0.0
fun JA?.os()=this?.objects().orEmpty()
@Cp fun Tx(s:Any,x:Any?=null,c:Color=CU,m:u=M,fw:FontWeight?=null,
fs:F=F.Unspecified,lh:F=F.Unspecified,ff:FontFamily?=null,
ta:TextAlign=TextAlign.Unspecified,max:Int=Int.MAX_VALUE,ov:TextOverflow=TextOverflow.Clip,
wrap:B=true,st:TextStyle?=null){ val G=if(x is u)x else m
val H=st?:(x as?TextStyle)?:LocalTextStyle.current
if(s is AnnotatedString)Text(s,G,color=c,fontSize=fs,fontWeight=fw,fontFamily=ff,textAlign=ta,
lineHeight=lh,overflow=ov,softWrap=wrap,maxLines=max,style=H)
else Text(s as S,G,color=c,fontSize=fs,fontWeight=fw,fontFamily=ff,textAlign=ta,lineHeight=lh,
overflow=ov,softWrap=wrap,maxLines=max,style=H)}
@Cp fun T1(s:Any,x:Any?=null,c:Color=CU,m:u=M,fw:FontWeight?=null,
fs:F=F.Unspecified,lh:F=F.Unspecified,ff:FontFamily?=null,
ta:TextAlign=TextAlign.Unspecified,max:Int=1,ov:TextOverflow=EL,wrap:B=true,
st:TextStyle?=null)=Tx(s,max=max,ov=ov,wrap=wrap)
@Cp fun Ic(v:ImageVector,sz:Int=20,tint:Color=CU,b8:S?=null){
if(tint==CU)Icon(v,b8,M.sz(sz))else Icon(v,b8,M.sz(sz),tint=tint)}

typealias Fn=()->Unit
typealias Sf=(S)->Unit
typealias Lst<T> =List<T>
typealias Mo=u
typealias Kf=@androidx.compose.runtime.Composable ()->Unit
val Fw=M.fw()
val Fs=M.fs()
val Z48=M.sz(48)
val H48=M.minH(48)
val R16=rc(16)
val IC=Icons
val CU=Color.Unspecified
val TU=F.Unspecified
fun J?.b(k:S,d:B)=this?.optBoolean(k,d)?:d
fun J?.d(k:S,def:Double)=this?.optDouble(k,def)?:def
fun J.p(k:S,v:Any?)=put(k,v)
@Cp inline fun Col(m:Mo=M,v:y.Vertical=y.Top,h:z.Horizontal=z.Start,c:@androidx.compose.runtime.Composable ColumnScope.()->Unit)=Column(m,v,h,content=c)
@Cp inline fun Rw(m:Mo=M,h:y.Horizontal=y.Start,v:z.Vertical=CV,c:@androidx.compose.runtime.Composable RowScope.()->Unit)=Row(m,h,v,content=c)

fun Any.s()=toString()
fun CharSequence.bB()=isEmpty()
fun Collection<*>.bB()=isEmpty()
fun Map<*,*>.bB()=isEmpty()
fun JA.bB()=length()==0
fun <T> Iterable<T>.bI(p:(T)->B)=filter(p)
fun <T> Array<T>.bI(p:(T)->B)=filter(p)
fun <T> Sequence<T>.bI(p:(T)->B)=filter(p)
fun <K,V> Map<K,V>.bI(p:(Map.Entry<K,V>)->B)=filter(p)
fun S.bI(p:(Char)->B)=filter(p)
inline fun <T> T.hA(p:(T)->B)=takeIf(p)
fun S.hC()=trim()
fun S.hP()=lowercase()
fun S.hQ(p:S)=startsWith(p)
fun <T> Iterable<T>.hT(sep:S=", ")=joinToString(sep)
fun <T> Iterable<T>.hT(sep:S,tr:(T)->CharSequence)=joinToString(sep,transform=tr)

fun <T> Iterable<T>.dI()=firstOrNull()
fun <T> Iterable<T>.dI(p:(T)->B)=firstOrNull(p)
fun <T> Array<T>.dI(p:(T)->B)=firstOrNull(p)
fun <T> Sequence<T>.dI(p:(T)->B)=firstOrNull(p)
inline fun <T,R> T.fB(f:(T)->R)=let(f)
fun <T> fM(vararg v:T):Lst<T> =v.toList()
fun <T> hU():Lst<T> =emptyList()
fun <T> hY(v:T)=androidx.compose.runtime.mutableStateOf(v)
@Cp fun hZ()=androidx.compose.foundation.lazy.rememberLazyListState()
@Cp fun h6()=androidx.compose.foundation.rememberScrollState()
@Cp fun iI()=androidx.compose.runtime.rememberCoroutineScope()
inline fun <E> iJ(b:MutableList<E>.()->Unit)=buildList(b)
typealias iO=Seimei
