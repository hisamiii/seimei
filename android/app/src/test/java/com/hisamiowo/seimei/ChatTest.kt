package com.hisamiowo.seimei
import androidx.compose.ui.geometry.*
import androidx.compose.ui.graphics.*
import androidx.compose.ui.input.nestedscroll.*
import androidx.compose.ui.text.*
import androidx.compose.ui.unit.*
import java.io.*
import java.nio.file.*
import java.time.*
import kotlin.random.*
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
class ChatTest{
 val z=ZoneId.of("UTC")
 var i=0L
 val T=1.8e9
 fun JO.o(k:S,v:Any?)=apply{if(v!=null)put(k,v)}
 fun v(y:S,vararg kv:Any?,t:D=T)=O("id",++i,"type",y,"t",t,*kv)
 fun u(s:S,t:D=T)=v("user","text",s,t=t)
 fun e(y:S,f:JO)=f.put("id",++i).put("type",y).put("t",T)
 fun t(n:S,i:S,s:S?=null,c:S?=null,l:S?=null,k:Int?=null,y:S?=null)=v("tool","name",n,"tool_id",i).o("summary",
 s).o("command",c).o("lane",l).o("turn",k).o("why",y)
 fun r(i:S,x:S)=v("tool_result","tool_id",i,"text",x)
 fun w(e:S,i:S,n:S,x:S?=null,l:S?=null,m:S?=null,c:S?=null,b:S?=null)=v("worker","event",e,"worker",i,"name",
 n).o("text",x).o("lane",l).o("model",m).o("cwd",c).o("by",b)
 fun K(i:S,a:S,g:S,d:S="d",x:D=1e10,s:JO?=null,t:D=T)=v("approval","aid",i,"who","seimei","action",a,"target",g,
 "detail",d,"expires",x,t=t).o("secret",s)
 fun a(s:S,l:S?=null,r:Long?=null,n:Int?=null,y:S?=null,p:Boolean?=null)=v("assistant","text",s).o("lane",l).o("re",
 r).o("turn",n).o("why",y).o("re_pin",p)
 fun s(x:S,l:S?=null,t:D=T)=v("system","text",x,t=t).o("lane",l)
 fun q(x:S,y:S,i:Int,l:S?=null)=v("user","text",x,"quote",y,"quote_id",i).o("quote_lane",l)
 fun p(x:S,f:S,n:S,h:Int,c:Int,H:S?=null)=v("user","text",x,"from_worker",f,"from_name",n,"peer_hop",h,"peer_cap",
 c).o("channel",H)
 fun H(vararg evs:JO)=C(z).apply{A(*evs)}
 @Test fun t1(){
  val c=H(t("Bash","a","l"),t("Bash","b","p"),t("Read","c","x"),r("a","out"))
  val b=c.o<I>().o()
  N(b.calls[0].running)
  E(3,b.calls.size,"out",b.calls[0].out,"Ran 2 commands, reading a file",activityLabel(b.calls))
  c.A(a("hi"),t("Bash","d","x"))
  X(2,c.o<I>().size)}
 @Test fun t2(){
  val c=H(v("update","text","a"),t("Bash","a","ls frames",c="ls frames\nwc -l"),r("a",""),t("Bash","b","l"),v("update",
 "text","b"),t("Bash","c","m"),v("reasoning","text","c"),a("Renamed."),v("reasoning","text","d"))
  val b=c.items.filter{it !is J}
  val d=b[0] as I
  val e=b[2] as I
  Y(e.calls.isEmpty())
  E(3,b.size,l("Thought","Tool","Tool","Thought","Tool","Thought"),d.steps.map{it::class.simpleName},"ls frames\nwc -l",
 d.calls[0].command,"",d.calls[0].out,"Ran 2 commands, running a command",activityLabel(d.calls),"Renamed.",
 (b[1] as M).text,"Thought",activityLabel(e.calls))}
 @Test fun t3(){
  val c=H(v("user","text","q","thread","t1","thread_name","k"),a("ok"))
  c.A(v("offer","re",i,"lane","c"),v("user","text","c","from","s"))
  val b=c.o<M>()
  Y(c.items.none{it is Item.Trig})
  E(("t1" to "k"),(b[0].thread to b[0].threadName),l(false,true,false),b.map{it.offer},"s",b[2].sender)}
 @Test fun t4()=Y(H(t("mcp__seimei__summon","s","x"),t("mcp__seimei__ask","q","x")).items.none{it is I})
 @Test fun t5(){
  val c=C(z)
  c.add(v("approval_done","aid","q1","outcome","denied"))
  c.add(K("q1","desktop","x"))
  E("denied",c.o<P>().o().outcome,0,c.waiting)
  c.add(K("q2","edit","x"))
  E(1,c.waiting,null,c.o<P>().last().outcome)
  c.add(v("approval_done","aid","q2","outcome","approved"))
  E("approved",c.o<P>().last().outcome,0,c.waiting)}
 @Test fun t6(){
  val c=H(K("s1","secret","ask",d="d",s=O("name","k","label","L","reason","r","multiline",false,"replaces",true)),
 K("s2","desktop","x"))
  val (a,b)=c.o<P>()
  E(Secret("k","L","r",false,true),a.secret,null,b.secret,2,c.waiting)}
 @Test fun t7(){
  val c=C(z)
  c.add(K("a1","desktop","f",t=T))
  c.add(v("approval_done","aid","a1","outcome","approved",t=T+5))
  c.fold(s("c",l="t",t=T+8))
  Y(c.items.none{it is F})
  c.fold(s("b",l="t",t=T+8+AFTER_CARD))
  X(1,c.o<F>().size)}
 @Test fun t8(){
  X(l(2,1),H(s("b",t=T),s("b",t=T+100),s("b",t=T+100+REPEAT+200)).o<Item.Note>().map{it.n})}
 @Test fun t9(){
  val c=H(u("a",t=T),u("b",t=T+60),u("c",t=T+86400))
  E(2,c.items.count{it is J})
  Y(c.items[0] is J)}
 @Test fun t10(){
  val c=H(w("summoned","w","f","t",m="o",c="/home/a/x"),w("stopped","w","f"))
  E("Summoned",c.o<W>().o().event.replaceFirstChar{it.uppercase()}.take(8),"f was stopped",c.o<Item.Note>().o().text,
 "~/x",home("/home/me/x"))}
 @Test fun t11()=X(l("a","b"),(H(v("user","text","","images",R("a","b"))).items.last()as M).images)
 @Test fun t12(){
  val c=H(v("user","text","","attachments",R(O("path","/a","name","a","size",1,"kind","image"),O("name","k","kind",
 "file","denied",true))))
  X(l(LocalRef("/a","a",1,"image"),LocalRef("","k",-1,"file")),(c.items.last()as M).local)}
 @Test fun t13(){
  val c=H(v("user","text","","files",R(O("id","a","name","n","size",1,"kind","text"))))
  X(l(FileRef("a","n",1,"text")),(c.items.last()as M).files)
  c.add(e("file",O("file","d","name","a","size",3 shl 20,"kind","pdf","caption","c")))
  N(expired(T,now=T+29*86400))
  Y(expired(T,now=T+31*86400))
  E(Item.Sent((c.items.last()as Item.Sent).key,FileRef("d","a",3L shl 20,"pdf"),"c",T),c.items.last(),"2 KB",
 sizeText(2048),"3.0 MB",sizeText(3L shl 20))}
 @Test fun t14(){
  val id="a"
  val a=H(e("artifact",O("artifact",id,"title","D","kind","svg","size",1,"url","/a/$id","from","w","worker",
 "w"))).items.last()as Item.Artifact
  E(ArtifactRef(id,"D","svg",1L,"/a/$id"),a.artifact,"w",a.from,"w",a.worker,"showed you an artifact",
 phrase("mcp__seimei__show_artifact",1),"showed you 2 artifacts",phrase("mcp__seimei__show_artifact",2))}
 @Test fun t15(){
  val c=C(z)
  c.A(O("id","1","type","user","text","g","t",1),O("id","2:0","type","tool","name","Read","tool_id","r","t",1),O("type",
 "tool_result","tool_id","r"),O("id","3","type","tool","name","Bash","tool_id","b","t",1))
  val a=c.o<I>().o()
  E("s2:0",a.key,"Read a file, running a command",activityLabel(a.calls,"b"),"Read a file, running a command",
 activityLabel(a.calls))
  Y(c.items.map{it.key}.toSet().size==c.items.size)}
 @Test fun t16(){
  val a=System.currentTimeMillis()/1000.0
  val b=JO()
  fun g(s:JO)=fromSession(s,b)
  val r=g(O("status","busy","since",a,"doing",O("tool","Bash","what","m","since",a-250)))
  val c=g(O("question",true,"ask","K"))
  val d=O("status","waiting","waiting_text","W")
  val e=g(O("name","vibe aaaaaa","kind","vibe","status","idle"))
  val f=g(O("name","vibe bbbbbb","kind","vibe","project","o","status","idle","line","R"))
  E("work",r.state,"m 4m",r.line,("ask" to "K"),(c.state to c.line),"W",g(d).line,"Waiting on the server",g(O("status",
 "waiting")).line,41,g(O("context",41)).context,null,g(d).context,"Editing a file: a",fromWorker(O("state","running",
 "doing",O("name","Edit","summary","a"))).line,"Untitled Vibe",e.name,"Idle in terminal",e.line,false,e.fresh,true,
 e.untitled,"o (Vibe)",f.name,false,f.untitled)}
 @Test fun t17(){
  val h=H(p("[from peer]\nhi","w","g",1,6)).o<Item.Hop>().o()
  E("g",h.from,"peer",h.to,false,h.isChannel,1,h.hop,6,h.cap,"hi",h.text,"messaged a peer",
 phrase("mcp__shikigami__message_peer",1),"sent 2 peer messages",phrase("mcp__shikigami__message_peer",2),
 "messaging a peer",doingPhrase("mcp__shikigami__message_peer"))}
 @Test fun t18()=G({x:S->tintOf(x,MOCHA)},"weather",Color(0xFF94E2D5),"plants",Color(0xFFEBA0AC),"seimei",
 Color(0xFFF9E2AF))
 fun L(vararg evs:JO):Pair<C,C>{
  val k=Asks()
  val a=C(z,"c",k)
  val b=C(z,"t",k)
  for(x in evs)if(x.inTraj()){
   b.add(x)
   a.fold(x)}else a.add(x)
  return a to b}
 @Test fun t19(){
  val (b,c)=L(u("go"),w("done","w1","a","ok",l="t"),s("s",l="t"),w("failed","w2","b","no",l="t"),a("n",l="t",n=5,
 y="a finished"))
  Y(b.items.none{it is W})
  E("a finished, b failed, and 1 more",b.o<F>().o().text,2,c.o<W>().size,"after a finished",c.o<Item.Trig>().o().text,
 5L,c.o<M>().o().reply,"n",c.said[5L])}
 @Test fun t20(){
  val b=arrayOf(t("session_peek","a",l="t",k=9,y="w"),e("tool_result",O("tool_id","a","lane","t","turn",9)),a("n",l="t",
 n=9,y="w"))
  val (c,d)=L(u("go"),*b)
  Y(c.items.none{it is F})
  X(1,d.o<M>().size)
  val (f,_)=L(*b,w("done","w1","d","ok",l="t"))
  X("d finished",f.o<F>().o().text)}
 @Test fun t21(){
  val (c,_)=L(u("q"),a("r",l="c",r=1),w("asking","w1","x","w"),a("a",l="c",r=1))
  val b=c.o<M>()
  E(null,b[1].anchor,Anchor("q","e1","c"),b[2].anchor)}
 @Test fun t22()=X("Answered",L(w("asking","w1","x","w"),w("done","w1","x","ok",l="t")).first.o<W>().o().settled)
 @Test fun t23(){
  val (a,_)=L(w("asking","w1","x","which?"),w("settled","w1","x",b="seimei"),w("asking","w2","y","s"),w("settled","w2",
 "y",b="user"))
  Y(a.items.none{it is Item.Note})
  X(l("Answered","Done"),a.o<W>().map{it.settled})}
 @Test fun t24()=X(Anchor("d","e9","t"),L(q("y","d",9)).first.o<M>().o().anchor)
 @Test fun t25(){
  val a=fromWorker(O("state","done","archived",true,"task","Sweep the q","summary",
 "Report: pp2048 1612 ms at matched clock, GPU"))
  val (line,b)=searchLine(a,"g")
  Q(a.archived,line.startsWith("…")&&!line.startsWith("…12"))
  E("g",line.substring(b,b+1).lowercase(),"Sweep the q" to 10,searchLine(a,"q"),a.line to -1,searchLine(a,""))}
 @Test fun t26(){
  val c=H(u("g"),a("o"),w("asking","a","n","\nw\n"),w("summoned","c","x","t"),K("a1","command","d",d="x",x=0.0))
  val b=c.items.mapNotNull{it.quote("c")}
  E(l("o","n asks: w","seimei wants to d"),b.map{it.text},l(2L,3L,5L),b.map{it.id},null,
 c.o<M>().first{it.role=="user"}.quote("c"))}
 @Test fun t27(){
  val a=H(q("y","d",7,"c"),q("o","e",3)).o<M>().map{it.anchor!!}
  E(l("c","t"),a.map{it.lane},"e7",a[0].goto)}
 @Test fun t28(){
  val a=T+86400
  val b=H(u("a",t=a),u("b",t=T),u("c",t=a+60)).o<J>()
  E(3,b.size,3,b.map{it.key}.toSet().size)}
 @Test fun t29(){
  val c=C(z)
  val b=u("a")
  val d=b.getLong("id")
  c.add(b)
  E(-1,c.liveInsertIndex(d,hasPending=false),0,c.liveInsertIndex(d,hasPending=true))
  val e=u("b")
  c.add(e)
  X(1,c.liveInsertIndex(d,hasPending=false))
  c.add(a("r",r=e.getLong("id")))
  X(-1,c.liveInsertIndex(d,hasPending=false))}
 @Test fun t30(){
  val c=C(z)
  val b=u("a")
  val d=b.getLong("id")
  c.add(b)
  val e=u("b")
  c.add(e)
  val f=maxEventId(c.items.asReversed())
  X(e.getLong("id"),f)
  c.add(a("r",r=d))
  E(1,missedSince(c.items.asReversed(),f),1,missedSince((l(Item.Msg("e0","user","o",emptyList(),0.0))+
 c.items).asReversed(),f))}
 @Test fun t31(){
  G({x:S->harnessLabel(x)},"acp:c","on c","acp:a","on a","c","on c","v","on v")
  X(null,harnessLabel(""))}
 @Test fun t32(){
  val c=C(z)
  c.add(u("q"))
  val u1=i
  c.A(t("B","t1","l"),u("s"))
  val b=i
  c.add(a("a",l="c",r=u1))
  val d=i
  c.A(r("t1","ok"),t("B","t2","p"),v("offer","re",d,"lane","c"))
  val e=c.items.filter{it !is J}
  val f=e[2] as M
  N((e[1] as I).calls[0].running)
  E(5,e.size,"q",(e[0] as M).text,"a",f.text,null,f.anchor,true,f.offer,"s",(e[3] as M).text,"t2",
 (e[4] as I).calls[0].id)
  c.A(a("b",l="c",r=b),a("l",l="c",r=u1),a("p",l="c",r=u1,p=true))
  val g=c.o<M>().takeLast(3)
  E(l("b","l","p"),g.map{it.text},"e$u1",g[2].anchor?.goto)}
 @Test fun t33(){
  val c=C(z)
  val a=C(z,lane="t")
  val b=e("peer_message",O("lane","t","from_name","b","to_name","g","hop",1,"cap",6,"rotated",true,"channel","a","text",
 "ok"))
  val d=e("channel_message",O("lane","t","channel","a","from_name","b","recipients",R("g","s"),"hop",2,"cap",20,"text",
 "st"))
  a.A(b,d)
  c.fold(b)
  c.fold(d)
  val f=a.o<Item.Hop>()
  Z(f[0].isChannel)
  Q(f[0].rotated,f[1].isChannel)
  Y(c.o<F>().o().text.contains("b → g"))
  E(2,f.size,"b",f[0].from,"g",f[0].to,"a",f[0].channel,"b",f[1].from,"#a",f[1].to,l("g","s"),f[1].recipients)
  val g=H(p("[from #a]\nhi","w","b",1,20,H="a")).o<Item.Hop>().o()
  E("#a",g.to,"hi",g.text)}
 @Test fun t34(){
  val c=C(z)
  c.A(u("c"),t("Bash","t1","t"),v("reasoning","text","r"),w("summoned","w1","q","t",m="m",c="/"),w("done","w1","q","o",
 m="m",c="/"))
  c.fold(w("done","w2","o","o",l="t"))
  c.add(a("g"))
  val b=compactChatItems(c.items).filter{it !is J}
  val d=b[1] as I
  Y(b.none{it is F||it is Item.Trig})
  E(3,b.size,4,d.steps.size,"Running a command, 2 agent updates",activityStepsLabel(d.steps),"g",(b[2] as M).text)}}
