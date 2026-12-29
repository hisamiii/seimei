package com.hisamiowo.seimei
import android.app.*import android.content.pm.ServiceInfo
import android.net.*import android.os.*import com.hisamiowo.seimei.shared.R
import java.util.concurrent.TimeUnit
import okhttp3.*class Listen:Service(){ companion object{private const val ID=7
  fun start(c:Cx){c.startForegroundService(I(c,Listen::class.java))}
  fun stop(c:Cx){c.stopService(I(c,Listen::class.java))}}
 val cl=OkHttpClient.Builder().connectTimeout(15,TimeUnit.SECONDS)
 .readTimeout(0,TimeUnit.SECONDS).pingInterval(75,TimeUnit.SECONDS).build()
 val mh=Handler(Looper.getMainLooper())
 var sk:WebSocket?=null
 var op=false
 var fl=0
 var sp=false
 var hn=true
 var an:Network?=null
 val rc=Runnable{connect()}
 val net=object:ConnectivityManager.NetworkCallback(){override fun onAvailable(n:Network){mh.post{an=n
    hn=true
    mh.removeCallbacks(rc)
    if(!op&&!sp)connect()}}
  override fun onLost(n:Network){mh.post{if(an!=null&&an!=n)return@post
    an=null
    hn=false
    mh.removeCallbacks(rc)}}}
 override fun onBind(i:I?):IBinder?=null
 override fun onCreate(){super.onCreate()
  getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(net)}
 override fun onStartCommand(i:I?,flags:Int,startId:Int):Int{
  startForeground(ID,notice("Connecting for notifications"),ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
  connect()
  return START_STICKY}
 fun notice(t:S):Notification{val o=PI.getActivity(this,0,I(this,MainActivity::class.java),PI.FLAG_IMMUTABLE)
  return android.app.Notification.Builder(this,"listen").setSmallIcon(R.drawable.ic_notify)
  .setColor(aP.accent(this)).setContentTitle(aP.brand(this)).setContentText(t)
  .setContentIntent(o).setOngoing(true).build()}
 fun connect(){mh.removeCallbacks(rc)
  sk?.cancel()
  sk=null
  val p=Prefs(this)
  val s=p.aG
  val d=p.device
  if(s==null||d==null)return stopSelf()
  val a=Request.Builder().url(p.server.trimEnd('/')+"/api/push/ws").header("Authorization","Push $d $s").build()
  sk=cl.newWebSocket(a,object:WebSocketListener(){override fun onOpen(w:WebSocket,r:Response){mh.post{
     if(w!==sk)return@post
     op=true
     fl=0
     notify("Connected for notifications")}}
   override fun onMessage(w:WebSocket,t:S){val j=tc{J(t)}?:return
    aP.show(this@Listen,jmap(j))}
   override fun onClosing(w:WebSocket,code:Int,reason:S){w.close(1000,null)
    gR(w,null)}
   override fun onClosed(w:WebSocket,code:Int,reason:S)=gR(w,null)
   override fun onFailure(w:WebSocket,t:Throwable,r:Response?)=gR(w,r?.code)})}
 fun gR(w:WebSocket,e:Int?){mh.post{if(w!==sk||sp)return@post
   sk=null
   op=false
   if(e==401){Prefs(this).aG=null
    return@post stopSelf()}
   fl++
   if(!hn){notify("Waiting for network")
    return@post}
   notify("Reconnecting")
   val b=minOf(300_000L,5_000L shl minOf(fl-1,6))
   mh.postDelayed(rc,(b*(0.8+Math.random()*0.4)).toLong())}}
 fun notify(t:S){getSystemService(NM::class.java).notify(ID,notice(t))}
 override fun onDestroy(){sp=true
  mh.removeCallbacksAndMessages(null)
  sk?.close(1000,null)
  runCatching{getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(net)}
  cl.dispatcher.executorService.shutdown()
  cl.connectionPool.evictAll()
  super.onDestroy()}}
