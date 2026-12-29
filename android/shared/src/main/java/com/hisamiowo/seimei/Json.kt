package com.hisamiowo.seimei
import java.io.*
import org.json.*
const val i8="worker"
const val i9="thread"
const val ia="text"
const val ib="session"
const val ie="id"
const val ig="assistant"
const val ih="catppuccin"
const val ii="session_id"
const val ij="name"
const val iq="Can't reach server."
const val ir="type"
const val iu="material-you"
const val iv="tool_result"
const val iw="failed"
const val ix="events"
const val iy="user"
const val iz="state"
const val j0="Couldn't transcribe"
const val j1="asking"
const val j2="windows"
const val j3="tool_id"
const val j4="summary"
fun uz(s:S):S{val z=java.util.zip.Inflater()
z.setInput(java.util.Base64.getDecoder().decode(s))
val o=java.io.ByteArrayOutputStream()
val b=Z(4096)
while(!z.finished())o.write(b,0,z.inflate(b))
z.end()
return o.toString("UTF-8")}
fun J.oj(k:S)=optJSONObject(k)
fun J.oa(k:S)=optJSONArray(k)
fun J.os(k:S)=optString(k)
fun J.os(k:S,def:S)=optString(k,def)
fun J.ob(k:S,def:B=false)=optBoolean(k,def)
fun J.oi(k:S,def:I=0)=optInt(k,def)
fun J.ol(k:S,def:Long=0L)=optLong(k,def)
fun J.od(k:S,def:D=0.0)=optDouble(k,def)
fun JA.oj(k:I)=optJSONObject(k)
fun JA.oa(k:I)=optJSONArray(k)
fun JA.os(k:I)=optString(k)
fun JA.od(k:I,def:D=0.0)=optDouble(k,def)
fun JA.oi(k:I,def:I=0)=optInt(k,def)
fun JA.ol(k:I,def:Long=0L)=optLong(k,def)
fun Any.s()=toString()
fun CharSequence.em()=isEmpty()
fun Collection<*>.em()=isEmpty()
fun Map<*,*>.em()=isEmpty()
fun ShortArray.em()=isEmpty()
fun <T> el():Li<T> =emptyList()
fun <T> Iterable<T>.fo(p:(T)->B)=firstOrNull(p)
fun J.str(k:S)=str(k,"")
fun J.str(k:S,def:S)=optString(k,def).let{if(it=="null")def else it}
fun JA?.objects():Li<J> =this?.let{a->List(a.length()){a.getJSONObject(it)}}?:el()
fun JA?.strList():Li<S> =this?.let{a->List(a.length()){a.os(it)}}?.filter{it.ne()}?:el()
fun J.obj(k:S):J=optJSONObject(k)?:J()
fun J.arr(k:S):JA=optJSONArray(k)?:JA()
fun J.merged(o:J):J=J().apply{for(k in this@merged.keys())put(k,this@merged.get(k))
for(k in o.keys())put(k,o.get(k))}
fun J.copyWith(vararg pairs:Pair<S,Any?>):J=J(toString()).apply{for((k,v)in pairs)if(v==null)remove(k)else put(k,v)}
fun errorOf(e:IO):S=(e as? HttpError)?.let{runCatching{J(it.body).str("error")}.getOrNull()}.orEmpty()
.ifEmpty{if(e is HttpError)"Request failed (HTTP ${e.code})." else iq}
class JsonReader(val o:J){fun str(k:S,def:S="")=o.str(k,def)
fun long(k:S,def:Long=0L)=o.ol(k,def)
fun double(k:S,def:D=0.0)=o.od(k,def).let{if(it.isNaN())def else it}
fun bool(k:S,def:B=false)=o.ob(k,def)
fun obj(k:S)=o.obj(k)
fun arr(k:S)=o.arr(k)
fun list(k:S)=o.oa(k).objects()
fun strList(k:S)=o.oa(k).strList()
fun has(k:S)=o.has(k)&&!o.isNull(k)}
data class ho(val id:S,val label:S,val h9:S="",val style:S="")
data class hr(val id:S,val title:S,val il:S="",val badge:S="",val active:B=false,
val meta:J=J(),val actions:Li<ho> =el())
data class hq(val id:S,val title:S,val items:Li<hr> =el())
data class hs(val id:S,val title:S,val icon:S="",val badge:S="",val empty:S="",
val sections:Li<hq> =el(),val items:Li<hr> =el(),
val actions:Li<ho> =el()){val itemCount get()=items.size+sections.sumOf{it.items.size}}
private fun a3(o:J)=ho(o.str(ie),o.str("label"),o.str("confirm"),o.str("style"))
private fun a2(o:J)=hr(o.str(ie),o.str("title"),o.str("subtitle"),o.str("badge"),o.ob("active"),
o.obj("meta"),o.arr("actions").objects().map(::a3))
fun parsePanels(arr:JA?):Li<hs> =arr.objects().map{p->
hs(p.str(ie),p.str("title"),p.str("icon"),p.str("badge"),p.str("empty"),
p.arr("sections").objects().map{s->hq(s.str(ie),s.str("title"),s.arr("items").objects().map(::a2))},
p.arr("items").objects().map(::a2),p.arr("actions").objects().map(::a3))}
fun watchesFromPanel(panel:hs):Li<J>{
val items=panel.sections.flatMap{s->s.items.map{it to s.id}}+panel.items.map{it to "ping"}
return items.map{(it,g)->val m=it.meta
J().put(ie,it.id).put("title",it.title).put("sub",it.il)
.put("group",m.str("group").ifEmpty{g}).put("running",m.ob("running",it.active)).apply{
if(m.has("at"))put("at",m.od("at",0.0))
if(m.str("every").ne())put("every",m.str("every"))}}}
class Store(dir:File){val a4=File(dir,"conversations")
fun read(key:S):J?=try{J(File(a4,"$key.json").readText())}catch(_:IO){null}catch(_:JSONException){null}
@Synchronized
fun write(key:S,data:S){val dest=File(a4,"$key.json")
val fu=dest.exists()
try{a4.mkdirs()
val tmp=File(a4,"$key.tmp")
tmp.writeText(data)
tmp.renameTo(dest)}catch(_:IO){return}
if(!fu&&key !in a1){val gw=a4.listFiles{f->f.name.endsWith(".json")&&f.name !in a0}.orEmpty()
gw.sortedByDescending{it.lastModified()}.drop(PAGES).forEach{it.delete()}}}
fun drop(key:S){File(a4,"$key.json").delete()}
fun clear(){a4.listFiles()?.forEach{it.delete()}}
companion object{const val CHAT="chat"
const val TASKS="tasks"
const val du="outbox"
const val CHAT_KEEP=300
const val PAGE_KEEP=400
const val SESSION_SHAPE=5
const val PAGES=40
val a1=setOf(CHAT,TASKS,du)
val a0=a1.map{"$it.json"}.toSet()
fun pageKey(kind:S,id:S)="$kind-$id"
fun tail(events:Li<J>,n:I):JA=JA().also{a->events.takeLast(n).forEach{a.put(it)}}
fun fresh(have:Li<J>,new:Li<J>):Li<J>{val ids=have.mapNotNullTo(HashSet()){it.opt(ie)?.s()}
return new.filter{e->e.opt(ie)?.s()?.let(ids::add)?:true}}}}
