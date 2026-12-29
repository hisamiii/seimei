package com.hisamiowo.seimei
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.*
sealed interface Block{data class Para(val text:An):Block
data class Heading(val level:I,val text:An):Block
data class Code(val text:S):Block
data class Math(val tex:S):Block
data class LocalImage(val path:S,val alt:S):Block
data class Quote(val ba:Li<Block>):Block
data class Bullets(val ordered:B,val start:I,val items:Li<Li<Block>>):Block
data object Rule:Block
data class Table(val head:Li<An>,val rows:Li<Li<An>>):Block}
data class MdColors(val fh:Co,val d5:Co)
data class FileTarget(val path:S,val start:I=0,val end:I=0)
private val ao=Regex(uz("eNp1kNFKxTAQRL+lUnA3VSv4ZLm4H5JJGwRFQYqQC/Uh5NudNBW9Dz4lO3N2stkofo5Yw6Axi506QNGjF7EJQJ/9jLWPQ"+
"QfTP3amJ5WhDawxUPCzMqeClHQP80wIbBDrkPS/TI8EHJi/v31kS+4MnpMhMNIpD5HX94+XaRxHqkk5L9/4ZYbGvJ3Pn8mmC+hSPD2JBvdzu7vB18Pz1"+
"Nn1FR+Fg2Oga3kscimsy16Xcnxpc5y1cSnsK6gNrtVq1bMDaxvddCG97ClLXcWm3zJ5bNQ="))
private val a0=Regex("^\\s*!\\[([^\\]\\n]*)\\]\\((file:///[^\\s)]+)\\)\\s*$")
private val a2=Regex("\\.(png|jpe?g|webp|gif)$",RegexOption.IGNORE_CASE)
val ab=Regex("^L(\\d+)(?:-L?(\\d+))?$",RegexOption.IGNORE_CASE)
private val a3=Regex("[:#]L?\\d")
val ap=Regex("^\\s*(```|~~~)")
private val ay=Regex("^(\\s*)([-*+]|\\d+[.)])\\s+(.*)$")
val q9=Regex("^\\s*([-*_])(\\s*\\1){2,}\\s*$")
val ac=Regex("^\\s*\\|?\\s*:?-+:?\\s*(\\|\\s*:?-+:?\\s*)*\\|?\\s*$")
private val a5=Regex("(?<!\\\\)\\|")
private val a4=Regex("^>\\s?")
private val al=Regex("^(#{1,6})\\s+(.*)$")
fun parseFileUri(raw:S):FileTarget{val parts=raw.split('#',limit=2)
val body=parts[0].removePrefix("file://")
val path=runCatching{java.net.URLDecoder.decode(body,"UTF-8")}.getOrDefault(body)
val m=ab.matchEntire(parts.getOrNull(1)?:"")
val start=m?.groupValues?.get(1)?.toIntOrNull()?:0
val end=m?.groupValues?.get(2)?.toIntOrNull()?.takeIf{it>0}?:start
return FileTarget(path,start,end)}
class Markdown(val c:MdColors){
val ae=SpanStyle(fontFamily=FontFamily.Monospace,background=c.d5,fontSize=f1)
val ag=SpanStyle(color=c.fh,textDecoration=TextDecoration.Underline)
val af=SpanStyle(color=c.fh,fontFamily=FontFamily.Monospace,background=c.d5,fontSize=f1)
fun AnnotatedString.Builder.styled(style:SpanStyle,text:S)=withStyle(style){inline(text)}
fun AnnotatedString.Builder.inline(ip:S){var at=0
for(m in ao.findAll(ip)){append(ip.substring(at,m.range.first))
at=m.range.last+1
val g=m.groupValues
when{g[1].ne()->withStyle(ae){append(g[1])}
g[2].ne()||g[3].ne()||g[4].ne()->appendMath(g[2].ifEmpty{g[3].ifEmpty{g[4]}})
g[6].ne()->fileLink(g[5],g[6])
g[7].ne()->fh(g[8]){inline(g[7])}
g[9].ne()->fh(g[9]){append(g[9])}
g[10].ne()->styled(SpanStyle(fontWeight=FontWeight.SemiBold),g[10])
g[11].ne()->styled(SpanStyle(textDecoration=TextDecoration.LineThrough),g[11])
g[12].ne()||g[13].ne()->styled(SpanStyle(fontStyle=FontStyle.Italic),g[12].ifEmpty{g[13]})}}
append(ip.substring(at))}
fun AnnotatedString.Builder.fileLink(label:S,uri:S){val t=parseFileUri(uri)
val base=label.ifBlank{t.path.substringAfterLast('/').ifEmpty{"file"}}
val shown=if(t.start>0&&!a3.containsMatchIn(base))
"$base:${t.start}"+if(t.end>t.start)"-${t.end}" else "" else base
withLink(LinkAnnotation.Url(uri,TextLinkStyles(af))){append(shown)}}
fun AnnotatedString.Builder.fh(url:S,body:AnnotatedString.Builder.()->U)=
withLink(LinkAnnotation.Url(url,TextLinkStyles(ag))){body()}
fun inline(ip:S):An=buildAnnotatedString{inline(ip)}
fun ar(ls:Li<S>,joined:S="\n"):An=buildAnnotatedString{ls.forEachIndexed{i,l->
if(i>0)append(joined)
inline(l)}}
fun a6(line:S):B{val t=line.trim()
val close=when{t.startsWith("$$")->"$$"
t.startsWith("\\[")->"\\]"else->return false}
val rest=t.substring(2)
return close !in rest||(rest.endsWith(close)&&rest.indexOf(close)==rest.length-close.length&&
rest.length>close.length)}
fun a1(line:S):Block.LocalImage?{val m=a0.matchEntire(line)?:return null
val t=parseFileUri(m.groupValues[2])
return if(a2.containsMatchIn(t.path))Block.LocalImage(t.path,m.groupValues[1])else null}
fun ax(l:S)=l.length-l.trimStart().length
fun an(ls:Li<S>,i:I)='|' in ls[i]&&i+1<ls.size&&ac.matches(ls[i+1])
fun a7(ls:Li<S>,i:I)=
ap.containsMatchIn(ls[i])||a6(ls[i])||a1(ls[i])!=null||al.matches(ls[i])||
ls[i].startsWith(">")||ay.matches(ls[i])||q9.matches(ls[i])||an(ls,i)
fun aq(row:S)=row.trim().removePrefix("|").removeSuffix("|").split(a5).map{inline(it.trim())}
fun av(ls:Li<S>,start:I):Pair<Block,I>{var i=start
val base=ax(ls[i])
fun ordered(l:S)=l.trimStart().firstOrNull()?.isDigit()==true
val cg=ordered(ls[i])
fun same(l:S)=ay.matches(l)&&ax(l)==base&&ordered(l)==cg
val items=Al<MutableList<S>>()
while(i<ls.size){val l=ls[i]
val m=ay.matchEntire(l)
if(m!=null&&m.groupValues[1].length==base){if(ordered(l)!=cg)break
items+=mutableListOf(m.groupValues[3])}else if(l.isBlank()){val next=ls.getOrNull(i+1)?:break
if(ax(next)<=base&&!same(next))break}else if(ax(l)>base&&items.ne()){
val drop=l.take(minOf(l.length,base+4)).takeWhile{it.isWhitespace()}.length
items.last().add(l.substring(drop))}else break
i++}
val first=ay.find(ls[start])!!.groupValues[2].takeWhile{it.isDigit()}.toIntOrNull()?:1
val ba=items.map{item->buildList{add(Block.Para(inline(item[0])))
if(item.size>1)addAll(parse(item.drop(1).joinToString("\n")))}}
return Block.Bullets(cg,first,ba) to i}
fun a8(ls:Li<S>,start:I,mark:S):Pair<Block,I>{
val body=ls.drop(start+1).takeWhile{!it.trim().startsWith(mark)}
return Block.Code(body.joinToString("\n")) to (start+body.size+2)}
fun ah(ls:Li<S>,start:I):Pair<Block,I>{val t=ls[start].trim()
val close=if(t.startsWith("$$"))"$$" else "\\]"
val rest=t.substring(2).trim()
if(rest.endsWith(close)&&rest.length>close.length)
return Block.Math(rest.dropLast(close.length).trim()) to start+1
val body=Al<S>()
if(rest.ne())body+=rest
var i=start+1
while(i<ls.size){val cur=ls[i].trim()
if(cur.endsWith(close)){val head=cur.dropLast(close.length).trim()
if(head.ne())body+=head
i++
break}
body+=ls[i++]}
return Block.Math(body.joinToString("\n")) to i}
fun a9(ls:Li<S>,start:I):Pair<Block,I>{var i=start
while(i<ls.size&&ls[i].startsWith(">"))i++
val body=ls.subList(start,i).map{it.replace(a4,"")}
return Block.Quote(parse(body.joinToString("\n"))) to i}
fun aa(ls:Li<S>,start:I):Pair<Block,I>{val rows=Al<Li<An>>()
var i=start+2
while(i<ls.size&&'|' in ls[i]&&ls[i].isNotBlank())rows+=aq(ls[i++])
return Block.Table(aq(ls[start]),rows) to i}
fun ai(ls:Li<S>,start:I):Pair<Block,I>{var i=start+1
while(i<ls.size&&ls[i].isNotBlank()&&!a7(ls,i))i++
return Block.Para(ar(ls.subList(start,i))) to i}
fun parse(ip:S):Li<Block> =ba(gx(ip).split('\n'),null)
internal fun ba(ls:Li<S>,c2:MutableList<I>?):Li<Block>{val out=Al<Block>()
var i=0
while(i<ls.size){val line=ls[i]
if(line.isBlank()){i++
continue}
c2?.add(i)
val g6=ap.find(line)
val img=a1(line)
val heading=al.matchEntire(line)
val (block,next)=when{g6!=null->a8(ls,i,g6.groupValues[1])
a6(line)->ah(ls,i)
img!=null->img to i+1
heading!=null->Block.Heading(heading.groupValues[1].length,inline(heading.groupValues[2])) to i+1
q9.matches(line)->Block.Rule to i+1
line.startsWith(">")->a9(ls,i)
an(ls,i)->aa(ls,i)
ay.matches(line)->av(ls,i)else->ai(ls,i)}
out+=block
i=next}
return out}
companion object{val f1=TextUnit(0.9f,TextUnitType.Em)
internal fun gx(ip:S)=ip.replace("\r\n","\n").replace('\r','\n')}}
class MdStream(val md:Markdown){var ip=""
var ba=el<Block>()
var c2=IntArray(0)
var au=-1
fun parse(ip:S):Li<Block>{var keep=0
if(ip.startsWith(this.ip))while(keep+1<c2.size&&c2[keep+1]<=au)keep++
val from=if(keep>0)c2[keep]else 0
val text=Markdown.gx(ip)
val ls=text.substring(from).split('\n')
val at=Al<I>()
val tail=md.ba(ls,at)
var o=from
val offs=IntArray(ls.size){k->o.also{o+=ls[k].length+1}}
val old=c2
c2=IntArray(keep+at.size){if(it<keep)old[it]else offs[at[it-keep]]}
ba=ba.subList(0,keep)+tail
val last=text.lastIndexOf('\n')
au=if(last>0)text.lastIndexOf('\n',last-1)else -1
this.ip=ip
return ba}}
val aj=uz("eNpNkM1u1DAUhffnnbxDYoPEqLBg65k4iYUTZxynTFkNLbSZsgDaSiCQqiKgorBA5a/8FBZ0n7xDnoRjz6jqxuc7ie+951qaKpeiO8VYeep"+
"nZLIoCF+QKBO+fIWqam1sKbpvWJfuirsfS74jyhl8HuEHtA36E3dlVRF+wchinJB+o2hEd46S5x/MtOj+otKin8PlVvQPUOuMw/steNmI/iGa1bD+Eaq"+
"cF7dDghVNguyAN0TfwhYqY+UC15f593Ftmf8At5e5XuDGKsYr3OHoQ4x4HuFWnNm9wYgNu2OM2LB7j5uxYXcCXaZ+QwztISrpvJaGvIlSjo0kMUAh/p2"+
"iqGj24XWhanHxHIleFxdnmCTWB2vUVAyLt9QoWbTvqFHKaI+oUfhszs6ILdS0YaNh8ZpPU3DCObwVw/YenM5yL52z96I1Kr10T7F25efOHnSaUg+4CTu"+
"0KK2PtEDdjGvlxbC7ucKQY5dP24RtPmAig54gtU6asPccaqZrXxO3WBISPQPDJoQn7M9e7UfUUxfgJbg8r86PYS5psqTHn/4DWrQQlw==")
.lines().associate{it.split('=',limit=2).let{(k,v)->k to v}}
val am=Regex("\\\\([a-zA-Z]+)")
val ak=Regex("\\\\frac\\{([^{}]+)\\}\\{([^{}]+)\\}")
private val aw=Regex("\\\\(?:text|mathrm|mathbf|mathit|mathbb|mathcal|operatorname)\\{([^{}]*)\\}")
private val ad=Regex("\\\\[,\\x3b:! ]")
fun formatMath(tex:S):S{var out=tex.trim().replace(aw,"$1")
repeat(2){out=out.replace(ak,"($1)/($2)")}
out=out.replace("\\left","").replace("\\right","").replace(ad," ")
out=am.replace(out){m->aj[m.groupValues[1]]?:m.value}
return out.replace("{","").replace("}","").replace("  "," ").trim()}
fun AnnotatedString.Builder.appendMath(tex:S)=
withStyle(SpanStyle(fontFamily=FontFamily.Monospace)){append(formatMath(tex))}
fun hk(tex:S):An=buildAnnotatedString{appendMath(tex)}
