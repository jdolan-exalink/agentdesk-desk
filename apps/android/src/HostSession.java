package ar.com.dolan.agentdesk.preview;

import android.accessibilityservice.AccessibilityService;
import android.content.*;
import android.graphics.*;
import android.hardware.display.*;
import android.media.*;
import android.media.projection.MediaProjection;
import android.os.*;
import android.util.DisplayMetrics;
import android.view.*;
import android.view.accessibility.AccessibilityNodeInfo;
import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import okhttp3.*;
import okio.ByteString;

/**
 * Una sesión aceptada: el técnico ve la pantalla del teléfono (MediaProjection → JPEG) y, si el
 * servicio de accesibilidad está activo y la sesión lo permite, la controla.
 * Viaja por el relay del servidor dentro del canal Noise (HostWire), como QuickSupport.
 */
final class HostSession extends WebSocketListener implements HostWire.Peer {
    interface Owner {
        void sessionStarted(HostSession s);
        void sessionEnded(HostSession s,String reason);
    }
    final HostService service;
    final Owner owner;
    final HostWire wire;
    final MediaProjection projection;
    final boolean control;
    final String technician;
    final HandlerThread thread=new HandlerThread("agentdesk-host");
    Handler worker;
    volatile WebSocket socket;
    volatile boolean ready,closed;
    // Captura
    private VirtualDisplay display;
    private ImageReader reader;
    private int capW,capH,rotation=-1,realW,realH;
    private volatile int maxWidth=1280,quality=60,fps=12;
    private Bitmap scratch;
    private final ByteArrayOutputStream jpeg=new ByteArrayOutputStream(256*1024);
    private byte[] lastJpeg;private int lastLen,lastW,lastH;
    private long seq,lastSentAt,lastAcked;
    private volatile boolean dirty,resend;
    // Entrada
    private float cx=.5f,cy=.5f;
    private boolean leftDown,ctrl,warnedControl,warnedText;
    private long leftAt;
    private float[] path=new float[512];private int points;
    private int wheelAcc;

    HostSession(HostService s,Owner o,HostWire w,MediaProjection p,boolean allowControl,String who){
        service=s;owner=o;wire=w;projection=p;control=allowControl;technician=who;
        thread.start();worker=new Handler(thread.getLooper());
    }

    // ---------------------------------------------------------------- canal
    @Override public void onOpen(WebSocket s,Response r){socket=s;if(closed)s.cancel();}
    @Override public void onMessage(WebSocket s,ByteString msg){
        if(closed)return;
        byte[] data=msg.toByteArray();
        worker.post(()->{
            if(closed)return;
            try{
                if(socket==null)socket=s;
                if(!ready){handshake(data);return;}
                if(data.length>4*1024*1024)throw new IllegalArgumentException();
                HostWire.dispatch(wire.open(data),this);
            }catch(Exception e){end("Se cortó el canal cifrado.");}
        });
    }
    private int stage;
    /** Noise XX como responder: mensaje 1 → respuesta con la identidad; mensaje 3 → canal listo. */
    private void handshake(byte[] m)throws Exception{
        if(stage==0){socket.send(ByteString.of(wire.answer(m)));stage=1;return;}
        wire.finish(m);ready=true;
        owner.sessionStarted(this);
        startCapture();
        say(control?(HostInput.enabled()?CONTROLS:!HostInput.declared(service)?"Este teléfono comparte la pantalla solo para ver: podés guiar a la persona, pero no tocar.":"El control está apagado en el teléfono: activá «AgentDesk · control» en Accesibilidad. Por ahora es solo vista.")
            :"Sesión solo de vista.");
    }
    static final String CONTROLS="Teléfono Android. Clic = tocar · arrastrar = deslizar · mantener = toque largo · "+
        "clic derecho o Esc = Atrás · clic del medio o Inicio = Inicio · F3 = Recientes · F4 = Notificaciones · "+
        "rueda = desplazar · escribir = texto en el campo activo (Ctrl+C/X/V/A funcionan).";
    @Override public void onClosing(WebSocket s,int code,String reason){end("El técnico cerró la sesión.");}
    @Override public void onFailure(WebSocket s,Throwable t,Response r){end("Se cortó la conexión con el técnico.");}