class MarkdownTest{
 val md=Markdown(MdColors(Color.Magenta,Color.Gray))
 fun lk(s:AnnotatedString)=s.getLinkAnnotations(0,s.length).map{(it.item as LinkAnnotation.Url).url}
 @Test fun m1(){
  val b=md.parse("# T\n\np **b** and `c`\nx\n\n- a\n- b\n  - c\n\n1. a\n2. b\n\n"+
 "```\nx < y\n```\n\n> q\n\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |")
  val a=b[2] as Block.Bullets
  val t=b[7] as Block.Table
  Q(a.items[1][1] is Block.Bullets,(b[3] as Block.Bullets).ordered)
  E(l("Heading","Para","Bullets","Bullets","Code","Quote","Rule","Table"),b.map{it::class.simpleName},"p b and c\nx",
 (b[1] as Block.Para).text.text,2,a.items.size,2,a.items[1].size,"x < y",(b[4] as Block.Code).text,l("a","b"),
 t.head.map{it.text},l("1","2"),t.rows[0].map{it.text})}
 @Test fun m2(){
  val d="# P\r\n\nq **b** \$a\$ x|y\n|-|-|\n|1|2|\n\n"+"\$\$x\$\$\n\n- a\n\n  b\n- c\n  1. d\n\n"+
 "a\n> q\n\n```\nx\n```\n---\n[l](u)*e*\n\n- a\n\n- b\nt\na|b\n|-x\n"
  val a=MdStream(md)
  for(n in 0..d.length)X(md.parse(d.take(n)),a.parse(d.take(n)))
  X(md.parse("other\n\n- x"),a.parse("other\n\n- x"))}
 @Test fun m3(){
  val s=md.inline("a [b](https://x.co/a) c https://y.co/b. d a_b_c, 2*3*4")
  E("a b c https://y.co/b. d a_b_c, 2*3*4",s.text,l("https://x.co/a","https://y.co/b"),lk(s))}
 @Test fun m4(){
  val s=md.inline("*a* _b_ ~~c~~ **d** *e*")
  E("a b c d e",s.text)
  Y(s.spanStyles.size>=5)}
 @Test fun m5(){
  val b=md.parse("\$e^{i\\pi} + 1 = 0\$ and \\(\\alpha_1 + \\beta_2\\)\n\n\$\$\n"+
 "\\sum \\frac{x_i}{2}\n\$\$\n\n\\[\n\\alpha \\to \\beta\n\\]")
  val p=b[0] as Block.Para
  Y(p.text.text.contains("e^iπ + 1 = 0"))
  Y(p.text.text.contains("α_1 + β_2"))
  Y(formatMath((b[1] as Block.Math).tex).contains("∑"))
  Y(formatMath((b[1] as Block.Math).tex).contains("(x_i)/(2)"))
  E(l("Para","Math","Math"),b.map{it::class.simpleName},"α → β",formatMath((b[2] as Block.Math).tex),
 "\$5-\$10 and \$x^2\$",md.inline("\$5-\$10 and `\$x^2\$`").text)}
 @Test fun m6(){
  val s=md.inline("see [c.js](file:///a%20b/c#L1-L2) and [p](file:///a)")
  val a=md.parse("b\n\n![s](file:///a.png)\n\nc")
  E("see c.js:1-2 and p",s.text,l("file:///a%20b/c#L1-L2","file:///a"),lk(s),FileTarget("/a b/c",1,2),
 parseFileUri("file:///a%20b/c#L1-L2"),l("Para","LocalImage","Para"),a.map{it::class.simpleName},
 Block.LocalImage("/a.png","s"),a[1])}
 @Test fun m7(){
  X(phrase("mcp__seimei__browser_tabs",1),phrase("mcp__browser__browser_tabs",1))
  G({x:S->phrase(x,1)},"mcp__desktop__screenshot","took a screenshot","mcp__watch__watch_add","used watch add",
 "mcp__mytool__x","used x","mcp__seimei__workers","checked the shikigami","mcp__seimei__archive",
 "archived a shikigami","mcp__seimei__ask","asked you a question")
  X("archived 2 shikigami",phrase("mcp__seimei__archive",2))}
 @Test fun m8(){
  val a=parseHarnesses(null)
  val p=parseHarnesses(O("harnesses",O("default","acp:a","thread","acp:p","list",O("builtin",O("models",R("o","s","h"),
 "efforts",R("low","medium","high","xhigh","max")),"acp:a",O("models",R("g","h"),"efforts",R()),"acp:p",O("models",R(),
 "efforts",R())))))
  fun c(vararg kv:Any?)=harnessModels(O(*kv),p.map,p.default)
  fun d(vararg kv:Any?)=harnessEfforts(O(*kv),p.map,p.default)
  E(MODELS,harnessModels(JO(),a.map),EFFORTS,harnessEfforts(JO(),a.map),"a",p.default,"p",p.thread,l("g","h"),
 c("harness","acp:a"),l("g","h"),c("harness","a"),l<S>(),d("harness","acp:a"),l("o","s","h"),c("model","o"),EFFORTS,
 d("model","o"),l<S>(),c("harness","acp:p"),l<S>(),d("harness","acp:p"),l<S>(),harnessModels(JO(),p.map,p.thread))}
 @Test fun m9(){
  val a="GIF89a".toByteArray()+byteArrayOf(1,0,1,0,0,0,0)
  val b=byteArrayOf(33,-7,4,0,10,0,0,0)
  val c=byteArrayOf(44,0,0,0,0,1,0,1,0,0,2,2,76,1,0)
  val d=byteArrayOf(59)
  Q(Seimei.isGifBytes(a+b+c+d),Seimei.isGifBytes(a+b+c+b+c+d))
  Z(Seimei.isAnimatedGif(byteArrayOf(-119)+"PNG".toByteArray()),Seimei.isAnimatedGif(byteArrayOf()))
  E("file.gif",Seimei.nameWithExt("file","image/gif"),"clip.gif",Seimei.nameWithExt("clip.gif","image/gif"),
 "sticker.webp",Seimei.nameWithExt("sticker","image/webp"))}}
