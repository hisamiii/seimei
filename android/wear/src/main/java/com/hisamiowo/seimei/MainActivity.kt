package com.hisamiowo.seimei
import android.Manifest
import android.accessibilityservice.*
import android.app.*
import android.app.Application
import android.content.*
import android.content.Context
import android.content.pm.*
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.BitmapFactory
import android.graphics.PixelFormat
import android.graphics.Rect
import android.graphics.drawable.Icon
import android.media.AudioManager
import android.net.*
import android.os.*
import android.provider.*
import android.provider.Settings
import android.provider.Settings as Sg
import android.util.*
import android.util.Log
import android.view.*
import android.view.accessibility.*
import android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction
import androidx.activity.*
import androidx.activity.compose.*
import androidx.activity.result.contract.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.text.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.focus.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.graphics.vector.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.input.*
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.*
import androidx.compose.ui.unit.dp
import androidx.concurrent.futures.CallbackToFutureAdapter
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import androidx.lifecycle.*
import androidx.lifecycle.viewModelScope
import androidx.wear.compose.foundation.*
import androidx.wear.compose.foundation.lazy.*
import androidx.wear.compose.material3.*
import androidx.wear.compose.material3.lazy.*
import androidx.wear.ongoing.*
import androidx.wear.protolayout.ActionBuilders as Abl
import androidx.wear.protolayout.ColorBuilders.argb
import androidx.wear.protolayout.DimensionBuilders.dp
import androidx.wear.protolayout.DimensionBuilders.sp
import androidx.wear.protolayout.LayoutElementBuilders as LE
import androidx.wear.protolayout.ModifiersBuilders as MB
import androidx.wear.protolayout.ResourceBuilders as RB
import androidx.wear.protolayout.TimelineBuilders as TB
import androidx.wear.tiles.RequestBuilders as RQ
import androidx.wear.tiles.TileBuilders as TL
import androidx.wear.tiles.TileService
import com.google.common.util.concurrent.ListenableFuture as LF
import com.google.firebase.messaging.*
import com.hisamiowo.seimei.shared.R
import com.hisamiowo.seimei.wear.BuildConfig
import java.io.IOException
import java.net.*
import java.util.concurrent.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.*
import okhttp3.*
import okio.ByteString
import okio.ByteString.Companion.toByteString
import org.json.*
import org.json.JSONObject
object Cf{
val ACTION="com.hisamiowo.seimei.CAFFEINE"
val LOW=15
class Knob(val global:B,val name:S,val stock:S?)
val TO=Knob(false,Sg.System.SCREEN_OFF_TIMEOUT,"30000")
val UG=Knob(true,"ungaze_enabled",null)
val TT=Knob(true,"ambient_tilt_to_wake","1")
val KNOBS=listOf(TO,UG,TT)
val main=Handler(Looper.getMainLooper())
var view:View?=null
var watch:BroadcastReceiver?=null
var until=0L
val on get()=view!=null
fun minutesLeft():Int=if(on)((until-SystemClock.elapsedRealtime()+59_999)/60_000).toInt()else 0
fun minutes(ctx:X):Int=prefs(ctx).getInt("caffeine.minutes",30)
fun start(ctx:X,m:Int):S?{
val app=ctx.applicationContext
val pkg=app.packageName
if(!Sg.canDrawOverlays(app))return "no permission to draw over other apps "+
"(adb shell appops set $pkg SYSTEM_ALERT_WINDOW allow)"
if(!Sg.System.canWrite(app))return "no permission to change system settings "+
"(adb shell appops set $pkg WRITE_SETTINGS allow)"
if(app.checkSelfPermission(Manifest.permission.WRITE_SECURE_SETTINGS)!=PackageManager.PERMISSION_GRANTED)
return "no permission to change global settings (adb shell pm grant $pkg ${Manifest.permission.WRITE_SECURE_SETTINGS})"
battery(app)?.let{if(low(it))return "battery at ${percent(it)}%, under $LOW%"}
if(view==null){
val v=View(app)
val lp=WindowManager.LayoutParams(1,1,WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE,PixelFormat.TRANSPARENT)
try{app.getSystemService(WindowManager::class.java).addView(v,lp)}catch(e:RuntimeException){
Log.w("seimei","caffeine: cannot add the overlay: $e")
return "cannot add the overlay: $e"}
view=v
val r=object:BroadcastReceiver(){
override fun onReceive(c:X,i:I){
if(!low(i))return
Log.i("seimei","caffeine: off, battery at ${percent(i)}%")
stop(c)}}
app.registerReceiver(r,IntentFilter(I.ACTION_BATTERY_CHANGED))
watch=r}
val p=prefs(app)
val r=app.contentResolver
val vs=listOf(TO to "${m * 60_000 + 60_000}",UG to "0",TT to "0")
val e=p.edit().putInt("caffeine.minutes",m)
for((k,v)in vs){
if(!p.contains("saved.${k.name}"))
e.putString("saved.${k.name}",(if(readable(r,k))get(r,k)else k.stock)?.let{"=$it"}?:"-")
e.putString("set.${k.name}",v)}
e.commit()
for((k,v)in vs)put(r,k,v)
until=SystemClock.elapsedRealtime()+m*60_000L
main.removeCallbacksAndMessages(null)
main.postDelayed({stop(app)},m*60_000L)
Log.i("seimei","caffeine: on for $m min")
refresh(app)
return null}
fun stop(ctx:X){
val app=ctx.applicationContext
main.removeCallbacksAndMessages(null)
watch?.let{app.unregisterReceiver(it)}
watch=null
view?.let{app.getSystemService(WindowManager::class.java).removeView(it)}
if(view!=null)Log.i("seimei","caffeine: off")
view=null
until=0
restore(app)
refresh(app)}
fun restore(ctx:X){
val p=prefs(ctx)
val r=ctx.contentResolver
for(k in KNOBS){
val saved=p.getString("saved.${k.name}",null)?:continue
if(!readable(r,k)||get(r,k)==p.getString("set.${k.name}",null)){
try{put(r,k,if(saved=="-")null else saved.substring(1))}catch(e:SecurityException){
Log.w("seimei","caffeine: cannot restore ${k.name}: $e")
continue}}
p.edit().remove("saved.${k.name}").remove("set.${k.name}").commit()}}
fun readable(r:ContentResolver,k:Knob):B=try{get(r,k).let{true}}catch(e:SecurityException){false}
fun get(r:ContentResolver,k:Knob):S?=if(k.global)Sg.Global.getString(r,k.name)else Sg.System.getString(r,k.name)
fun put(r:ContentResolver,k:Knob,v:S?){
if(k.global)Sg.Global.putString(r,k.name,v)else Sg.System.putString(r,k.name,v)}
fun status(ctx:X):S{
val b=battery(ctx.applicationContext)?.let{", battery ${percent(it)}%"+if(charging(it))" charging" else ""}?:""
return if(on)"on, ${minutesLeft()} min left$b" else "off$b"}
fun refresh(ctx:X){TileService.getUpdater(ctx).requestUpdate(CaffeineTile::class.java)}
fun prefs(ctx:X)=ctx.getSharedPreferences("caffeine",Context.MODE_PRIVATE)
fun battery(ctx:X):I?=ctx.registerReceiver(null,IntentFilter(I.ACTION_BATTERY_CHANGED))
fun percent(i:I):Int=i.getIntExtra(BatteryManager.EXTRA_LEVEL,0)*100/i.getIntExtra(BatteryManager.EXTRA_SCALE,100)
fun charging(i:I):B=i.getIntExtra(BatteryManager.EXTRA_PLUGGED,0)!=0
fun low(i:I):B=!charging(i)&&i.hasExtra(BatteryManager.EXTRA_LEVEL)&&percent(i)<LOW}
class CaffeineReceiver:BroadcastReceiver(){
override fun onReceive(ctx:X,intent:I){
if(intent.action!=Cf.ACTION)return
val error=when(intent.getStringExtra("mode")?:"status"){
"on"->Cf.start(ctx,intent.getIntExtra("minutes",Cf.minutes(ctx)).coerceIn(1,24*60))
"off"->Cf.stop(ctx).let{null}
"status"->null else->"mode is on, off or status"}
resultCode=if(error==null)0 else 1
resultData=error?:Cf.status(ctx)}}
class CaffeineTile:TileService(){
override fun onTileRequest(rq:RQ.TileRequest):LF<TL.Tile>{
if(rq.currentState.lastClickableId==TOGGLE){
if(Cf.on)Cf.stop(this)else Cf.start(this,Cf.minutes(this))}
val on=Cf.on
val tk=runCatching{val p=Pf(this)
resolveTheme(this,p.theme,true,custom=p.customTheme,materialYou=false)}
.getOrElse{MOCHA}
val button=LE.Box.Builder().setWidth(dp(96f)).setHeight(dp(96f))
.setModifiers(mods(bg(if(on)tk.warn.toArgb()else tk.containerHigh.toArgb(),48f),TOGGLE))
.addContent(text(if(on)"${Cf.minutesLeft()} min" else "Off",20f,if(on)tk.onWarn.toArgb()else tk.text.toArgb())).build()
val layout=LE.Column.Builder().setModifiers(mods(bg(android.graphics.Color.BLACK)))
.addContent(text("Caffeine",16f,tk.text2.toArgb())).addContent(button)
.addContent(text(if(on)"Tap to turn off" else "Tap for ${Cf.minutes(this)} min",13f,tk.text2.toArgb())).build()
val tile=TL.Tile.Builder().setResourcesVersion(RESOURCES).setFreshnessIntervalMillis(if(on)60_000L else 0L)
.setTileTimeline(TB.Timeline.fromLayoutElement(layout)).build()
return done(tile)}
override fun onTileResourcesRequest(rq:RQ.ResourcesRequest):LF<RB.Resources> =
done(RB.Resources.Builder().setVersion(RESOURCES).build())
fun bg(c:Int,corner:Float?=null)=MB.Background.Builder().setColor(argb(c))
.apply{if(corner!=null)setCorner(MB.Corner.Builder().setRadius(dp(corner)).build())}.build()
fun mods(b:MB.Background,click:S?=null)=MB.Modifiers.Builder().setBackground(b).apply{
if(click!=null)setClickable(MB.Clickable.Builder().setId(click).setOnClick(Abl.LoadAction.Builder().build()).build())
}.build()
fun text(s:S,size:Float,color:Int)=LE.Text.Builder().setText(s)
.setFontStyle(LE.FontStyle.Builder().setSize(sp(size)).setColor(argb(color)).build()).build()
fun<T:Any>done(value:T):LF<T> =CallbackToFutureAdapter.getFuture{it.set(value)}
companion object{
val TOGGLE="toggle"
val RESOURCES="1"}}
class CallService:BaseCallService(){
companion object:CallServiceHost(CallService::class.java,soft=true,trackLevels=false){
fun start(ctx:X,api:Api,speed:Double?):B=startWith(ctx,api,speed,Pf(ctx).voiceEcho)
override fun saveEcho(ctx:X,echo:Double){Pf(ctx).voiceEcho=echo}}
override val host:CallServiceHost get()=Companion
override val foregroundTypes:Int
get()=ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE or ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
override fun onCreateChannel(nm:NM){
nm.createNotificationChannel(NotificationChannel("call","Voice call",NM.IMPORTANCE_LOW))}
override fun notice():Notification{
val open=PI.getActivity(this,0,I(this,MainActivity::class.java).setAction(MainActivity.CALL),PI.FLAG_IMMUTABLE)
val b=NotificationCompat.Builder(this,"call").setSmallIcon(R.drawable.ic_notify)
.setContentTitle(CallNotice.TITLE).setContentText(call?.label?:"").setContentIntent(open)
.setOngoing(true).setCategory(NotificationCompat.CATEGORY_CALL).setWhen(since)
CallNotice.actions(call?.muted==true).forEachIndexed{i,(label,what)->
b.addAction(NotificationCompat.Action(R.drawable.ic_notify,label,
PI.getService(this,i+1,I(this,CallService::class.java).setAction(what),PI.FLAG_IMMUTABLE)))}
OngoingActivity.Builder(this,CallServiceHost.ID,b).setStaticIcon(R.drawable.ic_notify)
.setTouchIntent(open).setCategory(NotificationCompat.CATEGORY_CALL)
.setStatus(Status.Builder().addTemplate("#time#").addPart("time",Status.StopwatchPart(since)).build())
.build().apply(this)
return b.build()}}
@C fun Cb(c:VoiceCall,v:Vm){
val time="%d:%02d".format(c.seconds/60,c.seconds%60)
val status=if(c.state=="connecting"||c.state=="reconnecting")c.label else time
val speed=Voice.speedText(v.voiceSpeed)
Cl(4.dp,FW.fw(0.86f),CH){
if(c.saying.isNotBlank())T(c.saying)
Rw(6.dp,FW,ha=Arrangement.spacedBy(6.dp,CH)){
Bx(M.sz(48.dp).clk{c.toggleMute()}.cd(CallNotice.muteLabel(c.muted))){
Icon(if(c.muted)Icons.micOff else Icons.mic,CallNotice.muteLabel(c.muted),M.sz(20.dp))}
Column(w(1f).hm(48.dp).clk{v.nextSpeed()}.semantics{contentDescription="Status $status, speed $speed"},
horizontalAlignment=CH,verticalArrangement=Arrangement.Center){
T(status)
T(speed)}
Bx(M.sz(52.dp).clk(c::hangUp)){Icon(Icons.hangUp,"Hang up",M.sz(22.dp,17.dp))}}}}
val PB=38.dp
val LT=31.dp
val RA=Manifest.permission.RECORD_AUDIO
val RP=ActivityResultContracts.RequestPermission()
fun micOk(c:X)=ContextCompat.checkSelfPermission(c,RA)==PackageManager.PERMISSION_GRANTED
@C fun le(vararg k:Any?,b:suspend CoroutineScope.()->Unit)=LaunchedEffect(*k,block=b)
@C fun SS(s:LazyListState,c:@C ()->Unit)=
ScreenScaffold(scrollState=s,scrollIndicator={ScrollIndicator(s,M.align(AE))}){c()}
@C fun Hm(v:Vm){
var goto by rm{ms<S?>(null)}
if(v.hp==0)Chp(v,true){key->goto=key
v.ps(1)
}else Trp(v,true,goto){goto=null}}
@C fun BoxScope.Hd(v:Vm,title:@C ()->Unit){
val t=Tk
val count=nc(v)
Rw(8.dp,M.align(AT).hm(48.dp).clk{v.pu(Sc.D)}){
Ic(Icons.menu,18.dp)
title()
if(count>0)CB(count)}}
fun nc(v:Vm):Int=v.threads.sumOf{maxOf(0,it.optInt("unread"))}+v.ag().count{it.state=="ask"}
@C fun Lg(st:LazyListState,r:Dp=12.dp,b:Dp=8.dp,content:LazyListScope.()->Unit){
LazyColumn(M.fw(0.84f).fillMaxHeight(),state=st,reverseLayout=true,
verticalArrangement=Arrangement.spacedBy(6.dp),contentPadding=PaddingValues(top=r,bottom=b),content=content)}
@C fun Chp(v:Vm,active:B,onFold:(S)->Unit){
val list=rememberLazyListState()
val rows=rm(v.items){compactChatItems(v.items).asReversed()}
val liveHere by rm{derivedStateOf{v.live.isNotEmpty()&&v.liveLane=="c"}}
val newest=rows.firstOrNull()
val follow=rememberFollow(list,if(liveHere)"live" else v.pending.lastOrNull()?.cid?:newest?.key,v.sent,
force=newest is Item.Approval&&newest.outcome==null)
SS(list){
Box(FS){
Cl(0.dp,FS,CH){
Bx(w(1f)){
Lg(list){
if(liveHere)item("live"){T(v.live)}
items(v.pending.reversed(),key={"p"+it.cid}){p->Bb(p.text,if(p.failed)({v.retry(p)})else null)}
items(rows,key={it.key},contentType={it::class}){IR(it,v,"c",onFold)}}
JD(list,follow)}
val call=CallService.call
if(call!=null)Cb(call,v)else Cm(v.draft,v::edit,"Message ${v.brand}","chat",v,snd=v::send,ad=v.dn,tk=true,ac=v.cn)}
Hd(v){
Cl(0.dp,ha=CH){
T(v.brand)
if(isLargeWatch())T(if(v.online)"Connected" else "Offline")}}
if(!v.online&&v.items.isEmpty())T("Connecting…",M.align(AC))}}}
@C fun Trp(v:Vm,active:B,goto:S?,done:()->Unit){
val list=rememberLazyListState()
val rows=v.trail.asReversed()
le(goto,rows.size){
if(goto==null)return@le
val i=rows.indexOfFirst{it.key==goto||it.key=="g$goto"}
if(i>=0)list.scrollToItem(i)
done()}
val liveHere by rm{derivedStateOf{v.live.isNotEmpty()&&v.liveLane=="t"}}
val follow=rememberFollow(list,if(liveHere)"live" else rows.firstOrNull()?.key,0)
SS(list){
Bx(FS,AT){
Bx(M){
Lg(list,r=30.dp){
if(liveHere)item("live"){T(v.live)}
items(rows,key={it.key},contentType={it::class}){IR(it,v,"t")}}
JD(list,follow)}
Hd(v){
Ic(Icons.list,16.dp)
T("Trajectory")}}}}
@C fun BoxScope.JD(st:LazyListState,f:Follow){
if(f.on)return
val t=Tk
val sc=rememberCoroutineScope()
Bx(M.align(AB).sz(48.dp).clk{
sc.launch{
st.animateScrollToItem(0)
f.on=true}
}.cd("Jump to latest")){Ic(Icons.down,16.dp)}}
@C fun Cm(x:S,ch:(S)->Unit,h:S,tg:S,v:Vm,snd:()->Unit,st:(()->Unit)?=null,ad:B=false,tk:B=false,ac:B=false){
val t=Tk
val d=v.dictation
val ctx=LocalContext.current
val focus=rm{FocusRequester()}
val fm=LocalFocusManager.current
var cc by rm{ms(false)}
fun hn()=v.asrHint(tg,x)
val ask=rememberLauncherForActivityResult(RP){g->if(g)d.start(tg,hn())else v.snack="Allow microphone to dictate."}
val askCall=rememberLauncherForActivityResult(RP){g->if(g)v.sc()else v.snack="Allow microphone to start a call."}
val startCallNow={if(micOk(ctx))v.sc()else askCall.launch(RA)}
val call=if(!tk||!v.voiceOn)null else({cc=true})
val mic={if(micOk(ctx))d.start(tg,hn())else ask.launch(RA)}
le(d.results.size,d.target){
if(d.target!=tg||d.results.isEmpty())return@le
val add=d.results.joinToString(" ")
d.results.clear()
ch(if(x.isEmpty()||x.last().isWhitespace())x+add else "$x $add")}
le(ac){
if(!ac)return@le
val on=v.voiceOn||withTimeoutOrNull(5000){snapshotFlow{v.voiceOn}.first{it}}==true
v.cn=false
if(!on)v.snack="Voice calls are off." else startCallNow()}
le(ad){
if(!ad)return@le
val on=v.asrOn||withTimeoutOrNull(1500){snapshotFlow{v.asrOn}.first{it}}==true
v.dn=false
if(!on)runCatching{focus.requestFocus()}else if(d.state==Dictation.State.IDLE)mic()}
val rec=d.state==Dictation.State.RECORDING&&d.target==tg
val grown=x.isNotEmpty()||rec
if(cc){
Rw(6.dp,FW.hm(48.dp)){
Pl("Cancel",w(1f)){cc=false}
Pl("Call",w(1f)){
cc=false
startCallNow()}}
return}
Cl(0.dp,FW.fw(0.86f).hm(48.dp)){
if(rec&&d.results.isNotEmpty())T(d.results.joinToString(" "),M.fw())
Rw(0.dp){
BasicTextField(x,ch,w(1f).focusRequester(focus),textStyle=Type.bodyMedium.copy(color=t.text),
cursorBrush=SolidColor(t.primary),maxLines=if(grown)4 else 1,
keyboardOptions=KeyboardOptions(imeAction=ImeAction.Done),keyboardActions=KeyboardActions(onDone={
fm.clearFocus()
if(x.isNotBlank())snd()
}),decorationBox={field->Box{
if(x.isEmpty()&&!rec)T(h)
field()}
})
if(!grown)Bt(v,x,tg,mic,snd,st,call)}
if(rec)Rr(d)else if(grown)Rw(0.dp,M.fw(),ha=Arrangement.End){Bt(v,x,tg,mic,snd,st,call)}}}
@C fun PA(desc:S,en:B=true,on:()->Unit,c:@C BoxScope.()->Unit){
Bx(M.sz(48.dp).clk(en,on).cd(desc),c=c)}
@C fun Bt(v:Vm,x:S,tg:S,mic:()->Unit,snd:()->Unit,st:(()->Unit)?,call:(()->Unit)?){
val t=Tk
val d=v.dictation
Rw(0.dp){
if(v.asrOn)PA("Dictate",en=d.state==Dictation.State.IDLE,on=mic){Ic(Icons.mic,20.dp)}
when{
x.isNotBlank()->PA("Send",on=snd){Ic(Icons.send,18.dp)}
st!=null->PA("Stop",on=st){Ic(Icons.stopped,18.dp)}
call!=null->PA("Start voice call",on=call){Ic(Icons.wave,18.dp)}else->Bx(M.sz(48.dp)){Ic(Icons.send,18.dp)}}}}
@C fun Rr(d:Dictation){
val t=Tk
Rw(2.dp,FW){
PA("Discard recording",on={d.drop()}){Ic(Icons.close,18.dp)}
T("%d:%02d".format(d.seconds/60,d.seconds%60))
PA("Stop dictating",on={d.stop()}){Ic(Icons.stopped,18.dp)}}}
class MainActivity:ComponentActivity(){
companion object{val CALL="com.hisamiowo.seimei.CALL"}
val v:Vm by viewModels()
override fun onCreate(savedInstanceState:Bundle?){
super.onCreate(savedInstanceState)
lifecycle.addObserver(object:DefaultLifecycleObserver{
override fun onStart(owner:LifecycleOwner)=v.start()
override fun onStop(owner:LifecycleOwner)=v.stop()
})
take(intent)
setContent{
CompositionLocalProvider(LocalAmbientModeManager provides rememberAmbientModeManager()){
val amb=ambient()
le(amb){v.amb(amb)}
WT(v.theme,v.customTheme){
val t=Tk
if(amb)Amb(v)else AppScaffold(containerColor=BK,timeText={
TimeText(contentPadding=PaddingValues(top=6.dp)){time->
timeTextCurvedText(time,CurvedTextStyle(color=t.text2,fontSize=Sm,fontWeight=FN,fontFamily=Sans))}
}){
Box(FS){
if(v.ph==Ph.Pair)Pr(v)else Nv(v)
if(v.ph==Ph.Ready)Box(M.align(AT).offset(0.dp,40.dp).sz(24.dp,48.dp).clk{v.pu(Sc.G)}.cd("Agents"))
Sn(v)}}}}}}
override fun onNewIntent(intent:I){
super.onNewIntent(intent)
take(intent)}
fun take(intent:I?){
val talk=intent?.component?.className?.endsWith(".Talk")==true
if((intent?.action==CALL||talk)&&v.ph==Ph.Ready){
v.go(Sc.H)
v.hp=0
if(talk&&CallService.call==null)v.cn=true
return}
val voice=intent?.action==I.ACTION_ASSIST||intent?.action==I.ACTION_VOICE_COMMAND||
intent?.component?.className?.endsWith(".Voice")==true
if(!voice||v.ph!=Ph.Ready)return
v.go(Sc.H)
v.hp=0
v.dn=true}}
@C fun Amb(v:Vm){
val dim=Color(0xFF8C8C8C)
val waiting=v.waiting+v.ag().count{it.state=="ask"}
val status=when{
CallService.call!=null->"Voice call active"
waiting>0->"$waiting waiting"
v.busy->"Working"
!v.online->"Offline"else->"Ready"}
Box(FS){
Cl(8.dp,M.align(AC),CH){
T(v.brand)
T(status)}}}
@C fun Nv(v:Vm){
val st=v.st
BackHandler(st.size>1||v.hp!=0){if(st.size>1)v.back()else v.hp=0}
Sw(v,st.last())}
@C fun Sw(v:Vm,s:Sc)=when(s){
Sc.H->Hm(v)
Sc.D->Dr(v)
Sc.G->Ag(v)
Sc.T->Th(v)
Sc.W->Wa(v)
Sc.F->Fl(v)
Sc.U->Us(v)
Sc.Q->St(v)
is Sc.A->v.page?.takeIf{it.kind==s.kind&&it.id==s.id}?.let{Ap(v,it)}?:Box(FS)}
@C fun Sn(v:Vm){
le(CallService.told){
CallService.told?.let{v.tell(it,null)}
CallService.told=null}
val text=v.snack?:return
le(text){delay(3500).also{v.snack=null}}
Bx(FS,AB){
Bx(M.hm(48.dp).clk{
v.snack=null
v.rt?.invoke().also{v.rt=null}
}){
T(text+if(v.rt!=null)". Tap to retry" else "")}}}
class QuickButton:Service(){
override fun onBind(intent:Intent?):IBinder?=null
override fun onStartCommand(intent:Intent?,flags:Int,startId:Int):Int{
val event=intent?.getIntExtra("ACTION_KEY_EVENT",-1)?:-1
val count=intent?.getIntExtra("ACTION_KEY_COUNT",0)?:0
val double=Settings.Global.getInt(contentResolver,"setting_action_button_start_method",0)==1
if(if(double)event==MULTI&&count==2 else event==PRESS)runCatching{
startActivity(I().setClassName(this,"com.hisamiowo.seimei.Talk").addFlags(I.FLAG_ACTIVITY_NEW_TASK))
}.onFailure{Log.w("seimei","quick button: cannot open the call: $it")}
stopSelf(startId)
return START_NOT_STICKY}
companion object{
val PRESS=2
val MULTI=5}}
class Pf(ctx:Context):BasePrefs(ctx,BuildConfig.SERVER){
override val allowMaterialYou=false}
object WK{
fun exists()=DeviceKey.exists()
fun delete()=DeviceKey.delete()
fun create():S=DeviceKey.create(null)
fun sign(n:S):S=DeviceKey.sign(n)}
object Ss{
@Volatile var api:Api?=null
val lock=Mutex()
class Unpaired:IOException("unpaired")
suspend fun login(ctx:Context,fresh:B=false):Api=lock.withLock{
val p=Pf(ctx)
api?.takeIf{!fresh&&it.token!=null&&it.base==p.server.trimEnd('/')+"/"}?.let{return it}
val d=p.device?:throw Unpaired()
val a=Api(p.server)
val n=try{a.post("api/devices/challenge",J().put("device",d)).str("nonce")}
catch(e:HttpError){if(e.code==401)throw Unpaired()else throw e}
val sig=withContext(Dispatchers.Default){WK.sign(n)}
a.token=a.post("api/devices/login",J().put("device",d).put("nonce",n).put("signature",sig)).str("token")
api=a
a}}
sealed interface Sc{
data object H:Sc
data object D:Sc
data object G:Sc
data object T:Sc
data object W:Sc
data object F:Sc
data object U:Sc
data object Q:Sc
data class A(val kind:S,val id:S):Sc}
enum class Ph{Pair,Ready}
class Vm(app:Application):BaseSeimeiModel<Pf>(app,Pf(app)){
val app get()=getApplication<Application>()
var ph by ms(if(prefs.device!=null&&WK.exists())Ph.Ready else Ph.Pair)
var pb by ms(false)
var pe by ms<S?>(null)
var st by ms(listOf<Sc>(Sc.H))
var hp by ms(0)
var rt:(()->Unit)?=null
var dn by ms(false)
var cn by ms(false)
var ia=false
var pca=0L
override val isReady get()=ph==Ph.Ready
override val clientName="watch"
override val activeTransport get()=foreground&&!ia
override val policy=StreamPolicy(66L,2500L,1500L,15*60_000L,60_000L,true,Store.CHAT_KEEP*2,true)
override fun tell(text:S,retry:(()->Unit)?){snack=text.also{rt=retry}}
override fun onPresenceView(view:S){Notify.onChat=view=="chat"}
override fun onSpeedChanged(speed:Double){CallService.call?.changeSpeed(speed)}
override suspend fun prepareStream(freshAuth:B){api=Ss.login(app,freshAuth)}
override fun onStreamOpen(){if(System.currentTimeMillis()-pca>policy.capsRefreshMs)rp()}
override fun onChatEvent(ev:J){if(ev.str("type")=="approval_done")Notify.settled(app,ev.str("aid"))}
override fun currentView():S=when(val top=st.last()){
Sc.H->if(hp==0)"chat" else "trajectory"
is Sc.A->if(top.kind=="session")"session" else "page"else->top.toString().lowercase()}
override fun onStreamError(e:Exception):B?=when(e){
is Ss.Unpaired->{
snack="This watch was unpaired on the server"
unpair()
false}
is HttpError->if(e.code==401)true else null else->null}
fun pair(ts:S,code:S){
if(pb)return
val sv=when(val a=address(ts.ifEmpty{prefs.server})){
is Address.Bad->return run{pe=a.why}
is Address.Ok->a.url}
pb=true
pe=null
viewModelScope.launch{
val a=Api(sv)
try{
val pub=withContext(Dispatchers.Default){WK.create()}
val name=Settings.Global.getString(app.contentResolver,Settings.Global.DEVICE_NAME)?:android.os.Build.MODEL
val r=a.post("api/devices/claim",J().put("code",code.trim().uppercase()).put("name",name).put("public_key",pub))
prefs.server=sv
prefs.device=r.str("device")
withContext(Dispatchers.IO){store.clear()}
Ss.api=null
ph=Ph.Ready
if(activeTransport)connect()
}catch(e:HttpError){
WK.delete()
pe=if(e.code==401)"Wrong or expired code" else "The server said: ${e.message}"
}catch(_:JSONException){WK.delete().also{pe="The server's answer made no sense"}}catch(_:IOException){
WK.delete()
pe="Couldn't reach ${sv.substringAfter("://").trimEnd('/')}"
}finally{pb=false}}}
fun unpair(){
stream?.cancel()
api.closeStream()
Ss.api=null
prefs.device=null
applyBrand(null)
setServerTheme(null)
WK.delete()
resetChatState()
viewModelScope.launch(Dispatchers.IO){store.clear()}
st=listOf(Sc.H)
ph=Ph.Pair}
fun pk(n:S){prefs.theme=n.also{theme=it}}
fun start(){
foreground=true
Notify.visible=!ia
Notify.clear(app)
if(activeTransport)cn()}
fun cn(){
if(isReady)connect().also{wakePage()}}
fun stop(){
foreground=false
Notify.visible=false
suspendTransport()}
fun amb(a:B){
if(ia==a)return
ia=a
if(a){
Notify.visible=false
suspendTransport()
}else if(foreground){
Notify.visible=true
Notify.clear(app)
cn()}}
fun all(f:(J)->B)=(workers.filter(f).map(::fromWorker)+sessions.map{fromSession(it,seen)}).filter{!it.archived}
fun ag()=all{it.str("state")in ACTIVE}
fun ra(n:Int):List<Agent>{
val rank=mapOf("ask" to 0,"work" to 1)
return all{it.str("state")!="released"}.sortedWith(compareBy<Agent>{rank[it.state]?:2}
.thenByDescending{it.since}).take(n)}
fun pu(s:Sc){
st=st+s
when(s){
Sc.T->loadThreads()
Sc.W,Sc.D->loadWatches()
Sc.F->loadGallery()
Sc.U->throttledCost{
val r=api.get("api/cost")
if(r.has("all"))cost=r}
is Sc.A->openPage(s.kind,s.id)else->{}}
presence()}
fun go(s:Sc){
val pg=page
if(pg!=null&&(s!is Sc.A||s.kind!=pg.kind||s.id!=pg.id))closePage()
st=st.filter{it==Sc.H}
if(s!=Sc.H)pu(s)else presence()}
fun back(){
if(st.size<=1)return
val top=st.last()
st=st.dropLast(1)
if(top is Sc.A)closePage()
presence()}
fun open(a:Agent)=pu(Sc.A(a.kind,a.id))
fun ps(n:Int){
if(hp!=n){
hp=n
presence()}}
fun sc(){
go(Sc.H)
hp=0
if(CallService.call!=null)return
viewModelScope.launch{
val a=try{Ss.login(app)}catch(_:Exception){return@launch tell("Couldn't reach the server",::sc)}
CallService.start(app,a,voiceSpeed)}}
fun send()=sendChat()
fun rp()=launchIo{
Notify.register(app,api,prefs)
AdbRelay.ready(api)
pca=System.currentTimeMillis()}}
typealias NM=NotificationManager
typealias PI=PendingIntent
class WearApp:Application(){
override fun onCreate()=super.onCreate().also{Notify.start(this)}.also{Cf.restore(this)}}
object Notify{
val CHANNELS=listOf(Triple("approval","Approvals",NM.IMPORTANCE_HIGH),
Triple("quiet","Quiet pings",NM.IMPORTANCE_LOW),Triple("ping","Pings",NM.IMPORTANCE_DEFAULT),
Triple("urgent","Urgent",NM.IMPORTANCE_HIGH))
@Volatile var visible=false
@Volatile var onChat=true
fun start(ctx:X){
val nm=ctx.getSystemService(NM::class.java)
for((id,name,importance)in CHANNELS)nm.createNotificationChannel(NotificationChannel(id,name,importance))
FcmCore.start(ctx,BuildConfig.FCM_APP,BuildConfig.FCM_KEY,BuildConfig.FCM_PROJECT,BuildConfig.FCM_SENDER)}
suspend fun register(ctx:X,api:Api,prefs:Pf)=FcmCore.register(ctx,api,prefs,BuildConfig.FCM_APP)
fun clear(ctx:X)=ctx.getSystemService(NM::class.java).cancelAll()
fun settled(ctx:X,aid:S)=ctx.getSystemService(NM::class.java).cancel("approval:$aid",0)
fun show(ctx:X,d:Map<S,S>){
val nm=ctx.getSystemService(NM::class.java)
val kind=NotificationCore.kind(d,CHANNELS.map{it.first}.toSet())?:return
val tag=d["tag"]?:kind
if(d["cancel"]=="1")return nm.cancel(tag,0)
if(!NotificationCore.shouldShow(d,visible,onChat,tag))return
val open=PI.getActivity(ctx,tag.hashCode(),I(ctx,MainActivity::class.java).addFlags(I.FLAG_ACTIVITY_SINGLE_TOP),
PI.FLAG_IMMUTABLE or PI.FLAG_UPDATE_CURRENT)
val body=d["body"].orEmpty()
val brand=Pf(ctx).brand
val title=d["title"].orEmpty().ifEmpty{brand}
val color=accent(ctx)
val n=NotificationCore.builder(ctx,kind,tag,title,body,open,color,d["alert"]=="1",d["group"])
val aid=d["aid"]
if(aid!=null){
val perm=d["perm"]=="1"
for((approve,label)in listOf(false to "Deny",true to "Allow")){
val pi=PI.getBroadcast(ctx,(aid+label).hashCode(),I(ctx,Decide::class.java)
.putExtra("aid",aid).putExtra("approve",approve).putExtra("option",if(!perm)null else if(approve)"once" else "deny"),
PI.FLAG_IMMUTABLE or PI.FLAG_UPDATE_CURRENT)
n.addAction(Notification.Action.Builder(Icon.createWithResource(ctx,R.drawable.ic_notify),label,pi).build())}}
nm.notify(tag,0,n.build())}
fun accent(ctx:X):Int=runCatching{
val p=Pf(ctx)
resolveTheme(ctx,p.theme,true,custom=p.customTheme,materialYou=false).primary.toArgb()
}.getOrElse{MOCHA.primary.toArgb()}}
class FcmService:FirebaseMessagingService(){
override fun onNewToken(token:S){Pf(this).pushToken=token}
override fun onMessageReceived(msg:RemoteMessage){
val d=msg.data
if(d["kind"]=="adb")d["id"]?.let{AdbRelay.wake(this,it)}else Notify.show(this,d)}}
class Decide:BroadcastReceiver(){
override fun onReceive(ctx:X,intent:I){
val aid=intent.getStringExtra("aid")?:return
val body=JSONObject().put("decision",if(intent.getBooleanExtra("approve",false))"approve" else "deny")
intent.getStringExtra("option")?.let{body.put("option",it)}
val done=goAsync()
CoroutineScope(Dispatchers.IO).launch{
try{Ss.login(ctx).post("api/approvals/$aid",body).also{Notify.settled(ctx,aid)}}
catch(e:Exception){if(e is HttpError&&e.code==409)Notify.settled(ctx,aid)else again(ctx,aid)}finally{done.finish()}}}
fun again(ctx:X,aid:S)=Notify.show(ctx,
mapOf("kind" to "approval","tag" to "approval:$aid","title" to "Couldn't send your answer",
"body" to "Tap to answer in ${Pf(ctx).brand}","test" to "1"))}
@C fun Ch(x:S,ic:ImageVector?=null,bold:S="",on:(()->Unit)?=null){
val t=Tk
Rw(6.dp,M.hm(if(on!=null)48.dp else 36.dp).let{if(on!=null)it.clk(on)else it}){
if(ic!=null)Ic(ic,14.dp)
if(bold.isNotEmpty())T(bold)
T(x,w(1f,false))}}
fun ww(w:Item.Worker):S=when(w.event){
"summoned"->listOf(modelName(w.model),w.effort).filter{it.isNotEmpty()}.joinToString(" ")
"done"->"finished"
"failed"->"failed"
"asking"->w.settled?.lowercase()?:"asks"else->w.event}
@C fun IR(it:Item,v:Vm,lane:S,onFold:(S)->Unit={}){
val t=Tk
when(it){
is Item.Day->T(dayLabel(it.t),FW)
is Item.Msg->if(it.role=="user")
Bb(it.text+if(it.images.isNotEmpty())"  [${plural(it.images.size, "photo", "photos")}]" else "")else T(it.text)
is Item.Fold->if(it.text.isNotEmpty())Ch(it.text.cap(),Icons.list){onFold(it.goto)}
is Item.Trig->T(it.text)
is Item.Note->T(it.text+if(it.n>1)" (${it.n}x)" else "")
is Item.Activity->Ch(activityStepsLabel(it.steps),
it.calls.lastOrNull()?.let{c->if(c.name=="mcp__seimei__workers")Icons.agents else toolIcon(c.name)}?:Icons.think)
is Item.Worker->{
val op={v.pu(Sc.A("worker",it.worker))}
if(it.event=="asking"&&it.settled==null&&it.text.isNotEmpty())
Cl(2.dp,FW){
T(it.name)
T(it.text)}else Cl(4.dp){
Ch(ww(it),bold=it.name,on=op)
if(it.event in setOf("done","failed")&&it.text.isNotEmpty()&&lane!="c")T(it.text)}}
is Item.Approval->Ac(it,v)
is Item.Shown->Pc(it.file,it.caption,v)
is Item.Sent->Ch(it.file.name,Icons.doc)
is Item.Artifact->Ch(it.artifact.title.ifEmpty{"Artifact"},Icons.code)
is Item.Hop->Cl(2.dp){
T("${it.from} -> ${it.to}")
if(it.text.isNotEmpty())T(it.text)}}}
@C fun Bb(x:S,on:(()->Unit)?=null){
if(on!=null)Bx(M.clk(on)){T(x)}else T(x)}
@C fun Ac(a:Item.Approval,v:Vm){
var sent by rm(a.aid){ms<B?>(null)}
val open=a.outcome==null&&sent==null
val sec=a.secret
val who=a.who.let{if(it.isEmpty()||it=="seimei")v.brand else it}
val title=if(sec!=null)"$who requested a secret: ${sec.label}"
else if(a.action=="question")"$who asked a question" else "$who wants to ${a.target.ifEmpty { a.action }}"
Cl(6.dp,FW){
T(title,M)
if(a.detail.isNotEmpty()&&sec==null)T(a.detail.take(400),FW)
if(open&&sec!=null)T("Enter this secret on your phone or web.",M)else if(open)Rw(6.dp){
Pl("Deny",w(1f)){
sent=false
v.decide(a,false){sent=null}}
Pl("Allow",w(1.4f)){
sent=true
v.decide(a,true){sent=null}}
}else{
val out=a.outcome?:if(sent==true)"approved" else "denied"
val word=when(out){
"approved"->if(sec!=null)"Given" else "Allowed"
"denied"->if(sec!=null)"Refused" else "Denied"
"expired"->"Expired"else->"Canceled"}
T(word+if(a.outcome==null)"…" else "",M)}}}
@C fun Pl(label:S,m:Mod=M,on:()->Unit)=Rw(0.dp,m.hm(48.dp).clk(on),ha=Arrangement.Center){T(label)}
@C fun Pc(name:S,caption:S,v:Vm,width:Dp=158.dp){
val img by produceState<ImageBitmap?>(null,name){
value=try{
val bytes=v.api.bytes("api/files/$name?w=thumb")
withContext(Dispatchers.Default){BitmapFactory.decodeByteArray(bytes,0,bytes.size)?.asImageBitmap()}
}catch(_:Exception){null}}
Cl(3.dp){
val b=img
if(b!=null)Image(b,caption,M.width(width),contentScale=ContentScale.FillWidth)else Box(M.sz(width,width*.6f))
if(caption.isNotEmpty())T(caption)}}
@C fun Sc(eb:(@C BoxScope.()->Unit)?=null,c:TransformingLazyColumnScope.(TS)->Unit){
val st=rememberTransformingLazyColumnState()
val spc=rememberTransformationSpec()
val bp=PaddingValues(16.dp,16.dp,36.dp,if(eb!=null)60.dp else 48.dp)
val ind:@C BoxScope.()->Unit={ScrollIndicator(st,M.align(AE))}
val bd:@C (PaddingValues)->Unit={p->
TransformingLazyColumn(state=st,contentPadding=p,verticalArrangement=Arrangement.spacedBy(4.dp),modifier=FS){c(spc)}}
if(eb!=null)ScreenScaffold(scrollState=st,contentPadding=bp,scrollIndicator=ind,edgeButton=eb){bd(it)}
else ScreenScaffold(scrollState=st,contentPadding=bp,scrollIndicator=ind){bd(it)}}
@C fun Cd(tg:Double,c:Color,r:(Double)->S)=T(r(tg))
@C fun Dr(v:Vm){
val t=Tk
@C fun Tm(x:S)=T(x)
Sc(eb={
EdgeButton(onClick={v.go(Sc.Q)},buttonSize=EdgeButtonSize.Small){
Icon(Icons.tune,"Settings",M.sz(18.dp))}
}){sp->item("seimei"){WR(v.brand,sp,on={v.go(Sc.H)})}
item("h-threads"){WR("Side threads",sp,on={v.go(Sc.T)})}
items(v.threads.take(3),key={"t"+it.str("id")}){th->val u=th.optInt("unread")
WR(th.str("name"),sp,r=if(u>0)({CB(u)})else null){v.go(Sc.A("thread",th.str("id")))}}
if(v.threadsArchived>0)item("arch"){WR("Archived",sp){v.go(Sc.T)}}
item("h-agents"){WR("Agents",sp,on={v.go(Sc.G)})}
items(v.ra(4),key={"a"+it.kind+it.id}){a->WR(a.name,sp){v.go(Sc.A(a.kind,a.id))}}
item("watches"){
val wb=v.panels.firstOrNull{it.id=="watches"}?.badge?.ifEmpty{null}?:v.watches.size.takeIf{it>0}?.toString()
WR("Watches",sp,r=wb?.let{{Tm(it)}}){v.go(Sc.W)}}
item("files"){WR("Files",sp){v.go(Sc.F)}}
item("usage"){
val w=v.usage?.optJSONObject("windows")?.optJSONObject("five_hour")
WR("Usage",sp,r=w?.let{{Tm(pct(it.optDouble("utilization")))}}){v.go(Sc.U)}}}}
@C fun Ag(v:Vm){
val all=v.ag()
fun by(st:S)=all.filter{it.state==st}.sortedByDescending{it.since}
val gs=listOf("Needs you" to by("ask"),"Working" to by("work"),"Idle" to by("idle"))
Sc{sp->if(all.isEmpty())item("none"){T("No agents")}
for((x,l)in gs){
if(l.isEmpty())continue
item("h$x"){T(x)}
itemsIndexed(l,key={_,a->a.kind+a.id}){i,a->Ar(a,sp){v.open(a)}}}}}
@C fun TI.Ar(a:Agent,sp:TS,on:()->Unit){
val t=Tk
Rw(8.dp,tm(sp).fw().hm(48.dp).clk(on)){
Bx(M.sz(24.dp)){}
T(a.name,w(1f))
if(a.line.isNotEmpty()&&a.state=="ask")T(a.line)}}
@C fun Ap(v:Vm,pg:Page){
val t=Tk
val a=when(pg.kind){
"worker"->fromWorker(pg.row)
"thread"->fromThread(pg.row)else->fromSession(pg.row,v.seen)}
val list=rememberLazyListState()
val runs=when(pg.kind){
"thread"->pg.row.str("state")in setOf("running","starting")
"worker"->pg.row.str("state")in ACTIVE&&pg.row.str("state")!="asking"else->false}
val follow=rememberFollow(list,Triple(pg.items.lastOrNull()?.key,pg.ask?.str("tool_id"),
pg.row.str("question")),pg.sent.size,force=pg.ask!=null)
SS(list){
Box(FS){
Cl(0.dp,FS,CH){
Bx(w(1f)){
Lg(list,r=30.dp){
pg.note?.let{n->item("note"){T(n)}}
val q=pg.row.str("question")
if(pg.kind=="worker"&&pg.row.str("state")=="asking"&&q.isNotEmpty())
item("wask"){T(q)}
pg.ask?.let{ask->item("ask"){Qn(v,ask)}}
items(pg.sent.reversed(),key={"p"+it.cid}){Bb(it.text)}
items(pg.items.asReversed(),key={it.key},contentType={it::class}){IR(it,v,"p")}}
JD(list,follow)}
Cm(pg.draft,{pg.draft=it},"Message ${a.name.ifEmpty { "agent" }}",pg.chatKey,v,
snd=v::pageSend,st=if(runs)({v.workerStop(pg)})else null)}
Ph(a)}}}
@C fun BoxScope.Ph(a:Agent){
val t=Tk
val word=if(a.state=="ask")"Needs you" else if(a.state=="work")"Working"else if(a.state=="done")"Finished" else "Idle"
Rw(0.dp,M.align(AT)){
T(a.name,w(1f,false))
T("  $word")}}
@C fun Qn(v:Vm,ask:J){
val t=Tk
val q=ask.optJSONArray("questions")?.optJSONObject(0)
var picked by rememberSaveable(ask.str("tool_id")){ms(0)}
Cl(2.dp,FW){
Cl(0.dp,FW){
T(q?.str("question")?:ask.str("text").ifEmpty{"A question"})}
val opts=q?.optJSONArray("options").objects()
for((i,o)in opts.withIndex()){
val n=i+1
Bx(FW.hm(48.dp).clk(picked==0&&ask.optBoolean("answerable",true)){
picked=n
v.pageAnswer(n){ok->if(!ok)picked=0}
},AS){T(o.str("label"))}}}}
@C fun Us(v:Vm){
val u=v.usage
val today=u?.optJSONObject("today")?.optJSONObject("sessions")
Sc{sp->val windows=usageWindows(u)
for((rowIdx,pair)in windows.chunked(2).withIndex()){
item("rings-$rowIdx"){
Rw(6.dp,tm(sp).fw(),ha=Arrangement.spacedBy(6.dp,CH)){
for((_,label,w)in pair){
val uu=w.optDouble("utilization",0.0)
val rs=w.optDouble("resets_at",0.0)
Cl(0.dp,w(1f),CH){
T(pct(uu))
T(label)
if(rs>0)T(resetText(rs).substringAfter(", "))}}}}}
if(today!=null&&today.length()>0){
item("h-today"){T("Agents & sessions")}
val rows=today.keys().asSequence().map{it to today.getJSONObject(it)}
.sortedByDescending{it.second.optLong("output")}.toList()
itemsIndexed(rows,key={_,r->"s"+r.first}){i,(name,s)->val turns=s.optInt("turns")
val input=s.optLong("input")+s.optLong("cache_read")+s.optLong("cache_write")
Uw(name.removePrefix("shikigami "),"${tokens(s.optLong("output"))} out, ${tokens(input)} in",sp){
T("$turns ${if (turns == 1) "turn" else "turns"}")}}}
val cost=v.cost
if(cost!=null){
item("h-cost"){T("Estimated cost")}
val wk=cost.optDouble("week_start",0.0)
val since=if(wk>0.0)sinceDayLabel(wk)else ""
val rows=listOf(Triple("day","Today",""),Triple("week","This week",since),Triple("all","All time",""))
.filter{cost.optJSONObject(it.first)!=null}
itemsIndexed(rows,key={_,r->"c"+r.first}){i,(key,label,sub)->val p=cost.getJSONObject(key)
Uw(label,listOf(sub,"%,d calls".format(java.util.Locale.US,p.optLong("messages")))
.filter{it.isNotEmpty()}.joinToString(", "),sp){
T(usd(p.optDouble("usd")))}}}}}
@C fun TI.Uw(title:S,sub:S,sp:TS,trail:@C ()->Unit){
Rw(6.dp,tm(sp).fw().hm(48.dp)){
Cl(2.dp,w(1f)){
T(title)
T(sub)}
trail()}}
@C fun Th(v:Vm){
val all=v.allThreads?:v.threads
val(archived,open)=all.partition{it.optBoolean("archived")}
Sc{sp->item("h"){T("Side threads")}
if(all.isEmpty())item("none"){T("No side threads")}
items(open,key={"o"+it.str("id")}){th->Tr(v,th,sp)}
if(archived.isNotEmpty())item("ha"){T("Archived")}
items(archived,key={"a"+it.str("id")}){th->Tr(v,th,sp)}}}
@C fun TI.Tr(v:Vm,th:J,sp:TS){
val u=th.optInt("unread")
WR(th.str("name"),sp,r=if(u>0)({CB(u)})else null){v.pu(Sc.A("thread",th.str("id")))}}
@C fun Wa(v:Vm){
Sc{sp->if(v.watches.isEmpty())item("none"){T("No watches")}
for((g,title)in WATCH_GROUPS){
val rows=v.watches.filter{it.str("group")==g}
if(rows.isEmpty())continue
item("h$g"){T(title)}
items(rows,key={"w"+it.str("id")}){w->WR(w.str("title"),sp,r=if(g=="time")({T(due(w.optDouble("at")))})else null)}}}}
@C fun Fl(v:Vm){
val items=v.gallery
Sc{sp->if(items!=null&&items.isEmpty())item("none"){T("No files yet")}
items(items.orEmpty().take(40),key={"f"+it.str("file")}){f->Box(tm(sp).fw()){
if(f.str("type")=="image")Pc(f.str("file"),"",v)else Cl(0.dp,FW){
T(f.str("name"))
val bytes=f.optLong("bytes")
if(bytes>0)T(sizeText(bytes))}}}}}
@C fun St(v:Vm){
val ctx=LocalContext.current
Sc{sp->item("h"){T("Theme")}
items(availableThemes(v.customTheme).filter{it!="material-you"},key={it}){name->
val label=if(name==CUSTOM_THEME)v.customTheme?.optString("name")?.ifEmpty{null}?:"Custom"else themeDisplayName(ctx,name)
WR(label,sp,on={v.pk(name)})}
item("server"){
T(v.prefs.server.substringAfter("://").trimEnd('/'),M.fw().padding(top=10.dp,start=16.dp,end=16.dp))}
item("version"){T(BuildConfig.VERSION_NAME,FW)}}}
@C fun Pr(v:Vm){
var server by rememberSaveable{ms(v.prefs.server)}
var code by rememberSaveable{ms("")}
var editServer by rememberSaveable{ms(v.prefs.server.isEmpty())}
Sc(eb={
EdgeButton(onClick={v.pair(server,code)},buttonSize=EdgeButtonSize.Small,enabled=!v.pb){
T(if(v.pb)"Pairing…" else "Pair")}
}){sp->if(editServer)item("server"){
FormField("Server address",server,{server=it})
}else item("server"){
Bx(FW.hm(48.dp).clk{editServer=true}){
T(server.substringAfter("://").trimEnd('/'))}}
item("code"){
FormField("Pairing code",code,{code=it})}
v.pe?.let{e->item("err"){T(e,M.fw().padding(top=4.dp,start=12.dp,end=12.dp))}}}}
typealias J=JSONObject
typealias A=JSONArray
typealias I=Intent
typealias X=Context
typealias IO=IOException
typealias Ex=IllegalStateException
typealias IA=IllegalArgumentException
typealias NI=AccessibilityNodeInfo
val WT=WatchTree
interface Element{
val cls:S?
val text:S?
val desc:S?
val id:S?
val bounds:IntArray
val visible:B
val clickable:B
val longClickable:B
val scrollable:B
val editable:B
val checkable:B
val checked:B
val focused:B
val password:B
val enabled:B
fun children():List<Element>}
object WatchTree{
val MAX=400
fun allowed(u:Int)=u==0||u==2000
fun flatten(e:Element,d:Int,refs:MutableList<Element>,nodes:A){
if(!e.visible||refs.size>=MAX)return
val k=keep(e)
if(k)refs.add(e).also{nodes.put(node(e,refs.size,d))}
for(c in e.children())flatten(c,if(k)d+1 else d,refs,nodes)}
fun keep(e:Element)=!e.text.isNullOrBlank()||!e.desc.isNullOrBlank()||!e.id.isNullOrBlank()||
e.clickable||e.longClickable||e.scrollable||e.editable||e.checkable
fun node(e:Element,ref:Int,d:Int):J{
val o=J().put("ref",ref).put("depth",d).put("cls",short(e.cls))
if(!e.password&&!e.text.isNullOrBlank())o.put("text",e.text)
if(!e.desc.isNullOrBlank())o.put("desc",e.desc)
val id=e.id?.substringAfter(":id/")
if(!id.isNullOrBlank())o.put("id",id)
val f=A()
if(e.clickable)f.put("click")
if(e.longClickable)f.put("long")
if(e.scrollable)f.put("scroll")
if(e.editable)f.put("edit")
if(e.checkable)f.put("check")
if(e.checked)f.put("checked")
if(e.focused)f.put("focused")
if(e.password)f.put("password")
if(!e.enabled)f.put("disabled")
if(f.length()>0)o.put("flags",f)
val b=e.bounds
return o.put("at",A().put((b[0]+b[2])/2).put((b[1]+b[3])/2))}
fun short(c:S?)=c?.substringAfterLast('.').orEmpty().ifEmpty{"View"}
fun name(e:Element):S{
val t=if(e.password)null else e.text?.takeIf{it.isNotBlank()}?:e.desc?.takeIf{it.isNotBlank()}
return if(t==null)short(e.cls)else "${short(e.cls)} \"${t.take(60)}\""}
fun forward(d:S):B?=if(d=="up"||d=="left")true else if(d=="down"||d=="right")false else null
val STREAMS=linkedMapOf("music" to AudioManager.STREAM_MUSIC,"alarm" to AudioManager.STREAM_ALARM,
"ring" to AudioManager.STREAM_RING,"notification" to AudioManager.STREAM_NOTIFICATION,
"call" to AudioManager.STREAM_VOICE_CALL)
fun adjust(c:S):Int?=if(c=="raise")AudioManager.ADJUST_RAISE
else if(c=="lower")AudioManager.ADJUST_LOWER else if(c=="mute")AudioManager.ADJUST_MUTE
else if(c=="unmute")AudioManager.ADJUST_UNMUTE else null}
class WatchControl:AccessibilityService(){
companion object{val SOCKET="seimei_watch"}
var server:LocalServerSocket?=null
@Volatile var running=false
var refs=mutableListOf<Element>()
class Node(val info:NI):Element{
override val cls get()=info.className?.toString()
override val text get()=info.text?.toString()
override val desc get()=info.contentDescription?.toString()
override val id get()=info.viewIdResourceName
override val bounds get()=Rect().also{info.getBoundsInScreen(it)}.let{intArrayOf(it.left,it.top,it.right,it.bottom)}
override val visible get()=info.isVisibleToUser
override val clickable get()=info.isClickable
override val longClickable get()=info.isLongClickable
override val scrollable get()=info.isScrollable
override val editable get()=info.isEditable
override val checkable get()=info.isCheckable
override val checked get()=info.isChecked
override val focused get()=info.isFocused
override val password get()=info.isPassword
override val enabled get()=info.isEnabled
override fun children()=(0 until info.childCount).mapNotNull{info.getChild(it)?.let(::Node)}}
override fun onServiceConnected(){
running=true
Thread(::serve,"seimei watch control").start()}
override fun onAccessibilityEvent(e:AccessibilityEvent?){}
override fun onInterrupt(){}
override fun onDestroy(){
running=false
server?.close()
Thread{try{LocalSocket().use{it.connect(LocalSocketAddress(SOCKET))}}catch(_:IO){}}.start()
super.onDestroy()}
fun serve(){
val s=try{LocalServerSocket(SOCKET)}catch(e:IO){
Log.w("seimei","watch control: cannot listen on $SOCKET: $e")
return}
server=s
while(running){
val c=try{s.accept()}catch(e:IO){break}
c.use{answer(it)}}}
fun answer(c:LocalSocket){
try{
if(!WT.allowed(c.peerCredentials.uid)){
Log.w("seimei","watch control: refused uid ${c.peerCredentials.uid}")
return}
c.soTimeout=10_000
val line=c.inputStream.bufferedReader().readLine()?:return
val r=try{J().put("result",handle(J(line)))}catch(e:Exception){J().put("error",e.message?:e.toString())}
c.outputStream.write("$r\n".toByteArray()).also{c.outputStream.flush()}
}catch(e:IO){Log.w("seimei","watch control: $e")}}
fun handle(r:J):Any=when(r.str("cmd")){
"tree"->tree()
"click"->click(element(r.getInt("ref")),r.optBoolean("long"))
"scroll"->scroll(element(r.getInt("ref")),r.str("direction"))
"set_text"->setText(if(r.has("ref"))element(r.getInt("ref"))else focused(),r.str("text"),r.optBoolean("enter"))
"volume"->volume(r)else->throw IA("no such request: ${r.str("cmd")}")}
fun tree():J{
val found=mutableListOf<Element>()
val wins=A()
for(w in windows.sortedByDescending{it.layer}){
val root=w.root?:continue
val nodes=A()
WT.flatten(Node(root),0,found,nodes)
val o=J().put("package",root.packageName?.toString().orEmpty()).put("active",w.isActive).put("nodes",nodes)
w.title?.let{o.put("title",it.toString())}
wins.put(o)}
refs=found
return J().put("screen",getSystemService(PowerManager::class.java).isInteractive)
.put("locked",getSystemService(KeyguardManager::class.java).isKeyguardLocked).put("windows",wins)}
fun element(ref:Int):Node{
val e=refs.getOrNull(ref-1)as Node??:throw IA("No element [$ref]: read ui_tree again.")
if(!e.info.refresh()||!e.info.isVisibleToUser)throw Ex("Element [$ref] is gone: read ui_tree again.")
return e}
fun focused():Node=Node(findFocus(NI.FOCUS_INPUT)?:throw Ex("No field has the focus: pass a ref."))
fun up(e:Node,test:(Node)->B):Node?{
var n:Node?=e
repeat(6){
val cur=n?:return null
if(test(cur))return cur
n=cur.info.parent?.let(::Node)}
return null}
fun click(e:Node,long:B):S{
val t=up(e){if(long)it.longClickable else it.clickable}
val a=if(long)NI.ACTION_LONG_CLICK else NI.ACTION_CLICK
if(t!=null&&t.info.performAction(a))return "${if (long) "Long-clicked" else "Clicked"} ${WT.name(t)}."
val b=e.bounds
val x=(b[0]+b[2])/2f
val y=(b[1]+b[3])/2f
if(!tap(x,y,if(long)800L else 50L))throw Ex("The tap on ${WT.name(e)} did not go through.")
return "Tapped ${WT.name(e)} at ${x.toInt()},${y.toInt()}."}
fun tap(x:Float,y:Float,ms:Long):B{
val s=GestureDescription.StrokeDescription(android.graphics.Path().apply{moveTo(x,y)},0,ms)
val d=CountDownLatch(1)
var ok=false
val sent=dispatchGesture(GestureDescription.Builder().addStroke(s).build(),object:GestureResultCallback(){
override fun onCompleted(g:GestureDescription?){
ok=true
d.countDown()}
override fun onCancelled(g:GestureDescription?){d.countDown()}
},null)
return sent&&d.await(ms+2000,TimeUnit.MILLISECONDS)&&ok}
fun scroll(e:Node,direction:S):S{
val forward=WT.forward(direction)?:throw IA("direction is up, down, left or right")
val t=up(e){it.scrollable}?:throw Ex("${WT.name(e)} does not scroll.")
val a=if(forward)NI.ACTION_SCROLL_FORWARD else NI.ACTION_SCROLL_BACKWARD
if(!t.info.performAction(a))return "${WT.name(t)} does not scroll further that way."
return "Scrolled ${WT.name(t)} ${if (forward) "forward" else "back"}."}
fun setText(e:Node,text:S,enter:B):S{
if(e.password)throw Ex("That is a password field: the user fills it.")
if(!e.editable)throw Ex("${WT.name(e)} is not a text field.")
val args=Bundle().apply{putCharSequence(NI.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE,text)}
if(!e.info.performAction(NI.ACTION_SET_TEXT,args))throw Ex("${WT.name(e)} refused the text.")
val name=WT.short(e.cls)
if(!enter)return "Set the text of $name."
if(!e.info.performAction(AccessibilityAction.ACTION_IME_ENTER.id))return "Set the text of $name\u003b it has no enter."
return "Set the text of $name and pressed enter."}
fun volume(r:J):J{
val audio=getSystemService(AudioManager::class.java)
val name=r.str("stream","music")
val stream=WT.STREAMS[name]?:throw IA("stream is one of ${WT.STREAMS.keys.joinToString()}")
try{
if(r.has("set")){
val level=r.getInt("set").coerceIn(audio.getStreamMinVolume(stream),audio.getStreamMaxVolume(stream))
audio.setStreamVolume(stream,level,0)}
if(r.has("change")){
val dir=WT.adjust(r.str("change"))?:throw IA("change is raise, lower, mute or unmute")
audio.adjustStreamVolume(stream,dir,0)}
}catch(e:SecurityException){throw Ex("The watch keeps the $name volume: ${e.message}")}
val streams=A()
for((n,s)in WT.STREAMS)streams.put(J().put("stream",n).put("level",audio.getStreamVolume(s))
.put("min",audio.getStreamMinVolume(s)).put("max",audio.getStreamMaxVolume(s)).put("muted",audio.isStreamMute(s)))
return J().put("streams",streams)}}
class AdbRelay:Service(){
companion object{
val ADBD=5555
fun wake(ctx:X,id:S){
try{ctx.startForegroundService(I(ctx,AdbRelay::class.java).putExtra("id",id))}
catch(e:IllegalStateException){Log.w("seimei","adb relay: cannot start: $e")}}
suspend fun ready(api:Api){api.post("api/adb/ready")}}
val scope=CoroutineScope(SupervisorJob()+Dispatchers.IO)
var open=0
val sockets=ConcurrentHashMap.newKeySet<Socket>()
override fun onBind(intent:Intent?):IBinder?=null
override fun onCreate(){
super.onCreate()
getSystemService(NotificationManager::class.java)
.createNotificationChannel(NotificationChannel("adb","ADB relay",NotificationManager.IMPORTANCE_MIN))}
override fun onStartCommand(intent:Intent?,flags:Int,startId:Int):Int{
val n=NotificationCompat.Builder(this,"adb").setSmallIcon(R.drawable.ic_notify)
.setContentTitle("ADB relay").setOngoing(true).build()
startForeground(10,n,ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
val id=intent?.getStringExtra("id")
if(id==null){
if(open==0)stopSelf()
return START_NOT_STICKY}
open++
scope.launch{
try{relay(id)}finally{withContext(Dispatchers.Main){if(--open==0)stopSelf()}}}
return START_NOT_STICKY}
suspend fun relay(id:S){
val api=try{Ss.login(this)}catch(e:Exception){
Log.w("seimei","adb relay: no login: $e")
return}
val adbd=Socket()
sockets.add(adbd)
val missing=try{
adbd.connect(InetSocketAddress("127.0.0.1",ADBD),3000)
adbd.tcpNoDelay=true
null
}catch(e:IO){"adbd is not listening on $ADBD"}
val done=CompletableDeferred<Unit>()
api.socket("api/adb/ws?id=$id",object:WebSocketListener(){
override fun onOpen(webSocket:WebSocket,response:Response){
if(missing!=null){
webSocket.close(1011,missing)
return}
Log.i("seimei","adb relay: open")
scope.launch{fromAdbd(adbd,webSocket)}}
override fun onMessage(webSocket:WebSocket,bytes:ByteString){
try{adbd.getOutputStream().write(bytes.toByteArray())}catch(e:IO){webSocket.close(1011,"adbd closed")}}
override fun onClosing(webSocket:WebSocket,code:Int,reason:S){webSocket.close(1000,null)}
override fun onClosed(webSocket:WebSocket,code:Int,reason:S){done.complete(Unit)}
override fun onFailure(webSocket:WebSocket,t:Throwable,response:Response?){
Log.w("seimei","adb relay: $t")
done.complete(Unit)}
})
done.await()
adbd.close()
sockets.remove(adbd)
Log.i("seimei","adb relay: closed")}
fun fromAdbd(adbd:Socket,ws:WebSocket){
val buf=ByteArray(64*1024)
try{
val input=adbd.getInputStream()
while(true){
val n=input.read(buf)
if(n<0)break
while(ws.queueSize()>(1 shl 20))Thread.sleep(20)
if(!ws.send(buf.toByteString(0,n)))return}
}catch(e:IO){}
ws.close(1000,null)}
override fun onDestroy(){
sockets.forEach{it.close()}
scope.cancel()
super.onDestroy()}}
typealias C=Composable
typealias S=String
typealias B=Boolean
typealias Mod=Modifier
typealias TS=TransformationSpec
typealias TI=TransformingLazyColumnItemScope
val M=Modifier
val Sm=12.sp
val FS=M.fillMaxSize()
val FW=M.fillMaxWidth()
val CV=Alignment.CenterVertically
val CH=Alignment.CenterHorizontally
val AC=Alignment.Center
val AT=Alignment.TopCenter
val AB=Alignment.BottomCenter
val AE=Alignment.CenterEnd
val AS=Alignment.CenterStart
val FN=FontWeight.Normal
val BK=Color.Black
fun Mod.fw(f:Float=1f)=fillMaxWidth(f)
fun Mod.hm(h:Dp)=heightIn(min=h)
fun Mod.sz(w:Dp,h:Dp=w)=size(w,h)
fun Mod.clk(f:()->Unit)=clickable(onClick=f)
fun Mod.clk(en:B,f:()->Unit)=clickable(enabled=en,onClick=f)
fun Mod.cd(x:S)=semantics{contentDescription=x}
fun RowScope.w(f:Float,fill:B=true)=Modifier.weight(f,fill)
fun ColumnScope.w(f:Float,fill:B=true)=Modifier.weight(f,fill)
fun<T>ms(v:T)=mutableStateOf(v)
@C fun<T>rm(vararg k:Any?,c:()->T):T=remember(*k,calculation=c)
@C fun Rw(sp:Dp=0.dp,m:Mod=M,va:Alignment.Vertical=CV,
ha:Arrangement.Horizontal=Arrangement.spacedBy(sp),c:@C RowScope.()->Unit)=
Row(m,verticalAlignment=va,horizontalArrangement=ha,content=c)
@C fun Cl(sp:Dp=0.dp,m:Mod=M,ha:Alignment.Horizontal=Alignment.Start,c:@C ColumnScope.()->Unit)=
Column(m,verticalArrangement=Arrangement.spacedBy(sp),horizontalAlignment=ha,content=c)
@C fun Bx(m:Mod=M,ca:Alignment=AC,c:@C BoxScope.()->Unit)=Box(m,contentAlignment=ca,content=c)
@C fun WT(n:S,cu:JSONObject?=null,c:@C ()->Unit){
val x=LocalContext.current
val t=rm(n,cu){resolveTheme(x,n,true,custom=cu,materialYou=false)}
val cs=rm(t){
with(t){
ColorScheme(primary=primary,primaryContainer=primaryContainer,onPrimary=onPrimary,
onPrimaryContainer=onPrimaryContainer,surfaceContainerLow=BK,surfaceContainer=container,
surfaceContainerHigh=containerHigh,onSurface=text,background=BK,onBackground=text,
error=error,onError=onError,errorContainer=errorContainer,onErrorContainer=onErrorContainer)}}
MaterialTheme(colorScheme=cs,typography=Typography(defaultFontFamily=Sans),motionScheme=MotionScheme.expressive()){
CompositionLocalProvider(LocalTokens provides t,content=c)}}
@C fun isLargeWatch():B=LocalConfiguration.current.screenWidthDp>=225
@C fun ambient()=LocalAmbientModeManager.current?.currentAmbientMode is AmbientMode.Ambient
@C fun T(x:S,m:Mod=M)=Text(x,m)
@C fun Ic(v:ImageVector,s:Dp=16.dp)=Icon(v,null,M.sz(s))
@C fun TI.tm(sp:TS):Mod=
M.transformedHeight(this,sp).graphicsLayer{with(sp){applyContainerTransformation(scrollProgress)}}
@C fun TI.WR(n:S,sp:TS,l:(@C ()->Unit)?=null,r:(@C RowScope.()->Unit)?=null,on:(()->Unit)?=null){
Row(tm(sp).fw().hm(48.dp).let{if(on!=null)it.clk(on)else it},
verticalAlignment=CV,horizontalArrangement=Arrangement.spacedBy(8.dp)){
if(l!=null)Bx(M.sz(20.dp)){l()}
T(n,w(1f))
r?.invoke(this)}}
@C fun CB(n:Int)=T(if(n>99)"99+" else "$n")
