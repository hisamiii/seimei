package com.hisamiowo.seimei
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.*
import androidx.compose.ui.unit.dp
fun icon(vararg d:S,s:Float=2f):ImageVector=
ImageVector.Builder(defaultWidth=24.dp,defaultHeight=24.dp,viewportWidth=24f,viewportHeight=24f)
.apply{for(p in d)addPath(pathData=PathParser().parsePathString(p).toNodes(),stroke=SolidColor(Co.Black),
strokeLineWidth=s,strokeLineCap=StrokeCap.Round,strokeLineJoin=StrokeJoin.Round)}.build()
const val ST=1.8f
val P=uz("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"+
"D3DHGi9ZJ6p/AJfDmGk=").split('\u0001')
object Icons{
val agents=icon(P[0],s=ST)
val check=icon(P[1])
val stopped=icon(P[2])
val info=icon(P[3],s=ST)
val restarted=icon(P[4])
val chev=icon(P[5])
val expand=icon(P[6])
val send=icon(P[7],s=2.4f)
val photo=icon(P[8],s=ST)
val close=icon(P[9])
val reply=icon(P[10],P[11])
val mic=icon(P[12],s=ST)
val attach=icon(P[13],s=ST)
val download=icon(P[14],s=ST)
val open=icon(P[15],s=ST)
val doc=icon(P[16],s=ST)
val archive=icon(P[17],s=ST)
val audio=icon(P[18],s=ST)
val video=icon(P[19],s=ST)
val code=icon(P[20],s=ST)
val lock=icon(P[21])
val fail=icon(P[22])
val fingerprint=icon(P[23],s=ST)
val bash=icon(P[24])
val read=icon(P[25])
val edit=icon(P[26])
val search=icon(P[27])
val shelf=icon(P[28],s=ST)
val web=icon(P[29])
val tool=icon(P[30])
val pulse=icon(P[31],s=ST)
val think=icon(P[32])
val laptop=icon(P[33])
val list=icon(P[34])
val alert=icon(P[35])
val clock=icon(P[36])
val back=icon(P[37])
val down=icon(P[38],s=2.2f)
val review=icon(P[39])
val ik=icon(P[40],P[41],s=ST)
val question=icon(P[42])
val key=icon(P[43])
val menu=icon(P[44])
val compose=icon(P[45],s=ST)
val thread=icon(P[46],s=ST)
val peer=icon(P[47],s=ST)
val channel=icon(P[48],s=ST)
val files=icon(P[49],s=ST)
val tune=icon(P[50],s=ST)
val server=icon(P[51],P[52],P[53],s=ST)
val copy=icon(P[54],s=ST)
val trash=icon(P[55],s=ST)
val wave=icon(P[56],s=2.2f)
val micOff=icon(P[57],s=ST)
val hangUp=ImageVector.Builder(defaultWidth=30.dp,defaultHeight=23.3.dp,viewportWidth=18f,viewportHeight=14f)
.apply{addGroup(translationX=-3f,translationY=-5f)
addPath(PathParser().parsePathString(P[62]).toNodes(),fill=SolidColor(Co.Black))
clearGroup()}.build()
val watch=mapOf("time" to icon(P[58],s=ST),"exits" to icon(P[59],s=ST),"reboot" to icon(P[60],s=ST),
"ping" to icon(P[61],s=ST))
}