class AddressTest{
 @Test fun t1(){
  val h="https://a.b"
  G({x:S->(address(x)as Address.Ok).url},"a.b",h,"  A.B/ ",h,"https://a.b/chat?x=1#y",h,"a.b:8443","$h:8443",
 "https://a.b:443",h,"https://me:pw@a.b",h,"http://localhost:1","http://localhost:1","http://127.0.0.1:1/",
 "http://127.0.0.1:1")
  X("a.b",(address("a.b")as Address.Ok).shown)
  val b:(S)->Address={Address.Bad(it)}
  G(::address,"http://1.2.3.4:8417",b(HTTPS_ONLY),"http://a.b",b(HTTPS_ONLY),"   ",b("Enter a server address."),
 "ftp://a.b",b("Enter a valid server address."),"not a host",b("Enter a valid server address."))}
}
class KeyGuardTest{
 @Test fun t1(){
  for((b,l,w)in l(H(true,true,KeyGuard.Fingerprint),H(true,false,KeyGuard.Fingerprint),H(false,true,
 KeyGuard.ScreenLock),H(false,false,KeyGuard.Open)))X(w,KeyGuard.pick(b,l))}
 @Test fun t2(){
  for((p,l,w)in l(H(null,true,KeyGuard.Fingerprint),H(null,false,KeyGuard.Open),H("screen",true,KeyGuard.ScreenLock),
 H("unknown",true,KeyGuard.Fingerprint))){
   X(w,KeyGuard.of(p,l))}
  for(g in KeyGuard.entries)X(g,KeyGuard.of(g.pref,false))
  X(KeyGuard.entries.size,KeyGuard.entries.map{it.pref}.toSet().size)
  E("Use fingerprint",KeyGuard.Fingerprint.button,"Use screen lock",KeyGuard.ScreenLock.button)
  Y("biometrics" in KeyGuard.Fingerprint.invalidated.lowercase())
  for(h in l(KeyGuard.ScreenLock,KeyGuard.Open)){
   Z("fingerprint" in h.button.lowercase(),"fingerprint" in h.invalidated.lowercase())}}
}
class NumbersTest{
 @Test fun t1()=G(::pct,0.0,"0%",-0.05,"0%",0.00001,"0%",0.004,"0.4%",0.0045,"0.45%",0.015,"1.5%",0.10,"10%",0.137,
 "13.7%",0.18,"18%",0.42,"42%",0.426,"42.6%",1.0,"100%")
 @Test fun t2()=G(::span,0.0,"0s",12.0,"12s",60.0,"1m",40*60.0,"40m",2*3600.0,"2h",65*60.0,"1h 5m",112*60.0,"1h 52m",
 3*86400.0,"3d")
 @Test fun t4()=G(::modelName,"vendor-opus-4-5","Opus 4.5","acme-sonnet-4","Sonnet 4","gemini-2.5-pro","Gemini-2.5-pro")
 @Test fun t5(){
  G(::fmtModel,"vendor-opus-4-6-high","Opus 4.6","gemini-4-neon-high","Gemini 4 Neon","gpt-5.3-codex","GPT-5.3 Codex",
 "gpt-oss-120b","GPT-OSS 120B")
  G(::fmtDur,0.0,"1s",45.0,"45s",12*60.0,"12m",135*60.0,"2h 15m",(14*60+20)*60.0,"14h",51*3600.0,"2d 3h")
  E("Since midnight",sinceDayLabel(0.0),"",sinceDateLabel(0.0))
  val a=1800000000000L
  for((m,w)in l(40 to "40m",120 to "2h",112 to "1h 52m",3*1440 to "3d")){
   Y(resetText((a+m*60000L)/1000.0,a).endsWith(", in $w"))}}
 @Test fun t6()=X("k",primaryUsageWindow(O("pools",R(O("primary",true,"windows",R(O("key","k"))))))?.optString("key"))
 @Test fun t7(){
  E(l("M","D","W"),usageWindows(O("pools",R(O("windows",R(O("key","m","label","M"),O("key","d","label","D"),O("key","w",
  "label","W")))))).map{it.second},"b",primaryUsageWindow(O("accounts",R(O("name","w","windows",R(O("key",
  "b"))))))?.optString("key"))}}
