package com.hisamiowo.seimei
import android.app.Activity as Act
import android.app.Notification
import android.content.ActivityNotFoundException as ANF
import android.content.ContentResolver as CR
import android.content.ContentValues as CV
import android.content.pm.PackageManager as PM
import android.content.pm.ServiceInfo as SI
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.ImageDecoder as ID
import android.graphics.drawable.AnimatedImageDrawable as AID
import android.os.Environment as Env
import android.provider.MediaStore as MS
import android.provider.OpenableColumns as OC
import android.security.keystore.KeyPermanentlyInvalidatedException as KPIE
import android.security.keystore.UserNotAuthenticatedException as UNA
import android.util.Log as L
import android.webkit.MimeTypeMap as MTM
import androidx.compose.runtime.*import androidx.compose.runtime.mutableStateOf as ms
import androidx.compose.ui.graphics.asImageBitmap
import androidx.core.content.FileProvider as FP
import androidx.lifecycle.viewModelScope
import com.hisamiowo.seimei.shared.R
import java.io.ByteArrayOutputStream as BAOS
import java.io.File
import java.io.InputStream as IS
import java.util.Base64
import kotlinx.coroutines.*import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
typealias S=String
typealias B=Boolean
typealias Ex=Exception
typealias J=org.json.JSONObject
typealias JA=org.json.JSONArray
typealias U=android.net.Uri
typealias Cx=android.content.Context
typealias I=android.content.Intent
typealias D=kotlinx.coroutines.Dispatchers
typealias IB=androidx.compose.ui.graphics.ImageBitmap
typealias Att=Attachment
typealias Doc=Attachment.Doc
typealias Photo=Attachment.Photo
typealias IOE=java.io.IOException
typealias CE=kotlinx.coroutines.CancellationException
typealias NC=kotlinx.coroutines.NonCancellable
typealias HE=HttpError
typealias JE=org.json.JSONException
typealias NM=android.app.NotificationManager
typealias PI=android.app.PendingIntent
typealias BR=android.content.BroadcastReceiver
typealias App=android.app.Application
fun J.sl(k:S):Lst<S> =optJSONArray(k).strList()
fun J.h(k:S):B=has(k)&&!isNull(k)
fun CharSequence.nn():B=isNotEmpty()
fun Collection<*>.nn():B=isNotEmpty()
fun S.oe(d:S):S=ifEmpty{ d}
fun S.rp(p:S):S=removePrefix(p)
fun now():Long=System.currentTimeMillis()
inline fun<T>tc(block:()->T):T?=runCatching(block).getOrNull()
inline fun<T>td(d:T,block:()->T):T=runCatching(block).getOrDefault(d)
fun jmap(o:J):Map<S,S> =o.keys().asSequence().associateWith{ o.s(it)}
enum class Phase{ Pair,Locked,Ready}
data class Shared(val text:S,val cE:Lst<U>)
class Prefs(c:Cx):BasePrefs(c,BuildConfig.SERVER){ var keyGuard:KeyGuard
 get()=KeyGuard.of(str("keyGuard"),p.getBoolean("keyAuth",true))
 set(v)=p.edit().putString("keyGuard",v.pref).remove("keyAuth").apply()
 var ss:S?
 get()=str("seedSent")
 set(v)=put("seedSent",v)
 var aO:S?
 get()=str("upEndpoint")
 set(v)=put("upEndpoint",v)
 var aG:S?
 get()=str("listenSecret")
 set(v)=put("listenSecret",v)
 var cL:B
 get()=p.getBoolean("listen",true)
 set(v)=p.edit().putBoolean("listen",v).apply()
 var bD:B
 get()=p.getBoolean("askedNotifications",false)
 set(v)=p.edit().putBoolean("askedNotifications",v).apply()
 var saved:S
 get()=str("saved","{}")
 set(v)=put("saved",v)
 var boardOpen:S
 get()=str("boardOpen","{}")
 set(v)=put("boardOpen",v)}
fun themeTokens(c:Cx,name:S,dark:B,accent:S?,custom:J?=null,flavor:S="mocha"):Tokens=
resolveTheme(c,name,dark,accent,custom,flavor,materialYou=true)
fun notificationAccent(c:Cx):Int=notificationAccent(c,Prefs(c))
val APP_ICONS=fM("default" to "Default","arcticon" to "Arcticon")
fun al(c:Cx,ck:S)=
android.content.ComponentName(c,"com.hisamiowo.seimei.Icon"+ck.replaceFirstChar{it.uppercase()})
fun appIcon(c:Cx):S=if(c.packageManager.getComponentEnabledSetting(al(c,"arcticon"))==
PM.COMPONENT_ENABLED_STATE_ENABLED)"arcticon" else "default"
fun setAppIcon(c:Cx,icon:S){ val Z=c.packageManager
 Z.setComponentEnabledSetting(al(c,icon),PM.COMPONENT_ENABLED_STATE_ENABLED,PM.DONT_KILL_APP)
 for((o,_)in APP_ICONS)if(o!=icon)Z.setComponentEnabledSetting(al(c,o),
 PM.COMPONENT_ENABLED_STATE_DISABLED,PM.DONT_KILL_APP)}
class CallService:BaseCallService(){ companion object:CallServiceHost(CallService::class.java){
  fun start(c:Cx,api:Api,speed:Double?):B=startWith(c,api,speed,Prefs(c).voiceEcho)
  override fun saveEcho(c:Cx,echo:Double){Prefs(c).voiceEcho=echo}}
 override val host:CallServiceHost get()=Companion
 override val foregroundTypes:Int get()=SI.FOREGROUND_SERVICE_TYPE_MICROPHONE
 override fun notice():Notification{  val Z=call
  val cl=PI.getActivity(this,0,I(this,MainActivity::class.java),PI.FLAG_IMMUTABLE)
  fun cm(l:S,w:S,cn:Int)=Notification.Action.Builder(android.graphics.drawable.Icon.createWithResource(this,
   R.drawable.ic_notify),l,PI.getService(this,cn,I(this,CallService::class.java).setAction(w),
   PI.FLAG_IMMUTABLE)).build()
  return Notification.Builder(this,"call").setSmallIcon(R.drawable.ic_notify).setColor(aP.accent(this))
   .setContentTitle(CallNotice.TITLE).setContentText(Z?.label?:"").setContentIntent(cl).setOngoing(true)
   .setCategory(Notification.CATEGORY_CALL).setWhen(since).setShowWhen(true).setUsesChronometer(true)
   .apply{for((l,w) in CallNotice.actions(Z?.muted==true))
    addAction(cm(l,w,if(w==CallServiceHost.MUTE)1 else 2))}.build()
 }}
