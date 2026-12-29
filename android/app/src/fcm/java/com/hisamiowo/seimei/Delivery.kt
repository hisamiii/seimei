package com.hisamiowo.seimei
import com.google.firebase.messaging.*object aC{ val available get()=FcmCore.available(BuildConfig.FCM_APP)
 val hL=false
 fun bC(c:Cx):Lst<S> =hU()
 fun current(c:Cx):S?=null
 fun label(c:Cx,pkg:S?)=pkg?:"none"
 fun pick(c:Cx,pkg:S){}
 fun route(c:Cx,prefs:Prefs)=eG("Through Firebase","",true)
 fun start(c:Cx)=
 FcmCore.start(c,BuildConfig.FCM_APP,BuildConfig.FCM_KEY,BuildConfig.FCM_PROJECT,BuildConfig.FCM_SENDER)
 suspend fun register(c:Cx,api:Api,prefs:Prefs)=FcmCore.register(c,api,prefs,BuildConfig.FCM_APP)
 fun fX(c:Cx,prefs:Prefs){}}
class Notify:FirebaseMessagingService(){ override fun onNewToken(token:S){Prefs(this).pushToken=token}
 override fun onMessageReceived(msg:RemoteMessage)=aP.show(this,msg.data)}
