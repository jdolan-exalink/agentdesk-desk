package ar.com.dolan.agentdesk.preview;

import android.graphics.*;
import android.os.SystemClock;
import android.view.*;
import java.nio.ByteBuffer;
import java.util.concurrent.atomic.AtomicBoolean;
import okhttp3.*;
import okio.ByteString;

final class Remote {
    final Main owner;
    final String identity;
    final boolean control;
    final Surface screen;
    final H264 video;
    final Files files;
    final android.widget.FrameLayout view;
    /** Vuelve a pedir la sesión al servidor (token de reconexión) cuando se corta la red. */
    interface Again{Request next()throws Exception;}
    volatile Again again;
    /** Botón 🔑 de la pantalla de bloqueo de Windows; null si no hay equipo de la cuenta o control. */
    volatile Logon logon;
    volatile Link link;
    volatile boolean closed,everReady;
    private final AtomicBoolean redraw=new AtomicBoolean();
    private Bitmap bitmap;
    private long lastKeyframeAsk;
    private volatile boolean h264=true;
    Remote(Main m,String expected,boolean input){
        owner=m;identity=expected;control=input;screen=new Surface();files=new Files(m,this);
        video=new H264(m,()->{if(!closed){screen.hasImage=true;screen.invalidate();}});
        view=new android.widget.FrameLayout(m);view.setBackgroundColor(0xff0e1729);
        view.addView(video.view,-1,-1);view.addView(screen,-1,-1);
    }
    void start(OkHttpClient http,Request request){
        Link l=new Link();link=l;
        try{l.wire=new Wire();}catch(Exception e){finish("No se pudo iniciar el canal seguro.");return;}
        l.socket=http.newWebSocket(request,l);
        if(!pinging){pinging=true;screen.postDelayed(this::ping,3000);}
    }
    private boolean pinging;
    private void ping(){
        if(closed)return;
        send(Wire.ping(System.currentTimeMillis()));
        screen.postDelayed(this::ping,3000);
    }
    void stop(){
        closed=true;
        Link l=link;
        if(l!=null&&l.socket!=null)l.socket.close(1000,"");
        files.close();
        video.reset();
    }
    void finish(String reason){
        if(closed)return;
        stop();
        owner.runOnUiThread(()->{if(owner.remote==this)owner.leave(reason);});
    }
    /** Corte de red: se reintenta con el token de reconexión (sin volver a pedir contraseña). */
    void lost(Link l,String reason){
        if(closed||l!=link)return;
        Again a=again;
        if(a==null||!everReady){finish(reason);return;}
        link=null;
        if(l.socket!=null)l.socket.cancel();
        files.close();
        owner.runOnUiThread(()->owner.reconnecting(this,true));
        new Thread(()->{
            long[] waits={500,1500,3000,6000,10000,15000};
            for(long w:waits){
                try{Thread.sleep(w);}catch(InterruptedException e){return;}
                if(closed)return;
                try{
                    Request next=a.next();
                    if(closed)return;
                    video.reset();files.ready=false;
                    owner.runOnUiThread(()->{if(!closed)start(owner.http,next);});
                    return;
                }catch(Main.Problem p){
                    // Error del servidor (5xx, p. ej. reiniciando): se sigue probando. El resto es definitivo.
                    if(!String.valueOf(p.getMessage()).contains("HTTP 5")){finish(p.getMessage());return;}
                }catch(Exception ignored){}
            }
            finish("Se cortó la conexión y no se pudo reconectar. Volvé a conectar.");
        },"agentdesk-reconexion").start();
    }
    void send(byte[] msg){
        Link l=link;
        if(l!=null)l.send(msg);
    }
    long queued(){Link l=link;return l==null||l.socket==null?0:l.socket.queueSize();}
    void input(byte[] msg){if(control&&screen.hasImage)send(msg);}
    void press(int key){input(Wire.key(key,true));input(Wire.key(key,false));}