class Seimei(app:App):BaseSeimeiModel<Prefs>(app,Prefs(app)){
 val sb=viewModelScope.async(D.IO){if(pf.device!=null)store.read(Store.TASKS)else null}
 var bs:Job?=null
 val saved=try{J(pf.saved)}catch(e:JE){J()}
 val auth=AuthState(if(pf.device!=null&&DeviceKey.exists())Phase.Locked else Phase.Pair)
 .apply{pairServer.value=pf.server.ifEmpty{null}
  lastServer.value=pf.server}
 var phase by auth.phase
 var iP by auth.authBusy
 var iQ by auth.authError
 var iR by auth.pairServer
 var iS by auth.serverError
 var iT by auth.lastServer
 var iU by auth.loggedOut
 val hB=BoardState().apply{boardOpen.value=try{J(pf.boardOpen)}catch(e:JE){J()}}
 var jL by hB.board
 var boardOpen by hB.boardOpen
 var jM by hB.taskArch
 var iV by hB.taskArchOpen
 var iW by hB.taskArchQuery
 val hD=SearchState()
 var aF by hD.query
 var aR by hD.hits
 var iX by hD.searched
 var bY by hD.more
 var iY by hD.searching
 var sr=0
 val hR=UpdateState<dX>()
 var iZ by hR.release
 var jA by hR.checking
 var jB by hR.installAllowed
 var jC by hR.about
 var lc=0L
 val gQ=FileState<aZ,ArtifactRef>().apply{savedIds.value=saved.keys().asSequence().toSet()}
 var jD by gQ.saving
 var jE by gQ.savedIds
 var jF by gQ.picturesSaved
 var jG by gQ.picturesSaving
 var jH by gQ.localPreview
 var jI by gQ.localImageViewer
 var jJ by gQ.openArtifact
 var aJ by ms<Map<S,aA>>(emptyMap())
 var aQ by ms("")
 var th by ms("")
 var aL by ms(false)
 var goto by ms<S?>(null)
 var aH by ms(false)
 var aY by ms(false)
 var dD by ms("chat")
 var said by ms("")
 var eF:(Fn)?=null
 var aW="Undo"
 var gP by ms(0)
 var dR by ms(0)
 var cW by ms(false)
 var bW by ms("")
 var aE by ms(false)
 var aM by ms("")
 var jK by ms<Lst<Att>>(hU())
 var bJ by ms<S?>(null)
 val laneSpot=HashMap<S,Triple<Int,Int,B>>()
 val ic get()=dD=="chat"&&page==null&&foreground
 var eS=0L
 var bg=0L
 var af=0L
 var ts=true
 var gZ:S?=null
 var ps:Shared?=null
 var sj:Job?=null
 val ol=Mutex()
 val pf get()=prefs
 val ap get()=getApplication<App>()
 var at:Lst<Att>
 get()=jK
 set(v){jK=v}
 fun go(Z:suspend CoroutineScope.()->Unit)=viewModelScope.launch{Z()}
 fun hG(Z:suspend CoroutineScope.()->Unit)=viewModelScope.launch(D.IO){Z()}
 fun hF(Z:suspend CoroutineScope.()->Unit)=viewModelScope.launch(NC){Z()}
 suspend fun<T>io(Z:suspend()->T):T=withContext(D.IO){Z()}
 suspend fun<T>nc(Z:suspend()->T):T=withContext(D.IO+NC){Z()}
 suspend fun<T>cpu(Z:suspend()->T):T=withContext(D.Default){Z()}
 fun err(e:HE):S?=tc{J(e.body).s("error")}?.ifEmpty{null}
 fun wo(e:HE):Int=runCatching{J(e.body).i("wait")}.getOrDefault(0)
 fun iA(e:HE):S{val w=wo(e)
  return when{e.code==401&&w>0->"Too many attempts. Try again in ${w}s."
   e.code==401->"Incorrect password."
   e.code==403->"Address mismatch. Use the server's configured origin URL." else->"Sign-in failed (HTTP ${e.code})."}}
 fun rs(e:Ex):S=(e.message?:e.javaClass.simpleName).take(120)
 fun ue(e:Ex):S=if(e is IOE)errorOf(e)else(e.message?:e.javaClass.simpleName)
 suspend fun pe(Z:S,co:J=J(),ignore:Set<Int> =emptySet()):S?=try{api.post(Z,co)
  null}catch(e:IOE){if(e is HE&&e.code in ignore)null else errorOf(e)}
 suspend fun pr(Z:S,cp:J=J(),ignore:Set<Int> =emptySet()):Pair<J?,S?> =
 try{api.post(Z,cp)to null}catch(e:IOE){if(e is HE&&e.code in ignore)null to null else null to errorOf(e)}
 fun lp(Z:S,cq:J=J(),onOk:(J)->Unit={},onFail:Sf={snack=it}){
  go{try{onOk(api.post(Z,cq))}catch(e:IOE){onFail(errorOf(e))}}}
 fun ua(Z:Doc,prepare:suspend()->()->IS,remove:Fn,fail:(Ex)->Unit,cleanup:Fn={}){
  Z.job=go{try{val cr=prepare()
    Z.id=api.upload(Z.name,cr).s("id")}catch(e:Ex){if(e is CE)throw e
    remove()
    fail(e)}finally{Z.uploading=false
    cleanup()}}}
 suspend fun rb(Z:CR,u:U,n:S):ByteArray=io{oi(Z,u,n).use{it.readBytes()}}
 fun cv(n:S,Z:S,m:S):CV=CV().apply{put(MS.MediaColumns.DISPLAY_NAME,n)
  put(MS.MediaColumns.MIME_TYPE,m)
  put(MS.MediaColumns.RELATIVE_PATH,Z)
  put(MS.MediaColumns.IS_PENDING,1)}
 suspend fun sm(Z:U,v:CV,cs:S):U?{val ct=ap.contentResolver
  val u=tc{io{ct.insert(Z,v)}}?:return null
  suspend fun N(){nc{runCatching{ct.delete(u,null,null)}}}
  val cu=tc{io{ct.openOutputStream(u)}}
  if(cu==null){N()
   return null}
  try{cu.use{api.download(cs,it)}
   io{ct.update(u,CV().apply{put(MS.MediaColumns.IS_PENDING,0)},null,null)}
   return u}catch(e:Ex){N()
   throw e}}
 fun sc(Z:ByteArray,cw:Int,cx:Fn={}):Bitmap=ID.decodeBitmap(ID.createSource(Z)){d,cy,_->
  d.allocator=ID.ALLOCATOR_SOFTWARE
  val s=maxOf(cy.size.width,cy.size.height)
  if(s>cw){cx()
   val f=cw.toFloat()/s
   d.setTargetSize((cy.size.width*f).toInt(),(cy.size.height*f).toInt())}}
 fun lv(Z:U,cz:S):B=try{ap.startActivity(I(I.ACTION_VIEW).setDataAndType(Z,mo(cz))
  .addFlags(I.FLAG_GRANT_READ_URI_PERMISSION or I.FLAG_ACTIVITY_NEW_TASK))
  true}catch(_:ANF){false}
 fun fl(){aP.live=api
  phase=Phase.Ready
  st()
  cH()
  bE()
  ps?.fB{ps=null
   iB(it)}}
 suspend fun uk(a:Act,g:KeyGuard):Unlock=when(g){  KeyGuard.Fingerprint->fingerprint(a,DeviceKey.signer(),brand)
  KeyGuard.ScreenLock->{try{DeviceKey.signer()}catch(e:UNA){}
   screenLock(a,brand)}
  KeyGuard.Open->Unlock.Ok(DeviceKey.signer())}
 override val policy=StreamPolicy(maxChatEvents=800)
 override val isReady get()=phase==Phase.Ready
 override val clientName="phone"
 override fun currentView()=when{page?.kind=="session"->"session"
  page!=null->"page" else->dD}
 override fun asrScreen()=if(page!=null)"agents" else dD
 override fun onPresenceView(view:S){aP.onChat=view=="chat"
  if(view=="chat")aP.cancel(ap,"reply")}
 override fun onBrandChanged(brand:S)=aP.cG(ap)
 override fun onServerThemeChanged(){themeMode=pf.themeMode
  accent=pf.accent}
 override fun onSpeedChanged(speed:Double){CallService.call?.changeSpeed(speed)}
 override fun onStreamOpen(){awaySince=null
  ts=true
  if(dD=="tasks")eb()}
 override suspend fun onBeforeRestore(){if(jL==null){jL=sb.await()
   gZ=jL?.toString()}}
 override fun onHistoryMeta(r:J){if(r.has("harnesses"))ah(r)}
 override fun onHistoryLoaded()=iF()
 override fun onChatReset(){eS=0
  aH=false}
 override fun onChatTrimmed(firstKeptId:Long){if(firstKeptId>0L){eS=firstKeptId
   aH=eS>1L}}
 override fun onExtraStreamEvent(type:S,ev:J){if(type=="tasks")tb(ev)}
 override fun onWorkersTaken(){if(dD=="agents")ra()}
 override fun onThreadsTaken(moved:B){if(dD=="threads"&&(aE||moved))loadThreads()}
 override fun onThreadViewed(iL:Page)=ss(iL)
 override fun onPageClosed(){if(dD=="chat")unread=0
  presence()}
 override fun onConnectStart(scope:CoroutineScope,began:Long):Job{awaySince=null
  return scope.launch{delay(G)
   if(!online&&awaySince==null)awaySince=began}}
 override fun onStreamError(e:Ex):B?=if(e is HE&&e.code==401){lk()
  false}else null
 override fun onStreamDisconnected(wasOnline:B,began:Long){
  if(wasOnline)awaySince=now()else if(awaySince==null)awaySince=began}
 override fun onChatEvent(ev:J){if(eS==0L&&ev.has("id")){eS=ev.getLong("id")
   aH=eS>1}
  val Z=ev.s("type")
  if(Z=="voice"&&ev.s("who")=="partner")CallService.call?.clearSaying()
  if(Z=="approval_done")aP.settled(ap,ev.s("aid"))
  if(now()/1000.0-ev.d("t",0.0)<60)iE(ev)?.fB{said=it}
  if(!ic&&!ev.inTraj()&&Z in setOf("assistant","approval","worker","image","file","artifact"))
  unread++}
 fun ah(Z:J?){val p=parseHarnesses(Z)
  if(p.map.isNotEmpty())aJ=p.map
  if(p.default.nn())aQ=p.default
  if(p.thread.nn())th=p.thread}
 fun cJ(){go{tc{api.get("api/auth/me")}?.fB{setServerTheme(it.o("theme"))}
   tc{api.get("api/hello")}?.fB(::ah)}}
 fun hf(da:B)=(if(da)th else "").oe(aQ).oe(harness)
 fun bK(row:J,thread:B=false):Lst<S> =harnessModels(row,aJ,hf(thread))
 fun cA(row:J,thread:B=false):Lst<S> =harnessEfforts(row,aJ,hf(thread))
 fun iE(Z:J):S?=when(Z.s("type")){"assistant"->"$brand replied"
  "approval"->{val db=Z.s("who").fB{if(it.bB()||it=="seimei")brand else it}
   when(Z.s("action")){"question"->"$db asked a question"
    "secret"->"$db requested a secret" else->"$db wants to ${Z.s("target").oe(Z.s("action"))}"}}
  "approval_done"->when(Z.s("outcome")){"approved"->"Allowed"
   "denied"->"Denied" else->"Canceled"}
  "worker"->when(Z.s("event")){"asking"->"${Z.s("name")} asks: ${bX(Z.s("text"))}"
   "done"->"${Z.s("name")} finished"
   "failed"->"${Z.s("name")} failed" else->null}else->null}
 override fun tell(text:S,retry:(Fn)?){if(retry!=null){eF=retry
   aW="Retry"}
  snack=text}
 fun cS(typed:S){if(iP)return
  iS=null
  val a=address(typed)
  if(a is Address.Bad)return run{iS=a.why}
  val Z=a as Address.Ok
  iP=true
  go{val dc="${Z.shown} is not a $brand server."
   try{val dd=Api(Z.url).get("api/hello")
    if(dd.has("seimei")){if(dd.has("name"))applyBrand(dd.s("name"))
     setServerTheme(dd.o("theme"))
     ah(dd)
     iR=Z.url
     iQ=null}else iS=dc}catch(e:Ex){if(e is CE)throw e
    iS=when{e is HE->if(e.code==421)"Address mismatch. Use the server's configured origin URL." else dc
     e is IOE->"Can't reach ${Z.shown}." else->dc}}finally{iP=false}}}
 fun eC(){iT=iR.orEmpty()
  iR=null
  iQ=null}
 fun pair(iN:Act,name:S,code:S="",password:S=""){val Z=iR?:return
  if(iP)return
  iP=true
  iQ=null
  go{api=Api(Z)
   try{val de=keyGuard(iN)
    fc()
    val K=if(password.bB())code else{try{api.postAsPage("api/auth/password",J().p("password",password))}
     catch(e:HE){if(e.code!=401)throw e
      iQ=iA(e)
      return@go}
     api.postAsPage("api/devices/pair").getString("code")}
    val dg=cpu{DeviceKey.create(de)}
    val r=api.post("api/devices/claim",J().p("code",K).p("name",name.hC()).p("public_key",dg))
    pf.server=Z
    pf.keyGuard=de
    pf.device=r.getString("device")
    api.endPageSession()
    phase=Phase.Locked
    iP=false
    unlock(iN)}catch(e:Ex){if(e is CE)throw e
    DeviceKey.delete()
    iQ=when(e){is HE->when(e.code){401->"Invalid or expired code."
      403->"Address mismatch. Use the server's configured origin URL." else->"Request failed (HTTP ${e.code})."}
     is JE->"Unexpected response from server."
     is IOE->"Can't reach ${Z.substringAfter("://")}." else->"Couldn't create device key."}}finally{
    withContext(NC){api.endPageSession()}
    iP=false}}}
 fun unlock(iN:Act){if(iP||phase!=Phase.Locked)return
  iP=true
  iQ=null
  go{try{val Z=pf.device?:return@go up(null)
    val dh=try{api.post("api/devices/challenge",J().p("device",Z)).getString("nonce")}catch(e:HE){
     if(e.code==401)return@go up("This phone was unpaired on the server. Pair it again with a new code.")
     throw e}
    val di=pf.keyGuard
    val dj=try{uk(iN,di)}catch(e:KPIE){return@go up(di.invalidated)}
    val dk=when(dj){is Unlock.Ok->dj.signer
     Unlock.Cancelled->return@go
     is Unlock.Failed->{iQ=dj.why
      return@go}}
    val dl=DeviceKey.sign(dk,dh)
    val r=api.post("api/devices/login",J().p("device",Z).p("nonce",dh).p("signature",dl))
    api.token=r.getString("token")
    fl()}catch(e:Ex){if(e is CE)throw e
    iQ=when(e){is HE->"Sign-in failed (HTTP ${e.code})."
     is IOE->"Can't reach server." else->"Couldn't sign in with device key."}}finally{iP=false}}}
 fun dG(password:S){if(iP||phase!=Phase.Locked||password.bB())return
  iP=true
  iQ=null
  go{try{api.postAsPage("api/auth/password",J().p("password",password))
    fl()}catch(e:HE){iQ=iA(e)}catch(e:IOE){iQ="Couldn't reach the server"}
   finally{iP=false}}}
 fun fY(){bJ="Sending…"
  go{bJ=try{api.post("api/devices/push/test")
    "Sent"}catch(e:HE){
    if(e.code==409)"This phone has no notifications registered yet" else "The server said: ${e.message}"
    }catch(e:IOE){"Couldn't reach the server"}}}
 fun cH()=launchIo{aC.register(ap,api,pf)}
 fun up(Z:S?){aC.fX(ap,pf)
  DeviceKey.delete()
  pf.device=null
  applyBrand(null)
  setServerTheme(null)
  api.token=null
  aP.live=null
  auth.reset()
  phase=Phase.Pair
  iQ=Z
  fc()}
 fun fc(){eS=0
  aH=false
  hB.reset()
  resetChatState()
  hG{store.clear()}}
 fun gX()=lk(byHand=true)
 fun lk(byHand:B=false){auth.reset()
  iU=byHand
  clearLive()
  stream?.cancel()
  stopPagePoll()
  api.closeStream()
  api.token=null
  hF{api.endPageSession()}
  aP.live=null
  online=false
  phase=Phase.Locked}
 fun cF(name:S?=null,mode:S?=null,accent:S?=null,flavor:S?=null){if(name!=null){pf.theme=name
   theme=name}
  if(mode!=null){pf.themeMode=mode
   themeMode=mode}
  if(accent!=null){pf.accent=accent
   this.accent=accent}
  if(flavor!=null){pf.flavor=flavor
   this.flavor=flavor}}
 fun gO(){val F=wallpaperSeed(ap)?:return
  if(F==pf.ss)return
  go{try{api.post("api/theme",J().p("seed",F))
    pf.ss=F}catch(e:Ex){L.w("seimei","could not send the wallpaper seed: $e")}}}
 fun onStart(){foreground=true
  CallService.call?.trackLevels=true
  if(ic)unread=0
  aP.visible=true
  aP.eT=Long.MAX_VALUE
  aP.clear(ap)
  jB=aU.eY(ap)
  if(phase!=Phase.Ready)return
  if(now()-lc>UC)bE()
  if(bg>0&&now()-bg>LA)return lk()
  connect()
  wakePage()
  gO()}
 fun onStop(){foreground=false
  CallService.call?.trackLevels=false
  aP.visible=false
  bg=now()
  aP.eT=bg+LA
  fb()
  suspendTransport()}
 fun st(){if(foreground){connect()
   wakePage()}
  gO()}
 fun fZ()=connect()
 fun iF(){eS=events.dI()?.l("id")?:0
  aH=eS>1
  rebuild()}
 fun fJ(){if(aY||!aH)return
  go{if(!ol.tryLock())return@go
   try{op(200)}finally{ol.unlock()}}}
 suspend fun op(Z:Int){if(!aH)return
  aY=true
  try{val dm=api.get("api/history?before=$eS&limit=$Z").getJSONArray("events")
   if(dm.length()>0){events.addAll(0,List(dm.length()){dm.getJSONObject(it)})
    eS=events[0].l("id")
    rebuild()}
   aH=dm.length()>0&&eS>1}catch(_:IOE){}finally{aY=false}}
 fun bQ(l:S,key:S?=null){lane=l
  goto=key
  dD=when(l){"t"->"trajectory"
   "k"->"tasks" else->"chat"}
  if(l=="k")eb()
  if(l=="c"&&page==null)unread=0
  presence()}
 fun dW(r:ReplyTo){replyTo=r
  aL=true
  bQ("c")}
 fun eP(){replyTo=null}
 fun tb(b:J){val Z=b.i("archived")!=jL?.i("archived")
  val dn=b.s()
  jL=b
  ts=false
  if(iV&&Z)bP()
  if(dn==gZ)return
  bs?.cancel()
  bs=go{delay(1200)
   val dq=jL?.toString()?:return@go
   if(dq==gZ)return@go
   gZ=dq
   nc{store.write(Store.TASKS,dq)}}}
 fun fb(){if(bs?.isActive!=true)return
  bs?.cancel()
  bs=null
  val Z=jL?.toString()?:return
  if(Z==gZ)return
  gZ=Z
  hF{store.write(Store.TASKS,Z)}}
 fun eb(){if(!ts||!online)return
  ts=false
  lb()}
 fun lb()=launchIo{tb(api.get("api/tasks"))}
 fun gE(id:S,done:B,j:B=true){val b=jL?:return
  val Z=b.copyWith()
  Z.a("tasks").objects().dI{it.s("id")==id}?.fB{it.p("state",if(done)"done" else "open")
   it.p("done_at",if(done)now()/1000.0 else J.NULL)}
  jL=Z
  go{try{api.post("api/tasks/${id.removePrefix("#")}/tick",J().p("done",done))
    if(j){eF={gE(id,!done,false)}
     snack=if(done)"Task done" else "Task reopened"}
    if(iV)bP()}catch(e:IOE){snack=errorOf(e)
    lb()}}}
 fun bP()=launchIo{jM=api.get("api/tasks/archive").a("tasks").objects()}
 fun dE(name:S,open:B){boardOpen=boardOpen.copyWith(name to open)
  pf.boardOpen=boardOpen.s()}
 fun show(t:S){dD=t
  when(t){"chat"->{lane="c"
    if(page==null)unread=0}
   "trajectory"->lane="t"
   "tasks"->{lane="k"
    eb()}
   "agents"->ra(force=true)
   "threads"->{aE=false
    loadThreads()}
   "watches"->loadWatches()
   "files"->loadGallery()
   "usage"->cQ()}
  presence()}
 fun ra(force:B=false){val t=now()
  if(!force&&t-af<2000)return
  af=t
  launchIo{val Z=api.get("api/workers").getJSONArray("workers").objects()
   allWorkers=Z
   val V=Z.bI{it.b("archived")}.map{Store.pageKey("worker",it.s("id"))}
   io{V.forEach(store::drop)}}}
 fun aD(id:S)=openPage("worker",id)
 fun aS(id:S)=openPage("thread",id)
 fun openSession(pid:Long)=openPage("session",pid.s())
 fun cR(iL:Page){
  if(iL.kind=="worker")launchIo{iL.metrics=api.get("api/workers/${iL.id}/metrics").o("metrics")}}
 fun bV(quote:ReplyTo?=null){opening++
  stopPagePoll()
  val Z=J().p("name","").p("state","new")
  if(quote!=null)Z.p("quote",J().p("id",quote.id).p("text",quote.text))
  page=Page("thread","").also{it.row=Z}
  presence()}
 fun ss(Z:Page){sj?.cancel()
  sj=go{delay(800)
   if(page!==Z||!foreground||Z.id.bB())return@go
   try{api.post("api/threads/${Z.id}/seen",J().p("last",Z.last))}catch(_:IOE){}}}
 fun dP(row:J){val Z=row.s("id")
  fun dr(dt:Lst<J>)=dt.map{if(it.s("id")==Z)it.merged(row)else it}
  threads=dr(threads)
  allThreads=allThreads?.fB(::dr)
  page?.hA{it.kind=="thread"&&it.id==Z}?.fB{it.row=it.row.merged(row)
   markPageDirty(it)}}
 suspend fun dF(id:S):Result<S>{val(r,Z)=pr("api/threads/$id/summary")
  return if(r!=null)Result.success(r.s("text"))else Result.failure(IOE(Z?:"Request failed."))}
 suspend fun eV(id:S,text:S):S?{val Z=pe("api/threads/$id/post",J().p("text",text))
  if(Z==null){eF={closePage()
    show("chat")}
   aW="Show"
   snack="Sent to $brand"}
  return Z}
 suspend fun eU(id:S,model:S):S?{val(r,Z)=pr("api/threads/$id/tune",J().p("model",model))
  if(r!=null)dP(r)
  return Z}
 suspend fun cV(id:S,body:J):S?{val(r,Z)=pr("api/threads/$id/shikigami",body)
  if(r!=null){r.o("thread")?.fB(::dP)
   val du=r.s("worker")
   eF={aD(du)}
   aW="Open"
   snack="Summoned ${r.s("name")}"}
  return Z}
 fun eL(id:S){go{val Z=try{api.post("api/panels/watches/remove",J().p("id",id))
    null}catch(e:HE){if(e.code==404){val Z=pe("api/watches/$id/remove")
     if(Z==null){watches=watches.bI{it.s("id")!=id}
      snack="Removed"}else snack=Z
     loadWatches()
     return@go}
    errorOf(e)}catch(e:IOE){errorOf(e)}
   if(Z!=null)snack=Z else{watches=watches.bI{it.s("id")!=id}
    snack="Removed"}
   loadWatches()}}
 fun eJ(id:S){
  lp("api/workers/$id/send",J().p("text","Please retry.").p("files",JA()),onOk={snack="Retrying"})}
 fun search(q:S,more:B=false){val Z=++sr
  if(q.isBlank()){iX=""
   aR=hU()
   bY=false
   iY=false
   return}
  val C=if(more)aR.lastOrNull()?.fB{java.math.BigDecimal.valueOf(it.d("t")).toPlainString()}else null
  iY=true
  go{try{val r=api.get("api/search?q="+java.net.URLEncoder.encode(q,"UTF-8")+(C?.fB{"&before=$it"}?:""))
    if(Z!=sr)return@go
    val dv=r.arr("hits").objects()
    aR=if(C!=null)aR+dv else dv
    bY=r.b("more")
    iX=q}catch(e:IOE){if(Z==sr)snack=errorOf(e)}finally{if(Z==sr)iY=false}}}
 fun gF(h:J){when(h.s("in")){"thread"->aS(h.s("log"))
   "worker"->aD(h.s("log"))else->go{val Z=h.l("id")
    ol.withLock{while(aH&&eS>Z){val X=eS
      op(minOf(eS-Z+20,1000L).toInt())
      if(eS==X)break}}
    show("chat")
    bQ(if(h.s("lane")=="t")"t" else "c","e$Z")}}}
 fun fm(Z:U):Pair<S,Long> =try{
  ap.contentResolver.query(Z,arrayOf(OC.DISPLAY_NAME,OC.SIZE),null,null,null)?.use{c->
   if(c.moveToFirst())(c.getString(0)?:"file")to(if(c.isNull(1))-1L else c.getLong(1))else null}
  }catch(e:Ex){null}?:("file" to-1L)
 fun oi(Z:CR,u:U,n:S):IS=Z.openInputStream(u)?:throw IOE("cannot read $n")
 fun ig(n:S,m:S):B=m=="image/gif"||n.endsWith(".gif",true)
 fun hE(n:S):S="$n is larger than 50 MB."
 fun ds(Z:Page?,d:Doc,dw:B){if(Z!=null)Z.files=if(dw)Z.files+d else Z.files-d
  else at=if(dw)at+d else at-d}
 fun df(Z:Page?,d:Doc,e:Ex){if(Z!=null)Z.note=when(e){is SecurityException->"Can't read ${d.name}."
   is IOE->"Couldn't upload ${d.name}: ${errorOf(e)}" else->"Couldn't upload ${d.name}."}else{
   chat.local(if(e is SecurityException)"Can't read ${d.name}. Share it again from the source app."
   else "Couldn't upload ${d.name}: ${ue(e)}")
   publish()}}
 fun bZ(cE:Lst<U>,mimeHint:S?=null,hold:Any?=null){val Z=page?:return
  val dx=ap.contentResolver
  for(u in cE){if(Z.files.size>=bL)break
   val(dy,dz)=fm(u)
   val m=dx.getType(u)?.hA{it.nn()}?:mimeHint.orEmpty()
   val n=nameWithExt(dy,m)
   if(dz>MF){Z.note=hE(n)
    continue}
   val ea=m in iC||m.hQ("image/")||n.endsWith(".gif",true)
   val ec=ig(n,m)
   val d=Doc(n,null,gif=ec)
   ds(Z,d,true)
   ua(d,prepare={val b=if(hold!=null||ea){val x=rb(dx,u,n)
     if(x.size.toLong()>MF)throw IOE(hE(n))
     if(ea)d.preview=cpu{dp(x)}
     if(isGifBytes(x)){d.name=nameWithExt(dy,"image/gif")
      d.gif=ec||isAnimatedGif(x)}
     x}else null
    if(b!=null)({b.inputStream()})else{io{oi(dx,u,n).close()}
     ({oi(dx,u,n)})}},remove={ds(Z,d,false)},fail={df(Z,d,it)},cleanup={hold?.hashCode()})}}
 fun eW(d:Doc){val Z=page?:return
  Z.files=Z.files-d
  d.job?.cancel()}
 override fun onVoiceNote(target:S,wav:ByteArray){val n="voice-note.wav"
  val Z=if(target=="chat")null else page?.hA{it.chatKey==target}?:return
  if((Z?.files?.size?:at.count{it is Doc})>=bL)return
  val d=Doc(n)
  ds(Z,d,true)
  ua(d,prepare={{wav.inputStream()}},remove={ds(Z,d,false)},fail={e->
   if(Z!=null)Z.note="Couldn't upload $n: ${ue(e)}" else{chat.local("Couldn't upload $n: ${ue(e)}")
    publish()}})}
 fun aX(a:Agent,on:B,j:B=true){val Z="api/${a.kind}s/${a.id}/archive"
  sa(a,on)
  if(on&&page?.fB{it.kind==a.kind&&it.id==a.id}!=true)
  hG{store.drop(Store.pageKey(a.kind,a.id))}
  if(j){eF={aX(a,!on,false)}
   snack="${if (on) "Archived" else "Unarchived"} ${a.name}"}
  go{val ed=try{api.post(Z,J().p("archived",on))
    null}catch(e:HE){err(e)?:"Couldn't ${if (on) "archive" else "unarchive"} ${a.name}"}
   catch(e:IOE){"Couldn't reach the server"}
   if(ed!=null){sa(a,!on)
    eF=null
    snack=ed}}}
 fun sa(a:Agent,Z:B){
  fun z(ee:Lst<J>,key:S)=ee.map{if(it.str(key)==a.id)it.copyWith("archived" to Z)else it}
  when(a.kind){"worker"->{workers=z(workers,"id")
    allWorkers=allWorkers?.fB{z(it,"id")}}
   "thread"->{threads=z(threads,"id")
    allThreads=allThreads?.fB{z(it,"id")}}else->sessions=z(sessions,"pid")}
  page?.hA{it.kind==a.kind&&it.id==a.id}?.fB{it.row=it.row.copyWith("archived" to Z)
   markPageDirty(it)}}
 fun dZ(id:S)=launchIo{api.post("api/workers/$id/settle")}
 suspend fun cZ(iL:Page,body:J):S?=try{iL.row=iL.row.merged(api.post("api/workers/${iL.id}/tune",body))
  markPageDirty(iL)
  cR(iL)
  null}catch(e:HE){err(e)?:e.body.hC().take(200).ifEmpty{"Request failed (HTTP ${e.code})."}}
 catch(_:IOE){"Can't reach server."}
 suspend fun eA(id:S):S?=pe("api/workers/$id/laptop")
 fun gH(iL:Page){val Z=iL.kind=="worker"
  lp(if(Z)"api/workers/${iL.id}/release" else "api/sessions/${iL.id}/adopt",onOk={if(Z){closePage()
    snack="Moved ${iL.row.s("name")} to your terminal."}else snack="Approve the handoff card in Chat."})}
 fun cQ(force:B=false)=throttledCost(force=force){coroutineScope{
   val O=async{tc{api.get(if(force)"api/usage?refresh=1" else "api/usage")}}
   val W=async{tc{api.get("api/cost")}}
   val P=async{tc{api.get("api/usage/today")}}
   O.await()?.fB{if(it.s("type")=="usage")usage=it}
   W.await()?.fB{if(it.has("all"))cost=it}
   P.await()?.fB{if(it.s("type")=="usage_today")usageToday=it}}}
 fun eM(key:S){usageHarness=key
  pf.usageHarness=key}
 fun dQ()=CallService.start(ap,api,voiceSpeed)
 fun send()=sendChat(at,replyTo){at=hU()
  replyTo=null
  if(lane!="c")lane="c"}
 fun eO(p:Pending){pending.remove(p)
  if(p.text.nn())edit(if(draft.isBlank())p.text else "$draft\n${p.text}")
  val Z=p.sending.bI{it!is Doc||it.id!=null}
  if(Z.nn())at=at+Z
  if(replyTo==null&&p.reply!=null)replyTo=p.reply
  aL=true}
 fun fK(onFail:Fn={}){lp("api/interrupt",onFail={snack=it
   onFail()})}
 fun eX(aid:S,value:S,landed:(S?)->Unit){
  go{landed(pe("api/approvals/$aid/secret",J().p("value",value),setOf(409)))}}
 fun eB(name:S,done:Fn){go{
   pe("api/secrets/$name/delete",ignore=setOf(404))?.fB{snack="Couldn't delete $name: $it"}
   done()}}
 fun attach(cE:Lst<U>)=ai(cE,mimeHint=null,hold=null)
 fun cC(cE:Lst<U>,mimeHint:S?,hold:Any?)=ai(cE,mimeHint,hold)
 fun ai(Z:Lst<U>,mimeHint:S?,hold:Any?){val ef=ap.contentResolver
  go{try{for(u in Z){val(eg,eh)=fm(u)
     if(eh>MF){chat.local(hE(eg))
      publish()
      continue}
     try{val ei=rb(ef,u,eg)
      if(ei.size.toLong()>MF){chat.local(hE(eg))
       publish()
       continue}
      val m=ef.getType(u)?.hA{it.nn()}?:mimeHint.orEmpty()
      if(isAnimatedGif(ei)){val n=nameWithExt(eg,"image/gif")
       val ej=cpu{dp(ei)}
       if(ei.size<=MB&&ej!=null&&at.count{it is Photo}<aT)
       at=at+Photo(Base64.getEncoder().encodeToString(ei),ej,gif=true)
       else if(at.count{it is Doc}<bL)ub(n,ei,ej,true)}else{if(at.count{it is Photo}>=aT)break
       at=at+cpu{hW(ei,m)}}}catch(e:Ex){chat.local("Couldn't read that image")
      publish()}}}finally{hold?.hashCode()}}}
 fun ub(n:S,Z:ByteArray,ek:IB?,el:B){val d=Doc(n,ek,gif=el)
  ds(null,d,true)
  ua(d,prepare={{Z.inputStream()}},remove={ds(null,d,false)},fail={df(null,d,it)})}
 fun gY(a:Att){at=at-a
  if(a is Doc)a.job?.cancel()}
 fun cT(cE:Lst<U>){val Z=ap.contentResolver
  val A=mutableListOf<U>()
  for(u in cE){val(n,em)=fm(u)
   val m=Z.getType(u).orEmpty()
   if((m in iC||n.endsWith(".gif",true))&&at.count{it is Photo}+A.size<aT){A+=u
    continue}
   if(at.count{it is Doc}>=bL)break
   if(em>MF){chat.local(hE(n))
    publish()
    continue}
   val d=Doc(n,null,gif=ig(n,m))
   ds(null,d,true)
   ua(d,prepare={io{oi(Z,u,n).close()}
    ({oi(Z,u,n)})},remove={ds(null,d,false)},fail={df(null,d,it)})}
  if(A.nn())attach(A)}
 fun hM(s:Shared){show("chat")
  if(phase==Phase.Ready&&(api.token!=null||api.pageSession))iB(s)else ps=s}
 fun iB(s:Shared){
  if(s.text.isNotBlank())edit(fM(draft.trimEnd(),s.text.hC()).bI{it.nn()}.hT("\n"))
  if(s.cE.nn())cT(s.cE)}
 fun bE(){if(!aU.enabled||jA)return
  jA=true
  lc=now()
  go{try{val a=api.get("api/app")
    val Z=a.i("code")
    iZ=if(a.b("available")&&Z>BuildConfig.VERSION_CODE)
    dX(a.s("version"),Z,a.l("size"))else null}catch(e:IOE){}catch(e:JE){}finally{jA=false}}}
 fun dH(){val r=iZ?:return
  if(aU.state is aB.bF)return
  go{aU.gG(ap,api,r)}}
 suspend fun sd(n:S,Z:S):U{val y=n.replace('/','_').ifBlank{"download"}
  sm(MS.Downloads.EXTERNAL_CONTENT_URI,cv(y,Env.DIRECTORY_DOWNLOADS+"/seimei",mo(y)),Z)?.fB{return it}
  val en=io{(ap.getExternalFilesDir(Env.DIRECTORY_DOWNLOADS)?:File(ap.filesDir,"downloads")).apply{mkdirs()}}
  var eo=File(en,y)
  if(eo.exists()){val b=y.substringBeforeLast('.',y)
   val e=y.substringAfterLast('.',"").fB{if(it.bB()||b==y)"" else ".$it"}
   eo=File(en,"${b}_${now()}$e")}
  try{io{eo.outputStream()}.use{api.download(Z,it)}
   return FP.getUriForFile(ap,"${ap.packageName}.files",eo)}catch(e:Ex){nc{eo.delete()}
   throw e}}
 fun gI(f:FileRef){if(f.id in jD)return
  val h=saved.s(f.id).hA{it.nn()}?.fB(U::parse)
  if(h!=null&&ex(h)){of(h,f)
   return}
  fg(f.id)
  jD=jD+f.id
  go{try{val u=sd(f.name,"api/uploads/${f.id}")
    saved.p(f.id,"$u")
    pf.saved="$saved"
    jE=jE+f.id}catch(e:Ex){if(e!is CE){
     chat.local(if((e as?HE)?.code==404)"${f.name} has expired on the server"
     else "Couldn't download ${f.name} (${rs(e)})")
     publish()}}finally{jD=jD-f.id}}}
 fun fg(Z:S){if(saved.remove(Z)!=null){pf.saved="$saved"
   jE=jE-Z}}
 fun ex(u:U):B=try{ap.contentResolver.query(u,arrayOf(OC.DISPLAY_NAME),null,null,null)?.use{it.count>0}==true
  }catch(e:Ex){false}
 fun of(u:U,f:FileRef){
  if(!lv(u,f.name)){chat.local("No app on this phone opens ${f.name}. It's in Downloads/seimei.")
   publish()}}
 fun dp(Z:ByteArray,ep:Int=256):IB?=try{sc(Z,ep).asImageBitmap()}catch(_:Ex){null}
 fun hW(Z:ByteArray,eq:S):Att{val g=isGifBytes(Z)
  if(isAnimatedGif(Z)&&Z.size<=MB)
  return Photo(Base64.getEncoder().encodeToString(Z),dp(Z)?:sc(Z,256).asImageBitmap(),gif=true)
  var M=false
  val E=sc(Z,MX){M=true}
  val Q=eq in setOf("image/png","image/gif","image/webp")
  val er=if(!M&&Q&&Z.size<=3_500_000)Z else{
   val f=Bitmap.createBitmap(E.width,E.height,Bitmap.Config.ARGB_8888)
   try{Canvas(f).apply{drawColor(android.graphics.Color.WHITE)
     drawBitmap(E,0f,0f,null)}
    BAOS().also{f.compress(Bitmap.CompressFormat.JPEG,85,it)}.toByteArray()}finally{f.recycle()}}
  val es=dp(Z)?.also{E.recycle()}?:E.asImageBitmap()
  return Photo(Base64.getEncoder().encodeToString(er),es,gif=g)}
 suspend fun li(Z:S,et:Int):IB?=try{cpu{sc(api.bytes(Z),et).asImageBitmap()}}catch(_:Ex){null}
 suspend fun fV(name:S,full:B=false):IB?=
 li(if(full)"api/files/$name" else "api/files/$name?w=thumb",if(full)4096 else 2048)
 data class aZ(val name:S,val path:S,val lines:Lst<S>,val start:Int=0,
 val end:Int=0,val fI:B=false,val error:S?=null)
 suspend fun dJ(a:ArtifactRef):S=api.text(a.url.ifEmpty{"api/artifacts/${a.id}"})
 fun cO(a:ArtifactRef){val e=if(a.kind=="svg")".svg" else ".html"
  val c=a.title.hC().replace(Regex("[^a-zA-Z0-9._ -]+"),"_").trimStart('.').oe("artifact")
  val Z=if(c.endsWith(e,true))c else "$c$e"
  val p=a.url.trimStart('/').ifEmpty{"api/artifacts/${a.id}"}+"?download=1"
  go{try{sd(Z,p)
    tell("Saved $Z to Downloads",null)}catch(e:Ex){if(e!is CE)tell("Couldn't download $Z (${rs(e)})",null)}}}
 fun hS(p:S):S=java.net.URLEncoder.encode(p,"UTF-8").replace("+","%20")
 fun bH(H:S){val t=parseFileUri(H)
  val p=t.path
  if(p.isBlank())return
  val Z=p.substringAfterLast('/').oe("file")
  go{try{val r=api.get("api/local?path=${hS(p)}")
    when(r.s("kind")){"image"->jI=r.str("path",p)
     "text"->{val a=r.a("lines")?:JA()
      val eu=List(a.length()){a.optString(it)}
      jH=aZ(r.str("name",Z),r.str("path",p),eu,t.start,t.end,r.b("truncated"))}
     else->bG(r.str("path",p),r.str("name",Z),openAfter=true)}}catch(e:Ex){if(e is CE)throw e
    val m=when((e as?HE)?.code){403->"Path is denied by server policy"
     404->"File not found on host"
     400->"Not a regular file" else->"Could not load file"}
    jH=aZ(Z,p,hU(),error=m)}}}
 suspend fun dA(path:S,full:B=false):IB?=
 li("api/local?raw=1${if (full) "" else "&w=thumb"}&path=${hS(path)}",if(full)4096 else 1600)
 fun sp(k:S,Z:S,ew:S,ey:S,ez:Fn){if(k in jG||k in jF)return
  jG=jG+k
  go{try{sm(MS.Images.Media.EXTERNAL_CONTENT_URI,cv(Z,Env.DIRECTORY_PICTURES+"/seimei",mo(ew)),ey)
    ?:throw IOE("no Pictures")
    jF=jF+k}catch(e:Ex){if(e!is CE)ez()}finally{jG=jG-k}}}
 fun cN(path:S){val Z=path.substringAfterLast('/').oe("image.png")
  sp("local:$path",Z,Z,"api/local?raw=1&download=1&path=${hS(path)}"){tell("Couldn't save $Z",null)}}
 fun bG(path:S,name:S,openAfter:B=false){go{try{
    val u=sd(name,"api/local?raw=1&download=1&path=${hS(path)}")
    if(openAfter&&lv(u,name))return@go
    tell("Saved $name to Downloads",null)}catch(e:Ex){if(e!is CE)tell("Couldn't download $name (${rs(e)})",null)}}}
 fun eK(name:S){sp(name,"seimei-${name.take(8)}.${name.substringAfterLast('.')}",name,"api/files/$name"){
   chat.local("Couldn't save the picture")
   publish()}}
 companion object{val G=8000L
  val LA=5*60_000L
  val MX=1568
  val aT=6
  val bL=10
  val MB=5 shl 20
  val MF=50L shl 20
  val iC=setOf("image/jpeg","image/png","image/webp","image/gif")
  fun isGifBytes(raw:ByteArray):B=raw.size>=6&&String(raw,0,6).fB{it=="GIF87a"||it=="GIF89a"}
  fun isAnimatedGif(raw:ByteArray):B=isGifBytes(raw)&&td(false){ID.decodeDrawable(ID.createSource(raw))is AID}
  fun nameWithExt(name:S,fU:S):S{if('.' in name)return name
   val Y=when(fU){"image/gif"->"gif"
    "image/webp"->"webp"
    "image/png"->"png"
    "image/jpeg"->"jpg" else->return name}
   return "${name.oe("image")}.$Y"}
  fun mo(fa:S)=MTM.getSingleton().getMimeTypeFromExtension(fa.substringAfterLast('.',"").hP())
  ?:"application/octet-stream"
  val UC=12*3_600_000L}}