    void send(byte[] raw){
        WebSocket s=socket;
        if(!ready||closed||s==null)return;
        try{if(!s.send(ByteString.of(wire.seal(raw))))end("Se cortó la conexión con el técnico.");}
        catch(Exception e){end("No se pudo enviar.");}
    }
    void say(String text){send(HostWire.chat("Teléfono",text));}

    /** Termina la sesión desde el teléfono (botón Detener) o por error. */
    void stop(String reason){
        if(closed)return;
        if(ready&&socket!=null){try{socket.send(ByteString.of(wire.seal(HostWire.terminate(reason))));}catch(Exception ignored){}}
        end(reason);
    }
    private void end(String reason){
        if(closed)return;
        closed=true;
        WebSocket s=socket;
        if(s!=null)s.close(1000,"");
        worker.post(()->{
            try{if(display!=null)display.release();}catch(RuntimeException ignored){}
            try{if(reader!=null)reader.close();}catch(RuntimeException ignored){}
            try{projection.stop();}catch(RuntimeException ignored){}
            thread.quitSafely();
        });
        owner.sessionEnded(this,reason);
    }

    // ---------------------------------------------------------------- captura
    private void startCapture(){
        projection.registerCallback(new MediaProjection.Callback(){
            @Override public void onStop(){end("Se dejó de compartir la pantalla en el teléfono.");}
        },worker);
        configure();
        worker.postDelayed(tick,500);
    }
    /** Tamaño real de la pantalla en la orientación actual y tamaño de la captura (cabe en maxWidth y 1600 px). */
    private void configure(){
        WindowManager wm=(WindowManager)service.getSystemService(Context.WINDOW_SERVICE);
        DisplayMetrics m=new DisplayMetrics();
        Display d=wm.getDefaultDisplay();
        d.getRealMetrics(m);
        rotation=d.getRotation();realW=m.widthPixels;realH=m.heightPixels;
        float scale=Math.min(1f,Math.min((float)Math.max(320,maxWidth)/realW,1600f/Math.max(realW,realH)));
        int w=Math.max(2,Math.round(realW*scale)&~1),h=Math.max(2,Math.round(realH*scale)&~1);
        if(w==capW&&h==capH&&display!=null)return;
        capW=w;capH=h;
        ImageReader old=reader;
        reader=ImageReader.newInstance(w,h,PixelFormat.RGBA_8888,2);
        reader.setOnImageAvailableListener(r->{dirty=true;pump();},worker);
        if(display==null)display=projection.createVirtualDisplay("AgentDesk",w,h,m.densityDpi,
            DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,reader.getSurface(),null,worker);
        else{display.resize(w,h,m.densityDpi);display.setSurface(reader.getSurface());}
        if(old!=null)old.close();
    }
    /** Cada 0,5 s: giro de pantalla y reenvío si el visor pidió un cuadro completo. */
    private final Runnable tick=new Runnable(){public void run(){
        if(closed)return;
        try{
            Display d=((WindowManager)service.getSystemService(Context.WINDOW_SERVICE)).getDefaultDisplay();
            if(d.getRotation()!=rotation)configure();
        }catch(RuntimeException ignored){}
        pump();
        worker.postDelayed(this,500);
    }};
    /** Manda el último cuadro si hay uno nuevo y el visor confirmó los anteriores (como mucho 2 en vuelo). */
    private boolean scheduled;
    private final Runnable later=()->{scheduled=false;pump();};
    private void pump(){
        if(closed||!ready||!(dirty||resend))return;
        long now=SystemClock.elapsedRealtime();
        boolean inFlight=seq-lastAcked>=2&&now-lastSentAt<3000;
        if(inFlight||now-lastSentAt<1000/Math.max(1,Math.min(30,fps))){
            if(!scheduled){scheduled=true;worker.postDelayed(later,30);}
            return;
        }
        boolean fresh=false;
        if(dirty){
            dirty=false;
            Image img=null;
            try{img=reader.acquireLatestImage();}catch(RuntimeException ignored){}
            if(img!=null){
                try{encode(img);fresh=true;}catch(RuntimeException ignored){}
                finally{img.close();}
            }
        }
        if(!fresh&&!resend)return;
        resend=false;
        if(lastJpeg==null)return;
        seq++;lastSentAt=now;
        send(HostWire.frame(seq,System.currentTimeMillis(),lastW,lastH,lastJpeg,lastLen));
    }
    private void encode(Image img){
        Image.Plane plane=img.getPlanes()[0];
        int w=img.getWidth(),h=img.getHeight(),px=plane.getPixelStride(),stride=plane.getRowStride()/px;
        if(scratch==null||scratch.getWidth()!=stride||scratch.getHeight()!=h){
            if(scratch!=null)scratch.recycle();
            scratch=Bitmap.createBitmap(stride,h,Bitmap.Config.ARGB_8888);
        }
        ByteBuffer buf=plane.getBuffer();buf.rewind();
        scratch.copyPixelsFromBuffer(buf);
        Bitmap out=stride==w?scratch:Bitmap.createBitmap(scratch,0,0,w,h);
        jpeg.reset();
        out.compress(Bitmap.CompressFormat.JPEG,Math.max(30,Math.min(90,quality)),jpeg);
        if(out!=scratch)out.recycle();
        lastJpeg=jpeg.toByteArray();lastLen=lastJpeg.length;lastW=w;lastH=h;
    }

