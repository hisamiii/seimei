package com.hisamiowo.seimei
import androidx.compose.runtime.*
import androidx.compose.ui.graphics.vector.ImageVector
import java.time.*
import java.time.format.*
import java.util.Locale
import kotlin.math.*
import org.json.JSONObject as J
sealed interface Item{val key:S
data class Day(override val key:S,val t:D):Item
data class Msg(override val key:S,val role:S,val text:S,val images:Li<S>,val t:D,
val files:Li<FileRef> =el(),val anchor:Anchor?=null,val reply:Long=0,val thread:S="",
val threadName:S="",val sender:S="",val offer:B=false,val voiced:B=false,
val local:Li<LocalRef> =el(),val fromWorker:S="",val a6:S="",val peerHop:I=0,val peerCap:I=0):Item
data class Fold(override val key:S,val text:S,val goto:S):Item
data class Trig(override val key:S,val text:S):Item
data class Note(override val key:S,val text:S,val level:S,val n:I=1,val t:D=0.0):Item
data class Activity(override val key:S,val steps:Li<ActivityStep>):Item{
val calls get()=steps.mapNotNull{(it as? ActivityStep.Tool)?.call}}
data class Worker(override val key:S,val event:S,val name:S,val worker:S,val text:S,val model:S,
val cwd:S,val effort:S="",val settled:S?=null):Item
data class Approval(override val key:S,val aid:S,val who:S,val action:S,val target:S,val detail:S,
val expires:D,val outcome:S?,val options:Li<Opt> =el(),val sub:S="",val subagent:B=false,
val done:Done?=null,val secret:Secret?=null):Item
data class Shown(override val key:S,val file:S,val caption:S,val w:I=0,val h:I=0,val from:S="",val worker:S=""):Item
data class Sent(override val key:S,val file:FileRef,val caption:S,val t:D=0.0,val from:S="",val worker:S=""):Item
data class Artifact(override val key:S,val artifact:ArtifactRef,val t:D=0.0,val from:S="",val worker:S=""):Item
data class Hop(override val key:S,val from:S,val to:S,val text:S,val channel:S="",
val isChannel:B=false,val recipients:Li<S> =el(),val hop:I=0,val cap:I=0,val rotated:B=false):Item}
data class Opt(val id:S,val label:S,val kind:S,val rule:S,val where:S,val broad:B)
data class Secret(val name:S,val label:S,val reason:S,val multiline:B,val replaces:B)
data class Done(val outcome:S,val chosen:S,val b2:S,val by:S)
data class ReplyTo(val id:Long,val text:S,val lane:S)
data class Anchor(val text:S,val goto:S,val lane:S)
data class FileRef(val id:S,val name:S,val size:Long,val kind:S)
data class ArtifactRef(val id:S,val title:S,val kind:S,val size:Long,val url:S)
data class LocalRef(val path:S,val name:S,val size:Long,val kind:S)
data class Call(val id:S,val name:S,val summary:S,val running:B=true,val error:B=false,val out:S="",val command:S="")
fun J.eu(id:S=str(ie))=FileRef(id,str(ij),optLong("size"),str("kind"))
fun J.fg()=LocalRef(str("path"),str(ij),optLong("size",-1),str("kind"))
sealed interface ActivityStep{data class Tool(val call:Call):ActivityStep
data class Thought(val text:S):ActivityStep
data class WorkerNote(val worker:Item.Worker):ActivityStep
data class HopNote(val hop:Item.Hop):ActivityStep}
const val dv=30*86400.0
const val REPEAT=900.0
const val AFTER_CARD=300.0
fun expired(t:D,now:D=ms()/1000.0)=t>0&&now-t>dv
fun sizeText(n:Long)=if(n>=1 shl 20)"%.1f MB".format(n/1048576.0)else "${maxOf(1L,Math.round(n/1024.0))} KB"
fun dayOf(t:D,ga:ZoneId=ZoneId.systemDefault()):LocalDate=
Instant.ofEpochMilli((t*1000).toLong()).atZone(ga).toLocalDate()
fun cj(item:Item):Long=if(item.key.startsWith("e"))item.key.substring(1).toLongOrNull()?:0L else 0L
fun maxEventId(rows:Li<Item>):Long=rows.maxOfOrNull(::cj)?:0L
fun missedSince(rows:Li<Item>,sinceId:Long):I=rows.count{cj(it)>sinceId}
fun openCard(rows:Li<Item>):I=rows.indexOfFirst{
(it is Item.Approval&&it.outcome==null)||(it is Item.Worker&&it.event==j1&&it.settled==null)}
fun gn(rows:Li<Item>,bu:Long,hasPending:B):I{if(bu<=0L)return -1
val u=rows.indexOfLast{it is Item.Msg&&it.role==iy&&cj(it)>bu}
return when{u>=0->(u+1).coerceIn(0,rows.size)
hasPending->0 else->-1}}
private val a2=mapOf("done" to "finished",iw to iw,j1 to "asks")
val af=mapOf("done" to "finished",iw to iw,"stopped" to "was stopped",
"interrupted" to "was interrupted")
private val ao=Regex("^[#>*\\-\\s]+")
val WS=Regex("\\s+")
private val ay=Regex("^/home/[^/]+")
fun Item.quote(lane:S):ReplyTo?{val id=key.removePrefix("e").toLongOrNull()?:return null
return when(this){is Item.Msg->if(role==ig)ReplyTo(id,text,lane)else null
is Item.Worker->a2[event]?.let{ReplyTo(id,"$name $it: "+
"${(text.lineSequence().firstOrNull{l->l.isNotBlank()}?:"") .replace(ao,"").trim()}",lane)}
is Item.Approval->ReplyTo(id,"$who wants to $target",lane)else->null}}
fun anchorText(text:S)=text.replace(WS," ").trim().let{if(it.length>60)it.take(60)+"…" else it}
fun J.inTraj()=str("lane")=="t"
class Asks:HashMap<S,Pair<Chat,I>>()
class Chat(val ga:ZoneId=ZoneId.systemDefault(),val lane:S="c",val b1:Asks=Asks()){
val items=Al<Item>()
val said=HashMap<Long,S>()
var f=-1
val rp=Al<S>()
val ns=Al<S>()
var lu=0L
var bw=false
class UM(val id:Long,var idx:I,val gu:Long,var g3:B)
val us=Al<UM>()
var mr=0L
var tn=0L
var fr=0L
var dy:LocalDate?=null
var ac=-1
val tl=HashMap<S,I>()
val nt=HashMap<S,I>()
val am=HashMap<S,I>()
val oc=HashMap<S,Done>()
val dt=HashMap<S,D>()
var cd:Pair<S,D>?=null
val ma=HashMap<Long,I>()
var sq=0
val sk=HashSet<Long>()
var ls:S?=null
val waiting get()=am.keys.count{it !in oc}
fun au(item:Item):I{items.add(item)
ls=null
cd=null
return items.size-1}
fun aj(re:Long):UM?=if(lane!="c"||re<=0L)null
else us.firstOrNull{it.id>re}?.takeIf{mr<it.id&&it.idx in 0..items.size}
fun liveInsertIndex(re:Long,hasPending:B):I=if(lane!="c"||re<=0L)-1
else aj(re)?.let{items.size-it.idx}?:if(hasPending&&lu==re)0 else -1
fun <K> an(m:MutableMap<K,I>,i:I){for((k,v)in m)if(v>=i)m[k]=v+1}
fun a7(i:I,item:Item):I{items.add(i,item)
if(f>=i)f++
if(ac>=i)ac++
an(tl,i)
an(nt,i)
an(am,i)
an(ma,i)
for((k,v)in b1)if(v.first===this&&v.second>=i)b1[k]=v.first to v.second+1
for(u in us)if(u.idx>=i)u.idx++
return i}
fun ap(key:S,why:S){if(why.ne()&&why==ls)return
au(Item.Trig(key,if(why.em())"on its own" else "after $why"))}
fun b2(text:S,level:S,t:D,key:S){val i=nt[text]
val s=i?.let{items[it] as? Item.Note}
if(s!=null&&t-s.t<REPEAT){items[i]=s.copy(n=s.n+1,t=if(t>0)t else s.t)
return}
nt[text]=au(Item.Note(key,text,level,1,t))}
fun local(text:S,level:S="error"){ac=-1
au(Item.Note("local${sq++}",text,level))}
fun ak(ev:J)=when(val id=ev.opt(ie)){is Number->"e${id.toLong()}"
is S->"s$id"else->"x${sq++}"}
fun ai(t:D){if(!(t>0))return
val d=dayOf(t,ga)
if(d!=dy){dy=d
au(Item.Day("d$d-${sq++}",t))}}
fun ab(i:I,w:S){(items[i] as? Item.Worker)?.let{items[i]=it.copy(settled=w)}}
fun a9(key:S,step:ActivityStep){if(ac<0)ac=au(Item.Activity(key,listOf(step)))
else{val a=items[ac] as Item.Activity
items[ac]=a.copy(steps=a.steps+step)}}
fun fold(ev:J){val type=ev.str(ir)
if(type==iv||type=="approval_done")return
cd?.let{(_,done)->if(done>0&&ev.od("t",0.0)-done<=AFTER_CARD)return}
val label=when(type){i8->"${ev.str("name")} ${af[ev.str("event")]?:ev.str("event")}"
"peer_message"->"${ev.a6()} → ${ev.ad()}"
"channel_message"->"${ev.a6()} → #${ev.str("channel")}"
"system"->e2(ev).removeSuffix(".")
"rate_limit"->df(ev)
ig->if(ev.ol("re")>0)"a reply to you" else ""else->""}
if(label.em()&&f<0)return
ai(ev.ar("t"))
val key=ak(ev)
if(f<0){rp.clear()
ns.clear()
f=au(Item.Fold("f$key","",key))
ac=-1
bw=true}
val list=if(type==i8)rp else ns
if(label.ne()&&label !in list)list.add(label)
val all=rp+ns
val shown=all.take(maxOf(1,minOf(3,rp.size)))
val text=shown.joinToString(", ")+
if(all.size>shown.size)"${if(shown.size>1)"," else ""} and ${all.size-shown.size} more" else ""
items[f]=(items[f] as Item.Fold).copy(text=text)}
fun add(ev:J){val type=ev.str(ir)
val t=ev.ar("t")
val key=ak(ev)
fun s(k:S)=ev.str(k)
fun i(k:S)=ev.oi(k)
fun l(k:S)=ev.ol(k)
fun b(k:S)=ev.ob(k)
if(type=="approval_done"){val aid=s("aid")
val done=Done(s("outcome"),s("chosen"),s("note"),s("by"))
oc[aid]=done
dt[aid]=if(t>0)t else ms()/1000.0
if(cd?.first==aid)cd=aid to dt.getValue(aid)
am[aid]?.let{items[it]=(items[it] as Item.Approval).copy(outcome=done.outcome,done=done)}
return}
if(type=="offer"){ma[l("re")]?.let{k->(items[k] as? Item.Msg)?.let{items[k]=it.copy(offer=true)}}
return}
val id=l(ie)
val re=l("re")
val aj=if(type==ig&&!b("re_pin")&&re>0L)aj(re)else null
if(type!=iv&&aj==null)f=-1
if(aj==null)ai(t)
val dg=l("turn")
if(lane=="t"&&dg>0&&dg!=tn&&type!=iv){tn=dg
ac=-1
ap("g$key",s("why"))}else if(lane=="t"&&dg==0L)tn=0
val dl=l("from")
if(lane=="c"&&aj==null&&dl>0&&dl!=fr&&type!=iv){fr=dl
ac=-1
ap("from$key",s("why"))}else if(lane=="c"&&aj==null&&dl==0L)fr=0
if(type=="tool"){if(s(ij) in setOf("mcp__seimei__summon","AskUserQuestion","mcp__seimei__ask"))return
val call=Call(s(j3),s(ij),s(j4),command=s("command"))
a9(key,ActivityStep.Tool(call))
tl[call.id]=ac
return}
if(type==iv){val tid=s(j3)
val idx=tl[tid]?:return
val a=items[idx] as Item.Activity
items[idx]=a.copy(steps=a.steps.map{step->val c=(step as? ActivityStep.Tool)?.call
if(c!=null&&c.id==tid&&c.running){val text=s(ia)
ActivityStep.Tool(c.copy(running=false,error=b("error"),
out=if(text.ne()||c.command.ne())text else "No output"))}else step})
return}
if(type=="update"||type=="reasoning"){val text=s(ia).trim()
if(text.em())return
a9(key,ActivityStep.Thought(text))
return}
if(aj==null)ac=-1
if(type=="voice_end"||type=="voice_summary")return
if(type=="voice")return add(J(ev.s()).put(ir,if(s("who")==iy)iy else ig)
.put("voice",true))
if(type==iy&&s("from_worker").ne()){val ch=s("channel")
val fi=ch.ne()
au(Item.Hop(key,ev.a6(),if(fi)"#$ch" else "peer",a5.replaceFirst(s(ia),""),
channel=ch,isChannel=fi,hop=i("peer_hop"),cap=i("peer_cap")))
return}
if(type==iy||type==ig){if(id>0)said[id]=s(ia)
val g5=said.containsKey(re)||s("re_text").ne()
val fd=said[re]?:s("re_text")
val anchor=when{type==iy&&s("quote").ne()->
Anchor(anchorText(s("quote")),"e${l("quote_id")}",s("quote_lane").ifEmpty{"t"})
aj!=null->if((re!=aj.gu||aj.g3)&&g5)Anchor(anchorText(fd),"e$re","c")else null
type==ig&&re>0&&(b("re_pin")||re!=lu||bw)&&g5->Anchor(anchorText(fd),"e$re","c")
else->null}
if(type==iy){if(lane=="c"&&id>0L){
us.add(UM(id,items.size,lu,bw))
if(us.size>64)us.removeAt(0)}
lu=id
bw=false}else{if(re>mr)mr=re
if(aj!=null)aj.g3=false else if(anchor!=null)bw=false}
if(type==iy&&b("voice"))sk.add(id)
val voiced=b("voice")||(type==ig&&re in sk)
val local=ev.arr("attachments").objects().map{it.fg()}
val fromWorker=s("from_worker")
val ep=s(ia)
val fk=if(fromWorker.ne())a1.replaceFirst(ep,"")else ep
val msg=Item.Msg(key,type,fk,ev.arr("images").let{a->List(a.length()){a.getString(it)}},t,
ev.arr("files").objects().map{it.eu()},anchor,if(lane=="t"&&type==ig)id else 0,
s(i9),s("thread_name"),(ev.opt("from") as? S).orEmpty(),false,voiced,local,fromWorker,
s("from_name"),i("peer_hop"),i("peer_cap"))
val at=if(aj!=null)a7(aj.idx,msg)else au(msg)
if(id>0)ma[id]=at
return}
if(s("lane")!="c")bw=true
when(type){"system"->b2(e2(ev),s("level"),t,key)
"peer_message"->au(Item.Hop(key,ev.a6(),ev.ad(),s(ia),channel=s("channel"),
isChannel=false,hop=i("hop"),cap=i("cap"),rotated=b("rotated")))
"channel_message"->{val ch=s("channel")
au(Item.Hop(key,ev.a6(),"#$ch",s(ia),ch,true,JsonReader(ev).strList("recipients"),i("hop"),i("cap")))}
i8->{val event=s("event")
val gp=s(i8)
if(event!="summoned")b1.remove(gp)?.let{(owner,idx)->
owner.ab(idx,when{event=="settled"&&s("by")==iy->"Done"
event in setOf("replied","done","settled")->"Answered"else->"Closed"})}
if(event!="replied"&&event!="settled"){if(event in dq){
if(event==j1)b1[gp]=this to items.size
au(Item.Worker(key,event,s(ij),s(i8),s(ia),s("model"),s("cwd"),s("effort")))
ls="${s("name")} ${af[event]?:event}"}else{
val what=if(event=="stopped")"was stopped" else "was interrupted by a restart"
au(Item.Note(key,"${s("name")} $what",""))}}}
"image"->au(Item.Shown(key,s("file"),s("caption"),i("w"),i("h"),s("from"),s(i8)))
"file"->au(Item.Sent(key,ev.eu(s("file")),s("caption"),t,s("from"),s(i8)))
"artifact"->{val aid=s("artifact").ifEmpty{s("url").substringAfterLast('/')}
au(Item.Artifact(key,ArtifactRef(aid,s("title"),s("kind"),l("size"),
s("url").ifEmpty{"/api/artifacts/$aid"}),t,s("from"),s(i8)))}
"approval"->{val aid=s("aid")
val opts=ev.arr("options").objects().map{o->
Opt(o.str(ie),o.str("label"),o.str("kind"),o.str("rule"),o.str("where").ifEmpty{o.str("sub")},
o.ob("broad"))}
val secret=ev.oj("secret")?.let{x->
Secret(x.str(ij),x.str("label"),x.str("reason"),x.ob("multiline"),x.ob("replaces"))}
am[aid]=au(Item.Approval(key,aid,s("who"),s("action"),s("target"),s("detail"),ev.ar("expires"),
oc[aid]?.outcome,opts,s("sub"),b("subagent"),oc[aid],secret))
cd=aid to (dt[aid]?:0.0)}
"rate_limit"->au(Item.Note(key,df(ev),if(s("status")=="rejected")"error" else "warn"))}}
companion object{val dq=setOf("summoned","done",iw,j1)
val a1=Regex("^\\[from (?:peer|#)[^\\]]+\\]\\s*\\n?")
val a5=Regex("^\\[from (?:peer|#)[^\\]]*\\]\\n?")}}
fun J.ar(k:S)=optDouble(k,0.0).let{if(it.isNaN())0.0 else it}
private fun J.a6()=str("from_name").ifEmpty{str("from_worker")}
private fun J.ad()=str("to_name").ifEmpty{str("to_worker")}
fun df(ev:J):S{val name=ax[ev.str("window")]?:ev.str("window")
val status=ev.str("status")
val used=if(JsonReader(ev).has("utilization"))"${pct(ev.optDouble("utilization"))} used, " else ""
val what=mapOf("rejected" to "limit reached","allowed" to "limit cleared")[status]?:"${used}ahead of pace"
val gc=ev.od("resets_at",0.0)
return "$name $what"+if(gc>0&&status!="allowed")", resets ${resetsAt(gc)}" else ""}
fun gs(t:D):S{val at=Instant.ofEpochMilli((t*1000).toLong()).atZone(ZoneId.systemDefault())
return if(at.toLocalDate()==LocalDate.now())clock(t)
else at.dayOfWeek.getDisplayName(TextStyle.SHORT,Locale.ENGLISH).lowercase()+" "+clock(t)}
fun e2(ev:J):S{var text=ev.str(ia)
val al=ev.oa("clock")?:return text
for(i in 0 until al.length())al.oa(i)?.let{text=text.replace(it.os(1),clock(it.od(0)))}
return text}
fun clock(t:D):S=DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT)
.format(Instant.ofEpochMilli((t*1000).toLong()).atZone(ZoneId.systemDefault())).replace('\u202f',' ')
fun plural(n:I,one:S,many:S)=if(n==1)one else "$n $many"
val az=Regex("^mcp__(desktop|browser|music|queue|watch)__")
fun phrase(tool:S,n:I):S=b0(az.replace(tool,"mcp__seimei__"),n)
private fun al(s:S)=s.lines().associate{it.split('|').let{p->p[0] to p[1]}}
val PL=uz("eNqdlM1OxCAQx+99iiY8yZqoJ000Go+E0tktaQuVoW5MeHiHltIv1914ocyvM3+YgeFOYOWt0LnIpWlbocvBYpOF2SsIYjSQy1E1MM7ZMMf"+
"svlTOAw2Q/kdr8viwZP7t8tQ3Tl1XejYOCmPq656PFjqPIKysiLoKRj4jljvVBsfGFDc5fkDxAE5W3nSgh3U7cYLJYoOF2eEE2nl0wo57w74QK8QSwux"+
"NYH2r7wHrdwT70gM6ZbSnUPL4Nj0Ffu4hSxCzVnacI1AWivOw5H9jO4DaU1FkPe63UrU6iVYllkiq2ioeAZFUdzojnlVGGy+ISAugsTLOO7oKIX5D2IJ"+
"sgkkNw6nF7zoLpEKH4JRE9Jo0Jp5kQiJ2qTXYUSbMLysU1ohSCnRcVkJraHwiuTOhFyOOatHMk9f2WOmyqi/w8btOLMFFcpuiVubMVRtKE6bT7dD5jrE"+
"R7U5Wl3zow2G/49Va21Nn7tely66OQrrN0r9hluhGiOpypvbgdvFWDf0Z36owp8FeigttPHe2E8Xc2GRcCCrNWTd0Hose3iGWEP4AGakLmQ==")
.lines().associate{it.split('|').let{p->p[0] to (p[1] to p[2])}}
val aq=al(uz("eNp9kLEKwzAMRPd8hf+lQ5dubclolFg0wkllLAVT8MfXDqEQiLtIcPew79TjcEeI45RlW+iMTmgSDt2DHfeRFPMaHGhxSMWIYpDuAeIv"+
"EaFpPje1Yd5ItGFd8dRhnveYM4OrIYsi3TIGawVpQbI2cfQYJZcSo997yESeXrDQERXlkOsIhYMWNUROgtEqDFL+5fooqPnwGk3VzmlJpPWc26oxmuQ4"+
"s2De5j/McXrX1sdmP/UL+1evSw=="))
fun b0(name:S,n:I):S{PL[name]?.let{(a,b)->return if(n==1)a else b.replace("#","$n")}
aq[name]?.let{return it}
val short=if(name.startsWith("mcp__"))name.split("__").last().replace('_',' ')else name
return if(n==1)"used $short" else "used $short $n times"}
private val ae=al(uz("eNptkMsKwjAQRff5Cn9FQbvShQpdhkl6bUKbB5kUN/l401ZEtJuBOWcY5s6B2JQ0eW99v6OdDs6R78QV1JVUy4ofdoQ4djYX"+
"1PLF2mQzfuF5GrPdmr6EDBXCsOWahFgYlLSZaTZYOItmDGpTtFC3Bf/YJ9TsTshVhYh3tEg9xL6Hz195eVI0I3EnHra401FKNnawPTkrpQNzNTICqazN"+
"e30Ff9MqBeo0cZbakPcYy4cs14b55at5AW6Zk80="))
fun doingPhrase(name:S):S=
ae[name]?:"using "+if(name.startsWith("mcp__"))name.split("__").last().replace('_',' ')else name
fun compactChatItems(rows:Li<Item>):Li<Item>{val out=Al<Item>(rows.size)
var qk:S?=null
val qs=Al<ActivityStep>()
fun flush(){val k=qk?:return
out.add(Item.Activity(k,qs.toList()))
qk=null
qs.clear()}
fun keep(k:S,add:()->U){if(qk==null)qk=k
add()}
for(x in rows)when{x is Item.Fold||x is Item.Trig->continue
x is Item.Activity->keep(x.key){qs.addAll(x.steps)}
x is Item.Worker&&x.event in setOf("summoned","done",iw)->keep(x.key){qs.add(ActivityStep.WorkerNote(x))}
x is Item.Hop->keep(x.key){qs.add(ActivityStep.HopNote(x))}else->{flush()
out.add(x)}}
flush()
return out}
fun activityStepsLabel(steps:Li<ActivityStep>,live:S?=null):S{
val calls=steps.mapNotNull{(it as? ActivityStep.Tool)?.call}
val extra=listOfNotNull(steps.count{it is ActivityStep.WorkerNote}.takeIf{it>0}
?.let{plural(it,"1 agent update","agent updates")},
steps.count{it is ActivityStep.HopNote}.takeIf{it>0}?.let{plural(it,"1 handoff","handoffs")})
if(calls.em())return extra.joinToString(", ").ifEmpty{"Thought"}.cap()
val base=activityLabel(calls,live)
return if(extra.em())base else "$base, ${extra.joinToString(", ")}"}
fun activityLabel(calls:Li<Call>,live:S?=null):S{if(calls.em())return "Thought"
val now=live?:calls.lastOrNull{it.running}?.id
val ej=LinkedHashMap<S,I>()
for(c in calls)if(c.id!=now)ej[c.name]=(ej[c.name]?:0)+1
return (ej.entries.map{phrase(it.key,it.value)}+
listOfNotNull(calls.firstOrNull{it.id==now}?.let{doingPhrase(it.name)}))
.joinToString(", ").replaceFirstChar{it.uppercase()}}
fun elapsed(since:D,now:Long=ms()):S{val s=maxOf(0L,(now/1000.0-since).toLong())
return if(s<60)"${s}s" else if(s<3600)"${s/60}m ${s%60}s" else "${s/3600}h ${s%3600/60}m"}
fun home(path:S)=path.replace(ay,"~")
val ACTIVE=setOf("running","starting",j1)
val PEACH:Co @Composable get()=Tk.warn
val MAUVE:Co @Composable get()=Tk.primary
val WATCH_GROUPS=listOf("time" to "Timers","exits" to "When it exits","reboot" to "After reboot","ping" to "Pings")
fun atTime(t:D):S=if(dayOf(t)==LocalDate.now())"at ${clock(t)}"
else "on ${dayOf(t).format(DateTimeFormatter.ofPattern("d MMM"))} at ${clock(t)}"
fun due(t:D):S{if(t<=0||t.isNaN())return ""
if(dayOf(t)==LocalDate.now())return clock(t)
return dayOf(t).dayOfWeek.getDisplayName(TextStyle.SHORT,Locale.getDefault())+" "+clock(t)}
fun stateText(w:J):S{val at=atTime(w.od("updated",0.0))
val since=at.removePrefix("at ").removePrefix("on ")
return when(w.str(iz)){"queued"->"Queued"
"blocked"->"Blocked $at"
"starting"->"Starting"
"running"->"Working since $since"
j1->"Needs you"
"done"->"Finished $at"
iw->"Failed $at"
"stopped"->"Stopped $at"
"interrupted"->"Interrupted $at"
"laptop"->"In a terminal on the server since $since"
"released"->"Your session since $since"else->w.str(iz)}}
fun S.cap()=replaceFirstChar{it.uppercase()}
fun cz(w:J):S{val d=w.oj("doing")?:return if(w.str(iz)=="starting")"Starting" else ""
val text=d.str(ia)
if(text.ne())return text
val summary=d.str(j4)
if(d.str(ij)=="Bash"&&summary.ne())return summary
val what=doingPhrase(d.str(ij)).cap()
return if(summary.ne())"$what: $summary" else what}
fun e1(d:J?):S{d?:return ""
val bash=d.str("tool")=="Bash"
val what=if(bash)d.str("what") else "${doingPhrase(d.str("tool"))}: ${d.str("what")}"
val since=d.od("since",0.0)
return (if(bash)what else what.cap())+if(since>0)" ${elapsed(since).substringBefore(' ')}" else ""}
fun short(t:D):S{val s=maxOf(0.0,ms()/1000.0-t)
return if(s<60)"now" else if(s<3600)"${(s/60).toInt()}m"
else if(s<86400)"${(s/3600).toInt()}h" else "${(s/86400).toInt()}d"}
fun whenText(t:D):S=if(dayOf(t)==LocalDate.now())clock(t) else dayOf(t).format(DateTimeFormatter.ofPattern("d MMM"))
@Composable fun tint(project:S):Co=tintOf(project,Tk)
fun tintOf(project:S,t:Tokens):Co{if(project.em())return t.text3
val h=project.fold(0L){h,c->(h*31+c.code) and 0xFFFFFFFFL}
return t.im[(h%t.im.size).toInt()]}
data class Agent(val kind:S,val id:S,val name:S,val project:S,val context:I?,val state:S,val since:D,
val line:S,val fresh:B=false,val bad:B=false,val end:S="",val archived:B=false,val quiet:B=false,
val find:Li<S> =el(),val icon:ImageVector?=null,val sent:I=0,val peers:Li<S> =el(),
val untitled:B=false,val card:S="")
val av=Regex("^(?:(vibe|dsh) [0-9a-f]{6,}|pid \\d+)$",RegexOption.IGNORE_CASE)
fun c3(raw:S,project:S,kind:S):Pair<S,B>{if(!av.matches(raw.trim()))return raw to false
val label=kind.trim().ifEmpty{raw.trim().substringBefore(' ').lowercase()}.cap()
return if(project.ne())"$project ($label)" to true else "Untitled $label" to true}
fun J.context():I?=if(has("context")&&!isNull("context"))optInt("context")else null
fun fromWorker(w:J):Agent{val st=w.str(iz)
val state=when(st){j1->"ask"
in ACTIVE->"work"
"queued"->"idle"else->"done"}
return Agent(i8,w.str(ie),w.str(ij),w.str("project"),w.context(),state,w.od("updated",0.0),
when(state){"ask"->w.str("question")
"work"->cz(w)else->w.str("blocked_reason").ifEmpty{w.str(j4).ifEmpty{stateText(w)}}},
bad=st==iw||st=="blocked",end=st,archived=w.ob("archived"),quiet=w.ob("quiet"),
find=listOf(w.str(ij),w.str("task"),w.str(j4),w.str("lock"),w.str("blocked_reason"),
w.oj("now")?.let{"${it.str("id")} ${it.str("title")}"}?:""),
peers=JsonReader(w).strList("can_message"),card=w.str("card"))}
fun fromSession(s:J,seen:J):Agent{val q=s.ob("question")
val asking=q||s.str("status")=="waiting"
val state=if(asking)"ask" else if(s.str("status")=="busy")"work" else "idle"
val eq=s.str(ij)
val project=s.str("project")
val (displayName,rawFallback)=c3(eq,project,s.str("kind"))
val di=when{q->s.str("ask")
asking->s.str("waiting_text").ifEmpty{"Waiting on the server"}
state=="work"->e1(s.oj("doing"))else->s.str("line")}
val bn=rawFallback&&state=="idle"&&di.em()
return Agent(ib,s.ol("pid").s(),displayName,project,s.context(),state,
s.od("since",0.0),if(bn)"Idle in terminal" else di,fresh=state=="idle"&&!bn&&
s.od("active",0.0)>seen.od(s.str(ii),0.0)+1,
archived=s.ob("archived"),find=listOf(displayName,eq,project,di),untitled=bn)}
fun fromThread(t:J):Agent{val work=t.str(iz) in setOf("running","starting")
val line=when{work->t.oj("doing")?.let{cz(J().put("doing",it))}?.ifEmpty{null}?:"Working"
t.str("shikigami").ne()->"Became a shikigami"else->t.str("last")}
return Agent(i9,t.str(ie),t.str(ij),"",t.context(),if(work)"work" else "idle",
t.od("updated",0.0),line,fresh=t.oi("unread")>0,archived=t.ob("archived"),
find=listOf(t.str(ij),t.str("last"),t.str("quote")),icon=Icons.thread,sent=t.oi("sent"))}
val ez=listOf("five_hour" to "5-hour","seven_day" to "Weekly")
val ax=ez.toMap()
private val a4=mapOf("oss" to "OSS","codex" to "Codex","mini" to "Mini","nano" to "Nano","luna" to "Luna")
fun pct(u:D):S="${"%.2f".format(Locale.US,if(u.isFinite()&&u>0.0)u*100.0 else 0.0).trimEnd('0').trimEnd('.')}%"
fun usageWindows(u:J?):Li<Triple<S,S,J>>{if(u==null)return el()
val out=mutableListOf<Triple<S,S,J>>()
fun add(k:S,w:J,def:S=ax[k]?:k){out+=Triple(k,w.os("label").ifEmpty{def},w)}
val pools=u.oa("pools")
if(pools!=null&&pools.length()>0){for(i in 0 until pools.length()){
val wins=pools.oj(i)?.oa(j2)?:continue
for(j in 0 until wins.length())wins.oj(j)?.let{add(it.os("key").ifEmpty{"w_${i}_$j"},it)}}
if(out.ne())return out}
val g2=u.oj(j2)?:return el()
if(u.os("source") in setOf("agy","command")){for(k in g2.keys())g2.oj(k)?.let{add(k,it)}
return out}
val seen=mutableSetOf<S>()
for((k,def)in ez)g2.oj(k)?.let{seen+=k
add(k,it,def)}
for(k in g2.keys())if(k !in seen)g2.oj(k)?.let{w->
w.os("label").takeIf{it.ne()}?.let{out+=Triple(k,it,w)}}
return out}
fun tokens(n:Long):S=when{n>=1_000_000_000->"%.1fB".format(Locale.US,n/1e9)
n>=1_000_000->"%.1fM".format(Locale.US,n/1e6)
n>=1_000->"${Math.round(n/1e3)}k"else->"$n"}
fun fmtTok(n:Long):S=when{n>=1_000_000_000L->
(if(n>=10_000_000_000L)"%.1f" else "%.2f").format(Locale.US,n/1e9).trimEnd('0').trimEnd('.')+"B"
n>=1_000_000L->(if(n>=100_000_000L)"%.0f" else "%.1f").format(Locale.US,n/1e6).removeSuffix(".0")+"M"
n>=1_000L->"${(n/1e3).roundToLong()}k"else->"$n"}
fun usd(n:D):S=if(n>=100)"$"+"%,d".format(Locale.US,Math.round(n))else "$"+"%.2f".format(Locale.US,n)
val aa=Regex("^[a-z]+-(?=opus|sonnet|haiku|fable|mythos)",RegexOption.IGNORE_CASE)
private val a0=Regex("-(high|medium|low|minimal)$",RegexOption.IGNORE_CASE)
val ah=Regex("-(\\d+)-(\\d+)$")
val ag=Regex("-(\\d+)$")
val a8=DateTimeFormatter.ofPattern("EEE")
private val a3=DateTimeFormatter.ofPattern("MMM d")
fun modelName(k:S):S=
k.trim().replace(aa,"").replace(ah," $1.$2").replace(ag," $1").replaceFirstChar{it.uppercase()}
fun fmtModel(raw:S):S{if(raw.isBlank())return ""
val s=raw.trim().replace(aa,"").replace(a0,"").replace(ah," $1.$2").replace(ag," $1")
if(s.startsWith("gpt-",ignoreCase=true))
return "GPT-"+s.substring(4).replace('-',' ').split(' ').joinToString(" "){w->a4[w.lowercase(Locale.US)]
?:if(w.endsWith("b",ignoreCase=true)&&w.length>1&&w.dropLast(1).all{it.isDigit()})
w.uppercase(Locale.US)else w}
return s.replace('-',' ').split(' ').joinToString(" "){it.replaceFirstChar{c->c.uppercaseChar()}}}
fun fmtDur(sec:D):S{val s=max(0.0,sec)
if(s<60.0)return "${max(1,s.roundToInt())}s"
val m=(s/60.0).roundToInt()
if(m<60)return "${m}m"
val h=m/60
return if(h<48)(if(m%60>0&&h<12)"${h}h ${m%60}m" else "${h}h")else if(h%24>0)"${h/24}d ${h%24}h" else "${h/24}d"}
fun resetClock(t:D):S{val z=ZoneId.systemDefault()
val d=Instant.ofEpochMilli((t*1000.0).toLong()).atZone(z)
val today=LocalDate.now(z)
val date=d.toLocalDate()
return when{date==today->clock(t)
abs(date.toEpochDay()-today.toEpochDay())>6->"${d.format(a3)}, ${clock(t)}"
else->"${d.format(a8)} ${clock(t)}"}}
fun primaryUsageWindow(u:J?):J?{if(u==null)return null
u.oj(j2)?.oj("five_hour")?.let{return it}
val pools=u.oa("pools")
if(pools!=null&&pools.length()>0){var chosen:J?=null
for(i in 0 until pools.length()){val p=pools.oj(i)?:continue
if(p.ob("primary")){chosen=p
break}
if(chosen==null)chosen=p}
chosen?.oa(j2)?.oj(0)?.let{return it}}
u.oj(j2)?.let{g2->g2.keys().asSequence().mapNotNull{g2.oj(it)}
.maxByOrNull{it.od("utilization",0.0)}?.let{return it}}
val accounts=u.oa("accounts")
if(accounts!=null)for(i in 0 until accounts.length()){
accounts.oj(i)?.oa(j2)?.oj(0)?.let{return it}}
return null}
fun sinceDayLabel(ts:D):S=if(ts<=0.0)"Since midnight" else "Since ${resetClock(ts)}"
fun sinceDateLabel(ts:D):S=if(ts<=0.0)"" else "Since "+
Instant.ofEpochMilli((ts*1000.0).toLong()).atZone(ZoneId.systemDefault()).format(a3)
private fun aw(mins:Long):S=when{mins<60->"${mins}m"
mins<2880->(mins/60).let{h->if(mins%60==0L)"${h}h" else "${h}h ${mins%60}m"}else->"${Math.round(mins/1440.0)}d"}
fun resetText(t:D,nowMs:Long=ms()):S=
"Resets ${resetClock(t)}, in ${aw(maxOf(0L,Math.round((t*1000-nowMs)/60000.0)))}"
fun span(sec:D):S=maxOf(0L,Math.round(sec)).let{if(it<60)"${it}s" else aw(Math.round(sec/60.0))}
