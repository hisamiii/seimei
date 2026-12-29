package com.hisamiowo.seimei
import androidx.activity.compose.*import androidx.activity.result.*import androidx.activity.result.contract.*
import androidx.compose.animation.core.*import androidx.compose.foundation.*import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*import androidx.compose.foundation.selection.*
import androidx.compose.foundation.shape.*import androidx.compose.material3.*import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*import androidx.compose.ui.draw.*import androidx.compose.ui.geometry.*
import androidx.compose.ui.graphics.*import androidx.compose.ui.graphics.drawscope.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.semantics.*import androidx.compose.ui.text.*import androidx.compose.ui.unit.*
import androidx.lifecycle.*import androidx.lifecycle.compose.*import kotlinx.coroutines.*
import androidx.compose.runtime.Composable as Cp
import com.hisamiowo.seimei.Icons as A
import com.hisamiowo.seimei.GroupRow as aa
import androidx.compose.runtime.LaunchedEffect as ab
import com.hisamiowo.seimei.fromWorker as ad
val Agent.st get()=state
val Page.r get()=row
val Page.k get()=kind
val Agent.k get()=kind
@Cp fun<T>st(v:T)=remember{ hY(v)}
@Cp fun<T>st(k:Any?,v:T)=remember(k){ hY(v)}
@Cp fun<T>sv(k:Any?,v:T)=rememberSaveable(k){ hY(v)}
@Cp fun Bx(m:Mo=M,c:Alignment=AC,ac:@androidx.compose.runtime.Composable BoxScope.()->Unit)=Box(m,c,content=ac)
fun eQ(iK:iO):Pair<Int,Int>{
 val a=(iK.workers.map(::ad)+iK.sessions.map{fromSession(it,iK.seen)}).bI{!it.archived}
 return a.count{it.st=="work"}to a.count{it.st=="ask"}}
fun cM(a:Agent):Int=when{ a.st=="ask"||a.card.nn()->0
 a.bad->1
 a.st=="work"->2
 a.st=="idle"->3 else->4}
@Cp fun aK(onClick:Fn,enabled:B=true,
colors:ButtonColors=ButtonDefaults.filledTonalButtonColors(),icon:Kf,label:S)=
FilledTonalButton(onClick,Fw.minH(48),enabled=enabled,colors=colors){icon()
 Gap(8)
 Tx(label)}
@Cp fun hb(ag:S,ak:S,onClick:Fn)=
FilledTonalButton(onClick,H48.semantics{contentDescription=ak},contentPadding=pv(16,0,16,0)){
 T1(ag,LL,fw=FM)}
fun harnessLabel(iK:iO,r:J):S{ val i=r.s("harness").rp("acp:").oe(iK.aQ)
 return iK.aJ[i]?.label?.oe(i.cap())?:i.cap()}
@Cp fun fR(iK:iO){ if(iK.cW)return al(iK)
 var at by st(false)
 var cf by st(setOf<S>())
 val cg=iK.workers.bI{it.s("state")in ACTIVE}.map(::ad)
 val cl=cg.mapTo(HashSet()){it.id}
 val df=(iK.allWorkers?:iK.workers)
 .bI{it.s("id")!in cl&&it.s("state")!in ACTIVE&&it.s("state")!="released"}.map(::ad)
 val dr=(cg+iK.sessions.map{fromSession(it,iK.seen)}+df).bI{!it.archived}
 val ex=bT(iK)
 if(dr.bB()&&ex.bB()){
  EmptyState(A.agents,"No agents or sessions yet","Ask ${iK.brand} to start an agent or open a terminal session.")
  return}
 val R=compareBy<Agent>(::cM).thenByDescending{it.since}
 val(fl,fm)=dr.partition{cM(it)<=1}
 val fn=fl.sortedWith(R)
 val fo=fm.sortedWith(R)
 val fp=fo.bI{it.st!="done"}
 val fq=fo.bI{it.st=="done"}
 val fr=if(at)fq else fq.take(15)
 val fu=(fp+fr).groupBy{it.project.oe("General")}.entries.map{(p,ft)->p to ft.sortedWith(R)}
 .sortedWith(compareBy<Pair<S,Lst<Agent>>>{it.second.minOf(::cM)}
 .thenByDescending{it.second.maxOf{r->r.since}})
 val fv=hZ()
 ab(fv){snapshotFlow{fv.canScrollBackward}.collect{iK.lifted=it}}
 LazyColumn(Fs,state=fv,contentPadding=pv(12,0,12,24)){if(fn.nn()){
   item("h-needs"){GroupTitle("Needs attention",PEACH)}
   grouped("exc",fn.map{a->aa("${a.k}-${a.id}"){s->
     val fx=if(a.k=="worker"&&a.end=="failed")({iK.eJ(a.id)})else null
     if(a.st=="done")aI(a,iK,s){aV(a,shape=s,gap=false,onRetry=fx){iK.open(a)}}
     else aV(a,shape=s,onRetry=fx){iK.open(a)}}},gap=0.dp)}
  for((p,fy)in fu){val fz=p!in cf
   val ga=fy.any{it.st=="work"}
   item("h-proj-$p"){Rw(Fw.clickable{cf=if(fz)cf+p else cf-p}){GroupTitle(p,if(ga)MAUVE else P3)
     Spacer(M.weight(1f))
     Ic(if(fz)A.expand else A.chev,tint=P3)}}
   if(fz)grouped("p-$p",fy.map{a->aa("${a.k}-${a.id}"){s->
     if(a.st=="idle"||a.st=="done")aI(a,iK,s){aV(a,shape=s,gap=false,showProject=false){iK.open(a)}
      }else aV(a,shape=s,showProject=false){iK.open(a)}}},gap=0.dp)}
  if(fq.size>fr.size)item("all"){
   Bx(Fw){TextButton({at=true}){Tx("Show all ${fq.size} finished",LL.tn())}}}
  if(ex.nn())item("archived"){bS(ex.size){iK.cW=true}}}}