    /** Una conexión al relay (cada reconexión crea una nueva, con su propio canal Noise). */
    final class Link extends WebSocketListener {
        Wire wire;
        volatile WebSocket socket;
        volatile boolean ready;
        synchronized void send(byte[] msg){
            if(!ready||closed||link!=this)return;
            try{if(!socket.send(ByteString.of(wire.seal(msg))))lost(this,"La sesión se cerró.");}
            catch(Exception e){lost(this,"No se pudo enviar el mensaje.");}
        }
        @Override public void onOpen(WebSocket s,Response r){
            socket=s;
            if(closed||link!=this){s.cancel();return;}
            try{s.send(ByteString.of(wire.hello()));}
            catch(Exception e){finish("No se pudo iniciar el canal seguro.");}
        }
        @Override public void onClosing(WebSocket s,int code,String reason){lost(this,"Sesión finalizada.");}
        @Override public void onFailure(WebSocket s,Throwable t,Response r){lost(this,"Se cortó el enlace con el servidor. Volvé a conectar.");}
        @Override public void onMessage(WebSocket s,ByteString message){
            if(closed||link!=this)return;
            try{
                if(!ready){
                    s.send(ByteString.of(wire.authenticate(message.toByteArray(),identity)));
                    ready=true;
                    boolean wasReady=everReady;everReady=true;
                    if(wasReady)owner.runOnUiThread(()->owner.reconnecting(Remote.this,false));
                    send(Wire.codec(h264?0:2));send(Wire.policy());
                    send(Wire.keyframe());
                    send(Wire.sessionAction("fs2"));
                    if(logon!=null)send(Wire.sessionAction("winlogon-hello"));
                    return;
                }
                if(message.size()>32*1024*1024)throw new IllegalArgumentException();
                ByteBuffer buf=wire.open(message.toByteArray());
                int type=buf.getInt();
                if(type==2){control(buf.getInt(),buf);return;}
                if(type!=0)return;
                frame(buf);
            }catch(Exception e){finish(ready?"No se pudo interpretar la transmisión.":message.size()==96?
                "El equipo no presentó su identidad. Si usa el servicio de Windows, actualizá el equipo remoto a 0.4.0.":
                "No se pudo verificar la identidad del equipo. Conexión cancelada.");}
        }
    }

    private void control(int cmd,ByteBuffer buf){
        if(cmd==4){finish("El equipo finalizó la conexión.");return;}
        if(cmd==0){send(Wire.packet(2,1,8).putLong(buf.getLong()).array());return;}
        try{
            if(cmd==5){
                int[] active=new int[1];
                java.util.List<Wire.Monitor> list=Wire.monitors(buf,active);
                owner.runOnUiThread(()->{if(!closed)owner.monitors(this,list,active[0]);});
            }else if(cmd==7){
                String text=Wire.str(buf);
                if(control)owner.runOnUiThread(()->{if(!closed)owner.remoteClipboard(text);});
            }else if(cmd==14){
                String action=Wire.str(buf),json=buf.get()==1?Wire.str(buf):"";
                Logon l=logon;
                if(l!=null)owner.runOnUiThread(()->{if(!closed)l.onMessage(action,json);});
            }else if(cmd>=34&&cmd<=44)files.handle(cmd,buf);
        }catch(RuntimeException ignored){} // un mensaje auxiliar raro no corta la sesión
    }

