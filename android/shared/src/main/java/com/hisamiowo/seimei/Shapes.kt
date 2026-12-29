package com.hisamiowo.seimei
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.*
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import java.util.Base64
import java.util.zip.Inflater
private val a1=listOf("pentagon","clover4","cookie9","sunny","cookie6","puffy-diamond","gem","flower",
"cookie4","cookie12","clover8","soft-burst","very-sunny")
private const val a2=
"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"+
"KesaQev4V0QdAVA="
private fun a0():Map<S,FloatArray>{val z=Inflater()
z.setInput(Base64.getDecoder().decode(a2))
val b=Z(3120)
var n=0
while(!z.finished()&&n<b.size)n+=z.inflate(b,n,b.size-n)
z.end()
val all=FloatArray(1560){((b[it].toInt() shl 8) or (b[it+1560].toInt() and 255))/1000f}
return a1.withIndex().associate{(i,s)->s to all.copyOfRange(i*120,i*120+120)}}
val SHAPES:Map<S,FloatArray> =a0()
private val a4=listOf("cookie4","cookie12","cookie6","sunny","cookie9","flower","clover8","clover4",
"puffy-diamond","gem","pentagon")
private fun a5(name:S):Long{var h=0L
for(c in name)h=(h*101+c.code) and 0xFFFFFFFFL
return h}
fun shapeOf(name:S):S=a4[(a5(name)%a4.size).toInt()]
fun phaseOf(name:S):I{var x=a5(name) xor 736562L
x=x xor (x ushr 16)
x=(x*0x45d9f3bL) and 0xFFFFFFFFL
x=x xor (x ushr 16)
return (x%96).toInt()*50}
fun writePolyPath(path:Path,from:FloatArray,to:FloatArray,t:Float,width:Float,height:Float){path.rewind()
var k=0
while(k<from.size){val x=(from[k]+(to[k]-from[k])*t)*width
val y=(from[k+1]+(to[k+1]-from[k+1])*t)*height
if(k==0)path.moveTo(x,y)else path.lineTo(x,y)
k+=2}
path.close()}
class hm(val from:FloatArray,val to:FloatArray=from,val t:Float=0f):Shape{
override fun createOutline(size:Size,layoutDirection:LayoutDirection,density:Density):Outline{val p=Path()
writePolyPath(p,from,to,t,size.width,size.height)
return Outline.Generic(p)}}
private val a3:Map<S,hm> =SHAPES.mapValues{hm(it.value)}
fun shape(name:S):hm=a3.getValue(name)