fun bT(iK:iO):Lst<Agent> =((iK.allWorkers?:iK.workers)
.bI{it.b("archived")&&it.s("state")!in ACTIVE&&it.s("state")!="released"}
.map(::ad)+iK.sessions.bI{it.b("archived")}.map{fromSession(it,iK.seen)})
.sortedByDescending{it.since}
fun searchLine(a:Agent,q:S):Pair<S,Int>{ if(q.bB())return a.line to-1
 val t=if(a.line.hP().contains(q))a.line else a.find.drop(1).dI{it.hP().contains(q)}?:a.line
 val i=t.hP().indexOf(q)
 if(i<=40)return t to i
 val f=t.lastIndexOf(' ',i-24)+1
 return "…"+t.substring(f)to i-f+1}
@Cp fun aI(a:Agent,iK:iO,shape:Shape=R16,content:Kf)=
SwipeAction({iK.aX(a,!a.archived)},if(a.archived)"Unarchive" else "Archive",A.shelf,shape){content()}
@Cp fun bS(n:Int,sub:S="$n archived ${if (n == 1) "agent" else "agents"}",onClick:Fn){
 ListRow(R16,M.pad(0,12,0,0),onClick=onClick,leading={Bx(M.sz(42).cb(SCH,rc(8))){Ic(A.shelf,tint=P3)}
  },trailing={Ic(A.chev,tint=P3)}){Tx("Archived",BL,fw=FM)
  Tx(sub,BM.tn(),P3)}}
@Cp fun al(gb:iO){ val gc={gb.cW=false
  gb.bW=""}
 val gd=bT(gb)
 val q=gb.bW.hC().hP()
 val ge=if(q.bB())gd else gd.bI{a->a.find.any{it.hP().contains(q)}}
 ArchiveScreen("Archived",gb.bW,{gb.bW=it},
 if(q.bB())"${gd.size}" else "${ge.size} of ${gd.size}",
 if(q.bB())"Nothing archived. Idle ones move here after 12 hours." else "No matches",gc){
  grouped("arch",ge.map{a->
   aa("${a.k}-${a.id}"){s->aI(a,gb,s){aV(a,q,shape=s,gap=false){gb.open(a)}}}},gap=0.dp)}}
fun Seimei.open(a:Agent)=when(a.k){ "worker"->aD(a.id)
 "thread"->aS(a.id)else->openSession(a.id.toLong())}
val sk=floatArrayOf(0f,.103f,.3f,.506f,.684f,.817f,.907f,.962f,.994f,1.009f,1.014f,1.014f,
 1.012f,1.008f,1.006f,1.003f,1f)
val se=Easing{t-> val x=t*(sk.size-1)
 val i=x.toInt().coerceAtMost(sk.size-2)
 sk[i]+(sk[i+1]-sk[i])*(x-i)}
@Cp fun fN(name:S,size:Dp,bg:Color,working:B=false,content:Kf){ val gf=remember(name){shapeOf(name)}
 val gg=LocalLifecycleOwner.current.lifecycle.currentStateAsState().value.isAtLeast(Lifecycle.State.STARTED)
 if(!working||!gg||!LocalTabVisible.current||reducedMotion()){
  Bx(M.size(size).clip(shape(gf)).background(bg)){content()}
  return}
 val gh=SHAPES.getValue(gf)
 val V=SHAPES.getValue("soft-burst")
 val gi=remember(name){phaseOf(name)}
 val gj=rememberInfiniteTransition("tile")
 val gk=gj.animateFloat(0f,4800f,infiniteRepeatable(tween(4800,easing=LinearEasing)),"morph")
 val Z=gj.animateFloat(0f,360f,infiniteRepeatable(tween(9000,easing=LinearEasing)),"turn")
 val gl=remember{Path()}
 Bx(M.size(size).preferredFrameRate(FrameRateCategory.Normal).graphicsLayer().drawBehind{
  val gm=(gk.value+gi)%4800f
  val t=se.transform(if(gm<2400f)gm/2400f else (4800f-gm)/2400f)
  writePolyPath(gl,gh,V,t,this.size.width,this.size.height)
  rotate(Z.value){drawPath(gl,bg)}
 }){content()}}
