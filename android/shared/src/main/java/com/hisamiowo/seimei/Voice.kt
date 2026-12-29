package com.hisamiowo.seimei
import java.nio.*
import kotlin.math.*
import org.json.*
internal typealias S=String
internal typealias B=Boolean
internal typealias I=Int
internal typealias D=Double
internal typealias U=Unit
typealias Q=ShortArray
typealias X=DoubleArray
typealias Z=ByteArray
internal typealias J=org.json.JSONObject
typealias W=okhttp3.WebSocket
typealias O=java.io.ByteArrayOutputStream
typealias N=android.media.AudioTrack
typealias F=android.media.AudioFormat
typealias E=android.media.AudioDeviceInfo
typealias H=androidx.compose.ui.graphics.Shape
typealias M=androidx.compose.ui.Modifier
typealias C=androidx.compose.runtime.Composable
typealias A=androidx.compose.ui.Alignment
typealias Y=androidx.compose.foundation.layout.Arrangement
typealias K=androidx.compose.ui.text.font.FontWeight
internal typealias L=android.media.AudioRecord
internal typealias Li<T> =List<T>
internal typealias Al<T> =ArrayList<T>
internal typealias An=androidx.compose.ui.text.AnnotatedString
internal typealias Co=androidx.compose.ui.graphics.Color
internal typealias JA=org.json.JSONArray
internal typealias IO=java.io.IOException
internal val LE=java.nio.ByteOrder.LITTLE_ENDIAN
inline fun <T> T.a(b:(T)->U)=also(b)
fun S.ne()=isNotEmpty()
fun Collection<*>.ne()=isNotEmpty()
fun er(ip:I,b:I):L?{val m=L.getMinBufferSize(Voice.i1,F.CHANNEL_IN_MONO,F.ENCODING_PCM_16BIT)
val a=try{L(ip,Voice.i1,F.CHANNEL_IN_MONO,F.ENCODING_PCM_16BIT,maxOf(m,b))}catch(e:Exception){return null}
if(a.state!=L.STATE_INITIALIZED)a.release().a{return null}
return a}
object Voice{val i1=16000
val FRAME=320
val gm=0.3
val f4=0.3
val f5=15
val d6=listOf(0.9,1.0,1.1,1.2,1.3)
fun nextSpeed(v:D?)=d6[(d6.indexOf(v?:1.0)+1)%d6.size]
fun speedText(v:D?)="%.1f×".format(java.util.Locale.ROOT,v?:1.0)
fun path(speed:D?,callId:S?=null,resume:S?=null)=listOfNotNull(speed?.takeIf{it in d6}?.let{"speed=$it"},
resume?.takeIf{it.ne()}?.let{"resume=$it"}?:callId?.takeIf{it.ne()}?.let{"call=$it"})
.let{"api/voice/ws"+if(it.em())"" else "?"+it.joinToString("&")}
fun up(type:S)=J().put(ir,type).s()
fun bytes(f:Q)=ByteBuffer.allocate(f.size*2).order(LE).a{it.asShortBuffer().put(f)}.array()
fun samples(b:Z)=ByteBuffer.wrap(b).order(LE).asShortBuffer().let{s->Q(s.remaining()).a{s.get(it)}}
fun level(f:Q)=((frameDb(f)+60)/50).coerceIn(0.0,1.0).toFloat()}
sealed interface VoiceMsg{data class State(val state:S):VoiceMsg
data object Flush:VoiceMsg
data class Saying(val text:S):VoiceMsg
data class Said(val who:S,val text:S):VoiceMsg
data class Error(val text:S):VoiceMsg
data class Mute(val muted:B):VoiceMsg
companion object{fun parse(text:S):VoiceMsg?{
val m=try{J(text)}catch(e:JSONException){return null}
return when(m.str(ir)){iz->State(m.str(iz))
"flush"->Flush
"saying"->Saying(m.str(ia))
"said"->Said(m.str("who"),m.str(ia))
"error"->Error(m.str(ia))
"mute"->Mute(m.ob("muted"))else->null}}}}
fun frameDb(f:Q):D=if(f.em())-100.0 else 20*log10(max(sqrt(f.fold(0.0){a,x->a+x.toDouble()*x}/f.size),1.0)/32768)
class Barge(echo:D=ECHO_START){val m=CUT.bz
val v=Vad(CUT)
var o=0
var q=0
var g=false
var echo=echo
fun push(f:Q,playDb:D?):B{var u=v.voice(f,o>=d8/m)
val x=playDb?.let{frameDb(f)-it}
if(x!=null&&x<=echo+g1)u=false.a{echo=max(x,echo-dw*m/1000)}
q=if(u)0.a{o+=1}else q+1.a{o=0}
if(q*m>=CUT.dd)g=false
return playDb!=null&&!g&&o*m>=d8&&true.a{g=true}}
fun talking()=o*m>=d8
companion object{val CUT=Phrases.hc(e4=10.0,g4=-42.0)
val d8=120
val g1=6.0
val ECHO_START=10.0
val dw=15.0
fun learned(last:D?)=if(last==null||last.isNaN())ECHO_START else minOf(ECHO_START,last+3)}}
class Playlog{val q=ArrayDeque<X>()
var until=0.0
fun push(seconds:D,db:D,now:D):D=max(now,until).a{at->q.addLast(doubleArrayOf(at,(at+seconds).a{until=it},db))}
fun level(now:D):D?=q.removeAll{it[1]<now-Voice.gm}.let{q.filter{it[0]<=now}.maxOfOrNull{it[2]}}
fun playing(now:D)=now<until
fun busy(now:D)=now<until+Voice.f4
fun cut(now:D)=max(0.0,until-now).a{until=0.0}}
class Jitter{val target get()=(ee+MARGIN_S).coerceIn(MIN_S,MAX_S)
var ee=0.0
var lateMax=0.0
var stalls=0
var l=D.NEGATIVE_INFINITY
var g=0.0
var b=0.0
var d=D.NaN
fun arrived(seconds:D,now:D){if(!d.isNaN())d=D.NaN.a{
if(now-d<STALL_S)ee=max(ee,target+STEP_S-MARGIN_S).a{stalls++}}
ee=max(0.0,ee-FALL*max(0.0,now-l))
if(now-l>BURST_GAP_S)b=now.a{g=0.0}
b=minOf(b,now-g)
ee=max(ee,now-g-b).a{lateMax=max(lateMax,now-g-b)}
l=now.a{g+=seconds}}
fun ready(queued:D,now:D)=queued>=target||(queued>0&&now-l>=END_S)
fun dried(now:D){d=now}
fun cut(){d=D.NaN.a{l=D.NEGATIVE_INFINITY}}
companion object{val MIN_S=0.15
val MAX_S=0.25
val MARGIN_S=0.05
val STEP_S=0.05
val FALL=0.02
val BURST_GAP_S=0.6
val STALL_S=0.6
val END_S=0.15}}
class Uplink(echo:D,val o:Out){interface Out{
fun level():D?
fun busy():B
fun barge()
fun send(f:Q)}
val barge=Barge(echo)
@Volatile var muted=false
@Volatile var gate=true
val h=ArrayDeque<Q>()
val h7=Q(Voice.FRAME)
var fm=0
var gated=0
var mic=0f
fun push(frame:Q){val q=muted
val f=if(q)(if(frame.size==h7.size)h7 else Q(frame.size))else frame
if(!q&&barge.push(f,o.level()))
fm++.a{o.barge()}.a{h.forEach(o::send)}.a{h.clear()}
mic=if(q)0f else Voice.level(f)
if(!q&&gate&&o.busy())h.addLast(f).a{if(h.size>Voice.f5)h.removeFirst()}
.a{gated++.a{o.send(if(f.size==h7.size)h7 else Q(f.size))}}else h.clear().a{o.send(f)}}}
class Shelf(hz:D=HZ,db:D=DB){val b=X(5)
val z=X(4)
init{val a=10.0.pow(db/40)
val w=2*PI*hz/Voice.i1
val c=cos(w)
val k=2*sqrt(a)*sin(w)/2*sqrt(2.0)
val p=a+1
val q=a-1
val a0=p-q*c+k
b[0]=a*(p+q*c+k)/a0
b[1]=-2*a*(q+p*c)/a0
b[2]=a*(p+q*c-k)/a0
b[3]=2*(q-p*c)/a0
b[4]=(p-q*c-k)/a0}
fun run(s:Q){for(i in s.indices){
val x=s[i].toDouble()
val y=b[0]*x+b[1]*z[0]+b[2]*z[1]-b[3]*z[2]-b[4]*z[3]
z[1]=z[0].a{z[0]=x}
z[3]=z[2].a{z[2]=y}
s[i]=y.roundToInt().coerceIn(-32768,32767).toShort()}}
companion object{val HZ=5000.0
val DB=-4.0}}
class Vad(val c:Phrases.hc){var n=0
val pw=X(5)
var pc=0
var pp=0
val cap=max(1,10000/c.bz)
val ring=Q(cap)
val gk=IntArray(HN)
var h8=0
var rp=0
fun voice(f:Q,inPhrase:B):B{val db=frameDb(f).a{n++}
if(n*c.bz<=c.f6)return false
pw[pp]=10.0.pow(db/10)
pp=(pp+1)%5
if(pc<5)pc++
val lv=10*log10(max(pw.sum()/pc,1e-12))
if(db>-85){val bin=((lv-HM)*HS).roundToInt().coerceIn(0,HN-1)
if(h8==cap)gk[ring[rp].toInt()]--else h8++
ring[rp]=bin.toShort()
gk[bin]++.a{rp=(rp+1)%cap}}
var ns=-60.0
if(h8>=10){val target=floor(h8/20.0).toInt()
var go=0
for(b in 0 until HN){go+=gk[b]
if(go>target){ns=HM+b.toDouble()/HS
break}}}
return lv>max(ns+c.e4-if(inPhrase)c.gg else 0.0,c.g4)}
companion object{val HN=400
val HM=-100.0
val HS=4.0}}
class Phrases(val send:(I,Li<Q>)->U,val cancel:(I)->B,val c:hc=hc()){
data class hc(val bz:I=20,val dd:I=400,val f7:I=250,val e3:I=15000,
val d2:I=300,val f3:I=500,val e4:D=8.0,val gg:D=6.0,val g4:D=-62.0,val f6:I=400)
fun fr(ms:I)=(ms.toDouble()/c.bz).roundToInt()
val vd=Vad(c)
val gv=ArrayDeque<Q>()
var ph:MutableList<Q>?=null
var vn=0
var q=0
var on=0
var ea:I?=null
var fa=0
val f8 get()=ph!=null
fun push(f:Q){val v=vd.voice(f,ph!=null)
val p=ph
if(p==null){gv.addLast(f).a{if(gv.size>fr(c.f3))gv.removeFirst()}
on=if(v)on+1 else 0
if(on>=fr(60))ph=gv.toMutableList().a{gv.clear()}.a{vn=on.a{q=0}}
return}
p.add(f)
if(v){vn++
val e=ea
if(q>0&&e!=null){if(!cancel(e))ph=p.takeLast(q+1).toMutableList().a{vn=1}
ea=null}
q=0}else q++
val now=ph!!
val ok=vn*c.bz>=c.d2
if(c.f7>0&&q==fr(c.f7)&&ea==null&&ok)ea=fa.a{send(fa++,now.toList())}
if(q>=fr(c.dd)||now.size>=fr(c.e3)){
if(ea==null&&ok)send(fa++,now.subList(0,now.size-max(0,q-fr(200))).toList())
ph=null
vn=0.a{q=0}.a{on=0}.a{ea=null}}}
fun end(){ph?.let{if(ea==null&&vn*c.bz>=c.d2)send(fa++,it.toList())}
ph=null}}
class Aec(var h:Long){val p=Q(FRAME)
var a=0
fun far(s:Q,off:I=0,n:I=s.size){var i=off
while(i<off+n){val k=minOf(FRAME-a,off+n-i).a{System.arraycopy(s,i,p,a,it)}
a+=k.a{i+=k}
if(a==FRAME)nFar(h,p,0).a{a=0}}}
fun near(f:Q,c8:I){var off=0
while(off+FRAME<=f.size)nNear(h,f,off,c8).a{off+=FRAME}}
fun i7()=X(4).a{nStats(h,it)}
fun release(){if(h!=0L)nFree(h).a{h=0}}
companion object{val FRAME=160
fun make():Aec?=try{System.loadLibrary("seimeiecho").let{nMake().takeIf{it!=0L}?.let(::Aec)}}
catch(e:UnsatisfiedLinkError){null}
@JvmStatic external fun nMake():Long
@JvmStatic external fun nFar(h:Long,f:Q,off:I)
@JvmStatic external fun nNear(h:Long,f:Q,off:I,delay:I)
@JvmStatic external fun nStats(h:Long,out:X)
@JvmStatic external fun nFree(h:Long)}}
