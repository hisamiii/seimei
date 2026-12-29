package com.hisamiowo.seimei
import android.content.Context
import android.media.*
import android.media.audiofx.*
import android.net.ConnectivityManager
import android.os.*
import androidx.compose.runtime.*
import androidx.compose.runtime.mutableStateOf as ms
import java.util.UUID
import java.util.concurrent.*
import java.util.concurrent.atomic.*
import kotlin.jvm.Volatile as Vl
import kotlin.synchronized as sync
import okhttp3.*
import okio.ByteString
import okio.ByteString.Companion.toByteString
val V=Voice
class VoiceCall(val ctx:Context,val api:Api,val speed:D?,echo:D,val host:Host,soft:B=false){interface Host{
fun tell(text:S)
fun g7(call:VoiceCall,why:S)}
var state by ms("connecting")
var muted by ms(false)
@Vl var trackLevels=true
var levels by ms(List(i6){0f})
var seconds by ms(0)
val since=System.currentTimeMillis()/1000.0
var talking by ms(false)
var playing by ms(false)
var saying by ms("")
val label get()=if(muted)"Muted" else LB[state]?:""
val echo get()=up.barge.echo
val mn=Handler(Looper.getMainLooper())
val am=ctx.getSystemService(AudioManager::class.java)
val lk=Any()
val lg=Playlog()
val jt=Jitter()
val q=LinkedBlockingQueue<Ck>()
val tl=Any()
var wn=0L
var pe=0L
var ah=V.i1*i2/1000
var wt=0L
var wp=0.0
var hb=0L
@Vl var ht=0L
@Vl var rt=""
@Vl var g=0
@Vl var rn=true
@Vl var op=false
@Vl var wo=false
@Vl var rc=0
val ci=UUID.randomUUID().s().replace("-","").take(16)
var rk:Runnable?=null
val ov=AtomicBoolean(false)
var w:W?=null
var r:L?=null
var tr:N?=null
val ef=Al<AudioEffect>()
var fc:AudioFocusRequest?=null
var md=AudioManager.MODE_NORMAL
@Vl var ld=false
@Vl var hd=0f
@Vl var gt=0
@Vl var pl=0.0
@Vl var cu=0.0
@Vl var fs=0
var ae="none"
var ns="none"
val of=runCatching{AudioEffect.queryEffects()?.map{it.name}?:el()}.getOrDefault(el())
val ao=runCatching{AcousticEchoCanceler.isAvailable()}.getOrDefault(false)
@Vl var fx=el<S>()
val cc=Aec.make()
var ei=0.0
val sh=if(soft)Shelf()else null
@Vl var vi=0.0
@Vl var vf=0
var eo=0.0
var ec=0
@Vl var a3=0
val al=AtomicInteger(2)
class Ck(val g:I,val s:Q,val d:D)
val up=Uplink(echo,object:Uplink.Out{override fun level()=sync(lk){lg.level(nw())}
override fun busy()=sync(lk){lg.busy(nw())}
override fun barge()=ct().a{tx(V.up("barge"))}
override fun send(f:Q){if(op)w?.send(V.bytes(f).toByteString())}})
fun nw()=System.nanoTime()/1e9
fun mr():L?=er(MediaRecorder.AudioSource.VOICE_COMMUNICATION,V.FRAME*2*16)
fun mt(s:I):N?{val om=N.getMinBufferSize(V.i1,F.CHANNEL_OUT_MONO,F.ENCODING_PCM_16BIT)
return try{AudioTrack.Builder().setAudioAttributes(AT).setAudioFormat(AudioFormat.Builder().setSampleRate(V.i1)
.setEncoding(F.ENCODING_PCM_16BIT).setChannelMask(F.CHANNEL_OUT_MONO).build())
.setTransferMode(N.MODE_STREAM).setBufferSizeInBytes(maxOf(om,V.i1*2*i3/1000)).setSessionId(s).build().a(::th)
}catch(e:Exception){null}}
fun start():B{ro()
val a=mr()?:return false.a{ur()}
r=a
val on=cc==null
ae=atc(a.audioSessionId,on){AcousticEchoCanceler.create(it)}
ns=atc(a.audioSessionId,on){NoiseSuppressor.create(it)}
up.gate=cc==null&&ae!="on"
val t=mt(a.audioSessionId)
if(t==null){for(e in ef)e.release()
a.release().a{ur()}.a{return false}}
tr=t
w=api.socket(V.path(speed,callId=ci),ls)
Thread(::rd,"voice-mic").start()
Thread(::pb,"voice-out").start()
return true}
fun th(t:N){val n=if(Build.VERSION.SDK_INT>=31)t.setStartThresholdInFrames(V.FRAME)
else t.setBufferSizeInFrames(V.i1*i2/1000)
if(n>0)ah=maxOf(ah,n)}
fun hangUp()=fn("")
fun changeSpeed(v:D)=tx(J().put(ir,"speed").put("speed",v).s())
fun toggleMute()=mu(!muted).a{tx(J().put(ir,"mute").put("muted",muted).s())}
fun mu(on:B){muted=on.a{up.muted=on}}
fun clearSaying(){saying="".a{ld=false}}
fun ro(){am.mode=AudioManager.MODE_IN_COMMUNICATION.a{md=am.mode}
fc=AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT).setAudioAttributes(AT).build()
.a(am::requestAudioFocus)
if(Build.VERSION.SDK_INT>=31)rt=am.availableCommunicationDevices.let{all->
all.firstOrNull{it.type in HS}?:all.firstOrNull{it.type==E.TYPE_BUILTIN_SPEAKER}}
.let{d->if(d==null)"none" else "${d.type}:${am.setCommunicationDevice(d)}"}
else if(!am.isWiredHeadsetOn&&!am.isBluetoothScoOn)rt="speakerphone".a{am.isSpeakerphoneOn=true}}
fun ur(){if(Build.VERSION.SDK_INT>=31)am.clearCommunicationDevice()else am.isSpeakerphoneOn=false
am.mode=md.a{fc?.let(am::abandonAudioFocusRequest)}}
fun atc(s:I,e0:B,mk:(I)->AudioEffect?):S{val e=try{mk(s)}catch(x:Exception){
return "error: ${x.javaClass.simpleName} ${x.message ?: ""}".trim()}?:return "none"
ef+=e
return try{e.enabled=e0
if(e.enabled)"on" else "off"}catch(x:IllegalStateException){"off"}}
fun rd(){val a=r?:return
var fr=0
try{a.startRecording()
fx=runCatching{a.activeRecordingConfiguration?.let{c->
(c.effects+c.clientEffects).map{it.name}.distinct()}?:el()}.getOrDefault(el())
while(rn){val buf=Q(V.FRAME)
var n=0
while(n<buf.size&&rn){val k=a.read(buf,n,buf.size-n)
if(k<=0)break
n+=k}
if(!rn)break
if(n<buf.size)fn("The microphone stopped")
if(n<buf.size)break
fr++
cc?.let{cl(it,buf)}
up.push(buf)
if(!muted&&up.barge.talking())vi+=pw(buf).a{vf++}
if(fr%4==0)tk(fr)
if(fr%(i4*50)==0)st()}}finally{try{a.stop()}catch(e:IllegalStateException){}
for(e in ef)e.release()
a.release().a{if(al.decrementAndGet()==0)cc?.release()}}}
fun cl(c:Aec,f:Q){val b=pw(f).a{c.near(f,a3+40)}
if(sync(lk){lg.playing(nw())})ei+=b.a{eo+=pw(f)}.a{ec++}}
fun pw(f:Q):D=f.fold(0.0){s,x->s+x.toDouble()*x}/f.size/(1073741824.0)
fun tk(fr:I){val p=sync(lk){lg.playing(nw())}
val t=!muted&&up.barge.talking()
if(trackLevels)levels=levels.drop(1)+(if(muted)0f else if(p&&!t)hd else up.mic)
if(fr/50!=seconds)seconds=fr/50
playing=p.a{if(t!=talking)talking=t}}
fun wr(t:N,h:Ck,o:I,g0:I):I=sync(tl){val q=(ah-(wn-hp(t))).toInt()
if(g0!=g)-1 else if(q<=0)0 else t.write(h.s,o,minOf(q,h.s.size-o),N.WRITE_NON_BLOCKING).a{if(it>0){
pe=(wn+it).a{wn+=it}.a{wt+=it}
cc?.far(h.s,o,it)
for(i in o until o+it)wp+=h.s[i].toDouble()*h.s[i]}}}
fun pb(){val t=tr?:return
val p=ArrayDeque<Ck>()
var g0=g
var off=0
var w=true
try{sync(tl){t.play()}
while(rn){if(g0!=g)g0=g.a{p.clear()}.a{off=0}.a{w=true}
var c=if(p.em()||w)q.poll(15,TimeUnit.MILLISECONDS)else q.poll()
while(c!=null){if(c.g==g0)p.addLast(c)
c=q.poll()}
val now=nw()
if(w){if(!sync(lk){jt.ready(sd(p.sumOf{it.s.size}-off),now)}){
fl(t,g0)
continue}
w=false}
var f=false
while(p.ne()){val h=p.first()
val n=wr(t,h,off,g0)
if(n<0)break
if(n==0)f=true
if(n==0)break
sync(lk){lg.push(sd(n),h.d,now)}
off+=n
if(off==h.s.size)off=0.a{p.removeFirst()}}
sync(tl){hp(t).a{h->a3=((wn-h)*1000/V.i1).toInt()}.a{h->ht=hb+h}}
if(f)Thread.sleep(10)else if(p.em()&&g0==g){val d=sync(tl){hp(t)>=pe}
if(d)w=true.a{sync(lk){jt.dried(now)}}
fl(t,g0)}}}catch(e:InterruptedException){}finally{try{t.stop()}catch(e:IllegalStateException){}
t.release().a{if(al.decrementAndGet()==0)cc?.release()}}}
fun hp(t:N)=t.playbackHeadPosition.toLong()and 0xffffffffL
fun fl(t:N,g0:I)=sync(tl){if(g0!=g)return
while(wn-hp(t)<V.i1*i5/1000){val n=t.write(SI,0,SI.size,N.WRITE_NON_BLOCKING)
if(n<=0)return
wn+=n.a{cc?.far(SI,0,n)}}}
fun ct(){sync(lk){cu+=lg.cut(nw()).a{jt.cut()}}
g++
q.clear()
if(!rn)return
try{sync(tl){
tr?.run{hb+=hp(this).a{pause()}.a{flush()}.a{play()}}
wn=0L.a{pe=0L}}}catch(e:IllegalStateException){}}
fun tx(s:S){if(op)w?.send(s)}
fun J.ps(vararg p:Pair<S,Any?>)=apply{for((k,v)in p)put(k,v)}
fun st()=tx(J().ps(ir to "stats","path" to "audiotrack","got" to gt,"played" to r1(pl),
"barges" to up.fm,"cut" to r1(cu),"flushes" to fs,"gated" to r1(sd(up.gated*V.FRAME)),
"echo" to r1(echo),"muted" to muted,"canceller" to if(cc!=null)"webrtc" else if(ae=="on")"platform" else "none",
"echoIn" to ed(ei),"echoOut" to ed(eo),"aec3" to cc?.i7()?.let{JA(it.map{v->if(v.isNaN())null else r1(v)})},
"aec" to ae,"aecOffered" to ao,"ns" to ns,"fx" to JA(fx),"wrote" to r1(sd(wt)),
"outDb" to if(wt==0L)null else r1(db(wp/wt/(1073741824.0))),"head" to r1(sd(ht)),"route" to rt,
"comm" to if(Build.VERSION.SDK_INT>=31)am.communicationDevice?.type?:-1 else-1,
ib to(tr?.audioSessionId==r?.audioSessionId),"gate" to up.gate,
"callMode" to(am.mode==AudioManager.MODE_IN_COMMUNICATION),
"mic" to(r?.routedDevice?.type?:-1),"speaker" to(tr?.routedDevice?.type?:-1),
"phone" to Build.MODEL,"net" to nt(),"soft" to(sh!=null),"voiceDb" to if(vf==0)null else r1(db(vi/vf)),
"underruns" to(tr?.underrunCount?:-1),"jitter" to sync(lk){
J().put("stalls",jt.stalls).put("lateMs",Math.round(jt.lateMax*1000)).put("prebufferMs",Math.round(jt.target*1000))
},"effects" to JA(of)).s())
fun nt()=try{ctx.getSystemService(ConnectivityManager::class.java).run{da(getNetworkCapabilities(activeNetwork))}
}catch(e:SecurityException){"unknown"}
fun r1(v:D)=Math.round(v*10)/10.0
fun sd(v:Number)=v.toDouble()/V.i1
fun db(v:D)=10*Math.log10(maxOf(v,1e-10))
fun ed(sum:D)=if(ec==0)null else r1(db(sum/ec))
fun fn(y:S){if(!ov.compareAndSet(false,true))return
rk?.let(mn::removeCallbacks)
rk=null
st().a{tx(V.up("end"))}.a{w?.close(1000,null)}.a{op=false}.a{rn=false}.a{ur()}
mn.post{saying=""
state="ended"
host.g7(this,y)}}
fun trc(c:I?,h:I?):B{if(ov.get()||!rn||!wo)return false
if(c==1000||h in setOf(401,403,404))return false
val i=rc.a{if(it>=RC.size)return false}
op=false.a{state="reconnecting"}.a{rc=i+1}
val task=Runnable{rk=null
if(!ov.get()&&rn)w=api.socket(V.path(speed,resume=ci),ls)}
rk?.let(mn::removeCallbacks)
rk=task.a{mn.postDelayed(it,RC[i])}
return true}
val ls=object:WebSocketListener(){override fun onOpen(w:W,q:Response){
if(w!==this@VoiceCall.w||!rn)return
val rs=wo.a{wo=true.a{rc=0}.a{op=true}}
if(rs&&muted)tx(J().put(ir,"mute").put("muted",true).s())}
override fun onMessage(w:W,bs:ByteString){if(w!==this@VoiceCall.w||!rn)return
val s=V.samples(bs.toByteArray())
if(s.em())return
sh?.run(s)
val secs=(sd(s.size)).a{sync(lk){jt.arrived(it,nw())}}
hd=V.level(s).a{gt++}.a{pl+=secs}
q.add(Ck(g,s,frameDb(s)))}
override fun onMessage(w:W,x:S){if(w!==this@VoiceCall.w)return
when(val m=VoiceMsg.parse(x)){is VoiceMsg.State->state=m.state.a{if(m.state=="ended")fn("")}
VoiceMsg.Flush->fs++.a{ct()}
is VoiceMsg.Saying->saying+=m.text.a{if(ld)clearSaying()}
is VoiceMsg.Said->if(m.who=="partner")ld=true
is VoiceMsg.Error->mn.post{host.tell(m.text)}
is VoiceMsg.Mute->mn.post{mu(m.muted)}
null->{}}}
override fun onClosing(w:W,c:I,q:S){if(w!==this@VoiceCall.w)return
w.close(1000,null)
if(!trc(c,null))fn(if(!wo)"Couldn't start the call" else "")}
override fun onFailure(w:W,t:Throwable,q:Response?){if(w!==this@VoiceCall.w)return
if(!trc(null,q?.code))fn(if(!wo)"Couldn't start the call" else "")}}
companion object{val i6=26
val i4=10
val i3=120
val i2=60
val i5=40
val RC=longArrayOf(500L,1000L,2000L,4000L,4000L)
val LB=mapOf("connecting" to "Connecting…","listening" to "Listening",
"speaking" to "Speaking","reconnecting" to "Reconnecting…")
val SI=Q(V.FRAME)
val HS=setOf(E.TYPE_WIRED_HEADSET,E.TYPE_WIRED_HEADPHONES,E.TYPE_USB_HEADSET,
E.TYPE_BLUETOOTH_SCO,E.TYPE_BLE_HEADSET,E.TYPE_HEARING_AID)
val AT=AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
.setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build()}}