@Cp fun tl(a:Agent){ if(a.st!="done"){val(gn,go)=when(a.st){"ask"->TW to OW
   "work"->PRI to ONP
   "idle"->KHH to(if(a.bad)ERR else P2)else->SCH to(if(a.bad)ERR else P2)}
  fN(a.name,44.dp,gn,a.st=="work"){val i=when(a.st){"ask"->A.question
    "work"->a.icon?:if(a.k=="session")A.bash else A.pulse
    "idle"->a.icon?:A.clock else->null}
   if(i!=null)Ic(i,tint=go)}
  return}
 val g=when{a.bad->A.alert
  a.end=="stopped"->A.stopped
  a.end=="interrupted"->A.restarted else->A.check}
 Bx(M.sz(44).cb(SCH,CIR)){Ic(g,tint=if(a.bad)ERR else P2)}}
@Cp fun aV(a:Agent,query:S="",shape:Shape=R16,gap:B=true,showProject:B=true,
onRetry:(Fn)?=null,onClick:Fn){val gp=a.st=="ask"||a.card.nn()
 val gq=when{gp->WC
  a.bad->KEC
  a.st=="done"->SC.copy(alpha=.55f).compositeOver(SCL)else->SC}
 ListRow(shape,M.pad(0,0,0,if(gap)2 else 0),bg=gq,onClick=onClick,minHeight=64.dp,
 padding=pv(10,if(gp)12 else 10,16,if(gp)12 else 10),leading={tl(a)},trailing=if(onRetry!=null)({
  FilledTonalButton(onClick=onRetry,modifier=H48,contentPadding=pv(14,0,14,0),
  colors=ButtonDefaults.filledTonalButtonColors(containerColor=TE,contentColor=KOEC)){Tx("Retry",LL,fw=SB)}
  })else null){Rw{Rw(M.weight(1f)){T1(a.name,BL,when{gp->OWC
     a.bad->KOEC
     a.st=="done"||a.archived->P2 else->CU},M.weight(1f,fill=false),if(gp||a.bad)FB else FM)
    if(a.sent>0)Tx("Sent",LS,OSC,M.pad(8,0,0,0).cb(SEC,rc(8)).pad(6,1,6,1))
    if(a.quiet)Tx("Quiet",LS,P2,M.pad(8,0,0,0).cb(SCH,rc(8)).pad(6,1,6,1))}
   Gap(8)
   RelativeTimeText(a.since,a.st=="done",LM.tn(),when{a.fresh->PRI
    gp->OWC.copy(alpha=.8f)
    a.bad->KOEC.copy(alpha=.8f)else->P3},if(a.fresh)FM else null)}
  GapH(3)
  val(gr,gs)=searchLine(a,query)
  val P=if(a.card.nn()&&a.st!="ask")a.card else gr
  val W=mdInline(P)
  val gt=if(gs>=0&&P==gr)W.text.hP().indexOf(query)else-1
  Tx(buildAnnotatedString{if(showProject&&a.project.nn()&&a.project!=a.name)
   withStyle(SpanStyle(fontWeight=FM,color=if(gp)OWC else if(a.bad)KOEC else P2)){append("${a.project}, ")}
   val gu=length
   append(W)
   if(gt>=0)addStyle(SpanStyle(background=PRI.copy(alpha=.3f)),gu+gt,gu+gt+query.length)},BM,when{gp->OWC
   a.bad->KOEC
   a.st=="work"->OS else->P3},max=if(gp||a.bad)2 else 1,ov=EL)}}
@Cp fun cr(gv:Int?,onClick:Fn){ val n=(gv?:0).coerceIn(0,100)
 val gw=if(n>=80)PEACH else P3
 Bx(Z48.clip(CIR).clickable(onClick=onClick).semantics{
  contentDescription=if(gv==null)"Details" else "Context $n% used"}){if(gv==null){Ic(A.info,22,P2)
   return@Bx}
  val U=SCHi
  Canvas(M.sz(32)){val w=3.dp.toPx()
   val r=Size(size.width-w,size.height-w)
   drawArc(U,0f,360f,false,Offset(w/2,w/2),r,style=Stroke(w))
   drawArc(gw,-90f,360f*n/100,false,Offset(w/2,w/2),r,style=Stroke(w,cap=StrokeCap.Round))}
  Tx("$n",LS.tn(),P2,fw=SB)}}
