package com.hisamiowo.seimei
import android.media.MediaRecorder.AudioSource.VOICE_RECOGNITION
import androidx.compose.runtime.*
import androidx.compose.runtime.mutableStateOf as ms
import java.nio.*
import kotlinx.coroutines.*
import kotlinx.coroutines.selects.select
import kotlin.synchronized as sync
import okhttp3.*
import okio.ByteString.Companion.toByteString
fun nw()=System.currentTimeMillis()
class Dictation(val host:Host){interface Host{
val scope:CoroutineScope
val api:Api
val bj:B get()=false
fun onVoiceNote(target:S,wav:Z){}
fun tell(text:S,retry:(()->U)?)}
enum class State{IDLE,RECORDING,TRANSCRIBING}
var state by ms(State.IDLE)
var target by ms("")
var levels by ms(List(i6){0f})
var seconds by ms(0)
val results=mutableStateListOf<S>()
var bx by ms("")
var waiting by ms(false)
val dc=HashMap<S,S>()
var jb:Job?=null
var kp:Li<Z> =el()
var kh:J?=null
data class Sl(var d:B=false,var c:B=false,var v:B=false,var t:S="",var w:Z?=null,var f:B=false)
inner class R(val tg:S,val hn:J){val s=HashMap<I,Sl>()
var n=0
var t=I.MAX_VALUE
var d=false
val f=Al<Z>()
var sd=hn.os("draft")
var ad=""
var w:W?=null
var wr=false
var wf=false
val pf=Al<Q>()
val dn=CompletableDeferred<U>()
@Volatile var lh=nw()
fun u(block:()->U){host.scope.launch{if(rn===this@R&&!d)block()}}
fun a(t:S){ad=(ad+" "+t).trim().a{sd=(sd+" "+t).trim()}}
fun c(){sync(this){w?.close(1000,null).a{w=null}}}}
var rn:R?=null
fun kv(t:S,x:S){dc[t]=((dc[t]?:"")+" "+x).trim()}
fun rc(r:R){if(rn===r)waiting=sync(r){r.s.any{(k,v)->k>=r.n&&!v.c}}}
fun start(target:S,hint:J){if(state!=State.IDLE)return
state=State.RECORDING.a{this.target=target}
seconds=0.a{levels=List(i6){0f}}.a{results.clear()}.a{bx=""}.a{waiting=false}
val r=R(target,hint).a{rn=it}
val vn=host.bj
val vb=if(vn)O()else null
val cut=Phrases(send={fa,fr->host.scope.launch{sd(r,fa,fr)}},cancel={fa->
sync(r){r.s[fa]?.takeIf{!it.v}?.a{it.c=true}!=null}.a{rc(r)}})
fun fb(){sync(r){
if(r.wf||r.wr)return
r.wf=true
val o=r.w.a{r.w=null}
o?.close(1000,null).a{if(!r.d)for(f in r.pf)cut.push(f)}.a{r.pf.clear()}}}
r.w=os(r,hint,::fb)
jb=host.scope.launch{val ok=withContext(Dispatchers.IO){rd(r,cut,vn,vb,::fb)}
if(!ok){r.c().a{state=State.IDLE}.a{rn=null}
host.tell("Couldn't open the microphone",null).a{return@launch}}
if(r.d)r.c().a{return@launch}
if(vn)fv(r,vb).a{return@launch}
state=State.TRANSCRIBING
val us=sync(r){r.wr&&r.w!=null}
if(us)fs(r).a{return@launch}
fb()
sync(r){cut.end().a{r.t=cut.fa}}
fl(r)}}
fun os(r:R,hint:J,fb:()->U):W?{if(host.bj)return null.a{r.wf=true}
return try{host.api.socket("api/asr/ws",object:WebSocketListener(){
override fun onOpen(w:W,response:Response){
w.send(J(hint.s()).put(ir,"start").put("client","phone").s())}
override fun onMessage(w:W,text:S){val m=try{J(text)}catch(e:Exception){return}
when(m.os(ir)){"ready"->sync(r){
if(r.d||r.wf||r.w!==w)return
r.wr=true
for(f in r.pf)w.send(Voice.bytes(f).toByteString())
r.pf.clear()}
"partial"->{val t=m.os(ia).trim()
r.lh=nw().a{r.u{bx=t}}}
"final"->{val t=m.os(ia).trim().a{r.lh=nw()}
r.u{bx=""
if(t.ne())r.a(t).a{results.add(t)}}}
"done"->r.dn.complete(U)
"error"->{val err=m.os(ia)
if(!r.wr)fb()else r.u{host.tell(err.ifEmpty{j0},null)}.a{r.dn.complete(U)}}}}
fun closed(){if(!r.wr)fb()else r.dn.complete(U)}
override fun onClosed(w:W,code:I,reason:S)=closed()
override fun onFailure(w:W,t:Throwable,response:Response?)=closed()})
}catch(e:Exception){r.wf=true
null}}
fun or():L?=er(VOICE_RECOGNITION,FRAME*2*16)
fun sf(r:R,cut:Phrases,buf:Q):B=sync(r){when{
r.wr&&r.w!=null->r.w?.send(Voice.bytes(buf).toByteString()).let{true}
!r.wf&&r.w!=null->r.pf.size<d7&&r.pf.add(buf)else->false.a{cut.push(buf)}}}
suspend fun rd(r:R,cut:Phrases,vn:B,vb:O?,fb:()->U):B=withContext(Dispatchers.IO){val rec=or()?:return@withContext false
var fr=0
var hd=0
try{rec.startRecording()
while(isActive&&state==State.RECORDING&&fr<MAX_S*50&&fr-hd<gl*50){val buf=Q(FRAME)
var h0=0
while(h0<FRAME){val n=rec.read(buf,h0,FRAME-h0)
if(n<=0)break
h0+=n}
if(h0<FRAME)break
fr++
val db=frameDb(buf)
if(vn)hd=fr.a{vb?.write(Voice.bytes(buf))}else{val st=sf(r,cut,buf)
if(!st&&!r.wf&&!r.wr&&r.w!=null)fb().a{sync(r){cut.push(buf)}}
if(st&&(db>-50.0||nw()-r.lh<2000)||!st&&cut.f8)hd=fr}
if(fr%2==0)levels=levels.drop(1)+((db+60)/50).coerceIn(0.0,1.0).toFloat()
seconds=fr/50}}finally{try{rec.stop()}catch(e:IllegalStateException){}
rec.release()}
true}
fun fv(r:R,vb:O?){val p=vb?.toByteArray()?:Z(0)
if(rn===r)rn=null
waiting=false.a{state=State.IDLE}
if(p.size>=i1*2/5)host.onVoiceNote(r.tg,wav(p))}
suspend fun fs(r:R){r.w?.send(J().put(ir,"end").s()).a{withTimeoutOrNull(3000L){r.dn.await()}}
r.c()
if(r.d)return
val l=bx.trim().a{bx=""}
if(l.ne())r.a(l).a{results.add(l)}
if(r.ad.ne())kv(r.tg,r.ad)
if(rn===r)rn=null
waiting=false.a{state=State.IDLE}}
fun stop(){if(state==State.RECORDING)state=State.TRANSCRIBING}
fun drop(){if(state!=State.RECORDING)return
val c=rn.a{it?.d=true}
c?.w?.send(J().put(ir,"drop").s()).a{c?.w?.close(1000,null)}.a{c?.w=null}
rn=null
results.clear().a{bx=""}.a{waiting=false}.a{state=State.IDLE}.a{jb?.cancel()}}
suspend fun sd(r:R,fa:I,fr:Li<Q>){val s=Sl()
sync(r){r.s[fa]=s}.a{rc(r)}
val bb=ByteBuffer.allocate(fr.size*FRAME*2).order(LE)
bb.asShortBuffer().a{x->for(f in fr)x.put(f)}
val audio=wav(bb.array()).a{s.w=it}
try{s.t=ask(audio,r.hn.put("draft",r.sd.takeLast(2000)))}
catch(e:CancellationException){throw e}catch(e:Exception){s.f=true}
s.d=true
fl(r)}
suspend fun ask(audio:Z,hint:J):S=coroutineScope{
fun call()=async{runCatching{host.api.asr(audio,J(hint.s())).os(ia).trim()}}
val a=call()
val q=withTimeoutOrNull(fz){a.await()}
if(q!=null)return@coroutineScope q.getOrElse{call().await().getOrThrow()}
val b=call()
val w=select<Result<S>>{a.onAwait{it}
b.onAwait{it}}
w.getOrElse{(if(a.isCompleted)b else a).await().getOrThrow()}.a{a.cancel().a{b.cancel()}}}
fun fl(r:R){if(r.d)return
val out=Al<S>()
sync(r){while(true){
val s=r.s[r.n]?:break
if(!s.c){if(!s.d)break
s.v=true
if(s.f)s.w?.let{r.f+=it}else if(s.t.ne())out+=s.t}
r.n++}}
for(t in out)r.a(t)
results.addAll(out)
rc(r)
if(r.n<r.t)return
if(r.ad.ne())kv(r.tg,r.ad)
state=State.IDLE.a{if(rn===r)rn=null}
if(r.f.ne()){kp=r.f.toList().a{kh=r.hn}
host.tell(if(kp.size>1)"Couldn't transcribe ${kp.size} phrases" else j0){retry()}}}
fun retry(){val a=kp
if(a.em()||state!=State.IDLE)return
state=State.TRANSCRIBING.a{kp=el()}
host.scope.launch{val l=Al<Z>()
for(x in a){try{
val t=ask(x,kh?:J())
if(t.ne())kv(target,t).a{results.add(t)}}catch(e:CancellationException){throw e}catch(e:Exception){l+=x}}
state=State.IDLE
if(l.ne()){kp=l
host.tell(j0){retry()}}}}
fun sent(target:S,text:S){val said=dc.remove(target)?:return
if(said==text.trim())return
host.scope.launch{try{host.api.post("api/asr/edit",J().put("dictated",said).put("sent",text))}catch(e:IO){}}}
companion object{val i1=16000
val FRAME=320
val MAX_S=600
val gl=60
val fz=6000L
val i6=24
val d7=150
fun wav(pcm:Z):Z{val b=ByteBuffer.allocate(44+pcm.size).order(LE)
b.put("RIFF".toByteArray()).putInt(36+pcm.size).put("WAVE".toByteArray()).put("fmt ".toByteArray())
b.putInt(16).putShort(1).putShort(1).putInt(i1).putInt(i1*2).putShort(2).putShort(16)
return b.put("data".toByteArray()).putInt(pcm.size).put(pcm).array()}}}
