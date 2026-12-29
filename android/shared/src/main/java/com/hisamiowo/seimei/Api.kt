package com.hisamiowo.seimei
import android.net.NetworkCapabilities
import java.io.*
import java.net.URLEncoder
import java.util.concurrent.TimeUnit
import kotlin.coroutines.*
import kotlinx.coroutines.*
import okhttp3.*
import okhttp3.Call
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import okio.*
const val HTTPS_ONLY="Server address must use HTTPS."
sealed interface Address{data class Ok(val url:S):Address{val shown get()=url.substringAfter("://")}
data class Bad(val why:S):Address}
fun address(typed:S):Address{val t=typed.trim()
if(t.em())return Address.Bad("Enter a server address.")
val u=(if("://" in t)t else "https://$t").toHttpUrlOrNull()?:return Address.Bad("Enter a valid server address.")
if(u.scheme=="http"&&u.host !in setOf("localhost","127.0.0.1"))return Address.Bad(HTTPS_ONLY)
val o=u.newBuilder().username("").password("").encodedPath("/").query(null).fragment(null).build()
return Address.Ok(o.s().trimEnd('/'))}
fun da(c:NetworkCapabilities?):S{if(c==null)return "none"
val ns=listOf(NetworkCapabilities.TRANSPORT_BLUETOOTH to "bluetooth",NetworkCapabilities.TRANSPORT_WIFI to "wifi",
NetworkCapabilities.TRANSPORT_CELLULAR to "cellular",NetworkCapabilities.TRANSPORT_ETHERNET to "ethernet",
NetworkCapabilities.TRANSPORT_VPN to "vpn")
return ns.filter{c.hasTransport(it.first)}.joinToString("+"){it.second}.ifEmpty{"other"}}
class HttpError(val code:I,val body:S):IO("HTTP $code: ${body.take(200)}")
object hl{
fun parse(line:S):J?=if(line.startsWith("data:"))J(line.substring(5).trim())else null}
class Api(server:S){val base=server.trimEnd('/')+"/"
val a0=base.trimEnd('/')
@Volatile var token:S?=null
set(value){if(field!=value){field=value
synchronized(a1){a1.clear()}}}
@Volatile var d4:S?=null
val a1=object:LinkedHashMap<S,Pair<S,Z>>(32,0.75f,true){
override fun removeEldestEntry(eldest:MutableMap.MutableEntry<S,Pair<S,Z>>?)=size>64}
val a4=OkHttpClient.Builder().connectTimeout(10,TimeUnit.SECONDS).readTimeout(75,TimeUnit.SECONDS).build()
fun a3(path:S)=Request.Builder().url(base+path).apply{
token?.let{header("Authorization","Bearer $it")}
d4?.let{header("Cookie",it).header("Origin",a0)}}
fun a2(r:Response):Z=r.body.bytes().also{
if(!r.isSuccessful)throw HttpError(r.code,String(it).take(2000))}
suspend fun call(req:Request):Z=withContext(Dispatchers.IO){a4.newCall(req).execute().use(::a2)}
suspend fun get(path:S):J=withContext(Dispatchers.IO){val key=base+path
val cached=synchronized(a1){a1[key]}
val req=a3(path).apply{cached?.let{header("If-None-Match",it.first)}}.build()
a4.newCall(req).execute().use{r->
if(r.code==304&&cached!=null)return@use J(String(cached.second,Charsets.UTF_8))
val body=a2(r)
val tag=r.header("ETag")
if(!tag.isNullOrEmpty()&&body.size<=512*1024)synchronized(a1){a1[key]=tag to body}
J(String(body,Charsets.UTF_8))}}
suspend fun bytes(path:S)=call(a3(path).build())
suspend fun text(path:S)=String(bytes(path.trimStart('/')),Charsets.UTF_8)
suspend fun json(method:S,path:S,body:J?=null,page:B=false)=
withContext(Dispatchers.IO){val req=a3(path).apply{
if(page)header("Origin",a0)
val b=(body?:J()).s().toRequestBody(JSON)
when(method){"POST"->post(b)
"PUT"->put(b)}}.build()
a4.newCall(req).execute().use{r->val text=r.body.string()
if(!r.isSuccessful)throw HttpError(r.code,text.take(2000))
if(page)r.header("Set-Cookie")?.let{d4=it.substringBefore(0x3b.toChar())}
J(text)}}
suspend fun post(path:S,body:J=J()):J=json("POST",path,body)
suspend fun put(path:S,body:J=J()):J=json("PUT",path,body)
suspend fun postAsPage(path:S,body:J=J()):J=json("POST",path,body,page=true)
val pageSession get()=d4!=null
suspend fun endPageSession(){if(d4==null)return
try{postAsPage("api/auth/logout")}catch(_:IO){}finally{d4=null}}
suspend fun <T> await(req:Request,a2:(ResponseBody)->T):T=suspendCancellableCoroutine{cont->
val call=a4.newCall(req)
cont.invokeOnCancellation{call.cancel()}
call.enqueue(object:Callback{override fun onFailure(call:Call,e:IO)=cont.resumeWithException(e)
override fun onResponse(call:Call,response:Response)=response.use{r->
runCatching{if(!r.isSuccessful)throw HttpError(r.code,r.body.string().take(2000))
a2(r.body)}.fold({cont.resume(it)},{cont.resumeWithException(it)})}})}
suspend fun asr(wav:Z,hint:J):J{
val h=buildString{for(c in hint.s())if(c.code<0x80)append(c)else append("\\u%04x".format(c.code))}
val req=a3("api/asr").header("X-Seimei-Asr",h).post(wav.toRequestBody(WAV)).build()
return J(await(req){it.string()})}
suspend fun upload(name:S,open:()->InputStream):J{val body=object:RequestBody(){
override fun contentType()=h4
override fun writeTo(sink:BufferedSink){val input=runCatching{open()}.getOrElse{
if(it is IO)throw it
throw IO("cannot read the file",it)}
input.use{sink.writeAll(it.source())}}}
val req=a3("api/upload?name="+URLEncoder.encode(name,"UTF-8")).post(body).build()
return J(await(req){it.string()})}
suspend fun download(path:S,out:OutputStream,progress:(Long)->U={})=await(a3(path).build()){body->
val ip=body.source()
val buf=Buffer()
var done=0L
out.sink().buffer().use{sink->while(true){val n=ip.read(buf,1L shl 16)
if(n<0)break
sink.write(buf,n)
done+=n
progress(done)}}}
@Volatile var current:Call?=null
fun closeStream(){current?.cancel()}
fun cy(){a4.connectionPool.evictAll()
current?.cancel()}
suspend fun stream(after:Long,onOpen:()->U,onEvent:(J)->U)=withContext(Dispatchers.IO){
val req=a3("api/stream?after=$after&ping=45&cap=250").header("Accept","text/event-stream").build()
val call=a4.newCall(req).also{current=it}
val ctx=currentCoroutineContext()
ctx[Job]?.invokeOnCompletion{call.cancel()}
call.execute().use{r->if(!r.isSuccessful)throw HttpError(r.code,"stream")
onOpen()
val ip=r.body.source()
while(true){ctx.ensureActive()
val line=ip.readUtf8Line()?:break
hl.parse(line)?.let(onEvent)}}}
fun socket(path:S,listener:WebSocketListener):WebSocket=
a4.newBuilder().readTimeout(0,TimeUnit.SECONDS).pingInterval(45,TimeUnit.SECONDS).build()
.newWebSocket(a3(path).build(),listener)
companion object{val JSON="application/json".toMediaType()
val h4="application/octet-stream".toMediaType()
val WAV="audio/wav".toMediaType()}}