fun ss(gx:Page):B=gx.k=="session"&&gx.r.s("status")=="busy"&&
if(gx.r.has("stoppable"))gx.r.b("stoppable")else(gx.reach==null||gx.r.s("kind")=="dsh")
fun gJ(iL:Page):S?{ if(iL.k=="worker")return null
 if(iL.k=="thread")return if(iL.r.s("shikigami").nn())"Now an agent" else null
 val gy=iL.ask
 iL.reach?.fB{if(iL.via!in setOf("seimei","job")||gy!=null)return if(gy!=null)"Answer on the server" else it}
 if(gy!=null&&!gy.b("answerable"))return "Answer on the server"
 if(iL.r.s("status")=="waiting"&&gy==null)
 return "${iL.r.s("waiting_text").oe("Waiting on the server")}. Answer it there."
 return null}
@Cp fun fS(iK:iO,iL:Page){ BackHandler(enabled=iL.details){iL.details=false}
 val gz=predictiveBack(!iL.details){iK.closePage()}
 val ha=iL.k=="thread"
 val hc=ha&&iL.id.bB()
 val a=when(iL.k){"worker"->ad(iL.r)
  "thread"->fromThread(iL.r)else->fromSession(iL.r,iK.seen)}
 var H by st<S?>(null)
 var hd by st(false)
 var hf by st(false)
 if(hd)fO(iK,iL){hd=false}
 if(hf){val w=iL.k=="worker"
  AlertDialog(onDismissRequest={hf=false},title={Tx(if(w)"Take over ${a.name}?" else "Hand off ${a.name}?")},
  text={Tx(if(w)"Moves ${a.name} to your own terminal session and closes this page."
   else "Creates an approval card in Chat to hand ${a.name} off to ${iK.brand}.")},confirmButton={Button({hf=false
    iK.gH(iL)}){Tx(if(w)"Take over" else "Hand off")}},dismissButton={TextButton({hf=false}){Tx("Cancel")}})}
 @OptIn(ExperimentalLayoutApi::class)val hg=WindowInsets.isImeVisible
 Surface(Fs.then(gz),color=SC){
  Col(Fs.statusBarsPadding().imePadding().then(if(!hg)M.navigationBarsPadding()else M)){
   val hh=if(iL.k=="worker")iL.r.b("started",true)&&iL.r.s("state")!in setOf("released","starting")
   else iL.r.opt("adoptable")as?B?:(iL.r.s("kind")in setOf("interactive","background"))
   ListRow(rc(0),bg=CT,minHeight=64.dp,padding=pv(4,0,8,0),leading={IconButton(iK::closePage,Z48){
     if(ha&&iK.unread>0)BadgedBox(badge={
      Badge(containerColor=PRI,contentColor=ONP){Tx(if(iK.unread>99)"99+" else "${iK.unread}",LS.tn())}
      }){Icon(A.back,"Back, ${iK.unread} unread in chat",M.sz(22))}
      else Icon(A.back,"Back",M.sz(22))}},trailing={
    if(ha&&!hc&&iL.r.s("shikigami").bB()&&iL.items.any{it is Item.Msg&&it.role=="assistant"})
    hb("Share","Send to ${iK.brand}"){hd=true}
    if(!ha&&hh)hb(if(iL.k=="worker")"Take over" else "Hand off",
    if(iL.k=="worker")"Take over ${a.name}" else "Hand ${a.name} off to ${iK.brand}"){hf=true}
    Gap(8)
    if(!hc)cr(a.context){iL.details=true}}){T1(if(hc)"New side thread" else a.name,TL)
    if(ha){val w=if(hc)"New" else if(a.st=="work")"Working" else if(iL.r.s("shikigami").nn())"Agent" else "Idle"
     T1(fM(iL.r.s("model"),w).bI{it.nn()}.hT(", "),LM,if(a.st=="work")PRI else P3,M.pad(0,2,0,0))
     }else Rw(M.pad(0,2,0,0)){if(a.project.nn()&&a.project!=a.name){T1(a.project,LM,P2,M.weight(1f,fill=false),FM)
      Tx(", ",LM,P3)}
     val w=when(a.st){"ask"->"Needs you"
      "work"->"Working"
      "idle"->"Idle" else->stateText(iL.r)}
     val Y=short(a.since)
     val hi=if(a.st=="done"||Y=="now")w else "$w, $Y"
     T1(if(a.quiet)"$hi, quiet" else hi,LM.tn(),when(a.st){"ask"->PEACH
      "work"->PRI else->P3})}}
   if(ha&&iL.r.s("shikigami").nn())
   an(A.check,"Became an agent","Open"){iK.aD(iL.r.s("shikigami"))}
   else if(a.archived)an(A.shelf,
   if(iL.k!="session")"Archived. A message brings it back." else "Archived, still running","Unarchive"){
    iK.aX(a,false)}
   val hj=hZ()
   val hk=iL.items.asReversed()
   val hl=rememberFollow(hj,
   "${iL.items.lastOrNull()?.key}:${iL.sent.size}:${iL.ask?.s("tool_id")}:${iL.live?.s("tool_id")}",0)
   Bx(M.weight(1f).fw()){LazyColumn(Fs,state=hj,reverseLayout=true,contentPadding=pv(16,12,16,12),
    verticalArrangement=Arrangement.spacedBy(12.dp,Alignment.Bottom)){
     iL.ask?.fB{hm->item("ask-${hm.s("tool_id")}"){cI(iK,iL,hm)}}
     if(iL.k=="worker"&&iL.r.s("state")=="asking"&&iL.r.s("question").nn())
     item("wask"){cI(iK,iL,J().p("text",iL.r.s("question")))}
     items(iL.sent.asReversed(),key={"p"+it.cid}){dB(it,iK)}
     items(hk,key={it.key},contentType={it::class}){fG(it,iK,live=iL.live){f->H=f}}
     if(hk.bB()&&iL.sent.bB()&&!hc)item("empty"){cX("Nothing yet","")}}
    if(!hl.on)fC(hj,hl,M.align(ABE))}
   eE(iK,iL,a)}}
 if(iL.details)if(ha)dL(iK,iL)else gL(iK,iL)
 H?.fB{gS(iK,it){H=null}}}
