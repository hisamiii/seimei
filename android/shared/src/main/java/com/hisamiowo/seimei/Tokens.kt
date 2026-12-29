package com.hisamiowo.seimei
import android.content.Context
import android.content.res.Configuration.*
import android.os.Build
import androidx.compose.material3.*
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.*
val dr=listOf(ih,"rose-pine","gruvbox","nord",iu)
const val CUSTOM_THEME="custom"
val APP_THEMES=dr+"oled"
fun availableThemes(custom:J?):Li<S> =if(custom!=null)listOf(CUSTOM_THEME)+dr else dr
fun appAvailableThemes(custom:J?):Li<S> =if(custom!=null)listOf(CUSTOM_THEME)+APP_THEMES else APP_THEMES
fun cf(raw:S?):J?=raw?.takeIf{it.isNotBlank()}?.let{runCatching{J(it)}.getOrNull()}
private val KEYS=uz("eNptTkEOgzAM+0o+kMv2oghlUNElUxrG9vuNFihFXGLHdt2kyR7UMaSCGHU+ck4OnYpTELbKcAj9cFqX"+
"6MvCk+wLKrjRFbG2VPMgBnmzJd6feRAHV6G45FcywkwmwGZq4PzxPPBW4A46efy35VT74VkZW7vZc33r"+
"X0j5ks0qHT+DVH3l").split(' ')
private fun tokens(values:Li<Co>,im:Li<Co>):Tokens=Tokens(KEYS.zip(values).toMap(),im)
private fun colors(s:S):Li<Co> =s.trim().split(Regex("\\s+")).map{Color(0xFF000000 or it.toLong(16))}
private fun ik(gh:S,im:Li<Co> =el()):Tokens=tokens(colors(gh),im)
class Tokens(m:Map<S,Co>,val im:Li<Co>){
private val m=m.withDefault{Co.Magenta}
private fun c(k:S)=m.getValue(k)
val surface=c("surface")
val surfaceLow=c("surface-low")
val surfaceLowest=c("surface-lowest")
val container=c("container")
val containerHigh=c("container-high")
val containerHighest=c("container-highest")
val primary=c("primary")
val onPrimary=c("on-primary")
val primaryContainer=c("primary-container")
val onPrimaryContainer=c("on-primary-container")
val inversePrimary=c("inverse-primary")
val tint=c("tint")
val tonal=c("tonal")
val onTonal=c("on-tonal")
val ok=c("ok")
val warn=c("warn")
val error=c("error")
val text=c(ia)
val text2=c("text-2")
val text3=c("text-3")
val outline=c("outline")
val warnContainer=c("warn-container")
val onWarnContainer=c("on-warn-container")
val okContainer=c("ok-container")
val onOkContainer=c("on-ok-container")
val errorContainer=c("error-container")
val onErrorContainer=c("on-error-container")
val onWarn=c("on-warn")
val onError=m["on-error"]?:dj(error)
val onOk=m["on-ok"]?:dj(ok)}
private fun dh(c:Float):D=if(c<=0.04045f)c/12.92 else Math.pow((c+0.055)/1.055,2.4)
fun dj(c:Co):Co{val lum=0.2126*dh(c.red)+0.7152*dh(c.green)+0.0722*dh(c.blue)
return if(lum>0.179)mix(c,Co.Black,0.14f)else Co.White}
fun themeDisplayName(ctx:Context,name:S):S=runCatching{themeFile(ctx,name).os(ij).ifEmpty{null}}.getOrNull()
?:name.replace('-',' ').replaceFirstChar{it.uppercase()}
fun gh(s:S):Co=Color(("FF"+s.removePrefix("#")).toLong(16))
fun gy(c:Co):S="#%06x".format(c.toArgb() and 0xFFFFFF)
fun mix(a:Co,b:Co,t:Float)=Color(a.red*t+b.red*(1-t),a.green*t+b.green*(1-t),a.blue*t+b.blue*(1-t))
private val files=mutableMapOf<S,J>()
fun themeFile(ctx:Context,name:S):J=
files.getOrPut(name){J(ctx.assets.open("$name.json").bufferedReader().use{it.readText()})}
private fun dz(o:J):Tokens{val m=mutableMapOf<S,Co>()
for(k in o.keys())(o.opt(k) as? S)?.takeIf{it.startsWith("#")}?.let{m[k]=gh(it)}
val t=o.oa("tints")
return Tokens(m,List(t?.length()?:0){gh(t!!.getString(it))})}
val CATPPUCCIN_FLAVORS=listOf("mocha" to "Mocha","macchiato" to "Macchiato","frappe" to "Frappe")
fun bv(ctx:Context,name:S,dark:B,accent:S?,flavor:S="mocha"):Tokens{val f=themeFile(ctx,name)
val side=if(dark)"dark" else "light"
val o=J(f.getJSONObject(side).s())
val go=f.oj("accents")?.oj(side)?.oj(accent?:f.os("accent"))
if(go!=null)for(k in go.keys())o.put(k,go.getString(k))
if(name==ih&&dark)f.oj("flavors")?.oj(flavor)?.let{fl->
for(k in fl.keys())if(k!="label")o.put(k,fl.getString(k))}
return dz(o)}
fun dm(custom:J,dark:B):Tokens?{
val side=custom.oj(if(dark)"dark" else "light")?:return null
return runCatching{dz(side)}.getOrNull()}
val MOCHA=ik(uz("eNpdjtENAzEIQ1fxCAFzCTcOCbD/CL1Waj/qH0t+tmRxcb0gb+2flZQWdOpigEI1w9kxe30rdA5rtJZ3"+
"Yw31vKEixfEdlH1YzGIIOjZ9oek7HCdztmHH0aynEnkcq93uAyYHFd01nlCdixdO9Tw3bOhFPiwt+//1"+
"x17DazOi"),colors(uz("eNoFwQEBwCAMAzArlfDDYCCn21v/Ep6cW2GCW5Mvbmh8C13cTnj1UKKiZMFXg0ZGpxoqPmyYNU/+rIQT"+
"6w==")))
val LocalTokens=staticCompositionLocalOf{MOCHA}
fun oledTokens(base:Tokens,dark:B):Tokens=ik(
if(dark)uz("eNpdTsERwzAMWoURJBTb8ji2ZO0/QpLr9dHCgwccIPIC8iPKhw7dunmBjc0EsVev8Y3QaeY4dViFIfSc"+
"UJHUC3r0cOJcp1fD6seWotY2HyjzvRwlxVoIRk/H5Bwr0arbcDApz3pVRrxlnJoILwuDqQb5epLx9/oj"+
"N8/rMZQ=") else uz("eNpVzsuNBDAIA9BWXAKEQEg5CZ/+S5isVnMYfPDFT6L779D6clBR0YKWF0d5eRMyMsrgLrve8h9k5+yJ"+
"ebldEPvYA72au1Cj5nNyJHVgtBM3rs5BiluUIuDgHI/rXHqgabQUy9b2QHNmTqyWQYa0stx4lthQNzkv"+
"bJNzfH/5qQ9VsDpp"),base.im)
val dynamicColors get()=Build.VERSION.SDK_INT>=31
fun d3(ctx:Context,cs:ColorScheme,dark:B):Tokens{
val side=themeFile(ctx,iu).getJSONObject(if(dark)"dark" else "light")
val ok=gh(side.getString("ok"))
val warn=gh(side.getString("warn"))
val on={c:Co->if(dark)mix(c,Co.White,.46f)else mix(c,Co.Black,.5f)}
val h2={c:Co->if(dark)mix(c,cs.surface,.18f)else mix(c,cs.surface,.14f)}
val values=listOf(cs.surface,cs.surfaceContainerLow,cs.surfaceContainerLowest,cs.surfaceContainer,
cs.surfaceContainerHigh,cs.surfaceContainerHighest,cs.primary,cs.onPrimary,cs.primaryContainer,
cs.onPrimaryContainer,cs.inversePrimary,mix(cs.primary,cs.surface,.07f),cs.secondaryContainer,
cs.onSecondaryContainer,ok,warn,cs.error,cs.onSurface,cs.onSurfaceVariant,
mix(cs.onSurfaceVariant,cs.surface,.78f),cs.outline,h2(warn),on(warn),h2(ok),on(ok),
cs.errorContainer,cs.onErrorContainer,if(dark)mix(warn,Co.Black,.22f)else Co.White,
cs.onError,dj(ok))
val t=side.getJSONArray("tints")
return tokens(values,List(t.length()){gh(t.getString(it))})}
fun resolveTheme(ctx:Context,name:S,dark:B,accent:S?=null,custom:J?=null,
flavor:S="mocha",materialYou:B=true):Tokens=when{
name==CUSTOM_THEME&&custom!=null->dm(custom,dark)?:bv(ctx,ih,dark,accent,flavor)
name=="oled"->oledTokens(bv(ctx,ih,dark,accent,flavor),dark)
name==iu&&materialYou&&dynamicColors->
d3(ctx,if(dark)dynamicDarkColorScheme(ctx)else dynamicLightColorScheme(ctx),dark)
else->bv(ctx,if(name in dr&&name!=iu)name else ih,dark,accent,flavor)}
fun notificationAccent(ctx:Context,prefs:BasePrefs):I=runCatching{
val dark=when(prefs.themeMode){"dark"->true
"light"->false
else->(ctx.resources.configuration.uiMode and UI_MODE_NIGHT_MASK)==UI_MODE_NIGHT_YES}
resolveTheme(ctx,prefs.theme,dark,prefs.accent,prefs.customTheme,prefs.flavor,prefs.allowMaterialYou)
.primary.toArgb()}.getOrElse{MOCHA.primary.toArgb()}
fun wallpaperSeed(ctx:Context):S?=
if(dynamicColors)gy(Color(ctx.getColor(android.R.color.system_accent1_500)))else null
fun schemeOf(t:Tokens,dark:B):ColorScheme{
val base=if(dark)darkColorScheme()else lightColorScheme()
val secondary=mix(t.primary,t.text2,0.45f)
return base.copy(primary=t.primary,onPrimary=t.onPrimary,primaryContainer=t.primaryContainer,
onPrimaryContainer=t.onPrimaryContainer,inversePrimary=t.inversePrimary,secondary=secondary,
onSecondary=dj(secondary),secondaryContainer=t.tonal,onSecondaryContainer=t.onTonal,
tertiary=t.warn,onTertiary=t.onWarn,tertiaryContainer=t.warnContainer,
onTertiaryContainer=t.onWarnContainer,background=t.surface,onBackground=t.text,surface=t.surface,
onSurface=t.text,onSurfaceVariant=t.text2,surfaceVariant=t.containerHigh,surfaceTint=t.primary,
surfaceDim=t.surfaceLowest,surfaceBright=t.containerHighest,scrim=Co.Black,
surfaceContainerLowest=t.surfaceLowest,surfaceContainerLow=t.surfaceLow,surfaceContainer=t.container,
surfaceContainerHigh=t.containerHigh,surfaceContainerHighest=t.containerHighest,inverseSurface=t.text,
inverseOnSurface=t.surface,outline=t.outline,outlineVariant=t.containerHighest,error=t.error,
onError=t.onError,errorContainer=t.errorContainer,onErrorContainer=t.onErrorContainer)}
