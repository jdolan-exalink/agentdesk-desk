package ar.com.dolan.agentdesk.preview;

import android.app.*;
import android.content.*;
import android.content.pm.ServiceInfo;
import android.media.projection.*;
import android.os.*;
import android.util.DisplayMetrics;
import java.io.File;
import java.security.SecureRandom;
import java.util.UUID;
import java.util.concurrent.TimeUnit;
import okhttp3.*;
import okio.ByteString;
import org.json.*;

/**
 * "Compartir esta pantalla": el teléfono se registra como equipo (igual que QuickSupport) con un
 * ID y una contraseña de un solo uso, espera pedidos de conexión por /ws/agent y, cuando la
 * persona acepta (nuestro aviso + el permiso de captura de Android), abre la sesión.
 * Corre en primer plano con una notificación fija mientras está activo.
 */
public class HostService extends Service implements HostSession.Owner {
    /** Lo que la pantalla de la app muestra. Se llama en el hilo principal. */
    interface Listener {void hostChanged();}
    static volatile HostService running;
    static Listener listener;

    static final String CHANNEL="agentdesk-host",ALERTS="agentdesk-host-alerts";
    static final int NOTE=7101,ASK=7102;
    final Handler main=new Handler(Looper.getMainLooper());
    final OkHttpClient http=new OkHttpClient.Builder().connectTimeout(12,TimeUnit.SECONDS)
        .readTimeout(0,TimeUnit.SECONDS).pingInterval(20,TimeUnit.SECONDS).build();
    HandlerThread netThread;Handler net;
    String base;
    HostWire.Key key;
    // Estado visible
    volatile String status="Conectando…",code="",password="";
    volatile boolean online;
    volatile Pending pending;
    volatile HostSession session;
    volatile String sessionWith="";
    // Registro
    private String deviceId,deviceToken;
    private WebSocket control;
    private boolean stopping;
    private int generation;

    /** Pedido de conexión esperando que la persona acepte (60 s, como QuickSupport). */
    static final class Pending {
        final String sessionId,technician,relayPath,relayToken;final boolean control;final long until;
        Pending(String s,String t,String p,String k,boolean c){sessionId=s;technician=t;relayPath=p;relayToken=k;control=c;until=SystemClock.elapsedRealtime()+60000;}
    }

    static void start(Context c,String server){
        Intent i=new Intent(c,HostService.class).putExtra("server",server);
        if(Build.VERSION.SDK_INT>=26)c.startForegroundService(i);else c.startService(i);
    }
    static void stop(Context c){c.stopService(new Intent(c,HostService.class));}

    @Override public IBinder onBind(Intent i){return null;}
    @Override public void onCreate(){
        super.onCreate();
        running=this;
        NotificationManager nm=getSystemService(NotificationManager.class);
        nm.createNotificationChannel(new NotificationChannel(CHANNEL,"Pantalla compartida",NotificationManager.IMPORTANCE_LOW));
        NotificationChannel alerts=new NotificationChannel(ALERTS,"Pedidos de conexión",NotificationManager.IMPORTANCE_HIGH);
        nm.createNotificationChannel(alerts);
        foreground(false);
        netThread=new HandlerThread("agentdesk-host-net");netThread.start();net=new Handler(netThread.getLooper());
    }
    @Override public int onStartCommand(Intent i,int flags,int id){
        if(i!=null&&"stop".equals(i.getAction())){
            if(session!=null)endSession();else stopSelf();
            return START_NOT_STICKY;
        }
        String s=i==null?null:i.getStringExtra("server");
        if(s!=null&&!s.equals(base)){
            base=s;int g=++generation;
            net.post(()->connect(g));
        }
        return START_NOT_STICKY;
    }
    @Override public void onDestroy(){
        stopping=true;generation++;
        HostSession s=session;
        if(s!=null)s.stop("El teléfono dejó de compartir la pantalla.");
        Pending p=pending;pending=null;
        if(p!=null)consent(p,false);
        WebSocket c=control;
        if(c!=null)c.close(1000,"");
        http.dispatcher().executorService().shutdown();
        if(netThread!=null)netThread.quitSafely();
        if(running==this)running=null;
        getSystemService(NotificationManager.class).cancel(ASK);
        changed();
        super.onDestroy();
    }