@Cp fun an(hn:ImageVector,ho:S,hp:S,onClick:Fn){
 ListRow(R16,M.pad(16,0,16,4),bg=SC,padding=pv(14,4,4,4),
 leading={Ic(hn,tint=P3)},trailing={TextButton(onClick){Tx(hp)}}){Tx(ho,M.pad(0,6,0,6),P2,fs=14.sp,lh=19.sp)}
 }
@Cp fun cI(iK:iO,iL:Page,ask:J){ val q=ask.oaL("questions").dI()
 val E=ask.b("answerable")&&iL.reach==null
 var hq by sv(ask.s("tool_id"),0)
 var u by sv(ask.s("tool_id"),0L)
 ab(u){if(u>0){delay(maxOf(0L,10_000-(now()-u)))
   hq=0
   u=0}}
 Col(Fw.cb(WC,R16).pad(16),v=S12){Rw(v=AT){
   Bx(M.sz(40).cb(TW,rc(12))){Ic(A.question,18,OW)}
   Gap(12)
   Col(M.weight(1f)){Tx(q?.s("question")?:ask.s("text").oe("A question"),OWC,fs=16.sp,lh=24.sp,fw=FM,
    m=M.semantics{heading()})}}
  if(q!=null&&iL.reach==null)Col(v=S2){val hr=q.oaL("options")
   for((i,o)in hr.withIndex()){val n=i+1
    val hs=E&&hq==0
    ListRow(segment(i,hr.size),modifier=M.alpha(if(E||hq==n)1f else.7f),
    bg=TW.copy(alpha=.10f).compositeOver(WC),onClick=if(hs)({hq=n
     iK.pageAnswer(n){ht->if(ht)u=now()else hq=0}})else null,minHeight=56.dp,padding=pv(14,12,14,12)){Rw{
      Tx(o.s("label"),c=OWC,m=M.weight(1f),fw=FM,fs=14.sp,lh=20.sp)
      if(hq==n&&u>0)Tx("Sent",c=PRI,fs=12.sp)}
     if(o.s("description").nn()){GapH(3)
      Tx(o.s("description"),c=OWC.copy(alpha=.82f),fs=12.sp,lh=16.sp)}}}}
  if(q!=null&&!E)Tx("Answer on the server",c=OWC.copy(alpha=.82f),fs=12.sp,m=M.pad(4,0,4,0))}}