    private void frame(ByteBuffer buf){
        long start=SystemClock.elapsedRealtime(),seq=buf.getLong();
        buf.getLong();
        int w=buf.getInt(),h=buf.getInt(),encoding=buf.getInt();
        if(buf.getLong()!=buf.remaining()||w<=0||h<=0||w>8192||h>8192||(long)w*h>9000000)
            throw new IllegalArgumentException();
        if(encoding==3){
            if(h264)try{
                boolean ask=video.decode(seq,w,h,buf.array(),buf.arrayOffset()+buf.position(),buf.remaining());
                screen.size(w,h,true);
                if(ask)askKeyframe();
            }catch(Exception e){
                // Este teléfono no decodifica H.264: se vuelve a los mosaicos.
                h264=false;video.release();
                send(Wire.codec(2));send(Wire.keyframe());
            }
            send(Wire.ack(seq,(int)(SystemClock.elapsedRealtime()-start)));
            return;
        }
        synchronized(this){
            if(bitmap==null||bitmap.getWidth()!=w||bitmap.getHeight()!=h)
                bitmap=Bitmap.createBitmap(w,h,Bitmap.Config.ARGB_8888);
            if(encoding==2){
                if((buf.get()&255)!=0xa1)throw new IllegalArgumentException();
                buf.get();
                int count=buf.getShort()&65535;
                if(count>4096)throw new IllegalArgumentException();
                for(int j=0;j<count;j++){
                    int codec=buf.get()&255;
                    int x=buf.getShort()&65535,y=buf.getShort()&65535;
                    int tw=buf.getShort()&65535,th=buf.getShort()&65535;
                    tile(buf,codec,x,y,tw,th,buf.getInt(),false);
                }
            }else tile(buf,encoding,0,0,w,h,buf.remaining(),true);
        }
        screen.size(w,h,false);
        if(redraw.compareAndSet(false,true))screen.post(()->{
            redraw.set(false);
            if(!closed){screen.hasImage=true;screen.invalidate();}
        });
        send(Wire.ack(seq,(int)(SystemClock.elapsedRealtime()-start)));
    }
    private void askKeyframe(){
        long now=SystemClock.elapsedRealtime();
        if(now-lastKeyframeAsk>250){lastKeyframeAsk=now;send(Wire.keyframe());}
    }
    void tile(ByteBuffer buf,int codec,int x,int y,int w,int h,int n,boolean rgba){
        if(n<1||n>buf.remaining()||w<1||h<1||x+w>bitmap.getWidth()||y+h>bitmap.getHeight())
            throw new IllegalArgumentException();
        int pos=buf.position();
        if(codec==0){
            BitmapFactory.Options bounds=new BitmapFactory.Options();
            bounds.inJustDecodeBounds=true;
            BitmapFactory.decodeByteArray(buf.array(),pos,n,bounds);
            if(bounds.outWidth!=w||bounds.outHeight!=h)throw new IllegalArgumentException();
            Bitmap tile=BitmapFactory.decodeByteArray(buf.array(),pos,n);
            if(tile==null)throw new IllegalArgumentException();
            new Canvas(bitmap).drawBitmap(tile,x,y,null);
            tile.recycle();
        }else if(codec==1){
            byte[] raw=Wire.unpack(buf,n,w*h);
            int[] colors=new int[w*h];
            for(int j=0;j<colors.length;j++){
                int k=j*4;
                colors[j]=Color.rgb(raw[k+(rgba?0:2)]&255,raw[k+1]&255,raw[k+(rgba?2:0)]&255);
            }
            bitmap.setPixels(colors,0,w,x,y,w,h);
        }else throw new IllegalArgumentException();
        buf.position(pos+n);
    }
    /**
     * Pantalla remota. Dos modos, como TeamViewer y AnyDesk:
     * - Mouse (por defecto): el dedo mueve un puntero como un touchpad, sin hacer clic, así se
     *   puede recorrer la pantalla con zoom. Toque = clic; doble toque = doble clic; doble toque
     *   y arrastrar = arrastrar con el botón apretado; mantener o tocar con dos dedos = clic derecho.
     * - Táctil: el dedo es el mouse (toque = clic ahí, arrastrar = arrastrar).
     * En los dos: dos dedos = zoom y desplazar la vista; tres dedos arriba/abajo = rueda.
     */
    final class Surface extends View {
        final RectF dest=new RectF();
        final Paint paint=new Paint(Paint.FILTER_BITMAP_FLAG);
        final Paint pointer=new Paint(Paint.ANTI_ALIAS_FLAG);
        final Path arrow=new Path();
        boolean hasImage,dragging,moved,doubleTap,mouseMode=true;
        float downX,downY,lastX,lastY,startCX,startCY,zoom=1,panX,panY,span,startSpan,focusX,focusY,cursorX=0.5f,cursorY=0.5f,wheel;
        long downAt,lastTapAt;
        int maxPointers;
        boolean multi;
        final Runnable hold=()->{
            if(!moved){
                if(!mouseMode)input(Wire.move(clamp((downX-dest.left)/dest.width()),clamp((downY-dest.top)/dest.height())));
                click(true);moved=true;
            }
        };
        Surface(){
            super(owner);paint.setColor(Color.WHITE);paint.setTextAlign(Paint.Align.CENTER);paint.setTextSize(owner.dp(14));
            float u=owner.dp(1);
            arrow.moveTo(0,0);arrow.lineTo(0,17*u);arrow.lineTo(4.5f*u,13*u);arrow.lineTo(7.5f*u,19.5f*u);
            arrow.lineTo(10*u,18.5f*u);arrow.lineTo(7*u,12*u);arrow.lineTo(12.5f*u,12*u);arrow.close();
        }
        void click(boolean right){input(Wire.button(right,true));input(Wire.button(right,false));}
        volatile int vw,vh;
        volatile boolean playing;
        volatile String banner;
        private final android.graphics.Matrix matrix=new android.graphics.Matrix();
        private final RectF applied=new RectF();
        /** Tamaño del cuadro y si viene por H.264 (se dibuja en la TextureView de abajo). */
        void size(int w,int h,boolean h264){
            if(w==vw&&h==vh&&h264==playing)return;
            vw=w;vh=h;playing=h264;post(this::invalidate);
        }
        @Override protected void onDraw(Canvas c){
            int bw=vw,bh=vh;
            boolean show=hasImage&&bw>0&&bh>0;
            if(!show||!playing)c.drawColor(0xff0e1729);
            if(!show){c.drawText(banner!=null?banner:"Esperando imagen del equipo…",getWidth()/2f,getHeight()/2f,paint);return;}
            float scale=zoom*Math.min((float)getWidth()/bw,(float)getHeight()/bh);
            float w=scale*bw,h=scale*bh;
            float maxX=Math.max(0,(w-getWidth())/2),maxY=Math.max(0,(h-getHeight())/2);
            panX=Math.max(-maxX,Math.min(maxX,panX));panY=Math.max(-maxY,Math.min(maxY,panY));
            dest.set((getWidth()-w)/2,(getHeight()-h)/2,(getWidth()+w)/2,(getHeight()+h)/2);
            dest.offset(panX,panY);
            if(playing){
                if(!dest.equals(applied)&&getWidth()>0&&getHeight()>0){
                    applied.set(dest);
                    matrix.setScale(dest.width()/getWidth(),dest.height()/getHeight());
                    matrix.postTranslate(dest.left,dest.top);
                    video.view.setTransform(matrix);
                    video.view.invalidate();
                }
            }else synchronized(Remote.this){
                if(bitmap!=null)c.drawBitmap(bitmap,null,dest,paint);
            }
            if(banner!=null){
                paint.setColor(0xcc000000);c.drawRect(0,0,getWidth(),owner.dp(34),paint);
                paint.setColor(Color.WHITE);c.drawText(banner,getWidth()/2f,owner.dp(22),paint);
            }
            if(mouseMode&&control){
                c.save();c.translate(dest.left+cursorX*dest.width(),dest.top+cursorY*dest.height());
                pointer.setStyle(Paint.Style.FILL);pointer.setColor(Color.WHITE);c.drawPath(arrow,pointer);
                pointer.setStyle(Paint.Style.STROKE);pointer.setStrokeWidth(owner.dp(1));pointer.setColor(Color.BLACK);c.drawPath(arrow,pointer);
                c.restore();
            }
        }
        float clamp(float n){return Math.max(0,Math.min(1,n));}
        /** Con zoom, la vista sigue al puntero cuando se acerca al borde. */
        void follow(){
            float m=owner.dp(48),sx=dest.left+cursorX*dest.width(),sy=dest.top+cursorY*dest.height();
            if(sx<m)panX+=m-sx;else if(sx>getWidth()-m)panX-=sx-(getWidth()-m);
            if(sy<m)panY+=m-sy;else if(sy>getHeight()-m)panY-=sy-(getHeight()-m);
        }
        void setMouseMode(boolean on){mouseMode=on;invalidate();}
        @Override public boolean onTouchEvent(MotionEvent e){
            if(!hasImage||dest.isEmpty())return false;
            float x=e.getX(),y=e.getY();
            int action=e.getActionMasked(),n=e.getPointerCount();
            if(action==MotionEvent.ACTION_DOWN){multi=false;maxPointers=1;downAt=e.getEventTime();}
            maxPointers=Math.max(maxPointers,n);
            if(n>=3){
                // Tres dedos: rueda del mouse (arriba/abajo).
                removeCallbacks(hold);
                if(dragging){input(Wire.button(false,false));dragging=false;}
                float cy=(e.getY(0)+e.getY(1)+e.getY(2))/3;
                if(action==MotionEvent.ACTION_MOVE&&multi&&control){
                    wheel+=cy-focusY;float step=owner.dp(18);
                    while(Math.abs(wheel)>=step){input(Wire.wheel(wheel>0?120:-120));wheel-=Math.signum(wheel)*step;}
                }else wheel=0;
                multi=true;focusY=cy;return true;
            }
            if(n==2){
                removeCallbacks(hold);
                if(dragging){input(Wire.button(false,false));dragging=false;}
                float cx=(x+e.getX(1))/2,cy=(y+e.getY(1))/2;
                float dist=(float)Math.hypot(x-e.getX(1),y-e.getY(1));
                if(!multi||action==MotionEvent.ACTION_POINTER_DOWN){startSpan=dist;startCX=cx;startCY=cy;}
                if(multi&&action==MotionEvent.ACTION_MOVE&&span>1){
                    float next=Math.max(1,Math.min(5,zoom*dist/span));
                    panX=cx-getWidth()/2f+(panX+getWidth()/2f-focusX)*next/zoom;
                    panY=cy-getHeight()/2f+(panY+getHeight()/2f-focusY)*next/zoom;
                    zoom=next;invalidate();
                }
                if(action==MotionEvent.ACTION_POINTER_UP&&maxPointers==2&&control&&e.getEventTime()-downAt<300
                    &&Math.abs(dist-startSpan)<owner.dp(20)&&Math.hypot(cx-startCX,cy-startCY)<owner.dp(12)){
                    // Toque con dos dedos = clic derecho.
                    if(!mouseMode)input(Wire.move(clamp((cx-dest.left)/dest.width()),clamp((cy-dest.top)/dest.height())));
                    click(true);
                }
                multi=true;span=dist;focusX=cx;focusY=cy;return true;
            }
            if(multi||!control)return true;
            return mouseMode?mouse(e,action,x,y):touch(action,x,y);
        }
        boolean mouse(MotionEvent e,int action,float x,float y){
            if(action==MotionEvent.ACTION_DOWN){
                moved=dragging=false;downX=lastX=x;downY=lastY=y;
                doubleTap=e.getEventTime()-lastTapAt<300;
                if(!doubleTap)postDelayed(hold,600);
                return true;
            }
            if(action==MotionEvent.ACTION_MOVE){
                if(!moved&&Math.hypot(x-downX,y-downY)>owner.dp(6)){
                    removeCallbacks(hold);moved=true;
                    if(doubleTap){input(Wire.button(false,true));dragging=true;}
                }
                if(moved){
                    cursorX=clamp(cursorX+(x-lastX)/dest.width());cursorY=clamp(cursorY+(y-lastY)/dest.height());
                    input(Wire.move(cursorX,cursorY));follow();invalidate();
                }
                lastX=x;lastY=y;return true;
            }
            if(action==MotionEvent.ACTION_UP||action==MotionEvent.ACTION_CANCEL){
                removeCallbacks(hold);
                if(dragging)input(Wire.button(false,false));
                else if(!moved&&action==MotionEvent.ACTION_UP){
                    input(Wire.move(cursorX,cursorY));click(false);
                    lastTapAt=doubleTap?0:e.getEventTime();
                    return true;
                }
                dragging=false;lastTapAt=0;
            }
            return true;
        }
        boolean touch(int action,float x,float y){
            if(action==MotionEvent.ACTION_DOWN){
                if(!dest.contains(x,y)){multi=true;return true;}
                moved=dragging=false;downX=x;downY=y;postDelayed(hold,600);
            }
            if(action==MotionEvent.ACTION_MOVE&&!moved&&Math.hypot(x-downX,y-downY)>owner.dp(6)){
                removeCallbacks(hold);dragging=moved=true;input(Wire.button(false,true));
            }
            if(action!=MotionEvent.ACTION_CANCEL){
                cursorX=clamp((x-dest.left)/dest.width());cursorY=clamp((y-dest.top)/dest.height());
                input(Wire.move(cursorX,cursorY));
            }
            if(action==MotionEvent.ACTION_UP||action==MotionEvent.ACTION_CANCEL){
                removeCallbacks(hold);
                if(!moved&&action==MotionEvent.ACTION_UP)click(false);
                if(dragging)input(Wire.button(false,false));
            }
            return true;
        }
    }
}