    // ------------------------------------------------------------ notificaciones
    private PendingIntent openApp(boolean ask){
        // La actividad de esta app (QuickSupport; Main en compilaciones viejas).
        Intent i=getPackageManager().getLaunchIntentForPackage(getPackageName());
        if(i==null)i=new Intent(this,Main.class);
        i.setFlags(Intent.FLAG_ACTIVITY_NEW_TASK|Intent.FLAG_ACTIVITY_SINGLE_TOP).putExtra("host",true);
        return PendingIntent.getActivity(this,ask?2:1,i,PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_UPDATE_CURRENT);
    }
    private Notification note(){
        String text=session!=null?"Compartiendo con "+sessionWith:code.isEmpty()?status:"ID "+code+" · esperando conexión";
        Notification.Builder b=new Notification.Builder(this,CHANNEL).setSmallIcon(android.R.drawable.ic_menu_share)
            .setContentTitle(session!=null?"AgentDesk · pantalla compartida":"AgentDesk · listo para recibir soporte")
            .setContentText(text).setOngoing(true).setContentIntent(openApp(false));
        PendingIntent stop=PendingIntent.getService(this,3,new Intent(this,HostService.class).setAction("stop"),PendingIntent.FLAG_IMMUTABLE);
        b.addAction(new Notification.Action.Builder(null,session!=null?"Terminar":"Dejar de compartir",stop).build());
        return b.build();
    }
    /** Primer plano: mientras espera, "uso especial"; durante la sesión, captura de pantalla (Android 10+ lo exige). */
    private void foreground(boolean capturing){
        if(Build.VERSION.SDK_INT>=34)startForeground(NOTE,note(),capturing?ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION:ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        else if(Build.VERSION.SDK_INT>=29&&capturing)startForeground(NOTE,note(),ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION);
        else startForeground(NOTE,note());
    }
    private void changed(){
        main.post(()->{
            if(running==this&&!stopping)try{getSystemService(NotificationManager.class).notify(NOTE,note());}catch(RuntimeException ignored){}
            Listener l=listener;if(l!=null)l.hostChanged();
        });
    }
    private void setStatus(String s,boolean on){status=s;online=on;changed();}

    // ------------------------------------------------------------ registro y canal de control
    static String newPassword(){
        String set="abcdefghjkmnpqrstuvwxyz23456789";SecureRandom r=new SecureRandom();
        StringBuilder b=new StringBuilder();for(int i=0;i<8;i++)b.append(set.charAt(r.nextInt(set.length())));
        return b.toString();
    }
    private String wsBase(){return base.startsWith("https://")?"wss://"+base.substring(8):base.startsWith("http://")?"ws://"+base.substring(7):base;}
    private void retry(int g,String why){
        setStatus(why,false);
        net.postDelayed(()->{if(g==generation&&!stopping)connect(g);},5000);
    }
    private void connect(int g){
        if(g!=generation||stopping)return;
        try{
            if(key==null)key=HostWire.Key.loadOrCreate(new File(getFilesDir(),"host_identity.key"));
            if(password.isEmpty())password=newPassword();
            setStatus("Conectando con "+base+"…",false);
            DisplayMetrics m=getResources().getDisplayMetrics();
            long at=System.currentTimeMillis();
            String model=(Build.MANUFACTURER+" "+Build.MODEL).trim();
            JSONObject body=new JSONObject().put("ed25519_pubkey",key.pubHex()).put("hostname",model)
                .put("os_name","Android "+Build.VERSION.RELEASE).put("os_arch",Build.SUPPORTED_ABIS.length>0?Build.SUPPORTED_ABIS[0]:"arm64")
                .put("agent_version",Updater.installed(this).replaceAll("[^0-9.].*$",""))
                .put("screen_width",Math.min(m.widthPixels,m.heightPixels)).put("screen_height",Math.max(m.widthPixels,m.heightPixels))
                .put("private_mem_mb",0.0).put("access_password",password).put("signed_at_ms",at)
                .put("signature",key.registerSignature(at)).put("client_kind","quicksupport")
                .put("mac_addresses",new JSONArray()).put("lan_ips",new JSONArray());
            Request req=new Request.Builder().url(base+"/api/v1/clients/register")
                .post(RequestBody.create(MediaType.parse("application/json"),body.toString())).build();
            JSONObject reg;
            try(Response r=http.newCall(req).execute()){
                if(!r.isSuccessful()){retry(g,"El servidor rechazó el registro (HTTP "+r.code()+"). Reintentando…");return;}
                reg=new JSONObject(r.body().string());
            }
            deviceId=reg.getString("device_id");deviceToken=reg.getString("device_token");
            code=reg.optString("connection_id");
            Request ws=new Request.Builder().url(base+"/ws/agent?device_id="+UUID.fromString(deviceId)+"&v="+
                    Updater.installed(this).replaceAll("[^0-9.].*$",""))
                .header("Authorization","Bearer "+deviceToken).build();
            control=http.newWebSocket(ws,new ControlListener(g));
        }catch(Exception e){retry(g,"Sin conexión con el servidor. Reintentando…");}
    }

    final class ControlListener extends WebSocketListener {
        final int g;Runnable beat;
        ControlListener(int gen){g=gen;}
        @Override public void onOpen(WebSocket s,Response r){
            send(s,obj("capabilities","features",new JSONArray().put("consent")));
            beat=new Runnable(){public void run(){
                if(g!=generation||stopping)return;
                DisplayMetrics m=getResources().getDisplayMetrics();
                send(s,obj("heartbeat","screen_width",m.widthPixels,"screen_height",m.heightPixels,
                    "private_mem_mb",0.0,"mac_addresses",new JSONArray(),"lan_ips",new JSONArray()));
                net.postDelayed(this,15000);
            }};
            net.post(beat);
            setStatus("Listo. Pasale el ID y la contraseña a quien te ayuda.",true);
        }
        @Override public void onMessage(WebSocket s,String text){net.post(()->handle(s,text));}
        @Override public void onClosing(WebSocket s,int c,String r){s.close(1000,"");}
        @Override public void onClosed(WebSocket s,int c,String r){lost();}
        @Override public void onFailure(WebSocket s,Throwable t,Response r){lost();}
        void lost(){
            net.post(()->{
                if(beat!=null)net.removeCallbacks(beat);
                if(g==generation&&!stopping)retry(g,"Se cortó la conexión con el servidor. Reintentando…");
            });
        }
        void handle(WebSocket s,String text){
            if(g!=generation||stopping)return;
            JSONObject m;
            try{m=new JSONObject(text);}catch(JSONException e){return;}
            switch(m.optString("type")){
                case "welcome":
                    if(!m.optString("public_code").isEmpty())code=m.optString("public_code");
                    changed();break;
                case "incoming_session":incoming(m);break;
                case "terminate_session":{
                    HostSession cur=session;
                    if(cur!=null)cur.stop("El servidor terminó la sesión.");
                    Pending p=pending;
                    if(p!=null&&p.sessionId.equals(m.optString("session_id"))){pending=null;cancelAsk();changed();}
                    break;
                }
                case "run_diagnostic":
                    send(s,obj("diagnostic_result","request_id",m.optString("request_id"),"ok",false,
                        "data",JSONObject.NULL,"screenshot_jpeg_b64",JSONObject.NULL,"error","no disponible en Android"));break;
                case "run_command":case "run_task":
                    send(s,obj("command_result","request_id",m.optString("request_id"),"ok",false,
                        "exit_code",-1,"stdout","","stderr","AgentDesk en Android no ejecuta comandos.","duration_ms",0));break;
                default:
            }
        }
    }
    /** {"type": type, k1: v1, …} (los mensajes de /ws/agent llevan la variante en "type"). */
    static JSONObject obj(String type,Object... kv){
        try{
            JSONObject o=new JSONObject().put("type",type);
            for(int i=0;i<kv.length;i+=2)o.put((String)kv[i],kv[i+1]);
            return o;
        }catch(JSONException e){throw new IllegalStateException(e);}
    }
    static void send(WebSocket s,JSONObject o){if(s!=null)s.send(o.toString());}

    // ------------------------------------------------------------ pedido de conexión
    private void incoming(JSONObject m){
        String id=m.optString("session_id"),path=m.optString("relay_path"),tok=m.optString("host_relay_token");
        if(!path.matches("/ws/relay/[a-fA-F0-9-]{36}")||tok.isEmpty())return;
        if(session!=null||pending!=null){
            consent(new Pending(id,"",path,tok,false),false);return;
        }
        String who=m.optString("technician_name","Un técnico");
        Pending p=new Pending(id,who.isEmpty()?"Un técnico":who,path,tok,m.optBoolean("allow_control",true));
        pending=p;
        ask(p);
        changed();
        net.postDelayed(()->{if(pending==p){pending=null;cancelAsk();consent(p,false);rotate();changed();}},60000);
    }
    /** Aviso de pedido de conexión: abre la app aunque esté en segundo plano (si el sistema lo permite). */
    private void ask(Pending p){
        Notification n=new Notification.Builder(this,ALERTS).setSmallIcon(android.R.drawable.ic_menu_share)
            .setContentTitle(p.technician+" quiere "+(p.control?"ver y controlar":"ver")+" este teléfono")
            .setContentText("Tocá para aceptar o rechazar (60 s).").setCategory(Notification.CATEGORY_CALL)
            .setAutoCancel(true).setContentIntent(openApp(true)).setFullScreenIntent(openApp(true),true).build();
        try{getSystemService(NotificationManager.class).notify(ASK,n);}catch(RuntimeException ignored){}
    }
    private void cancelAsk(){getSystemService(NotificationManager.class).cancel(ASK);}
    private void consent(Pending p,boolean ok){
        send(control,obj("session_consent_result","session_id",p.sessionId,"accepted",ok,
            "reason",ok?JSONObject.NULL:"rejected by local user"));
    }
    /** La persona dijo que no (o no contestó). */
    void reject(){
        Pending p=pending;pending=null;cancelAsk();
        if(p==null)return;
        net.post(()->{consent(p,false);rotate();});
        changed();
    }
    /** La persona aceptó y Android dio el permiso de captura (resultCode/data de createScreenCaptureIntent). */
    void accept(int resultCode,Intent data){
        Pending p=pending;pending=null;cancelAsk();
        if(p==null||SystemClock.elapsedRealtime()>p.until){changed();return;}
        try{
            foreground(true); // Android 14: antes de pedir la proyección
            MediaProjection mp=getSystemService(MediaProjectionManager.class).getMediaProjection(resultCode,data);
            if(mp==null)throw new IllegalStateException();
            HostSession s=new HostSession(this,this,new HostWire(key),mp,p.control,p.technician);
            session=s;sessionWith=p.technician;
            net.post(()->{
                consent(p,true);
                Request r=new Request.Builder().url(wsBase()+p.relayPath+"?role=host")
                    .header("Authorization","Bearer "+p.relayToken).build();
                s.socket=http.newWebSocket(r,s);
            });
        }catch(Exception e){
            session=null;foreground(false);
            net.post(()->{consent(p,false);rotate();});
        }
        changed();
    }
    void endSession(){HostSession s=session;if(s!=null)s.stop("La persona dejó de compartir la pantalla.");}

    @Override public void sessionStarted(HostSession s){changed();}
    @Override public void sessionEnded(HostSession s,String reason){
        main.post(()->{
            if(session!=s)return;
            session=null;sessionWith="";
            if(!stopping){try{foreground(false);}catch(RuntimeException ignored){}}
            changed();
        });
        // La contraseña que usó el técnico deja de servir.
        net.post(this::rotate);
    }
    /** Contraseña nueva en el servidor y en pantalla (como QuickSupport después de cada sesión). */
    private void rotate(){
        if(deviceId==null||stopping)return;
        String next=newPassword();password=next;changed();
        try{
            JSONObject body=new JSONObject().put("device_id",deviceId).put("new_password",next);
            Request r=new Request.Builder().url(base+"/api/v1/clients/password").header("x-device-token",deviceToken)
                .post(RequestBody.create(MediaType.parse("application/json"),body.toString())).build();
            try(Response res=http.newCall(r).execute()){if(!res.isSuccessful())throw new java.io.IOException();}
        }catch(Exception e){
            // Si falla, al reconectar se registra de nuevo con esta contraseña nueva.
            WebSocket c=control;if(c!=null)c.cancel();
        }
    }
}