@Cp fun eE(iK:iO,iL:Page,a:Agent){
 val hu=rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(Seimei.bL)){
  iK.bZ(it)}
 val F=rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()){iK.bZ(it)}
 val hv=gJ(iL)
 val hw=if(a.name.length>22)a.name.take(21).hC()+"…" else a.name
 val hx=iL.ask!=null||(iL.k=="worker"&&iL.r.s("state")=="asking")
 val hy=when{iL.k=="thread"&&iL.id.bB()->"Ask on the side"
  hv!=null->if(iL.k=="thread")hv else "Can't reply from here right now"
  hx->"Your answer" else->"Message $hw"}
 val hz=when(iL.k){"thread"->iL.r.s("state")in setOf("running","starting")
  "worker"->iL.r.s("state")in ACTIVE&&iL.r.s("state")!="asking"
  "session"->ss(iL)else->false}
 ab(hz){if(!hz)iL.stopping=false}
 ab(iL.stopping){if(iL.stopping){delay(3000)
   iL.stopping=false}}
 val ia=iL.note?:hv
 val ib=iL.r.o("quote")?.s("text")?.hA{iL.k=="thread"&&iL.id.bB()&&it.nn()}
 cU(iK=iK,draft=iL.draft,onDraft={iL.draft=it},hint=hy,target=iL.chatKey,
 asrChat=iL.chatKey,attachments=iL.files,onDetach={if(it is Attachment.Doc)iK.eW(it)},
 onPickPhotos={hu.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))},
 onPickFiles={F.launch(arrayOf("*/*"))},
 iM={ic,ie,hold->iK.bZ(ic,ie,hold)},onSend=iK::pageSend,
 running=hz,stopping=iL.stopping,onStop={iL.stopping=true
  iK.workerStop(iL.id,iL.k){iL.stopping=false}},enabled=hv==null,maxLines=6,
 modifier=M.onSizeChanged{iK.dR=it.height}.pad(12,0,12,12),topSlot=if(ia!=null||ib!=null)({
  if(ia!=null)Tx(ia,c=if(iL.note!=null)ERR else P3,m=M.pad(4,0,4,8),fs=13.sp)
  if(ib!=null)Rw(M.pad(4,0,4,8)){Ic(A.reply,16,P3)
   Gap(8)
   T1(anchorText(ib),c=P3,fs=13.sp)}})else null)}
val EFFORTS=fM("low","medium","high","xhigh","max")
val MODELS=fM("opus","sonnet","haiku")
val cB=mapOf("plan" to "Plan first","default" to "Ask first","acceptEdits" to "Allow edits",
"auto" to "Auto","dontAsk" to "Allowed only","bypassPermissions" to "Bypass")
val fQ=mapOf("acceptEdits" to "Commands still ask","auto" to "Agent decides","dontAsk" to "Never asks",
"bypassPermissions" to "Deny rules still apply")
data class aA(val e:Lst<S>?,val effort:B,
val j:Lst<S> =if(effort)EFFORTS else hU(),val label:S="")
data class aN(val map:Map<S,aA>,val default:S,val thread:S=default)
fun ph(ig:S,v:J):aA{ val e=v.a("models")?.strList()
 val j=v.a("efforts")?.strList()
 val ih=when{j!=null->j.nn()
  v.h("effort")->v.b("effort",true)
  v.h("supports_effort")->v.b("supports_effort",true)else->true}
 return aA(e,ih,j?:if(ih)EFFORTS else hU(),v.s("label").oe(ig))}
fun parseHarnesses(hello:J?):aN{ if(hello==null)return aN(emptyMap(),"","")
 val ii=hello.o("harnesses")
 if(ii!=null){val ij=ii.s("default").oe(hello.s("default_harness")).oe(hello.s("harness")).rp("acp:")
  val ik=ii.s("thread").oe(ij).rp("acp:")
  val il=linkedMapOf<S,aA>()
  val im=ii.oaL("items")
  if(im.nn())for(v in im){val io=v.s("id").rp("acp:")
   if(io.nn())il[io]=ph(io,v)}else{val ip=ii.o("list")?:ii
   for(k in ip.keys()){val v=ip.o(k)?:continue
    il[k.rp("acp:")]=ph(k.rp("acp:"),v)}}
  return aN(il,ij,ik)}
 val iq=hello.s("default_harness").oe(hello.s("harness")).rp("acp:")
 val ir=hello.sl("models")
 return aN(if(ir.nn())mapOf("default" to aA(ir,true,EFFORTS))else emptyMap(),iq,iq)}
fun lh(iu:Map<S,aA>,iv:S):aA?{ val iw=iv.hC().rp("acp:")
 return if(iw.bB())null else iu[iw]?:iu[iv.hC()]}
fun he(ix:J,iy:Map<S,aA>,l:S):aA?{ if(iy.bB())return null
 val iz=ix.s("model")
 lh(iy,ix.s("harness"))?.fB{return it}
 if(iz.nn())iy.values.dI{it.e!=null&&iz in it.e}?.fB{return it}
 return lh(iy,l)?:iy["default"]?:iy.values.dI()}
fun harnessModels(row:J,map:Map<S,aA>,l:S=""):Lst<S>{ val ja=row.sl("models")
 if(ja.nn())return ja
 val jb=he(row,map,l)
 val jc=if(jb?.e!=null){if(jb.e.bB())return hU()
  jb.e.toMutableList()}else MODELS.toMutableList()
 val jd=row.s("model")
 if(jd.nn()&&jd!in jc)jc.add(0,jd)
 return jc}
