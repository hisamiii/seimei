package com.hisamiowo.seimei
import org.json.*
import org.junit.Assert.*
import org.junit.Test
class WatchTreeTest{
 val W=WatchTree
 fun X(w:Any?,g:Any?)=assertEquals(w,g)
 fun E(vararg p:Any?){for(i in p.indices step 2)X(p[i],p[i+1])}
 class F(override val cls:String?="FrameLayout",override val text:String?=null,override val desc:String?=null,
 override val id:String?=null,override val bounds:IntArray=intArrayOf(0,0,450,450),override val visible:Boolean=true,
 override val clickable:Boolean=false,override val longClickable:Boolean=false,override val scrollable:Boolean=false,
 override val editable:Boolean=false,override val checkable:Boolean=false,override val checked:Boolean=false,
 override val focused:Boolean=false,override val password:Boolean=false,override val enabled:Boolean=true,
 val kids:List<F> =emptyList()):Element{
  override fun children():List<Element> =kids}
 val s=F("Button",text="S",id="send",clickable=true,bounds=intArrayOf(100,350,350,410))
 val p=F("EditText",text="1",password=true,editable=true,focused=true)
 val c=F(kids=listOf(F(scrollable=true,kids=listOf(F("TextView",text="l"),F(visible=false,text="h"))),F(kids=listOf(s,
 p))))
 fun f(e:Element):Pair<MutableList<Element>,JSONArray>{
  val rs=mutableListOf<Element>()
  val ns=JSONArray()
  W.flatten(e,0,rs,ns)
  return rs to ns}
 fun d(o:JSONObject)=o.keys().asSequence().associateWith{o.get(it).toString()}
 @Test fun t1(){
  val (a,b)=f(c)
  val q=listOf("""{"ref":1,"depth":0,"cls":"FrameLayout","flags":["scroll"],"at":[225,225]}""",
 """{"ref":2,"depth":1,"cls":"TextView","text":"l","at":[225,225]}""",
 """{"ref":3,"depth":0,"cls":"Button","text":"S","id":"send","flags":["click"],"at":[225,380]}""",
 """{"ref":4,"depth":0,"cls":"EditText","flags":["edit","focused","password"],"at":[225,225]}""")
  assertSame(s,a[2])
  E(4,a.size,q.size,b.length())
  for((i,w)in q.withIndex())X(d(JSONObject(w)),d(b.getJSONObject(i)))
  assertFalse(W.node(p,1,0).has("text"))
  E("EditText",W.name(p),"Button \"S\"",W.name(s))}
 @Test fun t3()=X(W.MAX,f(F(kids=List(W.MAX+50){F(text="r")})).first.size)
 @Test fun t4()=E(true,W.allowed(2000),true,W.allowed(0),false,W.allowed(10123),false,W.allowed(1000))
 @Test fun t5()=E(true,W.forward("up"),false,W.forward("right"),null,W.forward("sideways"),listOf("music","alarm",
 "ring","notification","call"),W.STREAMS.keys.toList(),null,W.adjust("louder"),"View",W.short(null))}
