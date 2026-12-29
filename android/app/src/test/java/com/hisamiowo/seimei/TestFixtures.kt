package com.hisamiowo.seimei
import kotlin.random.*
import org.json.*
import org.junit.Assert.*
typealias JO=JSONObject
typealias S=String
typealias D=Double
typealias SA=ShortArray
typealias C=Chat
typealias I=Item.Activity
typealias M=Item.Msg
typealias W=Item.Worker
typealias F=Item.Fold
typealias P=Item.Approval
typealias J=Item.Day
typealias VM=VoiceMsg
fun X(w:Any?,g:Any?)=assertEquals(w,g)
fun Y(v:Boolean)=assertTrue(v)
fun N(v:Boolean)=assertFalse(v)
fun n(w:D,g:D,d:D=1e-9)=assertEquals(w,g,d)
fun E(vararg p:Any?){for(i in p.indices step 2)X(p[i],p[i+1])}
fun Q(vararg v:Boolean){for(x in v)Y(x)}
fun Z(vararg v:Boolean){for(x in v)N(x)}
fun j(s:S)=JO(s)
fun <A,B,C> H(a:A,b:B,c:C)=Triple(a,b,c)
fun <T> l(vararg v:T):List<T> =v.toList()
fun <T> List<T>.o()=single()
fun O(vararg kv:Any?):JO=JO().apply{for(i in kv.indices step 2)put(kv[i] as S,kv[i+1])}
fun R(vararg items:Any):JSONArray=JSONArray(items.toList())
fun U(i:Any?,y:S="assistant",x:S="x",t:D=1.8e9,vararg kv:Any?)=O("type",y,"text",x,"t",t,*kv).apply{if(i!=null)put("id",
i)}
fun C.A(vararg evs:JO)=evs.forEach{add(it)}
inline fun <reified T> C.o()=items.filterIsInstance<T>()
fun <T,R> G(f:(T)->R,vararg c:Any?){for(i in c.indices step 2)X(c[i+1],f(c[i] as T))}
fun <T> d(f:(T)->D,d:D,vararg c:Any?){for(i in c.indices step 2)assertEquals(c[i+1] as D,f(c[i] as T),d)}
fun q(ms:Int,db:D,rnd:Random)=(32768*Math.pow(10.0,db/20)*Math.sqrt(3.0)).let{k->
 List(ms/20){SA(320){(k*(rnd.nextDouble()*2-1)).toInt().toShort()}}}