fun harnessEfforts(row:J,map:Map<S,aA>,l:S=""):Lst<S>{
 if(row.h("effort_supported")&&!row.b("effort_supported",true))return hU()
 if(row.h("supports_effort")&&!row.b("supports_effort",true))return hU()
 row.a("efforts")?.fB{return it.strList()}
 val je=he(row,map,l)?:return EFFORTS
 return if(je.effort)je.j.ifEmpty{EFFORTS}else hU()}
fun pl(v:S):S=when(v){ "medium"->"Med"
 "xhigh"->"XHigh" else->v.cap()}
@Cp fun eH(values:Lst<S>,on:S,pick:Sf)=ConnectedButtonGroup(values.map{it to pl(it)},on,pick)
@Cp fun eR(iK:iO,iL:Page,done:Fn){ val r=iL.r
 val jf=iI()
 val e=iK.bK(r)
 val j=iK.cA(r)
 val jg=harnessLabel(iK,r)
 val z=r.s("effort_next").oe(r.s("effort")).oe(r.s("effort_now"))
 var jh by st(z.oe("high"))
 var ji by st(r.s("model"))
 var jj by st(r.s("mode"))
 var jk by st(false)
 var jl by st<S?>(null)
 if(jg.nn())Fact("Harness",jg)
 if(j.nn()){Tx("Effort",LL,P3)
  eH(j,jh){jh=it}}
 if(e.nn()){Tx("Model",LL,P3)
  eH(e,ji){ji=it}}
 Tx("From its next turn. A new model rebuilds the cache once.",BS,P3)
 Tx("Permissions",LL,P3)
 val jm=fM("plan","default","acceptEdits","bypassPermissions").fB{
  if(r.s("mode")in it)it else it.take(3)+r.s("mode")+it.last()}
 GroupedColumn(jm.map{m->aa(m){s->val jn=m==jj
   val jo=fQ[m].orEmpty()
   Rw(Fw.minH(48).cb(if(jn)PC else SCH,s).selectable(selected=jn,role=Role.RadioButton){jj=m}.pad(14,10,14,10)){
    RadioButton(selected=jn,onClick=null)
    Gap(12)
    Col(M.weight(1f)){Tx(cB[m]?:m,BL,if(jn)OPC else OS)
     if(jo.nn())Tx(jo,BS,if(jn)OPC.copy(alpha=.8f)else P3)}}}},modifier=M.selectableGroup())
 jl?.fB{Tx(it,BS,ERR)}
 Rw(Fw,h=ARR_END){TextButton(done){Tx("Cancel")}
  Gap(8)
  Button({val b=J()
   if(j.nn()&&jh!=z)b.p("effort",jh)
   if(e.nn()&&ji!=r.s("model"))b.p("model",ji)
   if(jj!=r.s("mode"))b.p("mode",jj)
   if(b.length()==0)return@Button done()
   jk=true
   jf.launch{jl=iK.cZ(iL,b)
    jk=false
    if(jl==null)done()}},enabled=!jk){Tx("Apply")}}}
