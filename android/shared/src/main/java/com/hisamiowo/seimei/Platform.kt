package com.hisamiowo.seimei
import android.app.*
import android.app.Notification.*
import android.content.*
import android.hardware.biometrics.*
import android.hardware.biometrics.BiometricManager.Authenticators.*
import android.hardware.biometrics.BiometricPrompt.*
import android.os.CancellationSignal
import android.os.IBinder
import android.security.keystore.*
import android.security.keystore.KeyProperties.*
import androidx.compose.runtime.*
import com.google.firebase.*
import com.google.firebase.messaging.FirebaseMessaging
import com.hisamiowo.seimei.shared.R
import java.security.*
import java.security.spec.ECGenParameterSpec
import java.util.Base64
import kotlin.coroutines.*
import kotlin.properties.ReadWriteProperty
import kotlin.reflect.KProperty
import kotlinx.coroutines.*
const val DEFAULT_BRAND="seimei"
fun normalizeBrand(raw:S?):S=(raw?:"").filter{!it.isISOControl()}.trim().take(60).ifEmpty{DEFAULT_BRAND}
open class BasePrefs(ctx:Context,val a5:S){
val p=ctx.getSharedPreferences("seimei",Context.MODE_PRIVATE)
open val allowMaterialYou:B get()=true
fun str(k:S):S?=p.getString(k,null)
fun str(k:S,def:S):S=p.getString(k,null)?:def
fun put(k:S,v:S?)=p.edit().putString(k,v).apply()
fun <T> pref(get:()->T,set:(T)->U)=object:ReadWriteProperty<Any?,T>{
override fun getValue(thisRef:Any?,property:KProperty<*>)=get()
override fun setValue(thisRef:Any?,property:KProperty<*>,value:T)=set(value)}
fun a3(key:S,ok:(D)->B={true})=pref({str(key)?.toDoubleOrNull()?.takeIf(ok)}){put(key,it?.s())}
fun a2(k:S)=ck?.os(k)?.ifEmpty{null}
var brand:S by pref({normalizeBrand(str("brand"))}){put("brand",normalizeBrand(it))}
var server:S by pref({str("server",a5)}){put("server",it)}
var device:S? by pref({str("device")}){put("device",it)}
var bh:S? by pref({str("serverTheme")}){put("serverTheme",it)}
val ck:J? get()=cf(bh)
val customTheme:J? get()=ck?.oj("custom")
var theme:S by pref({
val t=str("theme")?:a2("preset")?.takeIf{allowMaterialYou||it!=iu}?:ih
if(t==CUSTOM_THEME&&customTheme==null)ih else t}){put("theme",it)}
var themeMode:S by pref({str("themeMode")?:a2("mode")?:"system"}){put("themeMode",it)}
var accent:S? by pref({str("accent")?:a2("accent")}){put("accent",it)}
var flavor:S by pref({str("flavor","mocha")}){put("flavor",it)}
var usageHarness:S by pref({str("usageHarness","all")}){put("usageHarness",it)}
var draft:S by pref({str("draft","")}){put("draft",it)}
var pushToken:S? by pref({str("pushToken")}){put("pushToken",it)}
var voiceSpeed:D? by a3("voiceSpeed"){it in Voice.d6}
var voiceEcho:D? by a3("voiceEcho")
var seen:S by pref({str("seen","{}")}){put("seen",it)}}
val fp:Base64.Encoder=Base64.getUrlEncoder().withoutPadding()
enum class KeyGuard(val pref:S,val button:S,val invalidated:S){
Fingerprint("fingerprint","Use fingerprint","Biometrics changed. Pair this device again."),
ScreenLock("screen","Use screen lock","Screen lock was removed. Pair this device again."),
Open("open","Unlock","Device key is missing. Pair this device again.");
companion object{
fun pick(strongBiometric:B,screenLock:B)=if(strongBiometric)Fingerprint else if(screenLock)ScreenLock else Open
fun of(pref:S?,legacyAuth:B)=entries.firstOrNull{it.pref==pref}?:if(legacyAuth)Fingerprint else Open}}
fun keyGuard(ctx:Context):KeyGuard=KeyGuard.pick(
ctx.getSystemService(BiometricManager::class.java).canAuthenticate(BIOMETRIC_STRONG)==0,
ctx.getSystemService(KeyguardManager::class.java).isDeviceSecure)
const val c1=15
object DeviceKey{const val f2="seimei-device"
val h5="seimei device login\n".toByteArray()
fun a8()=KeyStore.getInstance("AndroidKeyStore").apply{load(null)}
fun exists()=a8().containsAlias(f2)
fun delete(){a8().deleteEntry(f2)}
fun create(guard:KeyGuard?):S{delete()
val gr=KeyGenParameterSpec.Builder(f2,PURPOSE_SIGN)
.setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1")).setDigests(DIGEST_SHA256).apply{
if(guard==KeyGuard.Fingerprint||guard==KeyGuard.ScreenLock)setUserAuthenticationRequired(true)
when(guard){KeyGuard.Fingerprint->{
setUserAuthenticationParameters(0,AUTH_BIOMETRIC_STRONG)
setInvalidatedByBiometricEnrollment(true)}
KeyGuard.ScreenLock->setUserAuthenticationParameters(c1,AUTH_DEVICE_CREDENTIAL)
KeyGuard.Open->{}
null->setUnlockedDeviceRequired(true)}}.build()
val gen=KeyPairGenerator.getInstance(KEY_ALGORITHM_EC,"AndroidKeyStore")
gen.initialize(gr)
return fp.encodeToString(gen.generateKeyPair().public.encoded)}
fun signer():Signature=Signature.getInstance("SHA256withECDSA").apply{
val key=a8().getKey(f2,null) as? PrivateKey?:throw KeyPermanentlyInvalidatedException("key missing")
initSign(key)}
fun sign(signer:Signature,nonce:S):S{signer.update(h5+nonce.toByteArray())
return fp.encodeToString(signer.sign())}
fun sign(nonce:S):S=sign(signer(),nonce)}
sealed interface Unlock{data class Ok(val signer:Signature):Unlock
data object Cancelled:Unlock
data class Failed(val why:S):Unlock}
suspend fun prompt(activity:Activity,brand:S,auth:I,crypto:CryptoObject?,onOk:(AuthenticationResult)->Unlock):Unlock=
suspendCoroutine{cont->var done=false
val finish={u:Unlock->if(!done){done=true
cont.resume(u)}}
val ex=activity.mainExecutor
val b=BiometricPrompt.Builder(activity).setTitle("Open $brand")
b.setAllowedAuthenticators(auth)
if(crypto!=null)b.setNegativeButton("Cancel",ex){_,_->finish(Unlock.Cancelled)}
val prompt=b.build()
val cb=object:AuthenticationCallback(){
override fun onAuthenticationSucceeded(result:AuthenticationResult)=finish(onOk(result))
override fun onAuthenticationError(code:I,msg:CharSequence){
val cancelled=code==BIOMETRIC_ERROR_USER_CANCELED||code==BIOMETRIC_ERROR_CANCELED
finish(if(cancelled)Unlock.Cancelled else Unlock.Failed(msg.s()))}}
val f9=CancellationSignal()
if(crypto!=null)prompt.authenticate(crypto,f9,ex,cb)else prompt.authenticate(f9,ex,cb)}
suspend fun fingerprint(activity:Activity,signer:Signature,brand:S=DEFAULT_BRAND):Unlock=
prompt(activity,brand,BIOMETRIC_STRONG,CryptoObject(signer)){result->result.cryptoObject?.signature?.let{Unlock.Ok(it)}
?:Unlock.Failed("Biometric authentication didn't unlock the key.")}
suspend fun screenLock(activity:Activity,brand:S=DEFAULT_BRAND):Unlock=prompt(activity,brand,DEVICE_CREDENTIAL,null){
runCatching{Unlock.Ok(DeviceKey.signer())}.getOrElse{Unlock.Failed("Screen lock didn't unlock the key.")}}
object NotificationCore{fun kind(d:Map<S,S>,known:Set<S>):S?=d["kind"]?.let{if(it in known)it else "ping"}
fun shouldShow(d:Map<S,S>,visible:B,onChat:B,tag:S):B=!(visible&&d["test"]!="1"&&(tag!="reply"||onChat))
fun builder(ctx:Context,kind:S,tag:S,title:S,body:CharSequence,open:PendingIntent,
color:I,alert:B,group:S?):Notification.Builder=Notification.Builder(ctx,kind).apply{setSmallIcon(R.drawable.ic_notify)
setColor(color).setContentTitle(title).setContentText(body)
setStyle(BigTextStyle().bigText(body))
setContentIntent(open).setAutoCancel(true).setOnlyAlertOnce(!alert)
setCategory(if(tag=="reply")CATEGORY_MESSAGE else CATEGORY_REMINDER)
group?.let{setGroup(it)}}
fun publicVersion(ctx:Context,kind:S,brand:S,color:I):Notification{val title=when(kind){
"approval"->"Approval waiting"
"urgent"->"$brand: urgent"else->brand}
return Notification.Builder(ctx,kind)
.apply{setSmallIcon(R.drawable.ic_notify).setColor(color).setContentTitle(title)}.build()}}
object CallNotice{const val TITLE="Voice call"
fun muteLabel(muted:B)=if(muted)"Unmute" else "Mute"
fun actions(muted:B):Li<Pair<S,S>> =
listOf(muteLabel(muted) to CallServiceHost.MUTE,"Hang up" to CallServiceHost.f0)}
object FcmCore{fun available(appId:S)=appId.ne()
fun start(ctx:Context,appId:S,key:S,project:S,sender:S){
if(!available(appId)||FirebaseApp.getApps(ctx).ne())return
FirebaseApp.initializeApp(ctx,FirebaseOptions.Builder().setApplicationId(appId).setApiKey(key)
.setProjectId(project).setGcmSenderId(sender).build())}
suspend fun token(appId:S):S?{if(!available(appId))return null
return suspendCancellableCoroutine{c->FirebaseMessaging.getInstance().token.addOnSuccessListener{c.resume(it)}
.addOnFailureListener{c.resume(null)}}}
suspend fun register(ctx:Context,api:Api,prefs:BasePrefs,appId:S){val token=token(appId)?:prefs.pushToken?:return
prefs.pushToken=token
api.post("api/devices/push",J().put("token",token))}}
open class CallServiceHost(val a6:Class<out BaseCallService>,val a9:B=false,
private val a0:B=true):VoiceCall.Host{companion object{
const val ID=9
const val MUTE="mute"
const val f0="hang-up"}
var call by mutableStateOf<VoiceCall?>(null)
set
var told by mutableStateOf<S?>(null)
var a4:Context?=null
fun startWith(ctx:Context,api:Api,speed:D?,echo:D?):B{if(call!=null)return true
val c=VoiceCall(ctx.applicationContext,api,speed,Barge.learned(echo),this,soft=a9)
c.trackLevels=a0
if(!c.start()){told="Couldn't open the microphone"
return false}
a4=ctx.applicationContext
call=c
ctx.startForegroundService(Intent(ctx,a6))
return true}
override fun tell(text:S){told=text}
override fun g7(call:VoiceCall,why:S){if(this.call!==call)return
this.call=null
if(why.ne())told=why
a4?.let{saveEcho(it,call.echo)}}
open fun saveEcho(ctx:Context,echo:D){}}
abstract class BaseCallService:Service(){abstract val host:CallServiceHost
abstract val foregroundTypes:I
val a7=MainScope()
val since=ms()
var a1=false
open fun onCreateChannel(nm:NotificationManager){}
abstract fun notice():Notification
override fun onBind(intent:Intent?):IBinder?=null
override fun onCreate(){super.onCreate()
val nm=getSystemService(NotificationManager::class.java)
onCreateChannel(nm)
a7.launch{snapshotFlow{host.call?.let{it.label to it.muted}}.collect{
if(it!=null)nm.notify(CallServiceHost.ID,notice())else if(a1)stopSelf()}}}
override fun onStartCommand(intent:Intent?,flags:I,startId:I):I{
startForeground(CallServiceHost.ID,notice(),foregroundTypes)
a1=true
when(intent?.action){CallServiceHost.MUTE->host.call?.toggleMute()
CallServiceHost.f0->host.call?.hangUp()}
if(host.call==null)stopSelf()
return START_NOT_STICKY}
override fun onDestroy(){a7.cancel()
super.onDestroy()}}
