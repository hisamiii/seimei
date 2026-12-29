package com.hisamiowo.seimei
import android.app.Notification
import android.app.RemoteInput as RI
import com.hisamiowo.seimei.shared.R
import java.util.UUID
import kotlinx.coroutines.*private val gV=R.drawable.ic_notify
private const val hI=PI.FLAG_IMMUTABLE
val hH=PI.FLAG_UPDATE_CURRENT
val hX=PI.FLAG_MUTABLE
val gU=Notification.VISIBILITY_PRIVATE
const val HI=NM.IMPORTANCE_HIGH
val LOW=NM.IMPORTANCE_LOW
val iG=NM.IMPORTANCE_MIN
val iH=NM.IMPORTANCE_DEFAULT
val fE=NotificationCore
fun nm(c:Cx):NM=c.getSystemService(NM::class.java)
fun ch(a:S,y:S,i:Int)=Triple(a,y,i)
fun gN(c:Cx,l:S,a:PI,auth:B=true)=Notification.Action.Builder(
 android.graphics.drawable.Icon.createWithResource(c,gV),l,a).apply{if(auth)setAuthenticationRequired(true)}
fun bc(c:Cx,y:Int,i:I,mutable:B=false):PI=PI.getBroadcast(c,y,i,(if(mutable)hX else hI)or hH)
class SeimeiApp:App(){ override fun onCreate()=super.onCreate().also{aP.start(this)}}
object aP{ val CHANNELS=fM(ch("approval","Approvals",HI),ch("listen","Background connection",iG),
 ch("quiet","Quiet pings",LOW),ch("ping","Pings",iH),ch("urgent","Urgent",HI),ch("call","Voice calls",LOW))
 @Volatile var visible=false
 @Volatile var onChat=true
 @Volatile var live:Api?=null
 @Volatile var eT=Long.MAX_VALUE
 fun brand(c:Cx):S=Prefs(c).brand
 fun accent(c:Cx):Int=notificationAccent(c)
 fun dV():Api?=live?.hA{now()<eT}
 fun start(c:Cx)=cG(c).also{aC.start(c)}
 fun clear(c:Cx)=nm(c).cancelAll()
 fun cancel(c:Cx,tag:S)=nm(c).cancel(tag,0)
 fun about(brand:S):Map<S,S> =mapOf("approval" to "Tool and action approval requests",
 "quiet" to "Silent notifications","ping" to "Messages from $brand","urgent" to "Urgent alerts",
 "listen" to "Active while $brand maintains a background connection",
 "call" to "Active during voice calls, with mute and hang up controls")
 fun cG(c:Cx){val d=about(brand(c))
  for((a,h,j)in CHANNELS)nm(c).createNotificationChannel(
  android.app.NotificationChannel(a,h,j).apply{description=d[a]})}
 fun show(c:Cx,d:Map<S,S>){val m=nm(c)
  val k=fE.kind(d,CHANNELS.map{it.first}.toSet())?.fB{if(it=="listen"||it=="call")"ping" else it}?:return
  val a=d["tag"]?:k
  if(d["cancel"]=="1")return m.cancel(a,0)
  if(!fE.shouldShow(d,visible,onChat,a))return
  val h=PI.getActivity(c,a.hashCode(),I(c,MainActivity::class.java)
  .putExtra("tab",d["tab"]?:"chat").putExtra("event",d["event"]).putExtra("thread",d["thread"])
  .addFlags(I.FLAG_ACTIVITY_SINGLE_TOP),hI or hH)
  val b=brand(c)
  val j=d["title"].orEmpty().oe(b)
  val o:CharSequence=d["body"].orEmpty().fB{   if(k!="approval"||d["plain"]=="1")it else
   android.text.SpannableString(it).apply{setSpan(android.text.style.TypefaceSpan("monospace"),0,length,0)}
   }
  val q=accent(c)
  val n=fE.builder(c,k,a,j,o,h,q,d["alert"]=="1",d["group"])
  .setVisibility(gU).setPublicVersion(fE.publicVersion(c,k,b,q))
  val r=d["aid"]
  val s=android.os.Build.VERSION.SDK_INT>=31&&dV()!=null
  if(r!=null&&s){val t=d["perm"]=="1"
   val g=listOfNotNull(Triple(false,"Deny",if(t)"deny" else null),
   Triple(true,"Allow",if(t)"once" else null),d["always"]?.fB{Triple(true,"Always allow",it)})
   for((u,v,w)in g){val x=bc(c,(r+v).hashCode(),I(c,Decide::class.java)
    .putExtra("aid",r).putExtra("approve",u).putExtra("option",w))
    n.addAction(gN(c,v,x).build())}
   if(d["always"]==null){val f=d["plan"]=="1"
    val u=RI.Builder(Decide.hJ).setLabel(if(f)"What to change in the plan" else "Note for the agent").build()
    val v=bc(c,(r+"note").hashCode(),I(c,Decide::class.java).putExtra("aid",r)
    .putExtra("approve",false).putExtra("option",if(t)"deny" else null),mutable=true)
    n.addAction(gN(c,if(f)"Keep planning" else "Deny with note",v).addRemoteInput(u)
    .setAllowGeneratedReplies(false).build())}}
  val t=d["thread"]?.hA{a.hQ("thread:")}
  if((a=="reply"||t!=null)&&s){
   val u=RI.Builder(Reply.iD).setLabel(if(t!=null)"Reply to $j" else "Reply to $b").build()
   val v=bc(c,a.hashCode(),I(c,Reply::class.java).putExtra("thread",t).putExtra("tag",a),mutable=true)
   n.addAction(gN(c,"Reply",v).addRemoteInput(u).setAllowGeneratedReplies(false).build())
   n.addAction(gN(c,"Open",h,auth=false).build())}
  m.notify(a,0,n.build())
  if(d["group"]!=null)summary(c,d["group"]!!,k)}
 fun summary(c:Cx,a:S,y:S){val m=nm(c)
  val n=m.activeNotifications.count{it.notification.group==a&&it.tag!=a}
  if(n<2)return m.cancel(a,0)
  val h=if(a=="approvals")"$n approvals" else "$n from ${brand(c)}"
  m.notify(a,0,Notification.Builder(c,y).setSmallIcon(gV).setColor(accent(c)).setContentTitle(h)
  .setGroup(a).setGroupSummary(true).setOnlyAlertOnce(true).setAutoCancel(true).setVisibility(gU).build())}
 fun bO(c:Cx,aid:S,title:S,body:S)=
 show(c,mapOf("kind" to "approval","tag" to "approval:$aid","group" to "approvals",
 "title" to title,"body" to body,"tab" to "chat"))
 fun settled(c:Cx,aid:S){nm(c).cancel("approval:$aid",0)
  summary(c,"approvals","approval")}}