class PhrasesTest{
 val r=Random(7)
 fun m(ms:Int)=q(ms,-55.0,r)
 fun t(ms:Int)=q(ms,-20.0,r)
 fun k(fs:List<SA>,v:Boolean=false):Pair<List<Int>,Int>{
  val s=linkedMapOf<Int,Int>()
  var n=0
  val p=Phrases({q,f->s[q]=f.size*20},{q->if(v)false else true.also{
    s.remove(q)
    n++}})
  fs.forEach(p::push)
  p.end()
  return s.values.toList()to n}
 @Test fun t1(){
  val (p,c)=k(m(1000)+t(2000)+m(1000)+t(2000)+m(1000)+t(1500)+m(800))
  E(3,p.size,0,c)
  Y(p.all{it in 1900..2800})}
 @Test fun t2(){
  val (p,c)=k(m(1000)+t(1000)+m(400)+t(1000)+m(800))
  E(1,c,1,p.size)
  Y(p[0]>=2400)}
 @Test fun t3(){
  val (p,_)=k(m(1000)+t(1000)+m(400)+t(1000)+m(800),v=true)
  X(2,p.size)}
 @Test fun t4()=X(1,k(m(1000)+t(1200)).first.size)
 @Test fun t5(){
  Y(k(m(5000)).first.isEmpty())
  Y(k(m(1000)+t(200)+m(1000)).first.isEmpty())}
 @Test fun t6(){
  val (p,_)=k(m(1000)+(1..36).flatMap{t(400)+m(160)}+m(800))
  E(2,p.size,15000,p[0])}}
