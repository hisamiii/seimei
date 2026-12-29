package com.hisamiowo.seimei
import android.annotation.SuppressLint
import android.content.*
import android.content.pm.PackageInstaller
import android.provider.Settings
import android.view.ViewGroup
import android.webkit.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.*
import androidx.compose.foundation.lazy.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.input.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.io.ByteArrayInputStream
import java.io.File
import kotlinx.coroutines.*
import org.json.*
import com.hisamiowo.seimei.SheetScaffold as w
import androidx.compose.runtime.LaunchedEffect as y
import com.hisamiowo.seimei.ConnectedButtonGroup as z
import androidx.compose.runtime.rememberCoroutineScope as A
import androidx.compose.runtime.remember as C
import com.hisamiowo.seimei.Col as E
@Cp fun eZ(iK:iO){ if(iK.aE)return bw(iK)
val (F,G,H)=C(iK.threads){ val F=iK.threads.map(::fromThread)
Triple(F,F.bI{it.state=="work"},F.bI{it.state!="work"})}
if(F.bB()&&iK.threadsArchived==0){
EmptyState(IC.thread,"No side threads yet","Start one here or hold a message in chat.",
"New side thread" to{iK.bV()})
return}
val K=hZ()
y(K){snapshotFlow{K.canScrollBackward}.collect{iK.lifted=it}}
LazyColumn(Fs,state=K,contentPadding=pv(12,0,12,24)){
for((N,O,P)in fM(Triple("Working",0,G),Triple("Idle",1,H))){ if(P.bB())continue
item("h-$N"){GroupTitle(N,if(O==0)MAUVE else P3)}
grouped("t$N",P.map{a->GroupRow(a.id){s->
if(a.state=="idle")aI(a,iK,s){aV(a,shape=s,gap=false){iK.open (a)}}
else aV(a,shape=s){iK.open (a)}}},gap=0.dp)}
if(iK.threadsArchived>0)item("archived"){
bS(iK.threadsArchived,"${iK.threadsArchived} thread${if (iK.threadsArchived == 1) "" else "s"}"){
iK.aE=true
iK.loadThreads()}}}}
@Cp fun bw(aa:iO){ val F={ aa.aE=false
aa.aM=""}
val G=C(aa.allThreads){ (aa.allThreads?:hU()).bI{it.b("archived")}.map(::fromThread)}
val q=aa.aM.hC().hP()
val H=C(G,q){if(q.bB())G else G.bI{a->a.find.any{it.hP().contains(q)}}}
ArchiveScreen("Archived",aa.aM,{aa.aM=it},
if(q.bB())"${G.size}" else "${H.size} of ${G.size}",
if(q.bB())"Nothing archived. Quiet ones move here after a day." else "No matches",F){ grouped("ta",H.map{a->
GroupRow(a.id){s->aI(a,aa,s){aV(a,q,shape=s,gap=false){aa.open (a)}}}},gap=0.dp)}}
@Cp fun bx(F:S,enabled:B,G:Fn,H:Fn)= Rw(Fw,ARR_END){ TextButton(G){Tx("Cancel")}
Button(H,enabled=enabled){Tx(F)}}
@Cp fun fO(iK:iO,iL:Page,a1:Fn){ var F by ms("")
var G by ms(false)
var H by ms(false)
var K by ms<S?>(null)
val N=A()
y(iL.id){ iK.dF(iL.id).onSuccess{F=it}
.onFailure{K="Couldn't generate summary (${it.message}). Enter one below."}
G=true}
w(a1,"Send to ${iK.brand}"){ TextField(F,{F=it},Fw.minH(140),enabled=G,
placeholder={Tx(if(G)"What ${iK.brand} should know" else "Writing a summary…")},
textStyle=BL,shape=R16,colors=fieldColors(),
keyboardOptions=KeyboardOptions(capitalization=KeyboardCapitalization.Sentences))
K?.fB{Tx(it)}
bx("Send",G&&!H&&F.isNotBlank(),a1){ H=true
N.launch{ K=iK.eV(iL.id,F.hC())
H=false
if(K==null)a1()}}}}
@Cp fun dL(iK:iO,iL:Page){ var F by ms("details")
val r=iL.row
val G={iL.details=false}
when(F){ "model"->bz(iK,iL){F="details"}
"agent"->c0(iK,iL,back={F="details"},done=G) else ->w(G,r.s("name")){ Tx("Side thread")
val H=r.s("shikigami").bB()&&iK.bK(r,thread=true).nn()
val K=iJ{ if(!H&&r.s("model").nn())add("Model" to r.s("model"))
r.context()?.fB{add("Context" to "$it% used")}
add("Started" to atTime(r.d("created")).fB{if(it.hQ("at "))"today $it" else it}.cap())}
GroupedColumn(iJ{ if(H)add(GroupRow("model"){s->TuneFact("Model",r.s("model"),s){F="model"}})
for((k,v)in K)add(GroupRow(k){s->Fact(k,v,shape=s)})})
if(r.s("shikigami").bB())aK(onClick={F="agent"},icon={},label="Make this an agent")
val a=fromThread(r)
aK(onClick={ G()
iK.aX(a,!a.archived)},icon={},label=if(a.archived)"Unarchive" else "Archive")}}}
@Cp fun bz(ab:iO,F:Page,G:Fn){ val H=ab.bK(F.row,thread=true)
var K by ms(F.row.s("model").ifEmpty{H.dI()?:"opus"})
var N by ms(false)
var O by ms<S?>(null)
val P=A()
w(G,"Change ${F.row.s("name")}"){ Tx("Model")
eH(H,K){K=it}
Tx("From its next message. A new model rebuilds the cache once.")
O?.fB{Tx(it)}
bx("Apply",!N,G){ if(K==F.row.s("model"))return@bx G()
N=true
P.launch{ O=ab.eU(F.id,K)
N=false
if(O==null)G()}}}}
@Cp fun c0(ac:iO,F:Page,back:Fn,done:Fn){
y(Unit){if(ac.lastCwd.bB())ac.loadThreads()}
val G=C(ac.aJ){ ac.aJ.entries.map{(G,H)->G to H.label.ifEmpty{G.cap()}}}
var H by ms(F.row.s("harness").rp("acp:").ifEmpty{ac.aQ}.ifEmpty{G.dI()?.first.orEmpty()})
val K=C(F.row,H){if(H.nn())F.row.copyWith("harness" to H)else F.row}
val N=ac.bK(K)
val O=ac.cA(K)
var P by ms(F.row.s("name"))
var Q by ms<S?>(null)
var R by ms(F.row.s("model").ifEmpty{N.dI()?:"opus"})
var T by ms("high")
var V by ms("")
var W by ms(false)
var X by ms<S?>(null)
val Y=A()
val Z=Q?:home(ac.lastCwd).ifEmpty{"~"}
y(N,O){ if(N.nn()&&R!in N)R=N.first()
if(O.nn()&&T!in O)T=O.first()}
w(back,"Make this an agent"){ FormField("Name",P,{P=it})
FormField("Folder",Z,{Q=it},mono=true)
if(G.size>1){ Tx("Harness")
z(G,H,{H=it})}
if(N.nn()){ Tx("Model")
eH(N,R){R=it}}
if(O.nn()){ Tx("Effort")
eH(O,T){T=it}}
FormField("Task",V,{V=it},placeholder="What it should do",lines=3)
X?.fB{Tx(it)}
bx("Start",!W&&V.isNotBlank(),back){ W=true
val af=J().p("name",P.hC()).p("cwd",Z.hC()).p("model",R).p("task",V.hC())
if(H.nn())af.p("harness",H)
if(O.nn())af.p("effort",T)
Y.launch{ X=ac.cV(F.id,af)
W=false
if(X==null)done()}}}}
val c1=fM("desktop","browser","music","queue","watch","peers")
val c2=fM("catppuccin","rose-pine","gruvbox","nord","material-you","oled")
val c3=fM("system","light","dark")
val c4=fM("")+EFFORTS
val c5=fM("default","acceptEdits","plan","auto","dontAsk","bypassPermissions")
val c6=fM("auto" to "Auto","bypass" to "Bypass","ask" to "Ask")
val c7=fM("opus","sonnet","haiku","fable")
val c8=fM("200k","256k","400k","1m")
data class c9(val path:S,val label:S,val placeholder:S="",val kind:S="text",
val options:Lst<S> =hU(),val labelOf:(S)->S={it},val default:S="")
fun ca(F:S,ai:S,aj:S="",ap:S="")= c9(F,ai,aj,default=ap)
fun cd(F:S,aq:S,ar:S="false")=c9(F,aq,kind="toggle",default=ar)
fun ce(F:S,au:S,av:Lst<S>,aw:S,ax:(S)->S={it})=
c9(F,au,kind="chip",options=av,labelOf=ax,default=aw)
val cf=fM(ca("server.name","Brand name","seimei"),
ca("server.port","Port","8417","8417"),ca("server.origin","Origin","https://..."),
ca("server.adb","Watch ADB port (0 to disable)","5590","5590"),
ca("host.about","Host description","computer","computer"),ca("sessions.terminal","Session terminal","auto"),
cd("server.web","Serve web & phone API","true"),ce("theme.preset","Theme preset",c2,"catppuccin"),
ce("theme.mode","Default mode",c3,"system"),ca("theme.accent","Accent","mauve"))
val cg=fM(c9("dispatcher.harness","Dispatcher harness",kind="harness"),
c9("workers.harness","Default worker harness",kind="harness"),
ca("dispatcher.model","Dispatcher model","Uses work model"),
ce("dispatcher.effort","Reasoning effort",c4,"",{it.ifEmpty{"Default"}}),
ca("dispatcher.cwd","Working directory","~","~"),ce("models.work","Work model",c7,"opus"),
ce("models.routine","Routine model",c7,"sonnet"), ce("models.quick","Quick model",c7,"haiku"),
ce("models.context","Max context",c8,"1m"),
ce("approvals.dispatcher","Dispatcher approvals",c5,"default",{cB[it]?:it}),
ce("workers.permissions","Worker permissions",c6.map{it.first},"auto", {p->c6.dI{it.first==p}?.second?:p}))
val cj=fM(ca("asr.model","Dictation model","microsoft/mai-transcribe-2"),
ca("asr.language","Dictation language","en","en"),cd("asr.zdr","Zero-data-retention providers only"),
cd("voice.on","Enable voice calls"),ca("voice.audio_speed","Voice speed (0.5-1.5)","1.0","1.0"),
ca("voice.default_language","Voice language","en","en"),ca("voice.tts_voice","TTS voice","bram"))
val ck=fM(ca("plugins.extra","External plugins (comma-separated)"))
val cm=cf+cg+cj+ck
fun cn(F:J):Map<S,S>{ val r=JsonReader(F)
val G =mutableMapOf<S,S>()
val H=mutableMapOf<S,JsonReader>()
for(f in cm){ val (K,N)=f.path.split(".")
val o=H.getOrPut(K){JsonReader(r.obj(K))}
G [f.path]=when(f.kind){ "toggle"->o.bool(N,f.default=="true").s() else ->o.str(N,f.default)}}
val K=r.obj("plugins").a("enabled").strList()
G ["plugins.enabled"]=K.bI{it in c1}.hT(",")
G ["plugins.extra"]=K.bI{it!in c1}.hT(", ")
if(G ["workers.permissions"].isNullOrEmpty()){
G ["workers.permissions"]=when(JsonReader(r.obj("approvals")).str("shikigami","auto")){ "bypassPermissions"->"bypass"
"default"->"ask" else ->"auto"}}
G ["dispatcher.harness"]=G ["dispatcher.harness"].orEmpty().rp("acp:")
G ["workers.harness"]=G ["workers.harness"].orEmpty().rp("acp:")
return G}
fun co(d:Map<S,S>,F:J):Result<J>{ val G=d["server.port"].orEmpty().hC().toIntOrNull()
?:return Result.failure(IllegalArgumentException("[server] port must be a number"))
val H=d["server.adb"].orEmpty().hC().toIntOrNull()
?:return Result.failure(IllegalArgumentException("[server] adb must be a number"))
val K=d["voice.audio_speed"].orEmpty().hC().toDoubleOrNull()
?:return Result.failure(IllegalArgumentException("[voice] audio_speed must be a number"))
val N=iJ{ for(p in c1)if(p in d["plugins.enabled"].orEmpty().split(","))add(p)
for(x in d["plugins.extra"].orEmpty().split(",").map{it.hC()}.bI{it.nn()})if(x!in this)add(x)}
val O=setOf("server.web","asr.zdr","voice.on")
val P=setOf("theme.preset","theme.mode","dispatcher.effort","models.work","models.routine",
"models.quick","models.context","approvals.dispatcher","workers.permissions")
val Q=fM("server.port","server.origin","server.name","server.web","server.adb","host.about",
"sessions.terminal","theme.preset","theme.mode","theme.accent","dispatcher.harness","dispatcher.model",
"dispatcher.effort","dispatcher.cwd","models.work","models.routine","models.quick","models.context",
"approvals.dispatcher","workers.harness","workers.permissions","plugins.enabled","asr.model",
"asr.language","asr.zdr","voice.on","voice.audio_speed","voice.default_language","voice.tts_voice")
val R=Q.map{k->k to when(k){ "server.port"->G
"server.adb"->H
"voice.audio_speed"->K
"plugins.enabled"->JSONArray(N)
in O->d[k]=="true"
in P->d[k].orEmpty() else ->d[k].orEmpty().hC()}}
val T=J(F.s())
for((V,W)in R.groupBy{it.first.substringBefore('.')}){ val X=F.o(V)?:J()
T.p(V,X.copyWith(*W.map{it.first.substringAfter('.')to it.second}.toTypedArray()))}
return Result.success(J().p("config",T))}
fun cp(F:Lst<S>)=
F.any{it=="theme"||it.hQ("theme.")||it.hQ("agents")||it.hQ("dispatcher")}
@Cp fun cq(F:Lst<c9>,G:Map<S,S>,H:(Map<S,S>)->Unit, K:Lst<Pair<S,S>> =hU()){ for(f in F){
val N=G[f.path].orEmpty()
val O ={v:S->H(G+(f.path to v))}
when(f.kind){ "toggle"->ToggleRow(f.label,N=="true"){O (it.s())}
"chip"->ChipRow(f.label,f.options,N,f.labelOf,O)
"harness"->if(K.size>1)
ChipRow(f.label,K.map{it.first},N,{P->K.dI{it.first==P}?.second?:P},O)
else FormField(f.label,N,O,"default") else ->FormField(f.label,N,O,f.placeholder)}}}
@OptIn(ExperimentalLayoutApi::class)
@Cp fun cv(F:Map<S,S>,G:(Map<S,S>)->Unit){ val H=F["plugins.enabled"].orEmpty().split(",").bI{it.nn()}
Rw(M.horizontalScroll(h6()),S4){ for(p in c1)FilterChip(selected=p in H,
onClick={G(F+("plugins.enabled" to(if(p in H)H-p else H+p).hT(",")))}, label={Tx(p)})}
cq(ck,F,G)}
@Cp fun cx(F:B,G:B,H:Fn,K:Fn){ Rw(Fw,ARR_END,CV){ if(F)Tx("Unsaved changes",M.weight(1f))
TextButton(H,H48,enabled=!G){Tx("Reload")}
Button(K,H48,enabled=F&&!G){Tx(if(G)"Saving…" else "Save")}}}
@Cp fun cK(iK:iO,ak:Fn){ val F=A()
var G by mi(0)
var H by ms(true)
var K by ms(false)
var N by ms<S?>(null)
var O by ms<S?>(null)
var P by ms(false)
var Q by ms(false)
var R by ms<Lst<S>>(hU())
var T by ms("form")
var V by ms(J())
var W by ms(emptyMap<S,S>())
var X by ms(emptyMap<S,S>())
var Y by ms("")
var Z by ms("")
var ay by ms("")
var az by mi(0)
var ba by ms("server")
var bd by ms<(Fn)?>(null)
val dd=!H&&N==null&&(if(T=="toml")Y!=Z else W!=X)
val de={if(dd)bd={ak()}else ak()}
fun df(dg:J){ val dh=dg.o("config")?:J()
val di=cn(dh)
val dj=dg.s("toml")
V=dh
W=di
X=di
Y=dj
Z=dj}
y(G){ H=true
N=null
try{ val dk=iK.api.get ("api/config")
df(dk)
val dl=dk.o("meta")?:J()
ay=dl.s("config_path")
az=dl.a("redacted")?.length()?:0}catch(e:IOE){ N=errorOf(e)}finally{ H=false}}
fun dm(){ O=null
P=false
val dn=if(T=="toml")J().p("toml",Y)else co(W,V).getOrElse{ O=it.message?:"Invalid configuration"
return}
F.launch{ K=true
try{ val dq=iK.api.put("api/config",dn)
df(dq)
val dr=dq.a("changed").strList()
R=dr
if(dq.b("restart_required",false))Q=true else P=true
if(cp(dr))iK.cJ()}catch(e:IOE){ O=errorOf(e)}finally{ K=false}}}
val du=C(iK.aJ){
fM("" to "Default")+iK.aJ.entries.map{(ds,dt)->ds to dt.label.ifEmpty{ds.cap()}}}
w(onDismiss=de,title="Server config", footer=if(!H&&N==null)({ cx(dd,K,{ O=null
P=false
G++},{dm()})})else null){ if(ay.nn())Tx(ay)
Tx(if(az>0)"$az secret ${if (az == 1) "field stays" else "fields stay"} "+
"on disk and are never shown or overwritten here." else "Secret files and keys are never shown or modified here.")
if(Q)cy(WC,OWC,"Restart required", if(R.bB())"Saved. Restart the server to apply changes."
else "Saved (${R.hT(", ")}). Restart the server to apply changes.")
else if(P)cy(OKC,OOKC,if(R.bB())"No changes to save" else "Saved and applied live")
O?.fB{cy(KEC,KOEC,it)}
if(H)Box(M,AC){Loader(36.dp,false)} else if(N!=null){ Tx(N?:"Could not load config")
OutlinedButton({G++}){Tx("Retry")}}else{
z(fM("form" to "Sections","toml" to "Source"),T,{dv->if(dv!=T){ if(dd)bd={ O=null
T=dv}else{ O=null
T=dv}}})
if(T=="toml"){ Tx("Non-secret sections. Comments and secrets on disk stay untouched.")
FormField("config.toml",Y,{Y=it},mono=true,lines=12)}else{
val dw=fM("server" to "Server & theme","harnesses" to "Harnesses & permissions",
"plugins" to "Plugins","voice" to "Dictation & voice")
E(M,S2){ for((dx,dy)in dw){ cz(dy,ba==dx,{ba=if(ba==dx)"" else dx}){ when(dx){ "server"->cq(cf,W,{W=it})
"harnesses"->cq(cg,W,{W=it},du)
"plugins"->cv(W){W=it} else ->cq(cj,W,{W=it})}}}}}}}
bd?.fB{dz->AlertDialog(onDismissRequest={bd=null},title={Tx("Discard unsaved changes?")},
text={Tx("You have unsaved configuration changes.")}, confirmButton={ TextButton({ bd=null
dz()}){Tx("Discard",c=ERR)}},dismissButton={TextButton({bd=null}){Tx("Keep editing")}})}}
@Cp fun cy(ea:Color,F:Color,G:S,H:S=""){ E(M){ Tx(G)
if(H.nn())Tx(H)}}
@Cp fun cz(F:S,G:B,H:Fn,K: Kf){ E(Fw){ LR(bg=SCH,oc=H,h=52.dp,t={
Tx(if(G)"Hide" else "Edit")}){Tx(F)}
if(G)E(M,S10){K()}}}
val d0=250L
@Cp fun fP(iK:iO){ val F=hZ()
y(F){snapshotFlow{F.canScrollBackward}.collect{iK.lifted=it}}
y(iK.aF){ val q=iK.aF.hC()
if(q!=iK.iX){ delay(d0)
iK.search(q)}}
val G=iK.aR.groupBy{dayOf(it.d("t"))}
LazyColumn(Fs,state=F,contentPadding=pv(12,0,12,24)){ item("field"){
TextField(iK.aF,{iK.aF=it},M,singleLine=true, placeholder={Tx("Search")},
trailingIcon={if(iK.aF.nn())IconButton({iK.aF=""}){ Icon(IC.close,"Clear search",M.sz(18))
}},shape=rc(24),colors=fieldColors())}
for((H,K)in G){ item("d$H"){GroupTitle(dayLabel(K.first().d("t")),P3)}
grouped("h$H",K.map{h->GroupRow("${h.s("in")}-${h.s("log")}-${h.l("id")}"){s->d1(h,s,iK.brand){iK.gF(h)}}})}
if(iK.bY)item("more"){
Box(Fw,AC){FilledTonalButton({iK.search(iK.iX,more=true)}){Tx("Older matches")}}}
if(iK.aR.bB())item("none"){ val H=iK.iY||iK.aF.hC()!=iK.iX
val K=iK.iX.bB()&&iK.aF.hC().bB()
if(H)Box(M,AC){Loader(36.dp,false)} else Box(M){ EmptyState(IC.search,if(K)"Search your history" else "No matches",
if(K)"Search messages, side threads, and agents" else "All search terms must appear in the same message.")}}}}
@Cp fun d1(h:J,F:Shape,G:S,H:Fn){ val K=h.s("in")
LR(F,oc=H){ Rw(M,v=CV){ Tx(if(K=="chat")G else h.s("name"),m=M.weight(1f,false),max=1,ov=EL)
val N=when(K){ "thread"->"Side thread"
"worker"->"Agent" else ->if(h.s("lane")=="t")"Trajectory" else ""}
if(N.nn())Tx(N)
Tx(clock(h.d("t")))}
val N=h.a("parts")?:JA()
val O=(0 until N.length()).hT(""){N.optString(it)}
val P=if(h.s("type")=="user"||(h.s("type")=="voice"&&h.s("who")=="user"))"You: " else ""
Tx(P+O,max=3,ov=EL)}}
@Cp fun eD(iK:iO,b0:Fn){ var F by mi(0)
val r by produceState<J?>(null,F){value=tc{iK.api.get ("api/secrets")}}
var G by ms<S?>(null)
w(b0,"Secrets"){
Tx("Secrets requested by agents are stored in files on the server and never posted to chat.")
val H=r?.a("secrets").objects()
if(r==null)Box(Fw,AC){Loader(36.dp,false)} else if(H.bB())Tx("None yet") else E(M,S2){
for((i,s)in H.withIndex()){ val K=s.s("name")
LR(segment(i,H.size),bg=KH,t={TextButton({G=K}){Tx("Delete")}}){
Tx(s.s("label").fB{if(it.bB())K else "$it ($K)"},max=2,ov=EL)
Tx("Given ${whenText(s.d("t"))}${s.s("by").fB { if (it.bB()) "" else " from $it" }}")}}}}
G?.fB{eb->AlertDialog(onDismissRequest={G=null},title={Tx("Delete $eb?")},
text={Tx("Deletes the secret file. Running plugins keep cached values until ${iK.brand} "+
"restarts. Revoke it with the provider if compromised.")}, confirmButton={ TextButton({ G=null
iK.eB(eb){F++}}){Tx("Delete",c=ERR)}},dismissButton={TextButton({G=null}){Tx("Cancel")}})}}
fun fL(c:J):S{ val F=c.s("input")
val G=tc{J(F)}?:return F
for(k in fM("command","file_path","path","pattern","url","query","description","prompt","to","task",
"worker","session")){ val v=G.opt(k)
if(v is S&&v.isNotBlank())return v.hC().lineSequence().first()}
return if(F=="{}")"" else F}
val d2=Regex("^mcp__.+?__")
data class d3(val time:S,val who:S,val tool:S,val failed:B,val what:S)
@Cp fun dO(iK:iO,b1:Fn){ val F by produceState<Lst<Pair<S,Lst<d3>>>?>(null){
val F=tc{iK.api.get ("api/audit?limit=300")}?.a("calls").objects()
value=F.groupBy{dayOf(it.d("t"))}.values.map{u->dayLabel(u.first().d("t"))to u.map{c->
d3(clock(c.d("t")),c.s("who").fB{if(it=="seimei")iK.brand else it},
c.s("tool").replace(d2,""),c.b("failed"),fL(c))}}}
w(b1,"Activity log"){ val G=F
if(G==null)Box(Fw,AC){Loader(36.dp,false)} else if(G.bB())Tx("Nothing yet")
else for((H,K)in G)E(M,S2){ Tx(H)
for((i,c)in K.withIndex())E(M,S4){ Rw(M,S8,CV){ Tx(c.time)
Tx(c.who)
Tx(c.tool)
if(c.failed)Tx("Failed")}
if(c.what.nn())Tx(c.what,max=1,ov=EL)}}}}
val d4=fM("system" to "System","light" to "Light","dark" to "Dark")
@Cp fun fA(iK:iO,b2:Fn){ val F=LocalContext.current
val G=isDark(iK.themeMode)
w(b2,"Theme"){ z(d4,iK.themeMode,{iK.cF(mode=it)})
for(H in appAvailableThemes(iK.customTheme).chunked(2))Rw(M,S12){ for(K in H){
val N=K!="material-you"||dynamicColors
val t=C(K,G,iK.accent,iK.customTheme,iK.flavor){ themeTokens(F,K,G,iK.accent,iK.customTheme,iK.flavor)}
val (O,P)=when(K){ CUSTOM_THEME->{ val c=iK.customTheme
(c?.optString("name")?.ifEmpty{null}?:"Custom")to
(c?.o(if(G)"dark" else "light")?.optString("label")?.ifEmpty{null} ?:if(G)"Dark" else "Light")}
"oled"->"OLED" to(if(G)"True black" else "Pure white") else ->{ val f=themeFile(F,K)
f.getString("name")to when{ !N->"Needs Android 12"
K=="material-you"->"From your wallpaper"
K=="catppuccin"&&G->CATPPUCCIN_FLAVORS.dI{it.first==iK.flavor}?.second?:"Mocha"
else ->f.getJSONObject(if(G)"dark" else "light").getString("label")}}}
d5(O,P,t,K==iK.theme,N,M.weight(1f)){iK.cF(name=K)}}
if(H.size==1)Spacer(M.weight(1f))}
if(iK.theme=="catppuccin"||iK.theme=="oled"){ if(G&&iK.theme=="catppuccin")E(M,S8){ Tx("Flavor")
z(CATPPUCCIN_FLAVORS,iK.flavor,{iK.cF(flavor=it)})}
val f=themeFile(F,"catppuccin")
val H=f.getJSONObject("accents").getJSONObject(if(G)"dark" else "light")
val K=iK.accent?:f.getString("accent")
Tx("Accent")
Rw(M.horizontalScroll(h6()),S4){ for(n in H.keys()){ val N=n==K
Tx(n,M.clickable{iK.cF(accent=n)}.semantics{ contentDescription="Accent $n"
selected=N
role=Role.RadioButton})}}}
var H by ms(appIcon(F))
E(M,S8){ Tx("App icon")
z(APP_ICONS,H,{ setAppIcon(F,it)
H=it})}}}
@Cp fun d5(ec:S,F:S,t:Tokens,G:B,H:B,K:Mo,N:Fn){
E(K.clickable(enabled=H,onClick=N).semantics{selected=G},S4){ E(Fw,S4){
Tx("ship it",LM,t.onPrimaryContainer)
Tx("Deployed 0ea1eca. Tests pass.",LM,t.text)
Tx("Run deploy.sh?",LM,t.text)
Rw(M,S6){ Tx("Deny",LS,t.onTonal,M.background(t.tonal),fw=SB)
Tx("Allow",LS,t.onPrimary,M.background(t.primary),fw=SB)}}
if(G)Tx("✓")
Tx(ec)
Tx(F)}}
data class eG(val title:S,val text:S,val ok:B)
@Cp fun cD(iK:iO,b8:Fn){ val F=LocalContext.current
var G by mi(0)
val H=C(G){aC.route(F,iK.prefs)}
val K=C(G){aC.bC(F)}
fun N(){ iK.cH()
iK.bJ=null
G++}
w(b8,"Notifications"){ E(Fw,S6){ E(Fw){ Tx(H.title)
if(H.text.nn())Tx(H.text)}
if(K.nn()){ var O by ms(false)
Box{ val P=if(K.size>1)" (${K.size} on this device)" else ""
d6("Push app",aC.label(F,aC.current(F))+P){ O=K.size>1}
DropdownMenu(O,{O=false}){ for(a in K)DropdownMenuItem(text={Tx(aC.label(F,a))},onClick={ O=false
aC.pick(F,a)
N()})}}}else if(aC.hL){ ToggleRow("Background connection",iK.prefs.cL){ iK.prefs.cL=it
N()}
d6("Get a push app","ntfy on F-Droid or Google Play"){ try{
F.startActivity(I(Intent.ACTION_VIEW,U.parse("market://details?id=io.heckel.ntfy")))
}catch(e:android.content.ActivityNotFoundException){
F.startActivity(I(Intent.ACTION_VIEW,U.parse("https://f-droid.org/packages/io.heckel.ntfy/")))}}}
val O=aP.about(iK.brand)
for((P,Q,_)in aP.CHANNELS){ if(P=="listen"&&!iK.prefs.cL)continue
d6(Q,O[P].orEmpty()){ F.startActivity(I(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
.putExtra(Settings.EXTRA_APP_PACKAGE,F.packageName).putExtra(Settings.EXTRA_CHANNEL_ID,P))}}
PressButton({iK.fY()},Fw,enabled=iK.bJ!="Sending…"){Tx("Send a test notification")}
iK.bJ?.fB{Tx(it,Fw)}}}}
@Cp fun d6(F:S,G:S,H:Fn){ LR(rc(12),bg=CT,oc=H){ Tx(F)
Tx(G)}}
data class dX(val fF:S,val code:Int,val size:Long)
sealed interface aB{ data object hK:aB
data class bF(val done:Long,val g:Long):aB
data object bN:aB
data class Failed(val why:S):aB}
object aU{ var state by hY<aB>(aB.hK)
val enabled get ()=BuildConfig.UPDATER
fun eY(ctx:Cx)=ctx.packageManager.canRequestPackageInstalls()
fun dK(ctx:Cx)=ctx.startActivity(I(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
U.parse("package:${ctx.packageName}")).addFlags(I.FLAG_ACTIVITY_NEW_TASK))
suspend fun gG(bf:Cx,bh:Api,r:dX){ val F=File(bf.cacheDir,"update.apk")
try{ state=aB.bF(0,r.size)
F.outputStream().use{G ->bh.download("api/app/seimei.apk",G){state=aB.bF(it,r.size)}}
state=aB.bN
withContext(D.IO){ val G=bf.packageManager.packageInstaller
val H=PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply{
setAppPackageName(bf.packageName)
if(android.os.Build.VERSION.SDK_INT>=31) setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED)}
val K=G.createSession(H)
G.openSession(K).use{s->s.openWrite("seimei.apk",0,F.length()).use{N ->F.inputStream().use{it.copyTo(N)}
s.fsync(N)}
val N=PI.getBroadcast(bf,K,I(bf,InstallResult::class.java).setPackage(bf.packageName),
PI.FLAG_UPDATE_CURRENT or PI.FLAG_MUTABLE)
s.commit(N.intentSender)}}}catch(e:Ex){ if(e is CE)throw e
state=aB.Failed(if(e is HE)"Update package unavailable (HTTP ${e.code})." else "Couldn't download update.")
}finally{ if(state!is aB.bN)F.delete()}}}
class InstallResult:BR(){ override fun onReceive(bi:Cx,bj:I){
when(bj.getIntExtra(PackageInstaller.EXTRA_STATUS,PackageInstaller.STATUS_FAILURE)){
PackageInstaller.STATUS_PENDING_USER_ACTION->{
@Suppress("DEPRECATION")val F=bj.getParcelableExtra<I>(I.EXTRA_INTENT)?:return
bi.startActivity(F.addFlags(I.FLAG_ACTIVITY_NEW_TASK))}
PackageInstaller.STATUS_SUCCESS,PackageInstaller.STATUS_FAILURE_ABORTED->aU.state=aB.hK
else ->aU.state=aB.Failed(bj.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
?.fB{"The install failed: $it"}?:"The install failed")}
if(aU.state!is aB.bN)File(bi.cacheDir,"update.apk").delete()}}
fun gW(n:Long)="%.1f MB".format(n/1048576.0)
@Cp fun fD(iK:iO,bl:Fn){ val F=LocalContext.current
val r=iK.iZ
val G=aU.state
w(bl,"${iK.brand} for Android"){ E(Fw,S6){ Tx("Version ${BuildConfig.VERSION_NAME}")
when{ !aU.enabled->Tx("In-app updates are disabled in debug builds.")
r==null->{ Tx(if(iK.jA)"Checking for updates…" else "Up to date")
TextButton(iK::bE,enabled=!iK.jA){Tx("Check again")}} else ->{ Tx("Update available: ${r.fF}")
Tx(gW(r.size))
when(G){ is aB.bF->{ LinearProgressIndicator({if(G.g>0)G.done.toFloat()/G.g else 0f},Fw)
Tx("Downloading…")}
aB.bN->Tx("Confirm installation in the system prompt.") else ->{ if(G is aB.Failed)Tx(G.why)
if(iK.jB)Button(iK::dH,Fw){Tx("Download and install")} else{
Tx("Allow ${iK.brand} to install updates first.")
Button({aU.dK(F)},Fw){Tx("Allow updates from ${iK.brand}")}}}}}}
var H by ms<S?>(null)
TextButton({ H=if(H==null)F.assets.open ("licenses/OFL-GoogleSansFlex.txt")
.bufferedReader().use{it.readText()}else null},H48){
Tx(if(H==null)"Font: Google Sans Flex (SIL Open Font License)" else "Hide font license")}
H?.fB{Tx(it)}}}}
class d7:WebViewClient(){ override fun shouldOverrideUrlLoading(view:WebView?,request:WebResourceRequest?)=true
override fun shouldInterceptRequest(bn:WebView?,bo:WebResourceRequest?):WebResourceResponse?{
val F=bo?.url?.scheme?.hP()?:return dT()
return if(F=="data"||F=="blob"||F=="about")null else dT()}
fun dT()=
WebResourceResponse("text/plain","utf-8",403,"Forbidden",emptyMap(),ByteArrayInputStream(ByteArray(0)))}
fun d8(F:WebView){ F.onPause()
F.stopLoading()
F.loadUrl("about:blank")
(F.parent as?ViewGroup)?.removeView(F)
F.destroy()}
fun d9(e:Ex)=when((e as?HE)?.code){ 404->"Artifact not found on server"
401->"Authentication required" else ->"Could not load artifact"}
@SuppressLint("SetJavaScriptEnabled")
@Cp fun dN(iK:iO,bp:ArtifactRef,bq:Fn){ val F=LocalContext.current
val G=LocalLifecycleOwner.current
var H by msk<S?>(bp.id,null)
var K by msk<S?>(bp.id,null)
var N by ms(false)
var O by ms<WebView?>(null)
fun P(){ O?.fB{ O=null
d8(it)}}
fun Q(){ P()
bq()}
y(bp.id){ H=null
K=null
try{ H=iK.dJ(bp)}catch(e:Ex){ if(e is CE)throw e
K=d9(e)}}
DisposableEffect(G){ val R=LifecycleEventObserver{_,R->N=R==Lifecycle.Event.ON_STOP
if(N)P()}
G.lifecycle.addObserver(R)
onDispose{ G.lifecycle.removeObserver(R)
P()}}
val R=bp.kind=="html"
val T=if(R)"text/html" else "image/svg+xml"
w(::Q,bp.title.ifEmpty{"Artifact"}){ val V=H
val W=K
Rw(Fw,v=CV){ Tx(if(bp.kind=="svg")"SVG" else "HTML")
Spacer(M.weight(1f))
if(V!=null)IconButton({ F.getSystemService(android.content.ClipboardManager::class.java)
?.setPrimaryClip(ClipData.newPlainText("artifact",V))
iK.tell("Copied artifact source",null)}){Icon(IC.copy,"Copy",M.sz(20),tint=OSV)}
IconButton({iK.cO(bp)}){Icon(IC.download,"Download",M.sz(20),tint=OSV)}
IconButton(::Q){Icon(IC.close,"Close",M.sz(20),tint=OS)}}
Box(Fw.ht(320),AC){ when{ W!=null->Tx(W,M)
V==null->Loader(36.dp,false)
!N->AndroidView(modifier=Fs,factory={j->WebView(j).apply{
layoutParams=ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
settings.apply{ allowFileAccess=false
allowContentAccess=false
domStorageEnabled=false
@Suppress("DEPRECATION")databaseEnabled=false
@Suppress("DEPRECATION")setGeolocationEnabled(false)
javaScriptEnabled=R
mixedContentMode=WebSettings.MIXED_CONTENT_NEVER_ALLOW}
webViewClient=d7()
loadDataWithBaseURL(null,V,T,"utf-8",null)
O=this}},onRelease={X->if(O===X)O=null
d8(X)})}}}}
@Cp fun bM(br:S,bs:S){ val F=bR.current
val G by produceState<Pair<B,IB?>>(false to null,br,F){ if(F!=null){ val G=F.dA(br,full=false)
value=(G==null)to G}}
val (H,K)=G
val N=bs.ifBlank{br.substringAfterLast('/')}
when{ K!=null->Image(K,N,M.maxW(320).maxH(260).clickable{F?.jI=br}, contentScale=ContentScale.Fit)
H->Box(H48.clickable{F?.bH("file://$br")},ACS){Tx(N)} else ->Box(M.sz(120),AC){Loader(24.dp,false)}
}}
@Cp fun dC(iK:iO,bt:Seimei.aZ,bu:Fn){ val F=LocalContext.current
val G=hZ()
val H=bt.start
y(bt.path,H){ if(H>1&&bt.lines.nn())
G.scrollToItem((H-4).coerceAtLeast(0).coerceAtMost(bt.lines.lastIndex))}
w(bu,bt.name){ Tx(bt.path,max=2,ov=EL)
Rw(M,S8){ FilledTonalButton({ F.getSystemService(android.content.ClipboardManager::class.java)
?.setPrimaryClip(ClipData.newPlainText("path",bt.path))
iK.tell("Copied path",null)}){Tx("Copy path")}
if(bt.error==null)FilledTonalButton({iK.bG(bt.path,bt.name)}){ Tx("Download")}}
if(bt.error!=null)Tx(bt.error) else{ LazyColumn(state=G,modifier=Fw.maxH(420)){ itemsIndexed(bt.lines){K,N->
Rw(Fw){ Tx((K+1).s(),M.wd(40))
Tx(N.ifEmpty{" "})}}}
if(bt.fI)Tx("Showing the first 512 KB. Use Download for the full file.")}}}
@Cp fun dM(iK:iO,bv:S,da:Fn){ var F by ms<IB?>(null)
y(bv){F=iK.dA(bv,full=true)}
val G="local:$bv"
Lightbox(F,da,onSave={iK.cN(bv)},saved=G in iK.jF,
saving=G in iK.jG,saveLabel="Save to Pictures")}