    // ---------------------------------------------------------------- visor → teléfono
    @Override public void ping(long ts){send(HostWire.pong(ts));}
    @Override public void ack(long s){if(s>lastAcked)lastAcked=s;pump();}
    @Override public void keyframe(){resend=true;pump();}
    @Override public void policy(int w,int q,int f){
        if(f>0)fps=Math.min(30,f);
        if(q>0)quality=Math.max(30,Math.min(85,q-10)); // JPEG de pantalla completa: algo menos que los mosaicos
        if(w>0&&w!=maxWidth){maxWidth=w;if(display!=null)configure();}
    }
    @Override public void clipboard(String text){
        if(!control)return;
        new Handler(Looper.getMainLooper()).post(()->{
            try{((ClipboardManager)service.getSystemService(Context.CLIPBOARD_SERVICE))
                .setPrimaryClip(ClipData.newPlainText("AgentDesk",text));}catch(RuntimeException ignored){}
        });
    }
    @Override public void special(String combo){
        String c=combo.toLowerCase(java.util.Locale.ROOT).replace(" ","");
        if(c.contains("del"))global(AccessibilityService.GLOBAL_ACTION_POWER_DIALOG);
        else if(c.contains("lock")||c.equals("win+l"))global(AccessibilityService.GLOBAL_ACTION_LOCK_SCREEN);
    }
    @Override public void terminate(String reason){end("El técnico terminó la sesión.");}

    private HostInput input(){
        if(!control)return null;
        HostInput in=HostInput.active;
        if(in==null&&!warnedControl){warnedControl=true;say(HostInput.declared(service)?"No se puede controlar: en el teléfono falta activar «AgentDesk · control» en Ajustes › Accesibilidad.":"Este teléfono comparte la pantalla solo para ver.");}
        return in;
    }
    private boolean global(int action){HostInput in=input();return in!=null&&in.global(action);}
    private float sx(float x){return Math.max(0,Math.min(1,x))*(realW-1);}
    private float sy(float y){return Math.max(0,Math.min(1,y))*(realH-1);}

