package com.hisamiowo.seimei
import android.app.Application
import android.net.*
import android.util.Log
import androidx.compose.runtime.*
import androidx.compose.ui.graphics.ImageBitmap
import androidx.lifecycle.*
import java.util.UUID
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import org.json.*
import org.json.JSONArray as A
import org.json.JSONObject as J
sealed interface Attachment{class Photo(val data:S,val preview:ImageBitmap,val gif:B=false):Attachment
class Doc(name:S,preview:ImageBitmap?=null,gif:B=false):Attachment{var name by dx(name)
var preview by dx(preview)
var gif by dx(gif)
var id by mutableStateOf<S?>(null)
var uploading by dx(true)
var job:Job?=null}}
class Pending(val cid:S,val text:S,val sending:Li<Attachment> =el(),val reply:ReplyTo?=null,
queued:B=false){var queued by dx(queued)
var failed by dx(false)
@Volatile internal var c6=false}
data class StreamPolicy(val bq:Long=40L,val br:Long=1500L,
val cx:Long=1000L,val capsRefreshMs:Long=10*60_000L,val dk:Long=60_000L,
val d9:B=true,val maxChatEvents:I=Int.MAX_VALUE,val c0:B=false)
private const val a2=Store.PAGE_KEEP*3/2
private const val ae=200
fun ms()=System.currentTimeMillis()
class Page(val kind:S,id:S){var id by dx(id)
val key="$kind:$id"
val state=i0()
var row by state.row
var items by state.items
var ask by state.ask
var live by state.live
var reach by state.reach
var via by state.via
var note by state.note
var draft by state.draft
var files by state.files
var details by state.details
var stopping by state.stopping
var metrics by state.metrics
val sent get()=state.sent
val chatKey get()=(if(kind==i8)"w:" else if(kind==i9)"t:" else "s:")+id
var chat=Chat()
internal set
var raw:Li<J> =el()
internal set
var last=0L
internal set
internal var next:Long?=null
internal var et=0L
internal var c5:Job?=null
internal var save:Job?=null
internal var cv=false
internal val ff=Channel<U>(Channel.CONFLATED)
var au=0
val aw=HashMap<S,I>()
fun reset(){state.reset()
raw=el()
last=0L
next=null
et=0L
au=0
aw.clear()
chat=Chat()}
fun al(l:Li<J>){aw.clear()
l.forEachIndexed{i,e->e.opt(ie)?.s()?.let{aw[it]=i}}}
fun aq(l:Li<J>){raw=l.takeLast(Store.PAGE_KEEP)
al(raw)
chat=Chat().also{c->raw.forEach(c::add)}
au=raw.size}
fun an(added:Li<J>,reset:B=false):B{
for(e in if(reset)raw else added)if(e.str(ir)==iy&&e.str("from_worker").em()&&
sent.ne()){val cid=e.str("cid")
val txt=e.str(ia)
val hit=(if(cid.ne())sent.firstOrNull{it.cid==cid}else null)
?:if(txt.ne())sent.firstOrNull{it.text==txt}
else if((e.oa("files")?.length()?:0)>0)sent.firstOrNull{it.sending.ne()}else null
if(hit!=null)sent.remove(hit)}
for(e in added)if(e.opt(ie) is Number)last=maxOf(last,e.getLong(ie))
items=chat.items.toList()
return true}
fun take(evs:Li<J>,reset:B):B{if(reset){
last=0L
et=0L
aq(evs)
return an(evs,reset=true)}
if(evs.em())return false
if(aw.em()&&raw.ne())al(raw)
val m=raw.toMutableList()
val f=Al<J>()
var r=false
for(e in evs){val id=e.opt(ie)?.s()
val p=id?.let(aw::get)
if(p!=null&&p<m.size){val q=m[p]
if(e.str(ia)!=q.str(ia)||e.str(j4)!=q.str(j4)||e.str("command")!=q.str("command")){m[p]=e
r=true}}else{if(id!=null)aw[id]=m.size
m.add(e)
f.add(e)}}
if(f.em()&&!r)return false
val ooo=kind!=ib&&f.any{it.opt(ie) is Number&&it.getLong(ie)<last}
if(ooo)aq(m.sortedBy{if(it.opt(ie) is Number)it.getLong(ie)else Long.MAX_VALUE})
else if(r||au+f.size>a2)aq(m)
else{raw=if(m.size>Store.PAGE_KEEP)m.takeLast(Store.PAGE_KEEP).also(::al)else m
f.forEach(chat::add)
au+=f.size}
return an(f)}}
abstract class BaseSeimeiModel<P:BasePrefs>(app:Application,val prefs:P):AndroidViewModel(app),Dictation.Host{
val store=Store(app.noBackupFilesDir)
val av=viewModelScope.async(Dispatchers.IO){if(prefs.device!=null)store.read(Store.CHAT)else null}
override var api=Api(prefs.server)
set
override val scope get()=viewModelScope
val e5=hu()
val b9=hy().apply{draft.value=prefs.draft}
val agents=hx().apply{seen.value=try{J(prefs.seen)}catch(_:JSONException){J()}}
val bi=hv().apply{usageHarness.value=prefs.usageHarness}
val bd=hw().apply{theme.value=prefs.theme
customTheme.value=prefs.customTheme
brand.value=prefs.brand
themeMode.value=prefs.themeMode
accent.value=prefs.accent
flavor.value=prefs.flavor}
var theme by bd.theme
var customTheme by bd.customTheme
var brand by bd.brand
var themeMode by bd.themeMode
var accent by bd.accent
var flavor by bd.flavor
var online by e5.online
var connected by e5.connected
var busy by e5.busy
var harness by e5.harness
var live by e5.live
var liveLane by e5.liveLane
var bu by e5.bu
var awaySince by e5.awaySince
var items by b9.items
var trail by b9.trail
var waiting by b9.waiting
val pending=b9.pending
var sent by b9.sent
var draft by b9.draft
var unread by b9.unread
var focus by b9.focus
var replyTo by b9.replyTo
var lane by b9.lane
var lifted by b9.lifted
var workers by agents.workers
var sessions by agents.sessions
var threads by agents.threads
var threadsArchived by agents.threadsArchived
var allThreads by agents.allThreads
var seen by agents.seen
var allWorkers by agents.allWorkers
var usage by bi.usage
var cost by bi.cost
var costRefreshing by bi.costRefreshing
var usageToday by bi.usageToday
var usageHarness by bi.usageHarness
var lastCwd by dx("")
var watches by mutableStateOf<Li<J>>(el())
var panels by mutableStateOf<Li<hs>>(el())
var gallery by mutableStateOf<Li<J>?>(null)
var page by mutableStateOf<Page?>(null)
var snack by mutableStateOf<S?>(null)
val dictation=Dictation(this)
var asrOn by dx(false)
var ey by dx("transcribe")
override val bj get()=ey=="voice_note"
var voiceOn by dx(false)
var voiceSpeed by dx(prefs.voiceSpeed)
var events=Al<J>()
var chat=Chat()
var ce=Chat(lane="t")
var bo=0L
var stream:Job?=null
var foreground=false
var d1=false
var ay=false
var ah=false
var b3=false
val b0=viewModelScope.async(Dispatchers.IO){if(prefs.device!=null)store.read(Store.du)else null}
val cm:ConnectivityManager?=runCatching{app.getSystemService(ConnectivityManager::class.java)}.getOrNull()
@Volatile var network:Network?=null
@Volatile var e8=false
val b6=object:ConnectivityManager.NetworkCallback(){
override fun onAvailable(n:Network){jl{b4(n)}}
override fun onLost(n:Network){jl{if(n==network)b4(null)}}}
init{b3=runCatching{cm?.registerDefaultNetworkCallback(b6)
cm!=null}.getOrDefault(false)}
override fun onCleared(){if(b3)runCatching{cm?.unregisterNetworkCallback(b6)}
super.onCleared()}
fun b4(n:Network?){val first=!e8
e8=true
if(n==network)return
network=n
runCatching{Log.i("seimei","route "+(n?.let{da(cm?.getNetworkCapabilities(it))}?:"none"))}
if(first)return
api.cy()
if(n!=null&&activeTransport&&isReady){connect()
wakePage()}}
var c9:Job?=null
var be=false
var bl:Job?=null
var cw=0L
var opening=0
var b7:S?=null
val az=Al<J>()
val ax=StringBuilder()
var at="c"
var b1=0L
var b5:Job?=null
var ac=0L
var ar=0L
var am=0L
abstract val isReady:B
abstract val clientName:S
open val policy=StreamPolicy()
open val activeTransport:B get()=foreground
open val bp:B get()=!e8||network!=null
abstract fun currentView():S
open fun asrScreen():S=if(page!=null)"agents" else "chat"
open fun onPresenceView(view:S){}
open fun onBrandChanged(brand:S){}
open fun onServerThemeChanged(){}
open fun onSpeedChanged(speed:D){}
open fun onConnectStart(scope:CoroutineScope,began:Long):Job?=null
open suspend fun prepareStream(freshAuth:B){}
open fun onStreamError(e:Exception):B?=null
open fun onStreamDisconnected(wasOnline:B,began:Long){}
open fun onStreamOpen(){}
open suspend fun onBeforeRestore(){}
open fun onHistoryMeta(r:J){}
open fun onHistoryLoaded()=rebuild()
open fun onChatReset(){}
open fun onChatTrimmed(firstKeptId:Long){}
open fun onChatEvent(ev:J){}
open fun onExtraStreamEvent(type:S,ev:J){}
open fun onWorkersTaken(){}
open fun onThreadsTaken(moved:B){}
open fun onThreadViewed(pg:Page){}
open fun onPageClosed(){}
fun jl(b:suspend CoroutineScope.()->U)=viewModelScope.launch{b()}
fun ji(b:suspend CoroutineScope.()->U)=viewModelScope.launch(Dispatchers.IO+NonCancellable){b()}
fun launchIo(block:suspend()->U){jl{try{block()}catch(_:IO){}}}
fun throttledCost(force:B=false,block:suspend()->U){val now=ms()
if((!force&&now-cw<15_000)||costRefreshing)return
cw=now
costRefreshing=true
jl{try{block()}catch(_:IO){}finally{costRefreshing=false}}}
fun applyBrand(raw:S?){normalizeBrand(raw).takeIf{it!=brand}?.let{
brand=it
prefs.brand=it
onBrandChanged(it)}}
fun setServerTheme(raw:J?){val enc=raw?.s()
if(enc!=prefs.bh){prefs.bh=enc
customTheme=prefs.customTheme
theme=prefs.theme
onServerThemeChanged()}}
fun wakePage(){val pg=page?.takeIf{it.kind==ib}?:return
if(pg.c5?.isActive!=true)pg.c5=jl{co(pg)}
pg.ff.trySend(U)}
fun suspendTransport(){eg()
c4()
d0(now=true)
page?.let{it.c5?.cancel()
it.c5=null
bt(it,now=true)}
stream?.cancel()
stream=null
api.closeStream()
online=false}
fun connect(){if(!activeTransport)return
stream?.cancel()
val began=ms()
online=false
stream=jl{val gz=onConnectStart(this,began)
var wait=1000L
var fresh=false
while(isActive&&activeTransport){if(!bp)return@launch
val ch=Channel<J>(Channel.UNLIMITED)
val gd=launch{for(first in ch){
var d=ao(first,deferPublish=true)
while(true){val next=ch.tryReceive().getOrNull()?:break
if(ao(next,deferPublish=true))d=true}
if(d)publish()}}
var err:Exception?=null
try{prepareStream(fresh)
fresh=false
restore()
if(events.em())cr()else if(!ay)fy()
api.stream(bo,onOpen={ch.trySend(h3)}){ch.trySend(it)}}catch(e:CancellationException){ch.close()
throw e}catch(e:Exception){err=e}
ch.close()
gd.join()
if(err!=null)when(onStreamError(err)){false->return@launch
true->fresh=true
null->if(err !is IO&&err !is JSONException)throw err}
if(!isActive||!activeTransport||!bp)break
val wasOnline=online
if(wasOnline)wait=1000L
online=false
gz?.cancel()
onStreamDisconnected(wasOnline,began)
delay(if(policy.d9)(wait*(0.8+Math.random()*0.4)).toLong()else wait)
wait=(wait*2).coerceAtMost(policy.dk)}}}
fun a1(r:J){ay=true
if(r.has(ij))applyBrand(r.os(ij))
setServerTheme(r.oj("theme"))
onHistoryMeta(r)}
fun a0(r:J){r.oj(iz)?.let(::ak)
a8(r.oa("workers").objects())
r.oj("threads")?.let(::a7)
r.oa("panels")?.let(::aa)}
suspend fun cr(){val r=api.get("api/history?limit=200")
a1(r)
val evs=r.getJSONArray(ix)
events=ArrayList(List(evs.length()){evs.getJSONObject(it)})
bo=r.getLong("last")
a0(r)
val eh=events.map{it.str("cid")}.toSet()
if(pending.removeAll{it.cid in eh})b2()
onHistoryLoaded()
be=true
d0()}
suspend fun restore(){if(d1)return
d1=true
onBeforeRestore()
val c=av.await()
if(c!=null&&events.em()){c.oa(ix).objects().takeIf{it.ne()}?.let{
events=ArrayList(it)
bo=events.last().ol(ie)
onHistoryLoaded()}}
val h2=b0.await()?.oa("items")?.objects().orEmpty()
if(h2.ne()){val eh=events.mapTo(HashSet()){it.str("cid")}
val have=pending.mapTo(HashSet()){it.cid}
var dropped=false
for(o in h2){val cid=o.str("cid")
val text=o.str(ia)
if(cid.em()||text.em()||cid in eh){dropped=true
continue}
if(cid !in have){
val reply=o.oj("reply")?.let{ReplyTo(it.ol(ie),it.str(ia),it.str("lane").ifEmpty{"c"})}
pending.add(Pending(cid,text,el(),reply,queued=true))}}
if(dropped)b2()}}
suspend fun fy(){val r=api.get("api/history?limit=0")
a1(r)
val last=r.getLong("last")
if(last<bo||last-bo>Store.CHAT_KEEP)return cr()
a0(r)}
fun a3(c8:Long,now:B,snapshot:()->(()->U)?):Job?=
if(now)snapshot()?.let{w->ji{w()}}
else jl{delay(c8)
val w=snapshot()?:return@launch
withContext(Dispatchers.IO+NonCancellable){w()}}
fun d0(now:B=false){if(!be||events.em()||prefs.device==null)return
c9?.cancel()
val c8=if(busy)maxOf(policy.br,5_000L)else policy.br
c9=a3(c8,now){if(!be||events.em()||prefs.device==null)return@a3 null
be=false
val snap=events.takeLast(Store.CHAT_KEEP)
return@a3{store.write(Store.CHAT,J().put(ix,Store.tail(snap,Store.CHAT_KEEP)).s())}}}
fun bt(pg:Page,now:B=false){if(!pg.cv||pg.id.em())return
pg.save?.cancel()
pg.save=a3(policy.cx,now){if(!pg.cv||pg.id.em())return@a3 null
pg.cv=false
val raw=ArrayList(pg.raw)
val last=pg.last
val row=pg.row
val next=pg.next
val key=Store.pageKey(pg.kind,pg.id)
return@a3{store.write(key,J().put(ix,A(raw)).put("last",last).put("row",row)
.put("shape",Store.SESSION_SHAPE).apply{next?.let{put("next",it)}}.s())}}}
fun resetChatState(){d1=true
ay=false
c9?.cancel()
be=false
clearLive()
page?.c5?.cancel()
page?.save?.cancel()
page=null
opening++
events=ArrayList()
bo=0
b9.reset()
onChatReset()
rebuild()}
fun rebuild(){val asks=Asks()
chat=Chat(b1=asks)
ce=Chat(lane="t",b1=asks)
events.forEach(::route)
publish()}
fun route(ev:J){if(ev.inTraj()){
ce.add(ev)
chat.fold(ev)}else chat.add(ev)}
fun publish(){items=chat.items.toList()
trail=ce.items.toList()
waiting=chat.waiting}
fun clearLive(){b5?.cancel()
b5=null
ax.setLength(0)
b1=0L
bu=0L
if(live.ne())live=""}
fun liveInsertIndex(lane:S):I=if(lane=="c")chat.liveInsertIndex(bu,pending.ne())else -1
fun c4(){b5?.cancel()
b5=null
if(ax.em())return
if(live.em()){liveLane=at
bu=b1}
live+=ax.s()
ax.setLength(0)
ac=ms()}
fun ad(ev:J){val text=ev.str(ia)
if(text.em())return
if(live.em()&&ax.em()){at=if(ev.str("lane")=="t")"t" else "c"
b1=ev.ol("re")}
ax.append(text)
val elapsed=ms()-ac
if(elapsed>=policy.bq)c4()
else if(b5?.isActive!=true)b5=jl{delay(policy.bq-elapsed)
c4()}}
fun ak(ev:J){connected=ev.ob("connected")
busy=ev.ob("busy")
harness=ev.os("harness")
if(!busy)clearLive()}
val ag:Map<S,(J)->U> =mapOf("reset" to{events=ArrayList()
bo=0L
clearLive()
c9?.cancel()
be=false
ji{store.drop(Store.CHAT)}
onChatReset()
rebuild()},iz to ::ak,"delta" to ::ad,"w" to ::a9,"threads" to ::a7,
"workers" to{a8(it.oa("list").objects())},
"sessions" to{a5(it.oa("list").objects())},
"s" to{cq(it.ol("pid").s())},"usage" to{usage=it},
"panels" to{aa(it.oa("panels"))})
fun ao(ev:J,deferPublish:B=false):B{if(ev===h3){
online=true
presence()
bc()
val now=ms()
if(now-ar>policy.capsRefreshMs)af()
if(now-am>policy.capsRefreshMs)ab("api/voice",{voiceOn=it},{am=it})
a4()
onStreamOpen()
return false}
val type=ev.str(ir)
if(ev.has(ie)){val id=ev.getLong(ie)
if(id<=bo)return false
bo=id
if(type==ig)clearLive()
if(type==iy&&ev.str("cid").ne()&&pending.removeAll{it.cid==ev.str("cid")})b2()
events.add(ev)
be=true
val en=events.size>policy.maxChatEvents
if(en){events=ArrayList(events.takeLast(Store.CHAT_KEEP))
onChatTrimmed(events.firstOrNull()?.ol(ie,0L)?:0L)
rebuild()}else{route(ev)
if(!deferPublish)publish()}
onChatEvent(ev)
d0()
return !en}
ag[type]?.invoke(ev)?:onExtraStreamEvent(type,ev)
return false}
fun a8(list:Li<J>){workers=list
page?.takeIf{it.kind==i8}?.let{pg->list.firstOrNull{it.str(ie)==pg.id}?.let{pg.row=pg.row.merged(it)}}
onWorkersTaken()}
fun a7(l:J){threads=l.oa("list").objects()
val moved=l.oi("archived")!=threadsArchived
threadsArchived=l.oi("archived")
page?.takeIf{it.kind==i9&&it.id.ne()}?.let{pg->
threads.firstOrNull{it.str(ie)==pg.id}?.let{pg.row=pg.row.merged(it)}}
onThreadsTaken(moved)}
fun a5(list:Li<J>){if(list.any{
val id=it.str(ii)
id.ne()&&!seen.has(id)}){val s=J().apply{seen.keys().forEach{put(it,seen.get(it))}}
for(x in list){val id=x.str(ii)
if(id.ne()&&!s.has(id))s.put(id,if(x.str("status")=="busy")0.0 else x.od("active",0.0))}
if(s.length()>ae){val fj=J()
for((k,v)in s.keys().asSequence().map{it to s.od(it,0.0)}.sortedByDescending{it.second}
.take(ae))fj.put(k,v)
aj(fj)}else aj(s)}
sessions=list
page?.takeIf{it.kind==ib}?.let{pg->
list.firstOrNull{it.ol("pid").s()==pg.id}?.let{pg.row=pg.row.merged(it)}}}
fun aj(s:J){seen=s
prefs.seen=s.s()}
fun markPageDirty(pg:Page){pg.cv=true}
fun stopPagePoll(){page?.let{
it.c5?.cancel()
it.c5=null}}
fun cq(id:S){page?.takeIf{it.kind==ib&&it.id==id}?.ff?.trySend(U)}
suspend fun c7(id:S,from:Long?,prevSid:S,dropOnReset:B):J{
var r=api.get(if(from!=null)"api/sessions/$id?from=$from" else "api/sessions/$id")
val es=r.getJSONObject(ib).str(ii)
val e7=from!=null&&prevSid.ne()&&es.ne()&&es!=prevSid
val gb=from!=null&&r.opt("next") is Number&&r.getLong("next")<from
if((e7||gb)&&!r.ob("reset")){
if(dropOnReset)withContext(Dispatchers.IO){store.drop(Store.pageKey(ib,id))}
r=api.get("api/sessions/$id").put("reset",true)}
return r}
fun openPage(kind:S,id:S){val tk=++
opening
b7=null
az.clear()
page?.c5?.cancel()
fun eb()=when(kind){i8->workers.firstOrNull{it.str(ie)==id}
i9->threads.firstOrNull{it.str(ie)==id}?:allThreads?.firstOrNull{it.str(ie)==id}
else->sessions.firstOrNull{it.ol("pid").s()==id}}?:J()
val pl=if(kind==i8)workers else if(kind==i9)threads else null
val ft=if(policy.c0)Page(kind,id).also{it.row=eb()
page=it}else null
if(ft==null&&(kind==i8||kind==i9))b7=id
jl{val kept=withContext(Dispatchers.IO){store.read(Store.pageKey(kind,id))}
?.takeIf{kind!=ib||it.oi("shape")==Store.SESSION_SHAPE}
if(tk!=opening)return@launch
var ca:Page?=null
if(kept!=null){val pg=ft?:Page(kind,id)
if(pg.raw.em()){pg.take(kept.oa(ix).objects(),reset=true)
pg.last=kept.ol("last")
if(kept.has("next")&&!kept.isNull("next"))pg.next=kept.getLong("next")
pg.row=(kept.oj("row")?:J()).merged(eb())
ca=pg}
if(ft==null){val g8=if(b7==id)ArrayList(az)else el()
b7=null
az.clear()
if(g8.ne())pg.take(g8,reset=false)
page=pg
presence()}}
var ap=ca?:ft
try{val r=if(kind==ib)
c7(id,ca?.next,ca?.row?.str(ii).orEmpty(),dropOnReset=false)
else api.get("api/${kind}s/$id"+if(ca!=null&&ca.last>0)"?after=${ca.last}" else "")
if(tk!=opening)return@launch
val bf=if(b7==id)ArrayList(az)else el()
b7=null
az.clear()
val pg=ap?:Page(kind,id)
ap=pg
val cl=if(kind==i8)workers else if(kind==i9)threads else null
val fl=eb()
val pn=pg.next
val pr=pg.row.s()
val lb=if(ft!=null&&ca==null&&!r.ob("reset")&&(kind==i8||kind==i9))
pg.raw else el()
var ch=pg.take(r.getJSONArray(ix).objects(),reset=ca==null||r.ob("reset"))
if(lb.ne()){val nw=lb.filter{it.opt(ie) is Number&&it.getLong(ie)>pg.last}
if(nw.ne()&&pg.take(nw,reset=false))ch=true}
if(bf.ne()&&pg.take(bf,reset=false))ch=true
when(kind){i8,i9->{
val fe=r.getJSONObject(kind)
pg.row=if(pl!=null&&cl!==pl&&fl.length()>0)pg.row.merged(fe).merged(fl)else pg.row.merged(fl).merged(fe)}
else->{pg.row=pg.row.merged(fl)
a6(pg,r)}}
if(page!==pg){page=pg
presence()}
if(ca==null||ch||pg.next!=pn||pg.row.s()!=pr){pg.cv=true
bt(pg)}
if(kind==i9)onThreadViewed(pg)}catch(e:HttpError){
if(ft!=null)ft.note=if(e.code==404)"Removed from server." else "Request failed (HTTP ${e.code})."
else if(ca==null)snack=iq else if(e.code==404)ca.note="Removed from server. Showing cached copy."
}catch(_:IO){if(ft!=null)ft.note=iq
else snack=if(ca==null)iq else "Offline. Showing cached copy."}finally{if(tk==opening&&b7==id){
b7=null
az.clear()}
if(activeTransport&&kind==ib&&tk==opening&&ap!=null&&page===ap&&ap.c5?.isActive!=true)
ap.c5=jl{co(ap)}}}}
fun a6(pg:Page,r:J){if(r.opt("next") is Number)pg.next=r.getLong("next")
val mr=pg.row.merged(r.getJSONObject(ib))
if(mr.s()!=pg.row.s())pg.row=mr
pg.reach=r.str("reach").ifEmpty{null}
pg.via=r.str("via").ifEmpty{null}
val ask=r.oj("ask")
if(ask?.s()!=pg.ask?.s())pg.ask=ask
val lo=r.oj("doing")?.let{d->
J(d.s()).put("output",r.oj("live")?.oa("output")?:A())}
if(lo?.s()!=pg.live?.s())pg.live=lo
val id=pg.row.str(ii)
val active=pg.row.od("active",0.0)
if(id.ne()&&seen.od(id,-1.0)!=active)aj(J(seen.s()).put(id,active))}
suspend fun co(pg:Page){while(activeTransport){
if(!bp){pg.ff.receive()
continue}
withTimeoutOrNull(if(online)15_000L else 30_000L){pg.ff.receive()}
if(!activeTransport||!isReady)break
if(!bp)continue
try{val r=c7(pg.id,pg.next,pg.row.str(ii),dropOnReset=true)
if(page!==pg)return
val pn=pg.next
val pr=pg.row.s()
val ch=pg.take(r.getJSONArray(ix).objects(),r.ob("reset"))
a6(pg,r)
if(ch||pg.next!=pn||pg.row.s()!=pr){pg.cv=true
bt(pg)}}catch(e:HttpError){if(e.code==404){
pg.reach="The session has ended"
return}}catch(_:IO){}}}
fun bc(after:Long?=null){if(page?.kind==ib)return wakePage()
val pg=page?.takeIf{(it.kind==i8||it.kind==i9)&&it.id.ne()}?:return
val pl=if(pg.kind==i8)workers else threads
launchIo{val r=api.get("api/${pg.kind}s/${pg.id}?after=${after?:pg.last}")
if(page!==pg)return@launchIo
val pr=pg.row.s()
val ch=pg.take(r.getJSONArray(ix).objects(),reset=r.ob("reset"))
val cl=if(pg.kind==i8)workers else threads
val lr=cl.firstOrNull{it.str(ie)==pg.id}
val fe=r.getJSONObject(pg.kind)
pg.row=if(cl!==pl&&lr!=null)pg.row.merged(fe).merged(lr)else (lr?.let{pg.row.merged(it)}?:pg.row).merged(fe)
if(ch||pg.row.s()!=pr){pg.cv=true
bt(pg)}
if(pg.kind==i9)onThreadViewed(pg)}}
fun a9(ev:J){val gp=ev.str(i8)
val e=ev.oj("ev")?:return
if(b7==gp){az.add(e)
return}
val pg=page?.takeIf{(it.kind==i8||it.kind==i9)&&it.id==gp}?:return
val ge=pg.last
val id=if(e.opt(ie) is Number)e.getLong(ie)else null
val gi=id!=null&&ge>0&&id>ge+1&&pg.et!=id
if(pg.take(listOf(e),reset=false)){pg.cv=true
bt(pg)}
if(pg.kind==i9)onThreadViewed(pg)
if(gi){pg.et=id
bc(ge)}}
fun closePage(){opening++
b7=null
az.clear()
page?.c5?.cancel()
page=null
onPageClosed()}
fun pageSend(){val pg=page?:return
val text=pg.draft.trim()
val files=pg.files
if(text.em()&&files.em())return
dictation.sent(pg.chatKey,text)
pg.draft=""
pg.files=el()
val ask=pg.ask
val shown=if(pg.kind!=ib||ask?.ob("answerable")!=true)
Pending(UUID.randomUUID().s().take(12),text.ifEmpty{files.joinToString(", "){it.name}},
if(text.em())files else el()).also{pg.sent.add(it)}else null
jl{try{
files.forEach{it.job?.join()}
val ready=files.mapNotNull{it.id}
if(files.any{it.id==null}||(text.em()&&ready.em())){shown?.let{pg.sent.remove(it)}
if(pg.draft.em()&&text.ne())pg.draft=text
pg.files=files.filter{it.id!=null}+pg.files
pg.note="Couldn't upload the attachment"
return@launch}
val body=J().put(ia,text).put("files",A(ready))
if(shown!=null&&(pg.kind==i8||pg.kind==i9))body.put("cid",shown.cid)
when{pg.kind==i8->{
api.post("api/workers/${pg.id}/send",body)
if(!online)bc()}
pg.kind==i9&&pg.id.em()->{pg.row.oj("quote")?.let{body.put("quote",it.ol(ie))}
val row=api.post("api/threads",body).getJSONObject(i9)
pg.id=row.str(ie)
pg.row=pg.row.merged(row)
bc()}
pg.kind==i9->{api.post("api/threads/${pg.id}/send",body)
if(!online)bc()}
ask!=null&&ask.ob("answerable")->{
api.post("api/sessions/${pg.id}/answer",body.put(j3,ask.str(j3)))
ai(pg)}else->{val r=api.post("api/sessions/${pg.id}/send",body)
if(r.ob("held"))snack=r.str("note").ifEmpty{"Waiting for confirmation in session."}
else if(r.str("via")=="seimei")snack="Relayed via $brand."
ai(pg)}}
pg.note=null
if(shown!=null&&pg.kind!=ib)jl{delay(800)
if(page===pg&&shown in pg.sent)bc()}}catch(e:IO){shown?.let{pg.sent.remove(it)}
if(pg.draft.em())pg.draft=text
pg.files=files.filter{it.id!=null}+pg.files
pg.note=errorOf(e)}}}
fun pageAnswer(n:I,onDone:(B)->U){val pg=page?:return
val ask=pg.ask?:return
jl{try{
api.post("api/sessions/${pg.id}/answer",J().put(j3,ask.str(j3)).put("option",n))
pg.note=null
ai(pg)
onDone(true)}catch(e:IO){pg.note=errorOf(e)
onDone(false)}}}
fun ai(pg:Page)=jl{delay(500).also{if(page===pg)pg.ff.trySend(U)}}
fun workerStop(id:S,kind:S=i8,onFail:()->U={}){jl{
try{api.post("api/${kind}s/$id/stop")
if(kind==ib)cq(id)}catch(e:IO){snack=errorOf(e)
onFail()}}}
fun workerStop(pg:Page)=workerStop(pg.id,pg.kind)
fun loadThreads()=launchIo{val r=api.get("api/threads")
allThreads=r.oa("threads").objects()
lastCwd=r.str("cwd").ifEmpty{lastCwd}}
fun aa(arr:A?){panels=parsePanels(arr)
panels.firstOrNull{it.id=="watches"}?.let{watches=watchesFromPanel(it)}}
fun loadWatches()=launchIo{try{
api.get("api/panels").oa("panels")?.let{aa(it)
return@launchIo}}catch(_:HttpError){}
watches=api.get("api/watches").oa("watches").objects()}
fun loadGallery()=launchIo{gallery=api.get("api/gallery").oa("items").objects()}
fun presence(){val view=currentView()
onPresenceView(view)
if(!foreground||!online)return
jl{try{api.post("api/presence",J().put("view",view))}
catch(_:IO){}catch(_:JSONException){}}}
fun edit(text:S){draft=text
bl?.cancel()
if(text.em()){bl=null
prefs.draft=""
return}
bl=jl{delay(500).also{prefs.draft=draft}}}
fun eg(){bl?.cancel()
bl=null
prefs.draft=draft}
fun af(){jl{
try{val r=api.get("api/asr")
asrOn=r.ob("enabled")
ey=r.os("mode","transcribe")
ar=ms()}catch(_:IO){}catch(_:JSONException){asrOn=false}}}
fun ab(path:S,set:(B)->U,stamp:(Long)->U){jl{
try{set(api.get(path).ob("enabled"))
stamp(ms())}catch(_:IO){}catch(_:JSONException){set(false)}}}
fun nextSpeed(){val v=Voice.nextSpeed(voiceSpeed)
prefs.voiceSpeed=v
voiceSpeed=v
onSpeedChanged(v)}
fun asrHint(chat:S,text:S):J=J().put("client",clientName).put("chat",chat)
.put("screen",asrScreen()).put("draft",text.takeLast(2000))
fun b2(){if(prefs.device==null)return
val arr=A()
for(p in pending)if((p.queued||p.failed)&&p.sending.em()&&p.text.ne()){
val o=J().put("cid",p.cid).put(ia,p.text)
p.reply?.let{r->o.put("reply",J().put(ie,r.id).put(ia,r.text).put("lane",r.lane))}
arr.put(o)}
ji{
if(arr.length()>0)store.write(Store.du,J().put("items",arr).s())else store.drop(Store.du)}}
fun sendChat(sending:Li<Attachment> =el(),reply:ReplyTo?=null,beforeSend:()->U={}){
val text=draft.trim()
if(text.em()&&sending.em())return
if(!online&&sending.ne()){snack="You're offline. Draft saved."
return}
dictation.sent("chat",text)
edit("")
beforeSend()
val p=Pending(UUID.randomUUID().s().take(12),text,sending,reply,queued=!online)
if(!online){pending.add(p)
sent++
b2()
}else ew(p)}
fun dropPending(p:Pending){if(pending.remove(p))b2()}
fun retry(p:Pending){pending.remove(p)
b2()
ew(Pending(p.cid,p.text,p.sending.filter{it !is Attachment.Doc||it.id!=null},p.reply))}
fun a4(){if(ah||!online)return
val gq=pending.filter{!it.c6&&(it.queued||it.failed)&&it.sending.none{a->a is Attachment.Doc&&a.id==null}}
if(gq.em())return
ah=true
jl{try{
for(p in gq){if(!online)break
if(p !in pending||p.c6)continue
p.queued=false
p.failed=false
if(!cn(p))break}}finally{ah=false}}}
fun ew(p:Pending){pending.add(p)
sent++
jl{cn(p)}}
suspend fun cn(p:Pending):B{p.c6=true
val gj=p.sending.filterIsInstance<Attachment.Doc>()
return try{gj.forEach{it.job?.join()}
if(gj.any{it.id==null})throw IO("upload failed")
val imgs=A().apply{p.sending.filterIsInstance<Attachment.Photo>().forEach{put(J().put("data",it.data))}}
api.post("api/send",J().put(ia,p.text).put("cid",p.cid).put("images",imgs)
.put("files",A(gj.map{it.id})).apply{p.reply?.let{put("reply",it.id)}})
b2()
true}catch(_:IO){if(p in pending){
p.failed=true
b2()}
false}finally{p.c6=false}}
fun decide(aid:S,approve:B,option:S?=null,note:S?=null,landed:(B)->U={},retryOnFail:B=true,onFail:()->U){
jl{try{
api.post("api/approvals/$aid",J().put("decision",if(approve)"approve" else "deny").apply{
option?.let{put("option",it)}
if(!note.isNullOrEmpty())put("note",note)})
landed(true)}catch(e:IO){if(e is HttpError&&e.code==409)return@launch
landed(false)
onFail()
if(retryOnFail)tell("Couldn't send your answer"){decide(aid,approve,option,note,landed,true,onFail)}
else snack="Couldn't send your answer"}}}
fun decide(a:Item.Approval,approve:B,onFail:()->U)=
decide(a.aid,approve,if(a.options.em())null else if(approve)"once" else "deny",retryOnFail=false,onFail=onFail)
companion object{val h3=J()}}