@Cp fun gL(iK:iO,iL:Page){ val r=iL.r
 val jp=iI()
 var jq by st(false)
 ab(iL){iK.cR(iL)}
 if(jq){SheetScaffold({jq=false},"Change ${r.s("name")}"){eR(iK,iL){jq=false}}
  return}
 SheetScaffold({iL.details=false},r.s("name")){if(iL.k!="worker")Tx("Session ${r.s("kind")}".hC(),BS,P3)
  if(iL.k=="worker"&&r.s("card").nn())
  ListRow(R16,bg=WC,padding=pv(16,12,16,12),leading={Ic(A.lock,18,OWC)}){
   Tx("Needs you: ${r.s("card").rp("wants to").substringBefore(':')}",BM,OWC,fw=FM)}
  val Q=r.s("effort").oe(r.s("effort_now"))
  val D=if(r.s("effort_next").nn())"${Q.oe("default")} -> ${r.s("effort_next")} at its next turn"
  else if(Q.bB())"" else Q+if(iL.k=="worker"&&r.s("effort").bB())" (default)" else ""
  val O=iK.bK(r).nn()
  val jr=iK.cA(r).nn()
  val js=harnessLabel(iK,r)
  val K=iL.k=="worker"&&r.s("state")!in fM("released","laptop")
  if(K){var y by st(false)
   val jt=r.b("quiet")
   val G={if(!y){y=true
     jp.launch{iK.cZ(iL,J().p("quiet",!jt))?.fB{iK.snack=it}
      y=false}}}
   GroupedColumn(iJ{if(O)add(aa("model"){s->TuneFact("Model",r.s("model"),s){jq=true}})
    if(jr)add(aa("effort"){s->TuneFact("Effort",D,s){jq=true}})
    add(aa("mode"){s->TuneFact("Permissions",cB[r.s("mode")]?:r.s("mode"),s){jq=true}})
    add(aa("quiet"){s->Rw(Fw.minH(48).cb(SCH,s).clickable(enabled=!y,onClick=G).pad(16,6,16,6)){
      Tx("Wakeups",BM,P3,M.wd(104))
      Tx(if(jt)"Muted" else "On",BM,m=M.weight(1f))
      Switch(checked=!jt,onCheckedChange={G()},enabled=!y)}})})}
  if(iL.k=="worker"&&r.s("task").nn())tr(r.s("task"),r.o("now"))
  val I=iJ<Triple<S,S,B>>{   fun f(k:S,v:S,m:B=false){if(v.nn())add(Triple(k,v,m))}
   f("Harness",js)
   if(!K||!O)f("Model",r.s("model"))
   if(!K&&D.nn())f("Effort",D)
   if(!K&&iL.k=="worker")f("Wakeups",if(r.b("quiet"))"Muted" else "On")
   f("Folder",home(r.s("cwd")),true)
   r.o("worktree")?.fB{ju->f("Worktree","${ju.s("branch")} of ${home(ju.s("repo"))}"+
    if(ju.b("removed"))" (removed)" else "",true)}
   f("Compacts at",r.s("context_cap"))
   f("Subagents",r.s("subagents"))
   val X=r.sl("channels")
   if(X.nn())f("Channels",X.hT(", "){"#$it"},true)
   val jv=r.sl("can_message")
   if(jv.nn())f("Linked peers","${jv.size} linked")
   r.context()?.fB{f("Context","$it% used")}
   val t=atTime(r.d(if(iL.k=="worker")"created" else "active")).fB{if(it.hQ("at "))"today $it" else it}.cap()
   f(if(iL.k=="worker")"Started" else "Last active",t)
   if(iL.k=="worker")iL.metrics?.fB{m->for((k,v)in eN(m,iK.brand))f(k,v)}}
  if(I.nn())GroupedColumn(I.map{(k,v,m)->aa(k){s->Fact(k,v,mono=m,shape=s)}})
  val N=r.s("state")
  if(iL.k=="worker"&&N!="laptop"&&N!="released"&&r.b("started",true)){var C by st(false)
   var jw by st(false)
   var jx by st<S?>(null)
   aK(onClick={if(N in ACTIVE&&!C){C=true
     return@aK}
    jw=true
    jp.launch{jx=iK.eA(iL.id)
     jw=false
     C=false}},enabled=!jw,icon={Ic(A.laptop,18)},
   label=if(C)"Stop and open in terminal" else "Open in terminal")
   jx?.fB{Tx("Couldn't open ${r.s("name")} on the server: $it",BS,ERR)}}
  if((iL.k=="worker"&&N in ACTIVE)||ss(iL))
  aK(onClick={iL.stopping=true
   iK.workerStop(iL.id,iL.k){iL.stopping=false}
   iL.details=false},enabled=!iL.stopping,colors=ButtonDefaults.filledTonalButtonColors(
  containerColor=ERR.copy(alpha=.16f).compositeOver(SC),contentColor=ERR),icon={Bx(M.sz(12).cb(ERR,rc(3))){}
   },label="Stop")
  val jy=if(iL.k=="worker")ad(r)else fromSession(r,iK.seen)
  if(jy.st=="done"||jy.st=="idle")aK(onClick={iL.details=false
   iK.aX(jy,!jy.archived)},icon={Ic(A.shelf,18)},label=if(jy.archived)"Unarchive" else "Archive")
  if(iL.k=="session")Tx(if(iL.via=="seimei")"Relayed via ${iK.brand} (terminal is read-only)."
  else if(iL.via=="job")"Messages go to its background job as your replies."
  else iL.reach?:"Typed into its terminal on the server",BS,P3)}}
@Cp fun tr(jz:S,ka:J?=null){ var kb by st(jz,false)
 val kc=ka?.fB{"Now on ${it.s("id")}"}?:"Task"
 val kd=ka?.s("title")?:jz
 val ke=if(ka!=null)"${ka.s("title")}\n\nFirst task: $jz" else jz
 Col(Fw.cb(SCH,R16)){ListRow(R16,bg=CT,onClick={kb=!kb},minHeight=52.dp,padding=pv(12,8,16,8),
  leading={Bx(M.sz(32).cb(SEC,rc(8))){Ic(A.list,18,OSC)}},trailing={
   Icon(A.chev,null,M.sz(20).then(if(kb)M.rotate(90f)else M),tint=P3)}){Tx(kc,BM,fw=FM)
   if(!kb)T1(mdInline(kd),BS,P3)}
  if(kb)Box(M.maxH(260).verticalScroll(h6()).pad(16,0,16,14)){Md(ke,14,P2)}}}