class SheetsTest{
 val ui=NestedScrollSource.UserInput
 val oz=Offset.Zero
 val vz=Velocity.Zero
 @Test fun t1(){
  val g=sheetBottomScrollGuard()
  G({x:Offset->g.onPostScroll(oz,x,ui)},Offset(15f,-42f),Offset(0f,-42f),Offset(-8f,-12f),Offset(0f,-12f))
  val h=sheetBottomScrollGuard()
  G({x:Offset->h.onPostScroll(oz,x,ui)},Offset(0f,36f),oz,oz,oz)}
 @Test fun t3()=runBlocking{
  val g=sheetBottomScrollGuard()
  X(Velocity(0f,-4200f),g.onPostFling(vz,Velocity(120f,-4200f)))
  for((a,w)in l(Velocity(0f,2400f)to vz,vz to vz)){
   X(w,g.onPostFling(vz,a))}}
 @Test fun t4()=runBlocking{
  val g=sheetBottomScrollGuard()
  E(oz,g.onPreScroll(Offset(0f,-50f),ui),vz,g.onPreFling(Velocity(0f,-3000f)))}}
class StoreTest{
 val K=Store
 fun t(b:(Store,File)->Unit){
  val d=Files.createTempDirectory("store").toFile()
  try{
   b(Store(d),d)}finally{
   d.deleteRecursively()}}
 @Test fun t2(){
  val a=Page("a","b")
  a.take((1..10).map{U(it.toLong())},reset=true)
  X(10L,a.last)
  val ch=a.chat
  a.take((8..12).map{U(it.toLong())},reset=false)
  Y(ch === a.chat)
  E((1..12).map{it.toLong()},a.raw.map{it.getLong("id")},12L,a.last)
  a.take((13..(12+K.PAGE_KEEP)).map{U(it.toLong())},reset=false)
  E(K.PAGE_KEEP,a.raw.size,12L+K.PAGE_KEEP,a.raw.last().getLong("id"))
  a.take(l(U(500L)),reset=true)
  X(l(500L),a.raw.map{it.getLong("id")})
  X(l("3","u:1",null),K.fresh(l(U(1),U(2),U("u:0")),l(U(2),U(3),U("u:0"),U("u:1"),U(null),
  U(3))).map{it.opt("id")?.toString()})}
 @Test fun t3(){
  val a=Page("s","1")
  val b={x:S->O("id","t1","type","reasoning","text",x,"t",1.8e9)}
  a.take(l(U("u0","user","h"),b("t"),U("a1","assistant","h")),reset=true)
  E(3,a.raw.size,4,a.items.size)
  fun c()=l(b("u"),U("a1","assistant","h"))
  a.take(c(),reset=false)
  E(3,a.raw.size,4,a.items.size,"u",((a.items[2] as I).steps.o()as ActivityStep.Thought).text,"h",
 (a.items[3] as M).text)
  val ch=a.chat
  Z(a.take(c(),reset=false),a.take(emptyList(),reset=false))
  Y(ch === a.chat)
  X(4,a.items.size)}
 @Test fun t4()=t{s,_ ->
 val a=l("a".repeat(200_000),"b".repeat(100_000))
  val b=a.map{x->Thread{repeat(50){s.write(K.CHAT,O("t",x).toString())}}}
  b.forEach{it.start()}
  b.forEach{it.join()}
  Y(s.read(K.CHAT)!!.getString("t")in a)}
 @Test fun t5()=t{s,d ->
  s.write(K.CHAT,O("events",K.tail((1..500).map{U(it.toLong())},K.CHAT_KEEP)).toString())
  X(K.CHAT_KEEP,s.read(K.CHAT)!!.getJSONArray("events").length())
  for(i in 0 until K.PAGES+5){
   s.write(K.pageKey("w","w$i"),O("last",i).toString())
   File(d,"conversations/w-w$i.json").setLastModified(1000000L*(i+1))}
  s.write(K.pageKey("w","n"),"{}")
  X(K.PAGES,File(d,"conversations").list()!!.filter{it.startsWith("w-")}.size)
  Y(s.read(K.CHAT)!=null)
  X(null,s.read("w-w0"))
  s.clear()
  X(null,s.read(K.CHAT))}}
