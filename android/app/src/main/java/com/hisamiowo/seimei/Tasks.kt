package com.hisamiowo.seimei
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable as j
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.*
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import com.hisamiowo.seimei.GroupRow as o
data class gT(val title:S,val state:S)
data class bA(val id:S,val title:S,val project:S,val owner:S,val state:S,
val worker:S?,val pos:Int=0,val steps:Lst<gT> =hU(),val e:Double=0.0, val stale:Int=0,val note:S=""){
val fT get ()=owner=="you"
val mine get ()=fT&&state=="open"
val stepsDone get ()=steps.count{it.state=="completed"}
val current get ()=steps.dI{it.state=="in_progress"}?.title}
data class hV(val asks:Lst<bA>,val review:Lst<bA>,val mine:Lst<bA>,val running:Lst<bA>,
val next:Lst<bA>){val needs get ()=asks.size+review.size+mine.size}
data class bU(val name:S,val c:B,val live:Lst<bA>,val done:Lst<bA>)
data class eI(val g:Lst<bA>,val projects:Lst<bU>,val folded:Lst<S> =hU(), val archived:Int=0){
val done get ()=g.bI{it.state=="done"}
val active get ()=projects.bI{!it.c}.flatMap{p->p.live.bI{it.state!="paused"}}
val nexts get ()=fW(active).map{it.id}.toSet()}
val dq=mapOf("review" to 0,"asks" to 1,"running" to 1,"open" to 2)
val dr=3
fun task(t:J,a1:Set<S> =emptySet(),at:Double=now()/1000.0):bA{ val r=t.s("state")
val u=at-maxOf(t.d("since"),t.d("updated"))
val x=r!="done"&&(r=="paused"||t.s("project")in a1)
return bA(t.s("id"),t.s("title"),t.s("project"),t.s("owner"),r,t.s("worker").ifEmpty{null},
t.i("pos"),t.a("steps").os().map{gT(it.s("title"),it.s("state"))},t.d("done_at"),
if(x&&u>=dr*86400.0)(u/86400).toInt()else 0,t.s("note"))}
fun fW(ts:Lst<bA>)=ts.sortedBy{it.pos}.bI{it.state=="open"&&!it.fT}.distinctBy{it.owner}
fun board(b:J):eI{ val r=b.a("projects").os().bI{it.b("paused")}.map{it.s("name")}.toSet()
val u=b.a("tasks").os().map{task(it,r)}
fun x(y:Lst<bA>)=when{ y.bB()->4
y.any{it.state=="asks"}->0
y.any{it.state=="review"}->1
y.any{it.state=="running"}->2 else ->3}
val y=b.a("projects").os().mapNotNull{p->val y=p.s("name")
val z=u.bI{it.project==y}
if(z.bB())return@mapNotNull null
bU(y,p.b("paused"), z.bI{it.state!="done"}.sortedWith(compareBy({dq[it.state]?:3},{it.pos})),
z.bI{it.state=="done"}.sortedByDescending{it.e})
}.withIndex().sortedWith(compareBy({x(it.value.live)},{it.index})).map{it.value}
val (z,A)=y.partition{it.live.nn()}
return eI(u,z,A.map{it.name},b.i("archived"))}
fun now(b:eI):hV{ val r=b.active.sortedBy{it.pos}
return hV(r.bI{it.state=="asks"},r.bI{it.state=="review"},r.bI{it.mine},
r.bI{it.state=="running"},fW(r))}
fun summary(p:bU):Lst<Pair<S,S>>{ val r=p.live
fun n(f:(bA)->B)=r.count(f)
return iJ{ n{it.state=="asks"}.hA{it>0}?.fB{add((if(it==1)"1 question" else "$it questions")to "warn")}
n{it.state=="review"}.hA{it>0}?.fB{add("$it review" to "warn")}
n{it.mine}.hA{it>0}?.fB{add("$it for you" to "warn")}
n{it.state=="running"}.hA{it>0}?.fB{add("$it running" to "run")}
n{it.state=="open"&&!it.fT}.hA{it>0}?.fB{add("$it open" to "")}
r.maxOfOrNull{it.stale}?.hA{it>0}?.fB{add("untouched $it days" to "warn")}}}
fun dt(t:bA)=when{ t.state=="asks"->"ask"
t.state=="review"->"review"
t.state=="running"->"run"
t.stale>0->if(t.fT)"you" else "open"
t.fT->"you" else ->"open"}
fun du(t:bA,r:S,u:B,x:Set<S>):Lst<S>{
val y=if(u&&t.owner!=t.project&&!t.fT)fM(t.owner)else hU()
return when(r){ "ask"->if(u)y+"question" else fM(t.owner,"question")
"review"->if(u)y+"review" else fM(t.owner,"review")
"run"->if(u)y+(t.current?:"running")else listOfNotNull(t.owner,t.current)
"done"->y+"done"
"archive"->fM(t.project)+(if(t.fT||t.owner==t.project)hU()else fM(t.owner))+"done"
"you"->if(u)fM(if(t.state=="paused")"paused" else "your task")else fM("your task") else ->if(u)y+when{
t.stale>0->t.state+"untouched ${t.stale} days"
t.id in x->"next"
t.state=="paused"->"paused" else ->"open"}else fM(t.owner)}}
@Cp fun gC(iK:iO){ val r=iK.jL
val b=remember(r){r?.fB(::board)}
var u by j{hY("now")}
var x by j{hY(fM<S>())}
var y by j{hY(false)}
var z by j{hY(false)}
var A by ms<bA?>(null)
if(iK.iV)return dv(iK,b)
Col(Fs){ if(b==null||(b.g.bB()&&b.archived==0)){ Box(Fs,AC){
if(b==null)Col(h=CH,v=S12){ Loader(40.dp)
Tx("Loading tasks…")}else EmptyState(IC.list,"No tasks","Tasks from your projects appear here.")}
return@Col}
val C=hZ()
val D=remember(b){now(b)}
LaunchedEffect(C){snapshotFlow{C.canScrollBackward}.collect{iK.lifted=it}}
LazyColumn(Fs,state=C,contentPadding=pv(16,12,16,24)){ item("view"){
ConnectedButtonGroup(fM("now" to "Now","all" to "All tasks"),u,{u=it},M)}
if(u=="now")hN(iK,D,z,{z=true}){A=it} else hO(iK,b,x,y,{x=if(it in x)x-it else x+it}, {y=!y}){A=it}}
}
A?.fB{t->dw(iK,t){A=null}}}
fun rw(K:iO,t:bA,L:S,open :((bA)->Unit)?=null,inset:B=false,
pad:Dp=16.dp,q:S="",ref:B=false,nexts:Set<S> =emptySet()):o=
o(t.id){s->dy(K,t,s,L,inset,pad,q,ref,nexts,open?.fB{{it(t)}})}
fun LazyListScope.hN(K:iO,n:hV,r:B,u:Fn,x:(bA)->Unit){ if(n.needs>0){
item("needs"){GroupTitle("Needs you  ${n.needs}",TW)}
val y=if(r)n.mine else n.mine.take(1)
val z=iJ{ n.asks.forEach{add(rw(K,it,"ask",x))}
n.review.forEach{add(rw(K,it,"review",x))}
y.forEach{add(rw(K,it,"you",x))}
if(n.mine.size>y.size)add(o("more"){s->LR(s,bg=WC,oc=u){Tx("Show ${n.mine.size - y.size} more")}})}
grouped("n",z)}else item("clear"){ val y=remember(K.jL){
K.jL?.fB(::board)?.g?.maxOfOrNull{it.e}?.hA{it>0}?:(now()/1000.0)}
LR(m=M,bg=OKC){ Tx("All clear",TM,fw=FB)
Tx("Since ${clock(y)}",BM.tn(),OOKC)}}
if(n.running.nn()){ item("running"){GroupTitle("Running  ${n.running.size}",PRI)}
grouped("r",n.running.map{rw(K,it,"run",x)})}
if(n.next.nn()){ item("next"){GroupTitle("Up next",T2)}
grouped("x",n.next.map{rw(K,it,"open",x)})}}
fun LazyListScope.hO(K:iO,b:eI,r:Lst<S>,u:B,x:Sf,
c:Fn,y:(bA)->Unit){ val z=b.nexts
fun A(C:Lst<bU>)=C.flatMap{p->val D =K.boardOpen.b(p.name)
iJ{ add(o("p:${p.name}"){s->e0(p,D,s){K.dE(p.name,!D)}})
if(!D)return@iJ
if(p.done.nn()){ val E=p.name in r
add(o("f:${p.name}"){s->LR(s,bg=SCH,oc={x(p.name)}){Tx(if(E)"Hide done" else "${p.done.size} done")}})
if(E)p.done.asReversed().forEach{add(rw(K,it,"done",y,inset=true,ref=true))}}
p.live.forEach{add(rw(K,it,dt(it),y,inset=true,ref=true,nexts=z))}}}
grouped("b",A(b.projects.bI{!it.c}))
val C=b.projects.bI{it.c}
val D=b.done.size+b.archived
if(C.nn()){ val E=iJ{ add(o("paused"){s->
e0(bU(if(C.size==1)"1 paused project" else "${C.size} paused projects",true,
hU(),hU()),u,s,sub=C.hT(", "){it.name},onClick=c)})
if(u)addAll(A(C))}
grouped("paused",E)}
if(D>0)item("archived"){
bS(D,if(b.folded.bB())"$D done" else "${b.folded.hT(", ")}: all done"){ K.iV=true
K.bP()}}}
@Cp fun dv(K:iO,b:eI?){ val r={ K.iV=false
K.iW=""}
val u=remember(b,K.jM){ val u=K.jM.map{task(it)}
val x=u.map{it.id}.toSet()
((b?.done.orEmpty()).bI{it.id!in x}+u).sortedByDescending{it.e}}
val q=K.iW.hC().hP()
val x=remember(u,q){
if(q.bB())u else u.bI{t->fM(t.id,t.title,t.project,t.owner).any{it.hP().contains(q)}}}
ArchiveScreen("Archived",K.iW,{K.iW=it},
if(q.bB())"${u.size}" else "${x.size} of ${u.size}",
if(q.bB())"Nothing done yet. Done items move here a day after." else "No matches",r,
contentPadding=pv(16,0,16,24)){ for((y,z)in x.groupBy{dayLabel(it.e)}){ item("d:$y"){GroupTitle(y,T2)}
grouped("a:$y",z.map{rw(K,it,"archive",inset=true,pad=16.dp,q=q,ref=true)})}}}
@Cp fun dw(K:iO,t:bA,r:Fn){ SheetScaffold(r,if(t.id.hQ("#"))"Task ${t.id}" else "Task"){
Md(t.title,16,OS)
val u=iJ{ if(t.project.nn())add("Project" to t.project)
if(t.owner.nn())add("Owner" to if(t.fT)"You" else t.owner)
add("State" to if(t.state=="asks")"Question" else t.state.cap())
if(t.stale>0)add("Idle" to "${t.stale} days")}
GroupedColumn(u.map{(k,v)->o(k){s->Fact(k,v,shape=s)}})
if(t.note.nn())Box(M){Md(t.note,14,T2)}
if(t.steps.nn()){ Tx("Steps (${t.stepsDone} of ${t.steps.size})")
GroupedColumn(t.steps.mapIndexed{i,x->o("$i"){s->dx(x,s)}})}
val x=t.worker
val y=iJ{ if(x!=null)add(PressSpec("Open agent",{ r()
K.aD(x)},IC.agents))
if(t.fT){ val y=t.state=="done"
add(PressSpec(if(y)"Reopen task" else "Mark done",{ K.gE(t.id,!y)
r()},IC.check))}}
if(y.nn())PressButtonGroup(y,Fw)}}
@Cp fun dx(r:gT,u:Shape){ val x=r.state=="completed"
val y=r.state=="in_progress"
LR(u,bg=if(y)PC else SCH){ Tx(mdInline(r.title))}}
@Cp fun dy(K:iO,t:bA,r:Shape,u:S,x:B=false,y:Dp=16.dp,
q:S="",z:B=false,A:Set<S> =emptySet(),open :(Fn)?=null){ val C=u=="ask"||u=="review"
val D=if(C)WC else if(x)SCH else SC
val E=open?:t.worker?.fB{w->{K.aD(w)}}
val F=du(t,u,x,A)+(if(z&&t.id.hQ("#"))fM(t.id)else hU())
val G=mdInline(t.title)
val H=if(q.bB())-1 else G.text.hP().indexOf(q)
val I: Kf={
LR(r,bg=D,oc=E,h=if(x)56.dp else 64.dp,p=pv(y.value.toInt(),12,16,12),l=if(t.fT)({dz(K,t)})else null){
Tx(if(H<0)G else buildAnnotatedString{ append(G)
addStyle(SpanStyle(background=PRI.copy(alpha=.3f)),H,H+q.length)},max=if(C)2 else 1,ov=EL)
Tx(F.hT(", ")+(if(u=="run"&&t.steps.nn())"  ${t.stepsDone} of ${t.steps.size}" else ""),
max=if(C)2 else 1,ov=EL)}}
if(!t.fT||t.state=="done")I() else SwipeAction({K.gE(t.id,true)},"Done",IC.check,r){I()}}
@Cp fun dz(K:iO,t:bA){ val r=t.state=="done"
Box(M.sz(40).clickable{K.gE(t.id,!r)}.semantics{ role=Role.Checkbox
toggleableState=if(r)ToggleableState.On else ToggleableState.Off
contentDescription=if(r)"Reopen ${t.title}" else "Tick off ${t.title}"},AC){
if(r)Ic(IC.check,20,TOK)else Box(M.sz(24).border(2.dp,TW,CIR))}}
@Cp fun e0(p:bU,open :B,r:Shape,sub:S?=null,onClick:Fn){
val u=sub?:if(p.live.bB())if(p.done.size==1)"1 done" else "${p.done.size} done"
else summary(p).hT(", "){it.first}
LR(r,M.semantics(mergeDescendants=true){ role=Role.Button
stateDescription=if(open)"Expanded" else "Collapsed"},bg=if(open &&sub==null)SCH else SC,oc=onClick){ T1(p.name)
T1(u)}}