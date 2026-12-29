package com.hisamiowo.seimei
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import kotlin.math.*
import org.json.*
import com.hisamiowo.seimei.Col as j
val e1=15.0*60.0
val e2=5
@Cp fun wt()=K.fB{mix(it.warn,it.onWarnContainer,0.40f)}
@Cp fun et()=K.fB{mix(it.error,it.onErrorContainer,0.55f)}
@Cp fun tc(q:S,n:Color)=when(q){ "bad"->et()
"warn"->wt() else ->n}
fun tb(k:Tokens,q:S)=when(q){ "bad"->k.errorContainer
"warn"->k.warnContainer else ->k.container}
@Cp fun e3(W:Color=SC,X: Kf)= Box(Fw.background(W)){X()}
@Cp fun ES(t:S)=LR(){Tx(t)}
@Cp fun e4(q:S,x:S,z:Sf)=
ConnectedButtonGroup(fM("day" to "Today","week" to x),q,z,fillWidth=false,compact=true)
@Cp fun SH(q:S,x: Kf?=null){ Rw(Fw,v=CV){ GroupTitle(q,T2)
Spacer(M.weight(1f))
Box(M){x?.invoke()}}}
fun uh(u:J?,q:J?,x:J?,z:Map<S,aA>):Lst<Pair<S,S>>{
val A=listOfNotNull(u.o("by_harness"),q.o("by_harness"),x.o("by_harness"),q.o("harnesses"))
fun C(k:S):S{ val D=k.rp("acp:")
z[D]?.label?.hA{it.nn()}?.fB{return it}
for(s in A)s.o(k)?.s("title")?.hA{it.nn()}?.fB{return it.rp("acp:")}
return D.cap()}
fun D(k:S)=A.any{it.has(k)}
val E =linkedMapOf<S,S>()
for(F in fM(u.a("order"),q.a("order"),x.a("order"))){ if(F==null)continue
for(i in 0 until F.length()){ val k=F.optString(i)
if(k.nn()&&D(k)&&k!in E)E [k]=C(k)}}
for(s in A)for(k in s.keys())if(k!in E)E [k]=C(k)
val c=x.s("harness")
if(c.nn()&&c!in E &&(x.o("all")?.l("messages")?:0L)>0)E [c]=C(c)
return E.toList()}
@Cp fun gB(iK:iO){ val u=iK.usage
val q=iK.usageToday
val x=iK.cost
val z=h6()
LaunchedEffect(z){snapshotFlow{z.value>0}.collect{iK.lifted=it}}
val A=uh(u,q,x,iK.aJ)
val C=u?.s("harness")?.hA{k->A.any{it.first==k}}?:A.dI()?.first.orEmpty()
val D=iK.usageHarness.hA{p->p!="all"&&A.any{it.first==p}}?:C
var E by msk(D,"day")
var F by msk(D,"day")
var G by msk<S?>(D,null)
var H by msk(D,false)
var I by msk<S?>(D,null)
var N by msk(D,-1)
var O by msk(D,-1)
val P=u.o("by_harness")?:if(u.o("windows")!=null)J().p(u.s("harness"),u)else J()
val Q=P.o(D)
val R=q.o("by_harness")?.o(D)
val T=x.o("by_harness")?.o(D)?:x?.hA{it.s("harness")==D}
val U=R?.s("week_label")?.ifEmpty{null}?:T?.s("week_label")?.ifEmpty{null}
?:Q?.s("week_label")?.ifEmpty{null}?:"7 days"
j(Fs.verticalScroll(z),S24){ if(A.size>1)ConnectedButtonGroup(A,D,iK::eM)
e5(Q,u!=null,iK.costRefreshing,N,{i->N=if(N==i)-1 else i}, {iK.cQ(force=true)})
e8(iK,q,R,D,E,U,G,H,{ E=it
G=null
H=false},{V->G=if(G==V)null else V},{H=true})
eb(x,T,U,I){k->I=if(I==k)null else k}
ej(T,F,U,O,{F=it},{i->O=if(O==i)-1 else i}){g->
val V=R?.a(if(F=="day")"day" else "week").os().any{it.s("id")==g}
E=if(V)F else if(F=="day")"week" else "day"
H=true
G=g}}}
data class QR(val bg:Color,val content: Kf)
@Cp fun e5(q:J?,x:B,z:B,A:Int,C:(Int)->Unit,D:Fn){ val E=remember(q){q.oaL("pools")}
val F=remember(q){q.oaL("accounts")}
val G=q.s("error")
val H=E.dI{it.b("primary")}?:E.dI()
val I=H.s("name")
val N=H.oaL("windows")
val O=E.bI{it!==H}.map{it to ""}+F.map{it to it.s("detail")}
val P=if(G.nn())1 else 0
val Q=if(A>=0)P+N.size+A else -1
val R=iJ{ if(G.nn())add(QR(KEC){ j(M){ Tx("Couldn't refresh usage")
Tx(G)}})
N.forEachIndexed{i,w->add(QR(tb(K,w.s("tone"))){e7(w)})}
O.forEachIndexed{R,(T,U)->
add(QR(SC){e6(T.s("name").oe("Account"),U,T.oaL("windows"),A==R){C(R)}})}}
j(M,S8){ if(I.nn())Tx(I,M)
j(M,S2){ if(R.bB())ES(if(x)"No quota readings for this harness yet" else "Loading quota…")
else R.forEach{r->e3(r.bg){r.content()}}}
val T=q.d("updated")
val U=T>0.0&&(now()/1000.0-T>e1|| N.any{it.b("stale")})
Rw(M,S8,CV){ j(M.weight(1f),S2){
if(T>0.0)Tx(if(U)"Updated ${clock(T)} (stale)" else "Updated ${clock(T)}",max=1,ov=EL)
if(T>0.0&&q?.isNull("source")==true)Tx("From session turns")}
TextButton({D()},H48,enabled=!z){ if(z)Loader(16.dp,false,TP)
Tx(if(z)"Refreshing…" else "Refresh")}}}}
@Cp fun e6(q:S,x:S,z:Lst<J>,open :B,A:Fn){ j{
Rw(Fw.minH(56).clickable(enabled=z.nn(),onClick=A),S12,CV){ j(M.weight(1f),S2){ Tx(q)
if(!open)Rw(M,S12,CV){ for(w in z){ val C=w.s("label").ifEmpty{w.s("name")}.hP()
Tx("${pct(w.d("utilization"))} $C")}
if(x.nn())Tx(x)}}}
if(open)j(M,S12){ z.forEach{w->val C=when(w.s("tone")){ "bad"->KEC
"warn"->WC else ->CT}
Box(Fw.background(C)){e7(w)}}}}}
@Cp fun e7(w:J){ val q=w.d("utilization")
val x=w.s("tone")
val z=x=="bad"||x=="warn"
val A=when(x){ "bad"->KOEC
"warn"->OWC else ->TX}
val C=when(x){ "bad"->TE
"warn"->TW else ->TP}
val D=w.o("projection")
val E=D.s("text")
val F=D.s("tone").oe("ok")
val G=w.d("resets_at")
val H=G-now()/1000.0
val I=w.s("detail")
val N=when{ G>0.0&&H>0.0->"Resets in ${fmtDur(H)}"
G>0.0||w.b("stale")->"Window reset, awaiting update"
I.nn()->I else ->"No active window"}
val O=when{ G>0.0&&H>0.0->I.ifEmpty{resetClock(G)}
(G>0.0||w.b("stale"))&&I.nn()->I else ->""}
j(M,S10){ Rw(Fw,S8,CV){ T1(w.s("label"),M.weight(1f))
if(E.nn())Tx(E,max=1)}
Rw(M,S6,AB){ Tx(pct(q))
Tx("used",M)}
LinearProgressIndicator({q.toFloat().coerceIn(0f,1f)},Fw.ht(10),color=C,
trackColor=if(z)A.copy(alpha=.2f)else OV,strokeCap=StrokeCap.Round,gapSize=4.dp)
T1(fM(N,O).bI{it.nn()}.hT("  "))
if(G>0.0&&H>0.0&&I.nn())Tx(resetClock(G))}}
@Cp fun e8(W:iO,q:J?,x:J?,z:S,A:S,C:S,D:S?,E:B, F:Sf,G:Sf,H:Fn){
val I=remember(q,x,z,A){ when{ x!=null->x.a(if(A=="week")"week" else "day").os()
A=="day"&&q!=null->q.a("sessions").os().bI{it.s("harness")==z} else ->hU()}}
j(M,S8){ SH(if(I.bB())"Agents & sessions" else "Agents & sessions  ${I.size}"){e4(A,C,F)}
if(q==null)return ES("Calculating usage…")
if(I.bB())return ES(if(A=="day")"No sessions today" else "No sessions in ${C.hP()}")
val N=x.o(if(A=="week")"week_split" else "day_split")
val O=N?.d("yours_usd")?:I.bI{it.s("who")=="yours"}.sumOf{it.d("usd")}
val P=N?.d("agents_usd")?:max(0.0,I.sumOf{it.d("usd")}-O)
Tx("${usd(O)} yours  ${usd(P)} agents",M)
val Q=!E&&I.size>e2+1
val R=if(Q)I.take(e2)else I
val T=R.indexOfFirst{it.s("id")==D}
j(M,S2){ R.forEachIndexed{i,s->e9(W,s,i==T){G(s.s("id"))}}
if(Q)LR(oc=H,h=48.dp){ Box(Fw,AC){Tx("Show all ${I.size} sessions")}}}}}
@Cp fun e9(W:iO,s:J,open :B,q:Fn){ val x=s.s("who")
val z=s.s("state")
val A=s.s("cache_tone").oe("ok")
val C=s.s("cache_pct").oe("100%")
val D=s.s("display_model").ifEmpty{fmtModel(s.s("model"))}
val E=s.s("role_label")
val F=s.l("input")
val G=s.l("cache_read")
val H=s.l("cache_write")
val I=s.l("output")
val N=F+G+H+I
j{ LR(oc=q,t={ Tx((if(s.isNull("usd"))"${s.l("calls")} calls" else usd(s.d("usd")))+"\n${fmtTok(N)} tokens")}){
T1(s.s("name").fB{if(x=="seimei"&&(it.bB()||it=="seimei"))W.brand else it.oe(s.s("id"))})
Rw(M,S8,CV){ if(D.nn())Tx(D)
if(E.nn())Tx(E)
if(!open &&A!="ok")Tx("$C cache")}}
if(open)j(M,S12){ Fact("Cache hit","$C${if (A != "ok") "  low caching" else ""}")
Fact("Tokens","in ${fmtTok(F)}  cache read ${fmtTok(G)}  cache write ${if (H > 0L) fmtTok(H) else "0"}"+
"  out ${fmtTok(I)}")
val O=listOfNotNull(s.s("effort").hA{it.nn()&&it!="default"},
s.s("context").hA{it.nn()}?.fB{"$it context"}).hT(", ")
val P=s.s("reopened_text").fB{if(it.nn()&&W.brand!=DEFAULT_BRAND)it.replace(" seimei"," ${W.brand}")else it}
j(M,S6){ fM("Config" to O,"Share" to s.s("share_text"),"Time" to s.s("time_text"),
"Reopened" to P,"Source" to s.s("source")).forEach{(k,v)->if(v.nn())Fact(k,v)}
s.s("cwd").hA{it.nn()}?.fB{Fact("Folder",home(it),mono=true)}}
val Q=s.s("worker_id")
val R=s.s("thread_id")
val T=x=="seimei"||(x=="shikigami"&&Q.nn())||(x=="thread"&&R.nn())
if(T)Rw(Fw,ARR_END){ PressButton({ when(x){ "seimei"->W.show("chat")
"thread"->W.aS(R) else ->W.aD(Q)}},H48){ val U=when(x){ "seimei"->"Open chat"
"thread"->"Open thread" else ->"Open agent"}
Tx(U)}}}}}
@Cp fun eb(q:J?,x:J?,z:S,A:S?,C:Sf){ if(q==null){ j(M,S8){ SH("Estimated cost")
ES("Calculating usage…")}
return}
if(x==null||(x.o("all")?.l("messages")?:0L)==0L)return
val D=x.o("week")?:J()
val E=x.o("day")?:J()
val F=x.o("all")?:J()
val G=remember(D){D.oaL("model_list")}
val H=remember(E){E.oaL("model_list")}
val I=remember(F){F.oaL("model_list")}
val N=x.d("week_start")
val O=when(A){ "week"->if(G.size>1)0 else -1
"day"->if(H.size>1)1 else -1
"all"->if(I.size>1)2 else -1 else ->-1}
j(M,S8){ val P=if(x.b("has_weekly_quota"))sinceDayLabel(N)else sinceDateLabel(N)
SH("Estimated cost"){if(P.nn())Tx(P)}
j(M,S2){ e3{ee(D,G,z,O==0,G.size>1){C("week")}}
e3{eg("Today",sinceDayLabel(x.d("day_start")),E,H,O==1){C("day")}}
e3{eg("All time",sinceDateLabel(x.d("first_ts")),F,I,O==2){C("all")}}}
Rw(M,S8){ val Q=if(x.b("estimated"))"Estimated at published API rates"
else "Prices as of ${x.s("prices_checked").ifEmpty { q.s("prices_checked") }}"
T1(Q,M.weight(1f))
Tx("This server only")}}}
@Cp fun ee(q:J,x:Lst<J>,z:S,open :B,A:B,C:Fn){ val y=q.o("yield")
val D=if(y!=null&&!y.isNull("weekly_utilization"))y.d("weekly_utilization")else null
val E=D!=null&&D>=0.05&&y!=null&&!y.isNull("at_100_pct")
val F=when{ D==null->"${fmtTok(q.l("output_tokens"))} out, ${fmtTok(q.l("input_tokens"))} in"
E->"~${usd(y.d("per_pct"))} per 1%" else ->"${pct(D)} of weekly"}
val G:S
val H:S
val I:TextStyle
val N:Color
when{ D==null->{ G="Volume"
H="${fmtTok(q.l("total_tokens"))} tokens"
I=BM
N=T3}
E->{ G="At 100%"
H="~${usd(y.d("at_100_pct"))}"
I=TL
N=TP} else ->{ G="Full-week estimate"
H="After 5% used"
I=BM
N=T3}}
j{ j(Fw.then(if(A)M.clickable{C()}else M),S12){ Rw(Fw,S12,AB){ j(M.weight(1f),S2){ Tx(z)
T1(usd(q.d("usd")))}
Rw(M,S8,CV){ Tx("$G  $H")}}
val O=if(A&&!open)q.s("model_split")else ""
T1(fM(F,O).bI{it.nn()}.hT("  "))}
if(open)eh(x,q.a("unpriced"))}}
@Cp fun eg(q:S,x:S,p:J,z:Lst<J>,open :B,A:Fn){ val C=z.size>1
j{ LR(oc=if(C)A else null,t={ j(M,S2,h=CH){ Tx(usd(p.d("usd")))
Tx("${fmtTok(p.l("total_tokens"))} tokens")}}){ Tx(q)
if(x.nn())Tx(x)}
if(open)eh(z,p.a("unpriced"))}}
@Cp fun eh(q:Lst<J>,x:JA?){ j(M,S10){ q.forEach{m->val z=m.l("cache_read")
val A=m.l("cache_write")
j(M,S2){ Tx("${m.s("display_model")}  ${m.i("share_pct")}%  ${usd(m.d("usd"))}")
Tx(listOfNotNull("${fmtTok(m.l("total_tokens"))} tokens","${fmtTok(m.l("output"))} out",
"${fmtTok(m.l("input"))} in",z.hA{it>0L}?.fB{"${fmtTok(it)} read"},
A.hA{it>0L}?.fB{"${fmtTok(it)} write"}).hT("  "))}}
if(x!=null&&x.length()>0){ val z=List(x.length()){x.getString(it)}.hT(", ")
Tx("Unpriced models counted as \$0: $z")}}}
@Cp fun ej(q:J?,x:S,z:S,A:Int,C:Sf,D:(Int)->Unit, E:Sf){ val c=q.o("cache")?.o(x)?:return
val F=c.s("invalidation_tone").oe("ok")
val G=c.o("invalidation_summary")
val H=c.oaL("cause_list")
val I=c.oaL("flagged_sessions")
val N=if(I.nn())3 else 2
val O=if(A in 1 until N)A else -1
j(M,S8){ SH("Cache"){e4(x,z,C)}
j(M,S2){ e3{ val P=c.o("ttl_display")
val Q=P.s("label").fB{if(it.bB()||it=="TTL (LRU)")"Cache lifetime" else it}
j(M,S6){ Fact("Hit rate",c.s("hit_pct").oe("0%"))
Fact("Saved","~${usd(c.d("saved_usd").roundToInt().toDouble())}")
Fact(Q,"${P.s("val").oe("None")}  ${P.s("note")}")}}
e3{ val P =O==1
j{ Rw(Fw.clickable{D(1)},v=CV){ j(M.weight(1f)){ Tx("Invalidations")
Tx("${c.s("invalidation_pct").oe("0%")} of turns")}
if(!P)Tx(G.s("text").oe("0 rebuilds"))}
if(P)j(M,S4){ for(Q in H)Fact(Q.s("label"),"${Q.l("count")}")}}}
if(I.nn())e3{ val P =O==2
j{ Rw(Fw.clickable{D(2)},v=CV){
T1("${I.size} low-cache ${if (I.size == 1) "session" else "sessions"}",M.weight(1f))
if(!P)T1("${I[0].s("name")} ${I[0].s("cache_pct")}")}
if(P)j(M,S6){ for(f in I){ val Q=f.s("display_model").ifEmpty{fmtModel(f.s("model"))}
LR(rc(12),bg=KH,oc={E(f.s("id"))},h=48.dp){ T1("${f.s("name")}  ${f.s("cache_pct")}")
if(Q.nn())Tx(Q)}}}}}}}}
fun eN(m:J,bq:S=DEFAULT_BRAND):Lst<Pair<S,S>>{ val t=m.o("tokens")?:J()
val q =m.o("followups_by")?:J()
val x=m.i("asks")
val z=m.i("followups")
val A=listOfNotNull(q.i("seimei").hA{it>0}?.fB{"$it from $bq"}, q.i("user").hA{it>0}?.fB{"$it from you"})
val C=listOfNotNull(if(z>0)"${if (z == 1) "Once" else "$z times"} (${A.hT(", ")})"
else if(x==0)"Never" else null,
x.hA{it>0}?.fB{"$it ${if (it == 1) "question" else "questions"}"}).hT(", ")
val D=listOfNotNull("${fmtTok(t.l("input"))} in","${fmtTok(t.l("cache_read"))} cache read",
t.l("cache_write").hA{it>0L}?.fB{"${fmtTok(it)} cache write"}, "${fmtTok(t.l("output"))} out").hT(", ")
return fM("Cost" to "${usd(m.d("usd"))}"+(if(m.b("adopted"))", with its time as your session" else ""),
"Tokens" to D,"Time" to "${fmtDur(m.d("wall"))}, busy ${fmtDur(m.d("busy"))}",
"Reopened" to C)+m.oaL("tunes").fB{e->if(e.bB())hU()
else fM("Changes" to e.hT(", "){"${it.s("what")} at ${clock(it.d("t"))}"})}}
@Cp fun UsageRing(iK:iO,on:B=false){ val w=primaryUsageWindow(iK.usage)
val q=w?.d("utilization")?:0.0
val x=when{ w==null->CT
iK.usage?.s("status")=="rejected"||q>=0.9->ERR
q>=0.8->PW
on->OPC else ->P2}
Box(M.sz(24),AC){ CircularProgressIndicator({q.toFloat().coerceIn(0f,1f)},M.size(19.4.dp),color=x,
trackColor=if(on)OPC.copy(alpha=0.25f)else OV,strokeWidth=2.4.dp,gapSize=0.dp, strokeCap=StrokeCap.Round)}}