    @Override public void move(float x,float y){
        cx=x;cy=y;
        if(leftDown&&points<path.length/2){
            float px=sx(x),py=sy(y);
            if(points==0||Math.hypot(px-path[points*2-2],py-path[points*2-1])>=4){path[points*2]=px;path[points*2+1]=py;points++;}
        }
    }
    @Override public void button(int b,boolean down){
        if(b==1){if(down)global(AccessibilityService.GLOBAL_ACTION_BACK);return;}
        if(b==2){if(down)global(AccessibilityService.GLOBAL_ACTION_HOME);return;}
        if(down){
            leftDown=true;leftAt=SystemClock.uptimeMillis();points=0;
            path[0]=sx(cx);path[1]=sy(cy);points=1;
            return;
        }
        if(!leftDown)return;
        leftDown=false;
        HostInput in=input();
        if(in==null)return;
        long held=SystemClock.uptimeMillis()-leftAt;
        float far=0;
        for(int i=1;i<points;i++)far=Math.max(far,(float)Math.hypot(path[i*2]-path[0],path[i*2+1]-path[1]));
        if(far<Math.max(12,realW*0.015f))in.gesture(path,1,held<450?60:Math.min(held,2500)); // toque o toque largo
        else in.gesture(path,points,Math.max(120,Math.min(held,3000)));
    }
    @Override public void wheel(int delta){
        boolean first=wheelAcc==0;
        wheelAcc+=delta;
        if(first)worker.postDelayed(()->{
            int d=wheelAcc;wheelAcc=0;
            HostInput in=input();
            if(in==null||d==0)return;
            // Rueda hacia arriba (positivo) = el contenido baja = el dedo baja.
            float dist=Math.max(-0.6f,Math.min(0.6f,d/120f*0.12f))*realH;
            float x=sx(cx),y=Math.max(realH*0.2f,Math.min(realH*0.8f,sy(cy)));
            float y0=y-dist/2,y1=y+dist/2;
            in.gesture(new float[]{x,y0,x,y1},2,Math.max(120,(long)Math.abs(dist)/3));
        },60);
    }
    @Override public void key(int vk,boolean down){
        if(vk==0x11||vk==0xA2||vk==0xA3){ctrl=down;return;}
        if(!down)return;
        HostInput in=input();
        if(in==null)return;
        if(ctrl){
            switch(vk){
                case 'A':in.selectAll();return;
                case 'C':in.edit(AccessibilityNodeInfo.ACTION_COPY);return;
                case 'X':in.edit(AccessibilityNodeInfo.ACTION_CUT);return;
                case 'V':in.edit(AccessibilityNodeInfo.ACTION_PASTE);return;
                default:return;
            }
        }
        switch(vk){
            case 0x1B:in.global(AccessibilityService.GLOBAL_ACTION_BACK);break;           // Esc
            case 0x5B:case 0x5C:in.global(AccessibilityService.GLOBAL_ACTION_HOME);break; // Win
            case 0x24:if(!in.cursor(-1,true))in.global(AccessibilityService.GLOBAL_ACTION_HOME);break; // Inicio
            case 0x23:in.cursor(1,true);break;                                             // Fin
            case 0x5D:case 0x72:in.global(AccessibilityService.GLOBAL_ACTION_RECENTS);break; // Menú, F3
            case 0x73:in.global(AccessibilityService.GLOBAL_ACTION_NOTIFICATIONS);break;  // F4
            case 0x74:in.global(AccessibilityService.GLOBAL_ACTION_QUICK_SETTINGS);break; // F5
            case 0x2C:in.global(AccessibilityService.GLOBAL_ACTION_TAKE_SCREENSHOT);break; // Impr Pant
            case 0x08:in.erase(false);break;
            case 0x2E:in.erase(true);break;
            case 0x25:in.cursor(-1,false);break;
            case 0x27:in.cursor(1,false);break;
            case 0x0D:in.enter();break;
            case 0x09:typed(in,"\t");break;
            case 0x26:case 0x28:case 0x21:case 0x22:{ // flechas y Re/Av Pág: desplazar
                int notch=vk==0x26?120:vk==0x28?-120:vk==0x21?480:-480;
                wheel(notch);break;
            }
            default:
        }
    }
    @Override public void character(int cp){
        HostInput in=input();
        if(in!=null)typed(in,new String(Character.toChars(cp)));
    }
    private void typed(HostInput in,String s){
        if(!in.type(s)&&!warnedText){warnedText=true;say("Para escribir, primero tocá un campo de texto en el teléfono.");}
    }
}
