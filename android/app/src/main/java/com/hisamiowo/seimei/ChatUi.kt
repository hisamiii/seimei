package com.hisamiowo.seimei
import android.app.Activity
import android.content.*
import android.view.*
import androidx.activity.compose.rememberLauncherForActivityResult as u
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts as v
import androidx.compose.foundation.*
import androidx.compose.foundation.content.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.text.*
import androidx.compose.foundation.text.input.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable as A
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.focus.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType as q
import androidx.compose.ui.layout.*
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.input.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import androidx.lifecycle.*
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.net.URLEncoder
import java.util.WeakHashMap
import kotlinx.coroutines.*
import androidx.compose.runtime.LaunchedEffect as e
import com.hisamiowo.seimei.Col as x
import com.hisamiowo.seimei.Item as y
import androidx.compose.runtime.rememberCoroutineScope as z
import androidx.compose.ui.Modifier as D
import androidx.compose.runtime.remember as E
import com.hisamiowo.seimei.ActivityStep as F
import com.hisamiowo.seimei.Icons as G
import androidx.compose.ui.platform.LocalHapticFeedback as H
val bR=compositionLocalOf<iO?>{null}
@Cp fun a1(t:Double,I:Color,K:D=M,copyText:S?=null, copyTint:Color=I,N:Fn={}){
val O=LocalClipboard.current
val P=z()
Rw(K,S4,v=CV){ Tx(clock(t))
if(copyText!=null)IconButton({ P.launch{O.setClipEntry(ClipEntry(ClipData.newPlainText("message",copyText)))}
N()},Z48){Icon(G.copy,"Copy",M.sz(16),tint=copyTint)}}}
@Cp fun a2(I:Lst<F>,at:iO,K:B=false){ for(s in I)when(s){ is F.Tool->ax(s.call)
is F.Thought->au(s.text,K)
is F.WorkerNote->b1(s.worker.name,if(s.worker.event=="done")" finished" else "",
b2(s.worker),modifier=Fw,fill=true){at.aD(s.worker.worker)}
is F.HopNote->b3(s.hop)}}
@Cp fun a4(p:Pending,bw:iO,I:B){ Rw(M,S4,v=CV){
if(I)TextButton({bw.retry(p)},H48){Tx("Retry")}
TextButton({bw.eO(p)},H48){Tx("Edit")}
TextButton({bw.dropPending(p)},H48){Tx("Delete",c=ERR)}}}
@Cp fun fH(iK:iO,c3:S){ val I=hZ()
var K by ms<S?>(null)
val N=c3=="t"
val O=E(iK.items,iK.trail,N){(if(N)iK.trail else compactChatItems(iK.items)).asReversed()}
val P=z()
val Q=O.dI()
val R by E(c3){derivedStateOf{iK.live.nn()&&iK.liveLane==c3}}
val T=rememberFollow(I,if(R)"live" else "${O.size}:${Q?.key}:${iK.busy}",
iK.sent,force=Q is y.Approval&&Q.outcome==null,enabled=iK.focus==null)
val V=fM(!iK.online&&iK.awaySince!=null,
R||(!N&&iK.online&&iK.busy&&iK.waiting==0)).count{it}+if(N)0 else iK.pending.size
fun W(i:Int)=V+i
e(iK.focus,O.size){ if(c3!=iK.lane)return@e
val X=iK.focus?:return@e
val i=O.indexOfFirst{it.key=="e$X"}
if(i>=0){ I.scrollToItem(W(i))
iK.focus=null}else if((if(N)iK.items else iK.trail).any{it.key=="e$X"})iK.bQ(if(N)"c" else "t")}
e(iK.goto){ if(c3!=iK.lane)return@e
val X=iK.goto?:return@e
iK.goto=null
val i=O.indexOfFirst{it.key==X}
if(i>=0){ T.on=false
I.scrollToItem(W(i),-200)}}
e(I){snapshotFlow{I.canScrollBackward}.collect{iK.lifted=it}}
val X=if(T.on)0 else missedSince(O,maxEventId(O))
Box(Fs){ LazyColumn(Fs,state=I,reverseLayout=true,contentPadding=pv(16,12),verticalArrangement=S12){
if(!iK.online&&iK.awaySince!=null)item(key="away"){a9(iK)}
if(R)item(key="live"){Md(iK.live)} else if(!N&&iK.online&&iK.busy&&iK.waiting==0)item(key="working"){gK()}
if(!N)items(iK.pending.asReversed(),key={"p"+it.cid}){dB(it,iK)}
fun LazyListScope.j(Y:Lst<y>)=items(Y,key={it.key},contentType={it::class}){Z->
val bx=Z.quote(if(N)"t" else "c")
val bz: Kf={fG(Z,iK,chat=!N){K=it}}
if(bx!=null)SwipeAction({iK.dW(bx)},"Reply",G.reply,R16){bz()}else bz()}
j(O)
if(iK.aH)item(key="older"){
Box(Fw,AC){TextButton({iK.fJ()},enabled=!iK.aY){Tx("Load earlier")}}}}
if(N&&iK.trail.bB()&&!iK.aH)Tx("Nothing yet",M.align(AC))
else if(!N&&iK.items.bB()&&iK.pending.bB()&&!iK.aH&&iK.online)
x(M.align(AC),S12,CH){ Mark(64)
Tx(iK.brand)
Tx("Ask anything, or share a photo or file.")}
if(!T.on)FilledTonalButton(onClick={ P.launch{ val Y =openCard(O)
val Z=I.layoutInfo.visibleItemsInfo.lastOrNull()?.index?:0
if(Y >=0&&W(Y)>Z)I.animateScrollToItem(W(Y)) else{ I.animateScrollToItem(0)
T.on=true}}},modifier=M.align(ABE).ht(48).semantics(mergeDescendants=true){
contentDescription=if(X>0)"Jump to latest, $X new" else "Jump to latest"},shape=R16,contentPadding=pv(14,0,18,0)){
Tx("Latest")
if(X>0)Tx("$X")}}
K?.fB{gS(iK,it){K=null}}}
@Cp fun a5(a:Anchor,ca:iO,onUser:B=false){
Rw(H48.clickable{ca.bQ(a.lane,a.goto)},v=CV){ T1(a.text)}}
@Cp fun a6(f:y.Fold,cd:iO){ LR(oc={cd.bQ("t",f.goto)},t={Tx("Trajectory")}){ T1(f.text)}}
@Cp fun a7(t:y.Trig)=Tx(t.text)
@Cp fun fG(c4:y,iK:iO,live:J?=null,chat:B=false,c5:Sf){ when(c4){
is y.Day->cX(dayLabel(c4.t),"")
is y.Msg->if(c4.role=="user"&&c4.fromWorker.nn())a8(c4,iK) else if(c4.role=="user")aa(c4,iK,c5)else ai(c4,iK,chat)
is y.Fold->a6(c4,iK)
is y.Trig->a7(c4)
is y.Note->cX(c4.text+if(c4.n>1)"  x${c4.n}" else "",c4.level)
is y.Activity->ar(c4,iK,live)
is y.Hop->b3(c4)
is y.Worker->b4(c4,iK)
is y.Approval->{ val I=c4.secret
if(I!=null)br(c4,I,iK)else bo(c4,iK)}
is y.Sent->x(Fw){ b0(c4.from,c4.worker,"sent you a file",iK)
cY(iK,c4.file,M.maxW(320),expired=expired(c4.t))
if(c4.caption.nn())Tx(c4.caption)}
is y.Artifact->x(Fw){ b0(c4.from,c4.worker,"showed you an artifact",iK)
ac(c4.artifact,M.maxW(320)){iK.jJ=c4.artifact}}
is y.Shown->x(Fw){ val I=LocalDensity.current.density
val K=if(c4.w>0)maxOf(48f,2f*c4.w/I).dp else Dp.Infinity
b0(c4.from,c4.worker,"showed you an image",iK)
dY(iK,c4.file,M.widthIn(max=K).clickable{c5(c4.file)}, ratio=if(c4.w>0&&c4.h>0)c4.w.toFloat()/c4.h else null)
if(c4.caption.nn())Tx(c4.caption)}}}
@Cp fun cX(c6:S,c7:S){ val I=when(c7){ "error"->ERR
"warn"->P2 else ->P3}
Box(Fw,AC){Tx(c6)}}
@Cp fun a8(m:y.Msg,ce:iO){ val I=m.fromName.ifEmpty{m.fromWorker}
x(M.fw(.92f),S6){ Rw(M.clickable{ce.aD(m.fromWorker)},S6,v=CV){ Tx(I)
if(m.peerCap>0&&m.peerHop>0)Tx("Hop ${m.peerHop}/${m.peerCap}")}
if(m.text.nn())Md(m.text,15,OS)}}
@Cp fun gK(){ Rw(M,v=CV){ Loader(40.dp)
Tx("Working...")}}
@Cp fun a9(cf:iO){ x(M,S14,CH){ Tx("Can't reach the server")
Tx("Since ${clock(cf.awaySince!! / 1000.0)}. Reconnects on its own.")
PressButton(onClick={cf.fZ()}){Tx("Try now")}}}
@Cp fun aa(m:y.Msg,cg:iO,I:Sf){ var K by ms(false)
val N=LocalClipboard.current
val O=z()
val P=H.current
val Q={ if(m.text.nn()){ P.performHapticFeedback(q.LongPress)
O.launch{N.setClipEntry(ClipEntry(ClipData.newPlainText("message",m.text)))}
cg.snack="Copied"}}
x(Fw,h=AE){ if(m.thread.nn())b1(m.threadName.ifEmpty{"Side thread"}," (Side thread)","",
modifier=M){cg.aS(m.thread)}
if(m.sender.nn())Tx(m.sender,M)
x(M.fw(.88f).combinedClickable(onClick={K=!K},
onLongClick=if(m.text.nn())Q else null,onLongClickLabel="Copy"),h=AE){
m.anchor?.fB{a5(it,cg,onUser=true)}
if(m.images.nn()){ ImageGrid(m.images,Seimei.aT){cn->val R=m.images.size==1
dY(cg,cn,(if(R)M.maxW(200)else Fw).clickable{I(cn)},crop=true)}
if(m.text.nn()||m.files.nn())Spacer(M.sz(8))}
for(f in m.files){ cY(cg,f,Fw,onUser=true,expired=expired(m.t))
Spacer(M.sz(6))}
for(f in m.local){ if(f.kind=="image"&&f.path.nn())bM(f.path,f.name)else af(cg,f,Fw)
Spacer(M.sz(6))}
if(m.text.nn()){ Row{ if(m.voiced){ Icon(G.wave,"Spoken",M.sz(14),tint=OPC)}
Tx(mdInline(m.text,OPC,OPC.copy(alpha=0.14f)))}}
if(K)a1(m.t,OPC.copy(alpha=.7f),copyText=m.text.hA{it.nn()}, copyTint=OPC.copy(alpha=.8f)){
P.performHapticFeedback(q.LongPress)
cg.snack="Copied"}}}}
@Cp fun dB(p:Pending,iK:iO){ Box(Fw,Alignment.CenterEnd){ x(M.fw(.88f),h=AE){
p.reply?.fB{a5(Anchor(anchorText(it.text),"e${it.id}",it.lane),iK,onUser=true)}
val I=p.sending.mapNotNull{ when(it){ is Photo->it.preview to it.gif
is Doc->it.preview?.fB{I->I to it.gif}}}
if(I.nn()){ ImageGrid(I.indices.map{"$it"},Seimei.aT){key->val (K,N)=I[key.toInt()]
val O=I.size==1
Box((if(O)M.maxW(200)else Fw).aspectRatio(1f)){ Image(K,null,Fs,contentScale=ContentScale.Crop)
if(N)Tx("GIF",M.align(ABS))}}
if(p.text.nn())Spacer(M.sz(8))}
for(d in p.sending.filterIsInstance<Doc>().bI{it.preview==null}){ T1(d.name)
Spacer(M.sz(6))}
if(p.text.nn())Tx(p.text)
if(p.failed){ Tx("Failed to send.")
a4(p,iK,true)}else if(p.queued){ Tx("Queued. Sends when online.")
a4(p,iK,false)}}}}
val ab=mapOf("pdf" to "PDF","archive" to "Zip","audio" to "Audio","video" to "Video","image" to "Image",
"code" to "Code","text" to "Text")
@Cp fun cY(iK:iO,f:FileRef,c9:D=M,onUser:B=false,expired:B=false){
val I=if(onUser)OPC.copy(alpha=.75f)else P3
val K=f.id in iK.jD
val N=f.id in iK.jE
val O=expired&&!N
LR(m=c9,bg=if(onUser)OPC.copy(alpha=.1f)else SCH,oc=if(O)null else({iK.gI(f)}), t={ if(!O){
if(K)Loader(20.dp,false,I)
else Icon(if(N)G.open else G.download,if(N)"Open" else "Download",M.sz(18),tint=I)}}){ T1(f.name)
Tx(when{ O->"Expired"
K->"Saving to Downloads..."
N->"In Downloads, tap to open" else ->"${sizeText(f.size)}, ${ab[f.kind] ?: "File"}"})}}
@Cp fun ac(a:ArtifactRef,I:D=M,K:Fn){ val N=if(a.size<1024)"${a.size} B" else sizeText(a.size)
LR(m=I,bg=SCH,oc=K){ T1(a.title.ifEmpty{"Artifact"})
Rw(M,S6,v=CV){ Tx(if(a.kind=="svg")"SVG" else "HTML")
Tx(N)}}}
@Cp fun af(co:iO,f:LocalRef,I:D=M){ val K =f.path.nn()
val N=ab[f.kind]?:"File"
LR(m=I,bg=OPC.copy(alpha=.1f),
oc=if(K)({co.bH("file://"+URLEncoder.encode(f.path,"UTF-8").replace("+","%20"))})else null){
T1(f.name.ifEmpty{"file"})
Tx(when{ !K ->"Denied path"
f.size<0->"$N, Missing" else ->"${sizeText(f.size)}, $N"})}}
@Cp fun ai(m:y.Msg,cp:iO,I:B=false){ var K by ms(false)
var N by ms(false)
val O=m.key.rp("e").toLongOrNull()?:0
val P=H.current
x(Fw.then(if(I&&O>0)
M.combinedClickable(indication=null,interactionSource=null,onLongClickLabel="Message options", onLongClick={
P.performHapticFeedback(q.LongPress)
N=true}){K=!K} else M.clickable(indication=null,interactionSource=null){K=!K})){ m.anchor?.fB{a5(it,cp)}
if(m.voiced)Icon(G.wave,"Spoken",M.sz(14),tint=P3)
Md(m.text,select=!I)
if(K)a1(m.t,P3,copyText=if(!I&&m.text.nn())m.text else null){cp.snack="Copied"}
if(m.reply>0)dU("Reply in chat"){cp.dW(ReplyTo(m.reply,m.text,"t"))}
if(m.offer&&I)dU("Ask on the side"){cp.bV(ReplyTo(O,m.text,"c"))}}
if(N)aq(cp,m,O){N=false}}
val aj=Regex("\\s+")
val ak=Regex("(?<=[.!?])\\s")
val ap=Regex("[\\s'\"=]+")
@Cp fun aq(cq:iO,m:y.Msg,I:Long,K:Fn){ val N=LocalClipboard.current
val O=z()
val P=m.text.replace(aj," ").hC()
val Q=if(P.length>90)P.take(90)+"..." else P
SheetScaffold(K,Q,titleAnnotated=mdInline(Q)){ @Cp fun R(cv:S,T:Fn)=LR(oc={ K()
T()}){Tx(cv)}
x{ R("Reply"){cq.dW(ReplyTo(I,m.text,"c"))}
R("Ask on the side"){cq.bV(ReplyTo(I,m.text,"c"))}
R("Copy"){ O.launch{N.setClipEntry(ClipEntry(ClipData.newPlainText("message",m.text)))}
cq.snack="Copied"}}}}
@Cp fun Md(cj:S,ck:Int=16,cm:Color=Colors.onSurface,select:B=true){ val I=bR.current
val K=MdColors(PRI,SCH)
val N=E(K){MdStream(Markdown(K))}
val O=E(cj,N){N.parse(cj)}
MarkdownView(O,ck,cm,select,onCopy={I?.snack=it}, onLocalImage={P,Q->bM(P,Q)})}
@Cp fun ar(a:y.Activity,cx:iO,I:J?=null){ var K by A(a.key){hY(false)}
val N=a.calls
val O=N.bB()&&a.steps.none{it is F.WorkerNote||it is F.HopNote}
val P=N.any{it.running}
val Q=I?.str("tool_id")
if(Q!=null&&N.any{it.id==Q&&it.running})return aw(a,cx,I,K){K =!K}
val R=N.count{it.error}
x(M,S8){ Rw(H48.clickable{K =!K},v=CV){ if(P)Loader(32.dp,false)
Tx(activityStepsLabel(a.steps)+if(R>0)", $R failed" else "",M.weight(1f,false),max=1,ov=EL)}
if(K)x(M,S4){a2(a.steps,cx,O)}}}
@Cp fun au(I:S,K:B=false){ var N by ms(false)
val O=N ||K
Rw(Fw.clickable(enabled=!K){N =!N},v=AT){ Tx(I,max=if(O)Int.MAX_VALUE else 2,ov=EL)}}
@Cp fun av(I:Double){ val K=LocalLifecycleOwner.current.lifecycle
val N by produceState(now(),I,K){ K.repeatOnLifecycle(Lifecycle.State.STARTED){ while(true){
val t=now()
value=t
val s=maxOf(0L,(t/1000.0-I).toLong())
delay(when{ s<60L->1000L
s<3600L->15_000L else ->60_000L})}}}
Tx(elapsed(I,N))}
@Cp fun aw(a:y.Activity,cy:iO,I:J,open :B,K:Fn){ val N=I.str("tool_id")
val O =I.arr("output").fB{o->List(o.length()){o.optString(it)}}
x(M){ LR(rc(0),bg=CT,oc=K,h=48.dp,l={Loader(32.dp,false)},t={ val P=I.d("since",0.0)
if(P>0)av(P)}){T1(activityStepsLabel(a.steps,N))}
Tx(I.str("what"),m=M)
if(O.nn())Tx(O.hT("\n"),max=6,wrap=false)
if(open)x(M,S2){a2(a.steps,cy)}}}
@Cp fun ax(c:Call){ var I by ms(false)
val K=c.command.nn()||(!c.running&&c.out.nn())
x{ LR(rc(8),bg=CT,oc=if(K)({I =!I})else null,h=if(K)48.dp else 0.dp){ Rw(M,v=CV){
Tx(if(c.name.hQ("mcp__"))c.name.split("__").last()else c.name)
T1(c.summary)}}
if(I &&(c.command.nn()||c.out.nn()))x(M,S4){ if(c.command.nn())Tx("$ ${c.command}")
if(c.out.nn())Tx(c.out.take(4000))}}}
val ay:Color@Cp get ()=KEC
val az:Color@Cp get ()=OKC
@Cp fun b0(I:S,K:S,N:S,cz:iO){ if(I.bB())return
if(K.nn())b1(I," $N","",modifier=M){cz.aD(K)} else Tx("$I $N")}
@Cp fun b1(I:S,K:S,N:S,failed:B=false,O:Shape=rc(12),modifier:D=M, fill:B=failed,open :Fn){
val P=if(failed)OEC else P2
Rw(modifier.minH(48).clickable(onClick=open),v=CV){ val Q=buildAnnotatedString{
withStyle(SpanStyle(color=if(failed)OEC else OS,fontWeight=FM)){append(I)}
append(K)
if(N.nn()&&!failed)withStyle(SpanStyle(fontSize=12.sp,color=P3)){append("  $N")}}
x(M.weight(1f,fill)){ Tx(Q)
if(failed&&N.nn())Tx(N)}}}
fun b2(w:y.Worker)=
fM(w.model.replaceFirstChar{it.uppercase()},w.effort).bI{it.nn()}.hT(" ")
fun bX(t:S)=
t.lineSequence().dI{it.isNotBlank()}.orEmpty().hC().split(ak).first().removeSuffix(".")
@Cp fun b3(h:y.Hop){ var I by A(h.key){hY(false)}
val K=E(h.text){h.text.lineSequence().dI{it.isNotBlank()}.orEmpty().hC()}
x(Fw){ LR(oc={I =!I},t={ if(h.rotated)Tx("rotated")
if(h.hop>0&&h.cap>0)Tx("${h.hop}/${h.cap}")}){ T1(buildAnnotatedString{
withStyle(SpanStyle(fontWeight=SB,color=OS)){append(h.from)}
withStyle(SpanStyle(color=P3)){append(" -> ")}
withStyle(SpanStyle(fontWeight=SB,color=if(h.isChannel)PRI else OS)){append(h.to)}})}
if(!I &&K.nn())T1(K)
if(I)x(M,S6){ if(h.isChannel&&h.recipients.nn())Tx("To: ${h.recipients.hT(", ")}")
else if(!h.isChannel&&h.channel.nn())Tx("via #${h.channel}")
if(h.text.nn())Md(h.text,14,P2)}}}
@Cp fun b4(w:y.Worker,db:iO){ val I ={db.aD(w.worker)}
when(w.event){ "summoned"->b1(w.name,"",b2(w),open =I)
"failed"->b1(w.name," failed",bX(w.text),failed=true,modifier=Fw,open =I)
"done"->x(Fw,S2){ b1(w.name," finished","",modifier=Fw,fill=true,open =I)
if(w.text.nn())b5(w.key,R16,SC){Md(w.text,14,OS)}} else ->b6(w,I){db.dZ(w.worker)}}}
@Cp fun b5(I:S,K:Shape,dc:Color,N: Kf){ var O by A(I){hY(false)}
var P by E{mutableIntStateOf(0)}
var Q by E{mutableIntStateOf(0)}
x(M){ Box(M.heightIn(max=if(O)10_000.dp else 200.dp).clipToBounds().onSizeChanged{Q=it.height}){
Box(M.wrapContentHeight(AT,unbounded=true).onSizeChanged{P=it.height}){N()}}
if(O ||P>Q)Tx(if(O)"Show less" else "Show more",M.clickable{O =!O})}}
@Cp fun b6(w:y.Worker,open :Fn,I:Fn){ val K=w.settled!=null
x(Fw.clickable(onClick=open),S8){ Rw(M,v=CV){ Tx(w.name,M.weight(1f))
val N=w.settled
if(N!=null)Tx(N) else IconButton(I,Z48){Icon(G.check,"Mark done",M.sz(20),tint=OWC)}}
if(w.text.nn())Md(w.text,14,if(K)P3 else OWC)
if(w.settled==null)Button(open,Fw.minH(48)){Tx("Answer")}}}
val b7=mapOf("approved" to "Allowed","denied" to "Denied","expired" to "Timed out (denied)",
"restart" to "Canceled (server restarted)","cancelled" to "Canceled")
fun b8(a:y.Approval):S{ val d=a.done
val o=a.outcome?:return ""
val I=a.secret
if(I!=null)return when(o){ "approved"->"Saved as ${I.name}"
"denied"->"Refused"
"expired"->"Timed out" else ->b7[o]?:o}
if(a.action=="question")return when(o){ "approved"->"Answered: "+(d?.chosen?.ifEmpty{null}?:"\"${d?.note.orEmpty()}\"")
"expired"->"Timed out"
"denied"->if(d?.by =="chat")"Answered in chat" else "Skipped" else ->b7[o]?:o}
return when{ o=="expired"&&a.expires==0.0->"Timed out (denied)"
o=="approved"&&d?.chosen=="Allow"->"Allowed once"
o=="approved"&&d!=null&&d.chosen.nn()->when{
d.chosen.hQ("Always allow")->"Always allowed"+d.chosen.rp("Always allow")
d.chosen.hQ("Allow ")->"Allowed "+d.chosen.rp("Allow ") else ->d.chosen}
o=="approved"&&a.action=="plan"->"Approved"
o=="denied"&&d?.by =="chat"->"Denied (replied in chat)"
o=="denied"&&!d?.note.isNullOrEmpty()->"Denied: \"${d.note}\"" else ->b7[o]?:o}}
@Cp fun b9(o:Opt):AnnotatedString{
val I=SpanStyle(fontFamily=MONO,background=if(o.broad)TW.copy(alpha=.2f)else SCHi)
val K=SpanStyle(color=if(o.broad)OWC.copy(alpha=.85f)else P3,fontSize=12.sp)
return buildAnnotatedString{ if(o.kind=="rule"&&o.rule.nn()){
append(if(o.label.hQ("Always"))"Always allow " else "Allow ")
withStyle(I){append(o.rule)}
if(o.where.nn()){ append(" ")
withStyle(K){append(o.where)}}
if(o.broad){ append("  ")
withStyle(K.copy(color=OWC,fontWeight=SB)){append("Allows arbitrary commands")}}
}else if(o.where.nn()&&o.label.endsWith(o.where)){ append(o.label.dropLast(o.where.length).hC())
append(" ")
withStyle(K){append(o.where)}}else{ append(o.label)
if(o.kind=="choice"&&o.where.nn()){ append(" ")
withStyle(K){append(o.where)}}}}}
@Cp fun ba(I:S):AnnotatedString{ val K=I.split('\n')
val N=K.drop(1).fB{if(it.dI()=="")it.drop(1)else it}
return buildAnnotatedString{ withStyle(SpanStyle(color=P3)){append(home(K[0]))}
for(l in N){ append("\n")
when{ l.hQ("-")->withStyle(SpanStyle(color=ERR,background=ay)){append(l)}
l.hQ("+")->withStyle(SpanStyle(color=POK,background=az)){append(l)} else ->append(l)}}}}
val bd=icon("M4 20h4L19 9l-4-4L4 16zM13.5 6.5l4 4")
val bf=icon("M8 6h12M8 12h12M8 18h12M4 6h.01M4 12h.01M4 18h.01")
@Cp fun bh(I:S?):Pair<Color,Color> =when(I){ null->PC to OPC
"approved"->az to POK
"denied","expired"->ay to ERR else ->SCH to P3}
@Cp fun bi(I:S?):Color=when(I){ "approved"->POK
"denied","expired"->ERR else ->P3}
fun bj(I:S,K:S)=if(I.bB()||I=="seimei")K else I
fun bl(a:y.Approval,dg:iO):S?=when{ a.options.nn()->
a.sub.ifEmpty{if(a.action=="edit")home(a.detail.substringBefore('\n')).substringAfterLast('/')else ""}
a.action=="edit"->home(a.detail.substringBefore('\n'))
a.action=="command"->a.detail.split(ap).toSet().fB{k->
dg.sessions.dI{it.str("name").nn()&&it.str("name")in k}?.fB{s->
"session ${s.str("name")}"+s.str("project").fB{if(it.bB())"" else ", $it"}}}
a.action=="browser"->"Browser action"
a.action=="desktop"->"Desktop action" else ->null}
@Cp fun bn(I:S,K:S,N:ImageVector?,O:B,P:S,Q:B,
R:S,allowEnabled:B=true,onDeny:Fn,onAllow:(Fn)?):Lst<PressSpec> =listOfNotNull(
PressSpec(I,onDeny,weight=1f,pressedWeight=1.3f,otherPressedWeight=.8f, busy=Q&&P=="deny"),
onAllow?.fB{ PressSpec(K,it,icon=N,weight=1.4f,pressedWeight=1.9f,otherPressedWeight=1.1f,
tonal=false,enabled=allowEnabled,busy=Q&&P==R)})
@Cp fun bo(a:y.Approval,dh:iO){ var I by ms(false)
var K by ms(false)
var N by ms("")
val O=a.action=="question"
val P=a.options.nn()
val Q=bl(a,dh)
val (R,T)=bh(a.outcome)
var V by ms("")
val W by produceState(false,I){ value=false
if(I){ delay(200)
value=true}}
val X=H.current
fun Y(Z:B,di:S?,dj:S?=null,key:S=di?:""){ if(I)return
I=true
V=key
dh.decide(a.aid,Z,di,dj,
landed={dk->X.performHapticFeedback(if(dk)q.Confirm else q.Reject)}){I=false}}
val Z=bj(a.who,dh.brand)
val dl=if(a.subagent)"$Z's subagent" else Z
val dm=O&&a.outcome!=null
x(M,S8){ if(!dm){ Tx(if(O)"$dl asked a question" else "$dl wants to ${a.target}")
if(!Q.isNullOrEmpty())Tx(Q)}
val dn=Fw.heightIn(max=if(a.outcome==null)220.dp else 80.dp)
if(P&&a.action=="plan")Box(dn.verticalScroll(h6())){ Md(a.detail,14,if(a.outcome==null)OS else P2)
}else if(dm)Tx(mdInline(a.detail)) else{ val dq=!O
val dr=P&&a.action=="edit"
val ds=when{ dr->ba(a.detail)
O->mdInline(a.detail) else ->AnnotatedString(a.detail)}
Tx(ds,wrap=!dr,max=if(a.outcome==null)Int.MAX_VALUE else 3,ov=EL)}
val dy=a.options.dI{it.id=="once"}
val dz=a.options.dI{it.id=="deny"}
val ea=a.options.bI{it.id!="once"&&it.id!="deny"}
if(a.outcome==null&&ea.nn()&&!K){ GroupedColumn(ea.map{o->GroupRow(o.id){eb->
LR(eb,bg=if(o.broad)WC else SCH,oc={Y(true,o.id)},h=48.dp,l=if(o.broad)({
Icon(G.fail,"Warning",M.sz(18),tint=OWC)})else null){Tx(b9(o))}}},outer=12.dp)}
if(a.outcome==null&&K){ val ec=E{FocusRequester()}
e(Unit){ec.requestFocus()}
TextField(N,{N=it},Fw.focusRequester(ec),
placeholder={Tx(if(O)"Answer ${a.who}" else "Note for ${a.who}")},minLines=2,maxLines=5,
shape=rc(12),colors=fieldColors())}
Rw(M,v=CV){ if(a.outcome!=null)Tx(b8(a),M.weight(1f)) else if(K){ Spacer(M.weight(1f))
TextButton({K=false},enabled=!I){Tx("Cancel")}
Button({ if(O)Y(true,"other",N.hC(),"note")else Y(false,"deny",N.hC(),"note")},enabled=!I){
BusyLabel(if(O)"Answer" else if(a.action=="plan")"Keep planning" else "Deny with note", W&&V=="note")}}else{
if(P)FilledTonalIconButton({if(!I)K=true},M.sz(52)){ Icon(bd,if(O)"Write an answer" else "Add a note",M.sz(20))}
PressButtonGroup(bn(dz?.label?:"Deny",dy?.label?:"Allow", if(O)null else G.check,I,V,W,"once",
onDeny={Y(false,if(P)"deny" else null,key="deny")},
onAllow=if(O)null else({Y(true,if(P)"once" else null,key="once")})),Fw)}}}}
val bp=WeakHashMap<Window,Int>()
@Cp fun bq(I:B){ val K=LocalContext.current
DisposableEffect(I,K){ val N=if(I)K.iN()?.window else null
if(N!=null){ val O=bp[N]?:0
bp[N]=O+1
if(O==0)N.addFlags(WindowManager.LayoutParams.FLAG_SECURE)}
onDispose{ if(N!=null){ val O=(bp[N]?:1)-1
if(O<=0){ bp.remove(N)
N.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)}else bp[N]=O}}}}
fun Cx.iN():Activity?=when(this){ is Activity->this
is ContextWrapper->baseContext.iN() else ->null}
@Cp fun br(a:y.Approval,s:Secret,ed:iO){ var I by ms("")
var K by ms("")
var N by ms("")
val O=H.current
e(a.outcome){if(a.outcome!=null)I=""}
bq(a.outcome==null)
val (P,Q)=bh(a.outcome)
fun R(T:S?){ K=""
if(T==null)I="" else N=T
O.performHapticFeedback(if(T==null)q.Confirm else q.Reject)}
fun T(){ if(K.nn()||I.isBlank())return
K="give"
N=""
ed.eX(a.aid,I,::R)}
fun V(){ if(K.nn())return
K="refuse"
ed.decide(a.aid,false,landed={W->
O.performHapticFeedback(if(W)q.Confirm else q.Reject)}){K=""}}
val W=bj(a.who,ed.brand)
x(M,S8){ Tx("$W requested a secret")
Tx("saved as ${s.name}")
x(M,S6){ Tx(mdInline(s.label))
if(a.outcome==null){ Tx(mdInline(s.reason))
if(s.replaces)Tx("Replaces the existing secret saved as ${s.name}.")}}
if(a.outcome==null){ x(M,S4){ TextField(I,{ I=it
N=""},Fw,placeholder={Tx(if(s.multiline)"Paste secret" else "Enter or paste secret")},
singleLine=!s.multiline,minLines=if(s.multiline)3 else 1,maxLines=if(s.multiline)6 else 1,
textStyle=BM.copy(fontFamily=MONO),
visualTransformation=if(s.multiline)VisualTransformation.None else PasswordVisualTransformation(),
keyboardOptions=KeyboardOptions(keyboardType=KeyboardType.Password,autoCorrectEnabled=false,
imeAction=if(s.multiline)ImeAction.Default else ImeAction.Done),
keyboardActions=KeyboardActions(onDone={T()}),shape=rc(12),colors=fieldColors())
Tx(N.ifEmpty{"Stored in a file on the server and never posted to chat."})}
PressButtonGroup(bn("Refuse","Save",G.check,K.nn(),K,K=="give","give",
allowEnabled=I.isNotBlank()||K=="give",onDeny=::V,onAllow=::T),Fw)}else Tx(b8(a))}}
@Cp fun dY(iK:iO,da:S,dd:D,crop:B=false,ratio:Float?=null){
val I by produceState<IB?>(null,da){value=iK.fV(da)}
val b=I
val K=da.endsWith(".gif",ignoreCase=true)
val r=if(b!=null&&b.height>0)b.width.toFloat()/b.height else(ratio?:(4f/3f))
val N=if(crop)M else M.aspectRatio(r,matchHeightConstraintsFirst=r<1f)
if(b==null)Box(dd.then(N)) else Box(dd.then(N)){
Image(b,"Image, tap to open",Fs,contentScale=if(crop)ContentScale.Crop else ContentScale.Fit)
if(K)Tx("GIF",M.align(ABS))}}
@Cp fun gS(iK:iO,de:S,df:Fn){ val I by produceState<IB?>(null,de){value=iK.fV(de)}
val K by produceState<IB?>(null,de){value=iK.fV(de,full=true)}
Lightbox(K?:I,df,onSave={iK.eK(de)},saved=de in iK.jF, saving=de in iK.jG)}
@Cp fun cU(iK:iO,draft:S,onDraft:Sf,hint:S,target:S,asrChat:S,
attachments:Lst<Att>,onDetach:(Att)->Unit,onPickPhotos:Fn,onPickFiles:Fn,
iM:(Lst<U>,S?,Any?)->Unit,onSend:Fn,running:B,stopping:B,
onStop:Fn,enabled:B=true,maxLines:Int=7,focus:FocusRequester?=null,
modifier:D=M,topSlot:(Kf)?=null){ var I by ms(false)
val d=iK.dictation
val K=draft.isNotBlank()||attachments.nn()
x(modifier.fw()){ topSlot?.invoke()
if(attachments.nn())Rw(M.horizontalScroll(h6()),S8){ for(a in attachments)Rw(M,v=CV){
val N=a as?Doc
val O=N?.preview?:(a as?Photo)?.preview
if(O!=null)Image(O,N?.name,Z48,contentScale=ContentScale.Crop)
if(N!=null)Tx(N.name,max=1,ov=EL)
IconButton({onDetach(a)},M.sz(32)){Icon(G.close,"Remove",M.sz(12))}}}
Rw(v=AB){ if(d.state==Dictation.State.RECORDING&&d.target==target)bu(d,draft,M.weight(1f))
else Rw(M.weight(1f),v=AB){ Box{ IconButton({I=true},Z48,enabled=enabled){
Icon(G.attach,"Attach",M.sz(22),tint=P3)}
DropdownMenu(I,{I=false}){ DropdownMenuItem({Tx("Photos")},{ I=false
onPickPhotos()})
DropdownMenuItem({Tx("Files")},{ I=false
onPickFiles()})}}
bs(draft,onDraft,hint,target,d,M.weight(1f),
maxLines=maxLines,enabled=enabled,focus=focus,iM=iM)
if(iK.asrOn)bt(d,target,enabled=enabled){iK.asrHint(asrChat,draft)}}
if(running&&!K)Box(M.sz(52).clickable(enabled=!stopping,onClickLabel=if(stopping)"Stopping" else "Stop",
onClick=onStop).semantics{contentDescription=if(stopping)"Stopping" else "Stop"},AC){ Box(M.sz(16))
}else FilledIconButton(onSend,M.sz(52),enabled=K&&enabled){ Icon(G.send,"Send",M.sz(20))}}}}
@Cp fun gD(iK:iO){
val I=u(v.PickMultipleVisualMedia(Seimei.aT)){
iK.attach(it)}
val K=u(v.OpenMultipleDocuments()){iK.cT(it)}
val N=E{FocusRequester()}
val O=LocalSoftwareKeyboardController.current
var P by ms(false)
e(iK.busy){if(!iK.busy)P=false}
e(P){if(P){ delay(3000)
P=false}}
e(iK.aL){ if(iK.aL){ iK.aL=false
N.requestFocus()
O?.show()}}
cU(iK=iK,draft=iK.draft,onDraft=iK::edit,hint="Message ${iK.brand}",target="chat",
asrChat="seimei",attachments=iK.jK,onDetach=iK::gY,
onPickPhotos={I.launch(PickVisualMediaRequest(v.PickVisualMedia.ImageOnly))},
onPickFiles={K.launch(arrayOf("*/*"))},iM=iK::cC,
onSend=iK::send,running=iK.busy,stopping=P,onStop={ P=true
iK.fK{P=false}},focus=N,modifier=M,topSlot=iK.replyTo?.fB{(_,Q)->{ Rw(M,v=CV){
T1("Replying to: ${Q.replace(aj, " ").hC()}",M.weight(1f))
IconButton(iK::eP,Z48){Icon(G.close,"Cancel reply",M.sz(16))}}}})}
@OptIn(ExperimentalFoundationApi::class)
@Cp fun bs(I:S,K:Sf,N:S,O:S,d:Dictation,
P:D=M,maxLines:Int=7,enabled:B=true,focus:FocusRequester?=null,
iM:((Lst<U>,S?,Any?)->Unit)?=null){ val Q=rememberTextFieldState(I)
var R by E{hY(I)}
val T by rememberUpdatedState(K)
val V by rememberUpdatedState(iM)
e(I){ if(Q.text.s()!=I){ R=I
Q.setTextAndPlaceCursorAtEnd(I)}}
e(Q){ snapshotFlow{Q.text.s()}.collect{W->if(W!=R){ R=W
T(W)}}}
e(d.results.size,d.target){ if(d.target!=O||d.results.bB())return@e
val t=d.results.hT(" ")
d.results.clear()
val W=Q.text.s()
val X=Q.selection.max.coerceIn(0,W.length)
val Y=W.substring(0,X)
val Z=W.substring(X)
val ee=if(Y.nn()&&!Y.last().isWhitespace())" " else ""
val ef=if(Z.nn()&&!Z.first().isWhitespace())" " else ""
val eg=X+ee.length+t.length
Q.edit{ replace(X,X,ee+t+ef)
selection=TextRange(eg)}
val eh=Q.text.s()
R=eh
T(eh)}
val g=E{ ReceiveContentListener{ei->val W=V?:return@ReceiveContentListener ei
val X=ei.clipMetadata.clipDescription
val Y=(0 until X.mimeTypeCount).map{X.getMimeType(it)}
val Z=ei.hasMediaType(MediaType.Image)||Y.any{it.hQ("image/")}
if(!Z)return@ReceiveContentListener ei
val ej=Y.dI{it.hQ("image/")&&it!="image/*"}
val ek=mutableListOf<U>()
val em=ei.consume{el->el.uri?.also{ek+=it}!=null}
if(ek.nn())W(ek,ej,ei.platformTransferableContent)
em}}
BasicTextField(state=Q,enabled=enabled,lineLimits=TextFieldLineLimits.MultiLine(maxHeightInLines=maxLines),
textStyle=BL.copy(color=TX),cursorBrush=SolidColor(PRI), modifier=P.then(if(focus!=null)M.focusRequester(focus)else M)
.then(if(iM!=null)M.contentReceiver(g)else M).semantics{contentDescription=N},decorator={W->
Box{ if(Q.text.bB())Tx(N,max=1)
W()}})}
@Cp fun bt(d:Dictation,I:S,enabled:B,K:()->J){ val N=LocalContext.current
val O=u(v.RequestPermission()){O->
if(O)d.start(I,K())else d.host.tell("Allow the microphone to dictate",null)}
Box(Z48,AC){ if(d.state==Dictation.State.TRANSCRIBING&&d.target==I)Loader(24.dp,false) else IconButton({
if(androidx.core.content.ContextCompat.checkSelfPermission(N,android.Manifest.permission.RECORD_AUDIO)==
android.content.pm.PackageManager.PERMISSION_GRANTED)d.start(I,K())
else O.launch(android.Manifest.permission.RECORD_AUDIO)},Z48,enabled=enabled&&d.state==Dictation.State.IDLE){
Icon(G.mic,"Dictate",M.sz(22),tint=P3)}}}
@Cp fun bu(d:Dictation,I:S,K:D=M){ Rw(K.minH(52),v=CV){
IconButton({d.drop()},Z48){Icon(G.trash,"Discard recording",M.sz(20))}
bv(d.levels,PRI,M.weight(1f).ht(32))
Tx(String.format(java.util.Locale.US,"%d:%02d",d.seconds/60,d.seconds%60),M)
Box(Z48.clickable{d.stop()},AC){Box(M.sz(14))}}}
@Cp fun bv(I:Lst<Float>,en:Color,modifier:D=M)=Box(modifier)
@Cp fun cP(iK:iO){ val I=LocalContext.current
val K=u(v.RequestPermission()){K->
if(K)iK.dQ()else iK.tell("Allow microphone access to start a voice call.",null)}
var N by ms(false)
IconButton({N=true},Z48){Icon(G.wave,"Start voice call",M.sz(22))}
if(N)AlertDialog(onDismissRequest={N=false},title={Tx("Start voice call?")},
text={Tx("Connects your microphone for a live voice conversation with ${iK.brand}.")}, confirmButton={ Button({
N=false
if(androidx.core.content.ContextCompat.checkSelfPermission(I,android.Manifest.permission.RECORD_AUDIO)==
android.content.pm.PackageManager.PERMISSION_GRANTED)iK.dQ()
else K.launch(android.Manifest.permission.RECORD_AUDIO)}){Tx("Start call")}
},dismissButton={TextButton({N=false}){Tx("Cancel")}})}
@Cp fun gM(iK:iO){ val c=CallService.call?:return
x(M,S8){ if(c.saying.nn())Rw(Fw,v=CV){ Tx(c.saying,M.weight(1f),max=3,ov=EL)}
Rw(M,S8,v=CV){ TextButton(c::toggleMute){Tx(if(c.muted)"Unmute" else "Mute")}
Rw(M.weight(1f).ht(52),v=CV){ Tx(c.label)
Spacer(M.weight(1f))
bv(c.levels,if(c.playing&&!c.talking)C.secondary else PRI,M.wd(60).ht(28))
Tx(String.format(java.util.Locale.US,"%d:%02d",c.seconds/60,c.seconds%60))}
PressButton(iK::nextSpeed,M.semantics{contentDescription="Speed ${Voice.speedText(iK.voiceSpeed)}"}){
Tx(Voice.speedText(iK.voiceSpeed))}
TextButton(c::hangUp){Tx("Hang up")}}}}
@Cp fun dU(dt:S,du:Fn){ Box(M.clickable(onClick=du),AC){Tx(dt)}}
@Cp fun fC(dv:LazyListState,dw:Follow,dx:D=M){ val I=z()
Rw(dx.ht(48).clickable{ I.launch{ dv.animateScrollToItem(0)
dw.on=true}}.semantics(mergeDescendants=true){contentDescription="Jump to latest"},S8,v=CV){
Tx("Latest")}}