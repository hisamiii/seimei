package com.hisamiowo.seimei
import androidx.activity.BackEventCompat
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.background as bg
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.interaction.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.padding as pd
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.selection.*
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.shape.RoundedCornerShape as Rc
import androidx.compose.foundation.text.*
import androidx.compose.material3.*
import androidx.compose.material3.Text as Tx
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.nestedscroll.*
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.*
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import androidx.compose.ui.unit.dp as d
import androidx.compose.ui.window.*
import androidx.lifecycle.*
import androidx.lifecycle.compose.*
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.hisamiowo.seimei.shared.R
import java.time.*
import java.time.format.*
import kotlinx.coroutines.*
@OptIn(ExperimentalTextApi::class)
val Sans=FontFamily(listOf(400,500,600,700).map{w->
Font(R.font.google_sans_flex,K(w),variationSettings=FontVariation.Settings(FontVariation.weight(w)))})
val Colors:ColorScheme @C get()=MaterialTheme.colorScheme
val Type:Typography @C get()=MaterialTheme.typography
val Palette:Extra @C get()=LocalExtra.current
val Tk:Tokens @C get()=LocalTokens.current
data class Extra(val ok:Co,val warn:Co,val text2:Co,val text3:Co)
val LocalExtra=staticCompositionLocalOf{Extra(MOCHA.ok,MOCHA.warn,MOCHA.text2,MOCHA.text3)}
val cs:ColorScheme @C get()=Colors
val p:Extra @C get()=Palette
val em=ExpressiveMotion
val ic=Icons
@C fun rm()=reducedMotion()
object ExpressiveMotion{fun <T> fastSpatial():FiniteAnimationSpec<T> = spring(0.6f,800f)
fun <T> defaultSpatial():FiniteAnimationSpec<T> = spring(0.8f,380f)
fun <T> slowSpatial():FiniteAnimationSpec<T> = spring(0.8f,200f)
fun <T> fastEffects():FiniteAnimationSpec<T> = spring(1f,3800f)
fun <T> defaultEffects():FiniteAnimationSpec<T> = spring(1f,1600f)}
@C fun reducedMotion():B{val c=LocalContext.current
val s=LC.currentStateAsState().value
return remember(s){android.provider.Settings.Global.getFloat(c.contentResolver,
android.provider.Settings.Global.ANIMATOR_DURATION_SCALE,1f)==0f}}
fun M.fw()=fillMaxWidth()
fun M.hi(d:Dp)=heightIn(min=d)
fun M.p2(h:Dp,v:Dp)=pd(horizontal=h,vertical=v)
val CV=A.CenterVertically
val LC:Lifecycle @C get()=LocalLifecycleOwner.current.lifecycle
val ColorScheme.fq get()=surfaceContainerHigh
val ColorScheme.sc get()=surfaceContainer
val Typography.bm get()=bodyMedium
val TR=Co.Transparent
val FM=FontFamily.Monospace
@C fun he(v:ImageVector,z:Dp=20.d,t:Co?=null,ds:S?=null,a:Float=1f)=
Icon(v,ds,M.size(z).alpha(a),tint=t?:LocalContentColor.current)
@C fun G(w:Dp)=Spacer(M.width(w))
@C fun Gv(h:Dp)=Spacer(M.height(h))
@C fun hg(g:Dp,m:M=M,c:@C ColumnScope.()->U)=Column(m,verticalArrangement=Y.spacedBy(g),content=c)
@C fun hf(m:M=M,c:@C BoxScope.()->U)=Box(m,contentAlignment=A.Center,content=c)
fun M.card(sh:H,c:Co)=fw().hi(48.d).clip(sh).bg(c).p2(16.d,12.d)
fun segment(i:I,n:I,outer:Dp=16.d,inner:Dp=4.d):H=Rc(if(i==0)outer else inner,if(i==0)outer else inner,
if(i==n-1)outer else inner,if(i==n-1)outer else inner)
data class GroupRow(val key:S,val content:@C (H)->U)
fun LazyListScope.grouped(key:S,rows:Li<GroupRow>,outer:Dp=16.d,inner:Dp=4.d,gap:Dp=2.d)=
itemsIndexed(rows,key={_,r->"$key-${r.key}"}){i,r->
Box(M.pd(bottom=if(i<rows.lastIndex)gap else 0.d)){r.content(segment(i,rows.size,outer,inner))}}
@C fun GroupedColumn(rows:Li<GroupRow>,modifier:M=M,outer:Dp=16.d,inner:Dp=4.d,gap:Dp=2.d)=
Column(modifier){rows.forEachIndexed{i,r->
Box(M.pd(bottom=if(i<rows.lastIndex)gap else 0.d)){r.content(segment(i,rows.size,outer,inner))}}}
@C fun GroupTitle(title:S,color:Co)=Tx(title,color=color,fontSize=14.sp,lineHeight=20.sp,
fontWeight=K.SemiBold,modifier=M.pd(start=16.d,top=20.d,bottom=8.d).semantics{heading()})
@C fun Fact(key:S,value:S,mono:B=false,shape:H=Rc(16.d)){if(value.em())return
Row(M.card(shape,cs.fq),verticalAlignment=CV){Tx(key,style=Type.bm,color=p.text3,modifier=M.width(104.d))
Tx(value,style=(if(mono)Type.bodySmall.copy(fontFamily=FM)else Type.bm)
.copy(fontFeatureSettings="tnum"),modifier=M.weight(1f))}}
@C fun TuneFact(key:S,value:S,shape:H=Rc(16.d),onClick:()->U){
Row(M.card(shape,cs.fq).clickable(onClick=onClick),verticalAlignment=CV){
Tx(key,style=Type.bm,color=p.text3,modifier=M.width(104.d))
Tx(value.ifEmpty{"default"},style=Type.bm,modifier=M.weight(1f))
he(ic.chev,18.d,p.text3)}}
fun sheetBottomScrollGuard():NestedScrollConnection=object:NestedScrollConnection{
override fun onPostScroll(consumed:Offset,available:Offset,source:NestedScrollSource):Offset=
if(available.y<0f)Offset(0f,available.y)else Offset.Zero
override suspend fun onPostFling(consumed:Velocity,available:Velocity):Velocity=
if(available.y<0f)Velocity(0f,available.y)else Velocity.Zero}
@OptIn(ExperimentalMaterial3Api::class)
@C fun SheetScaffold(onDismiss:()->U,title:S,titleAnnotated:An?=null,
footer:(@C ()->U)?=null,content:@C ColumnScope.()->U){val tall=LocalConfiguration.current.screenHeightDp.d*.844f-28.d
ModalBottomSheet(onDismiss,sheetState=rememberModalBottomSheetState(skipPartiallyExpanded=true),
containerColor=cs.sc,shape=Rc(topStart=28.d,topEnd=28.d),dragHandle={BottomSheetDefaults.DragHandle(color=cs.outline)}){
Column(M.fw().heightIn(max=tall).imePadding().navigationBarsPadding()){
Column(M.fw().weight(1f,fill=false).nestedScroll(remember{sheetBottomScrollGuard()})
.verticalScroll(rememberScrollState()).pd(start=20.d,end=20.d,top=4.d,bottom=if(footer!=null)12.d else 16.d),
verticalArrangement=Y.spacedBy(14.d)){
Tx(titleAnnotated?:An(title),style=Type.headlineSmall,fontWeight=K.Medium)
content()}
if(footer!=null)Box(M.fw().bg(cs.sc).pd(start=20.d,end=20.d,top=8.d,bottom=14.d)){footer()}}}}
@C fun ConnectedButtonGroup(options:Li<Pair<S,S>>,selected:S,onSelect:(S)->U,
modifier:M=M,fillWidth:B=true,compact:B=false){val st=rm()
val sp=if(st)snap<Dp>()else em.fastSpatial()
Row((if(fillWidth)modifier.fw()else modifier).selectableGroup(),horizontalArrangement=Y.spacedBy(2.d)){
options.forEachIndexed{i,(v,l)->val n=v==selected
val q by animateDpAsState(if(n)24.d else 8.d,sp,label="corner")
val h=Rc(if(i==0)24.d else q,if(i==options.lastIndex)24.d else q,
if(i==options.lastIndex)24.d else q,if(i==0)24.d else q)
val b=if(compact)(if(n)Tk.tonal else cs.sc)else if(n)cs.primary else cs.fq
val f=if(compact)(if(n)Tk.onTonal else Tk.text2)else(if(n)cs.onPrimary else cs.onSurface)
val r=remember{MutableInteractionSource()}
val e=(if(fillWidth)M.weight(1f)else M).hi(48.d)
hf(if(compact)e.selectable(selected=n,interactionSource=r,indication=null,role=Role.RadioButton){onSelect(v)}
else e.clip(h).bg(b).selectable(selected=n,role=Role.RadioButton){onSelect(v)}
.pd(horizontal=8.d)){hf(if(compact)M.height(36.d).clip(h).bg(b)
.indication(r,LocalIndication.current).pd(horizontal=12.d)else M){
Tx(l,style=if(compact)Type.labelMedium else Type.labelLarge,
fontWeight=if(n)K.SemiBold else K.Medium,color=f,maxLines=1,overflow=TextOverflow.Ellipsis)}}}}}
@C fun PressButton(onClick:()->U,modifier:M=M,tonal:B=true,enabled:B=true,
content:@C RowScope.()->U){val sr=remember{MutableInteractionSource()}
val down by sr.collectIsPressedAsState()
val r by animateDpAsState(if(down)12.d else 26.d,if(rm())snap()else em.fastSpatial(),label="pressR")
if(tonal)FilledTonalButton(onClick,modifier.hi(52.d),enabled=enabled,shape=Rc(r),interactionSource=sr,content=content)
else Button(onClick,modifier.hi(52.d),enabled=enabled,shape=Rc(r),interactionSource=sr,content=content)}
data class PressSpec(val label:S,val onClick:()->U,val icon:ImageVector?=null,val weight:Float=1f,
val pressedWeight:Float=1f,val otherPressedWeight:Float=1f,val tonal:B=true,
val enabled:B=true,val busy:B=false,val alpha:Float=1f)
@C fun PressButtonGroup(specs:Li<PressSpec>,modifier:M=M,gap:Dp=8.d){
val ss=remember(specs.size){List(specs.size){MutableInteractionSource()}}
val ds=ss.map{it.collectIsPressedAsState().value}
val st=rm()
Row(modifier,verticalAlignment=CV){specs.forEachIndexed{i,x->if(i>0)G(gap)
val q=ds.indices.any{it!=i&&ds[it]}
val w by animateFloatAsState(if(ds[i])x.pressedWeight else if(q)x.otherPressedWeight else x.weight,
if(st)snap<Float>()else em.fastSpatial(),label="pressW$i")
val r by animateDpAsState(if(ds[i])12.d else 26.d,if(st)snap<Dp>()else em.fastSpatial(),label="pressR$i")
val m=M.weight(w).hi(52.d).alpha(x.alpha)
val c:@C RowScope.()->U={if(x.icon!=null)he(x.icon,a=if(x.busy)0f else 1f).a{G(8.d)}
if(x.busy)BusyLabel(x.label,true)else Tx(x.label)}
if(x.tonal)FilledTonalButton(x.onClick,m,enabled=x.enabled,shape=Rc(r),interactionSource=ss[i],content=c)
else Button(x.onClick,m,enabled=x.enabled,shape=Rc(r),interactionSource=ss[i],content=c)}}}
@OptIn(ExperimentalMaterial3Api::class)
@C fun SwipeAction(onAction:()->U,actionLabel:S,icon:ImageVector,
shape:H=Rc(16.d),enabled:B=true,content:@C ()->U){val st=rememberSwipeToDismissBoxState()
val sc=rememberCoroutineScope()
val ha=LocalHapticFeedback.current
LaunchedEffect(st){snapshotFlow{st.targetValue}.collect{if(it==SwipeToDismissBoxValue.EndToStart)
ha.performHapticFeedback(HapticFeedbackType.GestureThresholdActivate)}}
SwipeToDismissBox(st,modifier=M.pd(bottom=2.d),backgroundContent={
Row(M.fillMaxSize().clip(shape).bg(cs.secondaryContainer).pd(end=24.d),
horizontalArrangement=Y.End,verticalAlignment=CV){he(icon,t=cs.onSecondaryContainer)
G(8.d)
Tx(actionLabel,style=Type.labelLarge,color=cs.onSecondaryContainer)}
},enableDismissFromStartToEnd=false,gesturesEnabled=enabled,onDismiss={
if(it==SwipeToDismissBoxValue.EndToStart)onAction()
sc.launch{st.snapTo(SwipeToDismissBoxValue.Settled)}}){Box(M.clip(shape).semantics{
customActions=listOf(CustomAccessibilityAction(actionLabel){onAction().let{true}})}){content()}}}
@C fun ListRow(shape:H,modifier:M=M,bg:Co=Colors.sc,onClick:(()->U)?=null,minHeight:Dp=64.d,
padding:PaddingValues=PaddingValues(horizontal=12.d,vertical=10.d),
leading:(@C ()->U)?=null,trailing:(@C RowScope.()->U)?=null,content:@C ColumnScope.()->U){
Row(modifier.fw().hi(minHeight).clip(shape).bg(bg)
.let{if(onClick!=null)it.clickable(onClick=onClick)else it}.pd(padding),verticalAlignment=CV){
if(leading!=null)leading().a{G(14.d)}
Column(M.weight(1f),content=content)
trailing?.invoke(this)}}
@C fun EmptyState(icon:ImageVector,title:S,il:S="",action:Pair<S,()->U>?=null){
Column(M.fillMaxSize().pd(32.d),verticalArrangement=Y.Center,horizontalAlignment=A.CenterHorizontally){
hf(M.size(56.d).clip(Rc(18.d)).bg(cs.fq)){he(icon,26.d,p.text2)}
Gv(16.d)
Tx(title,style=Type.titleMedium,fontWeight=K.Medium,textAlign=TextAlign.Center)
if(il.ne())Tx(il,M.pd(top=6.d),style=Type.bm,color=p.text3,textAlign=TextAlign.Center)
if(action!=null)Gv(16.d).a{FilledTonalButton(action.second,M.hi(48.d)){Tx(action.first)}}}}
@C fun RelativeTimeText(since:D,done:B,style:TextStyle,color:Co,fontWeight:K?=null){
val lc=LocalLifecycleOwner.current.lifecycle
val lb by produceState(if(done)whenText(since)else short(since),since,done,lc){
lc.repeatOnLifecycle(Lifecycle.State.STARTED){while(true){
value=if(done)whenText(since)else short(since)
val a=maxOf(0L,(ms()/1000.0-since).toLong())
val w=if(a<3600L)30_000L else if(a<86_400L)900_000L else break
delay(w)}}}
Tx(lb,style=style,color=color,fontWeight=fontWeight)}
val FD=DateTimeFormatter.ofPattern("EEEE, d MMMM")
fun dayLabel(t:D):S{val d=dayOf(t)
val td=LocalDate.now()
return if(d==td)"Today" else if(d==td.minusDays(1))"Yesterday" else d.format(FD)}
fun toolIcon(name:S)=when{name=="Bash"->ic.bash
name=="Read"->ic.read
name in setOf("Edit","Write","MultiEdit","NotebookEdit")->ic.edit
name in setOf("Grep","Glob")->ic.search
name.startsWith("Web")->ic.web else->ic.tool}
@C fun mdInline(ip:S,linkColor:Co=Colors.primary,d5:Co=Colors.fq):An=
remember(ip,linkColor,d5){Markdown(MdColors(linkColor,d5)).inline(ip)}
@C fun MarkdownView(ba:Li<Block>,size:I=16,color:Co=Colors.onSurface,select:B=true,
onCopy:((S)->U)?=null,onLocalImage:@C (S,S)->U={_,alt->Tx(alt,color=color)}){
if(select)androidx.compose.foundation.text.selection.SelectionContainer{q8(ba,size,color,onCopy,onLocalImage)}
else q8(ba,size,color,onCopy,onLocalImage)}
@C fun hh(t:S,s:I,c:Co,k:B,cp:((S)->U)?){val d=if(k)2 else 1
Box(M.fw().clip(Rc(12.d)).bg(cs.surfaceContainerLowest)){
Tx(t,fontFamily=FM,fontSize=(s-d).sp,lineHeight=((s-d)*1.55f).sp,
color=c,softWrap=false,modifier=M.fw().horizontalScroll(rememberScrollState())
.pd(start=if(k)12.d else 14.d,end=if(k)48.d else 14.d,top=10.d,bottom=10.d))
if(k){val cl=LocalClipboard.current
val sc=rememberCoroutineScope()
Box(M.align(A.TopEnd).pd(4.d).clip(CircleShape).bg(cs.surfaceContainerLowest.copy(alpha=0.92f))){IconButton({
sc.launch{cl.setClipEntry(ClipEntry(android.content.ClipData.newPlainText("code",t)))}
cp?.invoke("Copied code")},M.size(48.d)){he(ic.copy,16.d,p.text3,"Copy code")}}}}}
@C fun q8(ba:Li<Block>,size:I,color:Co,onCopy:((S)->U)?=null,
onLocalImage:@C (S,S)->U={_,alt->Tx(alt,color=color)}){Column(verticalArrangement=Y.spacedBy((size*0.6f).d)){
for(b in ba)when(b){is Block.Para->Tx(b.text,fontSize=size.sp,lineHeight=(size*1.5f).sp,color=color)
is Block.Heading->Tx(b.text,fontSize=(size+if(b.level==1)4 else if(b.level==2)2 else 0).sp,
lineHeight=(size*1.5f).sp,fontWeight=K.SemiBold,color=color,modifier=M.pd(top=6.d))
is Block.Code->hh(b.text,size,color,true,onCopy)
is Block.Math->hh(remember(b.tex){formatMath(b.tex)},size,color,false,null)
is Block.LocalImage->onLocalImage(b.path,b.alt)
is Block.Quote->Row(M.pd(start=2.d).height(IntrinsicSize.Min)){
Box(M.width(2.d).fillMaxHeight().bg(cs.outline)).a{G(12.d)}
Box(M.weight(1f)){q8(b.ba,size,p.text2,onCopy,onLocalImage)}}
is Block.Bullets->hg(3.d){b.items.forEachIndexed{i,it->Row(M.fw()){
Tx(if(b.ordered)"${b.start + i}." else "•",fontSize=size.sp,lineHeight=(size*1.5f).sp,
color=color,textAlign=TextAlign.End,modifier=M.width((size*1.4f).d).pd(end=5.d))
Box(M.weight(1f)){q8(it,size,color,onCopy,onLocalImage)}}}}
Block.Rule->Box(M.fw().pd(vertical=4.d).size(1.d).bg(cs.fq))
is Block.Table->BoxWithConstraints(M.fw()){val sc=rememberScrollState()
val ek=maxOf(140.d,maxWidth/maxOf(1,b.head.size,b.rows.maxOfOrNull{it.size}?:0))
Box(M.clip(Rc(16.d)).bg(cs.sc).height(IntrinsicSize.Min)){Box(M.horizontalScroll(sc)){
Column(M.width(IntrinsicSize.Max)){hj(b.head,head=true,size,ek)
for(r in b.rows){Box(M.fw().size(1.d).bg(cs.surfaceContainerHighest))
hj(r,head=false,size,ek)}}}
val sd=cs.sc.copy(alpha=.85f)
val ef=remember(sd){Brush.horizontalGradient(listOf(TR,sd))}
val sf=remember(sd){Brush.horizontalGradient(listOf(sd,TR))}
if(sc.canScrollForward)Box(M.align(A.CenterEnd).fillMaxHeight().width(16.d).bg(ef))
if(sc.canScrollBackward)Box(M.align(A.CenterStart).fillMaxHeight().width(16.d).bg(sf))}}}}}
@C fun hj(cells:Li<An>,head:B,size:I,ek:Dp=140.d)=Row{
for(c in cells)Tx(c,fontSize=(size-2).sp,lineHeight=20.sp,
fontWeight=if(head)K.SemiBold else null,color=if(head)p.text2 else cs.onSurface,modifier=M.width(ek).p2(12.d,10.d))}
@C fun Lightbox(bitmap:ImageBitmap?,onClose:()->U,onSave:(()->U)?=null,saved:B=false,
saving:B=false,saveLabel:S="Download original"){var sc by remember{mutableFloatStateOf(1f)}
var o by remember{dx(Offset.Zero)}
var z by remember{dx(IntSize.Zero)}
fun g9(o:Offset,s:Float)=Offset(o.x.coerceIn(-z.width*(s-1)/2,z.width*(s-1)/2),
o.y.coerceIn(-z.height*(s-1)/2,z.height*(s-1)/2))
Dialog(onClose,DialogProperties(usePlatformDefaultWidth=false,decorFitsSystemWindows=false)){
Box(M.fillMaxSize().bg(Co.Black).onSizeChanged{z=it}.pointerInput(U){
detectTapGestures(onTap={if(sc==1f)onClose()},onDoubleTap={q->if(sc>1f)sc=1f.a{o=Offset.Zero}
else o=g9((Offset(z.width/2f,z.height/2f)-q)*1.5f,2.5f).a{sc=2.5f}})
}.pointerInput(U){detectTransformGestures{_,p,m,_->sc=(sc*m).coerceIn(1f,8f)
o=if(sc==1f)Offset.Zero else g9(o+p,sc)}
},contentAlignment=A.Center){if(bitmap==null)Loader(40.d,contained=false,color=Co.White)
else Image(bitmap,null,M.fillMaxSize().graphicsLayer(scaleX=sc,scaleY=sc,
translationX=o.x,translationY=o.y),contentScale=ContentScale.Fit)
Row(M.align(A.TopEnd).statusBarsPadding().pd(8.d),horizontalArrangement=Y.spacedBy(8.d)){
if(onSave!=null)FilledTonalIconButton(onSave,enabled=!saving&&!saved){
if(saving)Loader(20.d,contained=false,color=cs.onSecondaryContainer)
else if(saved)he(ic.check,ds="Saved")else he(ic.download,ds=saveLabel)}
FilledTonalIconButton(onClose){he(ic.close,ds="Close")}}}}}
@C fun ImageGrid(images:Li<S>,max:I=4,modifier:M=M,ek:@C (S)->U){if(images.em())return
if(images.size==1)return ek(images[0])
val h1=if(images.size==2||images.size==4)2 else 3
hg(6.d,modifier.fw()){for(row in images.take(max).chunked(h1))
Row(M.fw(),horizontalArrangement=Y.spacedBy(6.d)){for(name in row)Box(M.weight(1f)){ek(name)}
repeat(h1-row.size){Spacer(M.weight(1f))}}}}
@C fun FormField(label:S,value:S,onChange:(S)->U,placeholder:S="",mono:B=false,lines:I=1,
error:S?=null,keyboardOptions:KeyboardOptions=KeyboardOptions.Default){
OutlinedTextField(value,onChange,M.fw(),label=if(label.ne())({Tx(label)})else null,
placeholder=if(placeholder.ne())({Tx(placeholder)})else null,singleLine=lines==1,minLines=lines,
textStyle=if(mono)Type.bm.copy(fontFamily=FM)else Type.bm,
isError=error!=null,supportingText=error?.let{{Tx(it)}},keyboardOptions=keyboardOptions,shape=Rc(12.d))}
@C fun ToggleRow(label:S,checked:B,onChange:(B)->U){
Row(M.fw().hi(48.d).clip(Rc(12.d)).toggleable(value=checked,onValueChange=onChange).p2(12.d,8.d),
verticalAlignment=CV){Tx(label,M.weight(1f),style=Type.bm).a{Switch(checked,null)}}}
@OptIn(ExperimentalLayoutApi::class)
@C fun ChipRow(label:S,options:Li<S>,selected:S,labelOf:(S)->S={it},onSelect:(S)->U){hg(6.d){
if(label.ne())Tx(label,style=Type.labelMedium,color=p.text3)
FlowRow(horizontalArrangement=Y.spacedBy(8.d),verticalArrangement=Y.spacedBy(4.d)){
for(o in options)FilterChip(selected=o==selected,onClick={onSelect(o)},label={Tx(labelOf(o))})}}}
@C fun ArchiveScreen(title:S,query:S,onQuery:(S)->U,count:S,empty:S,onBack:()->U,
modifier:M=M,contentPadding:PaddingValues=PaddingValues(start=12.d,end=12.d,bottom=24.d),rows:LazyListScope.()->U){
LazyColumn(modifier.fillMaxSize().then(predictiveBack(onBack=onBack)),contentPadding=contentPadding){item("ahead"){
Row(M.fw().pd(top=4.d),verticalAlignment=CV){IconButton(onBack,M.size(48.d)){he(ic.back,22.d,ds="Back")}
Tx(title,M.weight(1f),style=Type.titleMedium)
Tx(count,style=Type.bodySmall.copy(fontFeatureSettings="tnum"),color=p.text3,modifier=M.pd(end=8.d))}}
item("search"){TextField(query,onQuery,M.fw().pd(top=4.d,bottom=8.d),singleLine=true,
placeholder={Tx("Search")},leadingIcon={he(ic.search)},trailingIcon={
if(query.ne())IconButton({onQuery("")}){he(ic.close,18.d,ds="Clear search")}},shape=Rc(24.d),colors=fieldColors())}
if(count.startsWith("0"))item("none"){Tx(empty,M.fw().pd(32.d),color=p.text3,style=Type.bm,textAlign=TextAlign.Center)}
rows()}}
@C fun fieldColors()=TextFieldDefaults.colors(focusedContainerColor=cs.fq,
unfocusedContainerColor=cs.fq,disabledContainerColor=cs.fq,focusedIndicatorColor=TR,unfocusedIndicatorColor=TR,
disabledIndicatorColor=TR)
@OptIn(ExperimentalLayoutApi::class)
@C fun predictiveBack(enabled:B=true,onBack:()->U):M{val bk=remember{Animatable(0f)}
var e by remember{dx(0)}
val sc=rememberCoroutineScope()
val st=rm()
PredictiveBackHandler(enabled&&!WindowInsets.isImeVisible){ev->try{ev.collect{x->e=x.swipeEdge.a{bk.snapTo(x.progress)}}
if(st)bk.snapTo(1f)else bk.animateTo(1f,em.fastEffects())
onBack()
}catch(x:kotlinx.coroutines.CancellationException){sc.launch{if(st)bk.snapTo(0f)else bk.animateTo(0f,em.fastSpatial())}
throw x}}
return M.graphicsLayer{val p=bk.value
val s=1f-.1f*p
scaleX=s.a{scaleY=s}
translationX=(if(e==BackEventCompat.EDGE_LEFT)1 else-1)*8.d.toPx()*p
shape=Rc(28.d*p).a{clip=p>0f}.a{alpha=if(p>=1f)0f else 1f}}}
val LocalTabVisible=compositionLocalOf{true}
@C fun Loader(size:Dp=48.d,contained:B=true,color:Co=Colors.primary,modifier:M=M){
val started=LC.currentStateAsState().value.isAtLeast(Lifecycle.State.STARTED)
val active=started&&LocalTabVisible.current&&!rm()
val st=(size.value*0.085f).coerceIn(2f,4f).d
val rs=if(contained)size*0.58f else size*0.8f
val tr=color.copy(alpha=0.2f)
hf(modifier.size(size).then(if(contained)M.clip(CircleShape).bg(cs.primaryContainer)else M)){
if(active)CircularProgressIndicator(M.size(rs),color=color,trackColor=tr,strokeWidth=st,strokeCap=StrokeCap.Round)
else CircularProgressIndicator(progress={0.72f},modifier=M.size(rs),color=color,trackColor=tr,
strokeWidth=st,strokeCap=StrokeCap.Round)}}
@C fun BusyLabel(text:S,busy:B,fontSize:TextUnit=TextUnit.Unspecified){hf{
Tx(text,M.alpha(if(busy)0f else 1f),fontSize=fontSize)
if(busy)Loader(24.d,contained=false,color=LocalContentColor.current)}}
