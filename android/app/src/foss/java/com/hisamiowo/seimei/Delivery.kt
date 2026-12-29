package com.hisamiowo.seimei
import android.util.Log
import kotlin.coroutines.resume
import kotlinx.coroutines.*import org.unifiedpush.android.connector.*import org.unifiedpush.android.connector.data.*
object aC{ val available=true
 val hL=true
 val sc=CoroutineScope(SupervisorJob()+D.IO)
 @Volatile var api:Api?=null
 fun bC(c:Cx):Lst<S> =UnifiedPush.getDistributors(c)
 fun current(c:Cx):S?=UnifiedPush.getAckDistributor(c)?:UnifiedPush.getSavedDistributor(c)
 ?:bC(c).dI()
 fun label(c:Cx,pkg:S?):S=pkg?.fB{p->val d=c.packageManager
  runCatching{d.getApplicationLabel(d.getApplicationInfo(p,0)).s()}.getOrDefault(p)}?:"none"
 fun pick(c:Cx,pkg:S){if(pkg==current(c))return
  UnifiedPush.unregister(c,INSTANCE_DEFAULT)
  UnifiedPush.saveDistributor(c,pkg)}
 fun route(c:Cx,prefs:Prefs):eG{val a=current(c)
  return when{a!=null->label(c,a).fB{eG("Through $it","End-to-end encrypted",true)}
   prefs.cL->eG("Using background connection",
   "${aP.brand(c)} keeps its own connection open. Installing a push app saves battery.",false)
   else->eG("Notifications off","Install a push app, or enable the background connection.",false)}}
 fun start(c:Cx){if(dS(c))Listen.start(c)}
 fun dS(c:Cx):B{val p=Prefs(c)
  return p.cL&&p.aG!=null&&p.device!=null&&bC(c).bB()}
 suspend fun register(c:Cx,api:Api,prefs:Prefs){this.api=api
  if(bC(c).nn()){Listen.stop(c)
   prefs.aG=null
   prefs.aO?.fB{send(api,it)}
   val v=api.get("api/devices/push").s("vapid").ifEmpty{null}
   withContext(D.Main){
    val d=suspendCancellableCoroutine{k->UnifiedPush.tryUseCurrentOrDefaultDistributor(c){k.resume(it)}}
    if(!d)UnifiedPush.saveDistributor(c,bC(c).first())
    UnifiedPush.register(c,INSTANCE_DEFAULT,"seimei",v)}}else if(prefs.cL){prefs.aO=null
   prefs.aG=api.post("api/devices/push",J().p("ws",true)).s("ws")
   Listen.start(c)}else{Listen.stop(c)
   prefs.aG=null
   prefs.aO=null
   api.post("api/devices/push",J())}}
 suspend fun send(a:Api,e:S){a.post("api/devices/push",J().p("up",J(e)))}
 fun gA(c:Cx,e:S){Prefs(c).aO=e
  val a=api?:return
  sc.launch{try{send(a,e)}catch(e:IOE){Log.w("seimei","could not hand the server the push endpoint: $e")}}}
 fun fX(c:Cx,prefs:Prefs){api=null
  Listen.stop(c)
  prefs.aG=null
  prefs.aO=null
  if(bC(c).nn())UnifiedPush.unregister(c,INSTANCE_DEFAULT)}}
class UpService:PushService(){ override fun onNewEndpoint(e:PushEndpoint,b:S){val k=e.pubKeySet?:run{
   Log.w("seimei","the push app gave an endpoint without keys")
   return}
  aC.gA(this,J().p("endpoint",e.url).p("p256dh",k.pubKey).p("auth",k.auth).s())}
 override fun onMessage(msg:PushMessage,b:S){if(!msg.decrypted){
   Log.w("seimei","dropped a push that was not encrypted for this phone")
   return}
  aP.show(this,jmap(J(String(msg.content))))}
 override fun onRegistrationFailed(reason:FailedReason,b:S){
  Log.w("seimei","push app registration failed: $reason")
  Prefs(this).aO=null}
 override fun onUnregistered(b:S){Prefs(this).aO=null}}
class Boot:BR(){ override fun onReceive(c:Cx,i:I){
  if(i.action in setOf(I.ACTION_BOOT_COMPLETED,I.ACTION_MY_PACKAGE_REPLACED)&&aC.dS(c))
  Listen.start(c)}}