class TasksTest{
 fun t(id:S,p:S,o:S,s:S,pos:Int=0,done:D?=null)=O("id",id,"project",p,"owner",o,"state",s,"done_at",(done ?:0.0),"pos",
 pos)
 fun p(n:S,p:Boolean=false)=O("name",n,"paused",p)
 val q=O("projects",R(p("h",true),p("m"),p("w"),p("b"),p("a"),p("o"),p("e")),"tasks",R(t("1","h","c","open"),t("2",
 "m","you","open",1),t("3","m","you","open",2),t("4","w","d","open",3),t("5","b","d","open",2),t("6","b","k","running",
 1).put("steps",R(O("id","1","title","a","state","completed"),O("id","2","title","b","state","in_progress"),O("id","3",
 "title","c","state","pending"))),t("7","b","d","done",done=10.0),t("8","b","d","done",done=20.0),t("9","o","d","done",
 done=5.0),t("10","a","g","asks",1),t("11","a","g","review",2)))
 @Test fun t1(){
  val b=board(q)
  val a=b.projects.first{it.name=="b"}
  E(l("a","b","h","m","w"),b.projects.map{it.name},l("o"),b.folded,3,b.done.size,l("6","5"),a.live.map{it.id},l("11",
 "10"),b.projects.first{it.name=="a"}.live.map{it.id},l("8","7"),a.done.map{it.id})}
 @Test fun t2(){
  val a=1e6
  val b=a-4.5*86400
  for((t,h,w)in l(H(t("a","w","d","paused").put("since",b).put("updated",b),setOf<S>(),4),H(t("b","h","c",
 "open").put("since",b).put("updated",b),setOf("h"),4),H(t("c","w","d","paused").put("since",b).put("updated",a-3600),
 setOf<S>(),0),H(t("d","w","d","running").put("since",b).put("updated",b),setOf<S>(),0))){
   X(w,task(t,h,a).stale)}
  val c=JO(q.toString())
  c.getJSONArray("tasks").getJSONObject(0).put("since",1.0).put("updated",1.0)
  X("untouched",summary(board(c).projects.first{it.name=="h"}).last().first.substringBefore(" "))}
 @Test fun t3(){
  val b=board(q)
  fun s(n:S)=summary(b.projects.first{it.name==n})
  E(l("1 question" to "warn","1 review" to "warn"),s("a"),l("1 running" to "run","1 open" to ""),s("b"),
 l("2 for you" to "warn"),s("m"))
  val n=now(board(q))
  E(l("10"),n.asks.map{it.id},l("11"),n.review.map{it.id},l("2","3"),n.mine.map{it.id},4,n.needs,l("6"),
 n.running.map{it.id},"b",n.running[0].current,1,n.running[0].stepsDone,l("5"),n.next.map{it.id})}
}
class ThemeTest{
 val m=MOCHA
 val bl=Color.Black
 @Test fun t1(){
  val a=schemeOf(MOCHA,dark=true)
  G({x:Color->x},a.background,m.surface,a.surface,m.surface,a.surfaceContainerLow,m.surfaceLow,a.tertiaryContainer,
 m.warnContainer,a.onTertiaryContainer,m.onWarnContainer,a.surfaceTint,m.primary,a.surfaceDim,m.surfaceLowest,
 a.surfaceBright,m.containerHighest,a.surfaceContainer,Color(0xFF1E1E2E),a.surfaceContainerHigh,Color(0xFF26273A),
 a.surfaceContainerHighest,Color(0xFF313244),a.onPrimary,Color(0xFF11111B))
  val t=oledTokens(MOCHA,dark=true)
  val d=schemeOf(t,dark=true)
  Z(d.surfaceContainer==bl,d.surfaceContainerHigh==bl)
  Q("oled" in APP_THEMES,d.surfaceContainerLowest.red<=d.surfaceContainerLow.red,
 d.surfaceContainerLow.red<=d.surface.red,d.surface.red<d.surfaceContainer.red,
 d.surfaceContainer.red<d.surfaceContainerHigh.red,
 d.surfaceContainerHigh.red<d.surfaceContainerHighest.red)
  E(bl,d.surfaceContainerLowest,m.primary,d.primary,t.onError,d.onError)}
}
class VoiceTest{
 val V=Voice
 val J=Jitter
 val B=Barge
 val r=Random(11)
 val T=1.8e9
 fun s(ms:Int,db:D)=q(ms,db,r)
 fun h(ms:Int,db:D)=Barge().also{b->
 for(f in s(1000,-55.0))N(b.push(f,null))
  for(f in s(ms,db))N(b.push(f,-20.0))}
 @Test fun t1(){
  val b=h(3000,-50.0)
  val f=s(400,-25.0).map{b.push(it,-20.0)}
  Y(b.echo in -31.0..-28.0)
  E(5,f.indexOf(true),1,f.count{it})
  Y(b.talking())}
 @Test fun t2(){
  val q=h(3000,-22.0)
  for(e in s(1000,-22.0))N(q.push(e,-20.0))}
 @Test fun t3(){
  val b=h(3000,-50.0)
  X(1,s(400,-25.0).count{b.push(it,-20.0)})
  s(500,-50.0).forEach{b.push(it,-20.0)}
  X(1,s(400,-25.0).count{b.push(it,-20.0)})}
 @Test fun t4(){
  val q=Barge()
  for(f in s(1000,-55.0)+s(1000,-20.0))N(q.push(f,null))
  Y(q.talking())}
 @Test fun t5()=d({x:D?->B.learned(x)},0.0,null,B.ECHO_START,-30.0,-27.0,20.0,B.ECHO_START)
 @Test fun t6(){
  val p=Playlog()
  n(100.0,p.push(0.5,-20.0,100.0))
  n(100.5,p.push(0.5,-10.0,100.1))
  d({x:D->p.level(x)!!},0.0,100.2,-20.0,100.6,-10.0,101.25,-10.0)
  Q(p.playing(100.9),p.busy(101.2))
  Z(p.busy(101.31))
  X(null,p.level(101.4))
  p.push(1.0,-20.0,200.0)
  n(0.75,p.cut(200.25))
  N(p.busy(200.25))}
 fun f(j:Jitter,t:D,n:Int,l:Map<Int,D> =emptyMap())=run{
  for(i in 0 until n)j.arrived(0.02,t+i*0.02+(l[i] ?:0.0))
  t+(n-1)*0.02}
 fun k(n:Int,l:Map<Int,D> =emptyMap())=Jitter().let{it to f(it,10.0,n,l)}
 @Test fun t7(){
  val (j,t)=k(50)
  n(0.0,j.lateMax)
  n(Jitter.MIN_S,j.target)
  N(j.ready(0.10,t))
  Y(j.ready(0.16,t))}
 @Test fun t8(){
  val (j,_)=k(50,mapOf(30 to 0.12))
  n(0.12,j.lateMax,1e-6)
  n(0.17,j.target,0.01)
  f(j,20.0,50,mapOf(10 to 0.5))
  n(Jitter.MAX_S,j.target)
  f(j,30.0,1000)
  n(Jitter.MIN_S,j.target)
  val q=Jitter()
  for(i in 0 until 100)q.arrived(0.02,10.0+i*0.019)
  n(0.0,q.lateMax)}
 @Test fun t10(){
  val (j,t)=k(20)
  j.dried(t+0.03)
  f(j,t+0.2,20)
  X(1,j.stalls)
  Y(j.target>=Jitter.MIN_S+Jitter.STEP_S-1e-9)
  j.dried(20.0)
  f(j,21.0,20)
  X(1,j.stalls)
  val (q,u)=k(3)
  Z(q.ready(0.06,u+0.05),q.ready(0.0,u+1.0))
  Y(q.ready(0.06,u+Jitter.END_S+1e-6))}
 @Test fun t12(){
  val (j,t)=k(20)
  j.dried(t)
  j.cut()
  f(j,t+0.1,20)
  E(0,j.stalls)
  n(0.0,j.lateMax)}
 class F :Uplink.Out{
  var d:D?=null
  var b=false
  val s=ArrayList<SA>()
  var g=0
  override fun level()=d
  override fun busy()=b
  override fun barge(){
   g++
 b=false
   d=null}
  override fun send(f:SA){s+=f}}
 fun g(e:D=B.ECHO_START,g:Boolean=true,m:Boolean=false)=F().let{o->Uplink(e,o).also{it.gate=g}.also{it.muted=m}to o}
 @Test fun t13(){
  val (u,o)=g()
  s(1000,-55.0).forEach(u::push)
  o.d=-20.0
  o.b=true
  s(3000,-50.0).forEach(u::push)
  o.s.clear()
  val v=s(200,-25.0)
  v.forEach(u::push)
  E(1,o.g,5,o.s.takeWhile{f->f.all{it.toInt()==0}}.size,25,o.s.size)
  Q(o.s.subList(15,25).zip(v).all{(a,b)->a === b},u.gated>=150)}
 @Test fun t14(){
  val (u,o)=g(g=false)
  s(1000,-55.0).forEach(u::push)
  o.d=-20.0
  o.b=true
  o.s.clear()
  val f=s(1000,-50.0)
  f.forEach(u::push)
  E(0,u.gated)
  Y(o.s.zip(f).all{(a,b)->a === b})}
 @Test fun t15(){
  val (u,o)=g(e=-30.0,m=true)
  o.d=-20.0
  s(2000,-10.0).forEach(u::push)
  E(0,o.g,100,o.s.size,0f,u.mic)
  Y(o.s.all{f->f.all{it.toInt()==0}})}
 @Test fun t16(){
  val f=shortArrayOf(1,-2,4660,-32768)
  val b=V.bytes(f)
  assertArrayEquals(byteArrayOf(1,0,-2,-1,52,18,0,-128),b)
  assertArrayEquals(f,V.samples(b))
  X(640,V.bytes(SA(V.FRAME)).size)}
 @Test fun t17(){
  val a=l(H(null,null,"api/voice/ws"),H(1.2,null,"api/voice/ws?speed=1.2"),H(3.0,null,"api/voice/ws"),H(null,"a",
 "api/voice/ws?call=a"),H(1.2,"a","api/voice/ws?speed=1.2&call=a"))
  for((s,c,w)in a)X(w,V.path(s,c))
  X("api/voice/ws?speed=1.2&resume=a",V.path(1.2,"ignored","a"))
  d({x:D?->V.nextSpeed(x)},0.0,null,1.1,1.3,0.9)
  G({x:D?->V.speedText(x)},null,"1.0×",1.2,"1.2×")}
 @Test fun t18(){
  X("barge",j(V.up("barge")).getString("type"))
  G({x:S->VM.parse(x)},"""{"type":"state","state":"l"}""",VoiceMsg.State("l"),"""{"type":"flush"}""",VoiceMsg.Flush,
 """{"type":"saying","text":"S"}""",VoiceMsg.Saying("S"),"""{"type":"said","who":"p","text":"S"}""",VoiceMsg.Said("p",
 "S"),"""{"type":"error","text":"e"}""",VoiceMsg.Error("e"),"""{"type":"mute","muted":true}""",VoiceMsg.Mute(true))
  E(null,VM.parse("""{"type":"asking","request":"u"}"""),null,VM.parse("not json"))}
 @Test fun t19(){
  val c=C(ZoneOffset.UTC)
  c.A(O("id",1,"type","voice","who","user","text","q","t",T),O("id",2,"type","voice","who","partner","text","p","t",T+
 3),O("id",3,"type","voice_end","secs",1,"t",T+700),O("id",4,"type","voice_summary","call",3,"summary","s","t",T+720))
  val (a,b)=c.items.drop(1).map{it as M}
  E(l("Day","Msg","Msg"),c.items.map{it::class.simpleName},("user" to "q"),(a.role to a.text),("assistant" to "p"),
 (b.role to b.text))
  Y(a.voiced&&b.voiced)}
 @Test fun t20(){
  val c=C(ZoneOffset.UTC)
  c.A(O("id",1,"type","user","voice",true,"spoken",true,"text","q","t",T),O("id",2,"type","assistant","re",1,"text","a",
 "t",T+3),O("id",3,"type","assistant","text","b","t",T+4))
  E(l("Day","Msg","Msg","Msg"),c.items.map{it::class.simpleName},l(true,true,false),
 c.items.drop(1).map{(it as M).voiced})}
 fun w(f:Shelf?,hz:D)=SA(16000){(10000*Math.sin(2*Math.PI*hz*it/16000)).toInt().toShort()}.let{s->
 f?.run(s)
  frameDb(s.copyOfRange(1600,s.size))}
 @Test fun t21(){
  val h=w(Shelf(),7000.0)-w(null,7000.0)
  Y(Math.abs(w(Shelf(),300.0)-w(null,300.0))<0.3)
  Y(h<-3.0&&h>-4.5)}}