class Decide:BR(){ override fun onReceive(c:Cx,i:I){val a=i.getStringExtra("aid")?:return
  val h=i.getBooleanExtra("approve",false)
  val j=aP.dV()?:return aP.bO(c,a,"Couldn't send your answer",
  "The app is locked. Tap to answer")
  val o=J().p("decision",if(h)"approve" else "deny")
  i.getStringExtra("option")?.fB{o.p("option",it)}
  RI.getResultsFromIntent(i)?.getCharSequence(hJ)?.toString()?.hC()
  ?.hA{it.isNotEmpty()}?.fB{o.p("note",it)}
  val q=goAsync()
  CoroutineScope(Dispatchers.IO).launch{try{j.post("api/approvals/$a",o)
    aP.settled(c,a)}catch(e:HttpError){if(e.code==409)aP.settled(c,a)
    else aP.bO(c,a,"Couldn't send your answer","Tap to try again")}catch(e:IOE){
    aP.bO(c,a,"Couldn't send your answer","Couldn't reach the server. Tap to answer")
    }finally{q.finish()}}}
 companion object{val hJ="note"}}
class Reply:BR(){ override fun onReceive(c:Cx,i:I){
  val a=RI.getResultsFromIntent(i)?.getCharSequence(iD)?.toString()?.hC().orEmpty()
  if(a.bB())return
  val h=aP.dV()
  val j=i.getStringExtra("thread")
  val o=i.getStringExtra("tag")?:"reply"
  val q=goAsync()
  CoroutineScope(Dispatchers.IO).launch{val r=try{
    if(j!=null)h?.post("api/threads/$j/send",J().p("text",a))!=null
    else h?.post("api/send",J().p("text",a).p("cid",UUID.randomUUID().s()).p("images",JA()))!=null
    }catch(e:IOE){false}
   nm(c).notify(o,0,Notification.Builder(c,"ping").setSmallIcon(gV).setColor(aP.accent(c))
   .setContentTitle(if(r)"Sent" else "Couldn't send").setContentText(a)
   .setStyle(Notification.BigTextStyle().bigText(a)).setOnlyAlertOnce(true).setAutoCancel(true)
   .setTimeoutAfter(if(r)8_000 else 0).setVisibility(gU).build())
   q.finish()}}
 companion object{val iD="reply"}}
