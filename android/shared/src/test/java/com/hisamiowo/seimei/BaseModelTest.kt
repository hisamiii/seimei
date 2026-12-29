package com.hisamiowo.seimei
import java.io.*
import org.json.*
import org.junit.Assert.*
import org.junit.Test
typealias J=JSONObject
typealias S=String
class BaseModelTest{
 val K=Store
 fun X(w:Any?,g:Any?)=assertEquals(w,g)
 fun <T> l(vararg v:T):List<T> =v.toList()
 fun E(vararg p:Any?){for(i in p.indices step 2)X(p[i],p[i+1])}
 fun A(vararg v:Boolean){for(x in v)assertTrue(x)}
 fun O(vararg kv:Any?)=J().apply{for(i in kv.indices step 2)put(kv[i] as S,kv[i+1])}
 fun v(id:Long,text:S="m$id")=O("type","assistant","text",text,"t",1.8e9,"id",id)
 @Test fun t1(){
  E(DEFAULT_BRAND,normalizeBrand(null),DEFAULT_BRAND,normalizeBrand("   \n\t  "),"agent",
 normalizeBrand("  a\u0007gent\n "),"a".repeat(60),normalizeBrand("a".repeat(80)))}
 @Test fun t2(){
  val a=O("id","w1","state","running","name","alpha")
  val m=a.merged(O("state","done","summary","ok"))
  E("running",a.getString("state"),"w1",m.getString("id"),"done",m.getString("state"),"alpha",m.getString("name"),"ok",
 m.getString("summary"))
  E("bad token",errorOf(HttpError(401,"""{"error":"bad token"}""")),"Request failed (HTTP 502).",errorOf(HttpError(502,
 "gateway")),"Can't reach server.",errorOf(IOException("timeout")))}
 @Test fun t4(){
  val a=Page("worker","w1")
  A(a.take(l(v(1),v(3)),reset=true))
  X(3L,a.last)
  A(a.take(l(v(2)),reset=false))
  E(l(1L,2L,3L),a.raw.map{it.getLong("id")},l("e1","e2","e3"),a.items.filterIsInstance<Item.Msg>().map{it.key})
  assertFalse(a.take(l(v(2)),reset=false))}
 @Test fun t5(){
  val a=Page("worker","w1")
  a.sent.add(Pending("c1","h"))
  a.sent.add(Pending("c2","p"))
  A(a.take(l(O("type","user","text","h","cid","c1","t",1,"id",1),O("type","user","text","p","t",2,"id",2)),reset=true),
 a.sent.isEmpty())}
 @Test fun t6()=X(5,K.SESSION_SHAPE)
 @Test fun t7(){
  val a=Page("worker","w1")
  A(a.take((1L..420L).map{v(it,"m$it")},reset=true))
  E(K.PAGE_KEEP,a.raw.size,420L,a.last)
  A(a.take(l(v(420L,"m420u")),reset=false))
  E("m420u",a.raw.last().getString("text"),K.PAGE_KEEP,a.raw.size)
  A(a.take(l(v(421L,"m421")),reset=false))
  E(K.PAGE_KEEP,a.raw.size,421L,a.last)
  A(a.take(l(v(421L,"m421f")),reset=false))
  X("m421f",a.raw.last().getString("text"))}
 @Test fun t8(){
  val a=Page("worker","w")
  a.take((1L..1000L).map(::v),reset=true)
  fun b()=a.items.filterIsInstance<Item.Msg>()
  X((601L..1000L).map{"e$it"},b().map{it.key})
  for(id in 1001L..3000L){
   a.take(l(v(id)),reset=false)
   A(b().size<=K.PAGE_KEEP*3/2,b().last().key=="e$id")}
  E(K.PAGE_KEEP,a.raw.size,3000L,a.last)}
 @Test fun t9(){
  val a=JSONArray("""[{"id":"w","sections":[{"items":[{"id":"w1","title":"C",
      "meta":{"group":"t","every":"d"}}]}]}]""")
  val b=parsePanels(a)
  val c=watchesFromPanel(b[0])
  E(1,b.size,"w",b[0].id,1,b[0].itemCount,1,c.size,"w1",c[0].str("id"),"C",c[0].str("title"),"t",c[0].str("group"),"d",
 c[0].str("every"))}}
