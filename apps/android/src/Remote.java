package ar.com.dolan.agentdesk.preview;

import android.graphics.*;
import android.os.SystemClock;
import android.view.*;
import java.nio.ByteBuffer;
import java.util.concurrent.atomic.AtomicBoolean;
import okhttp3.*;
import okio.ByteString;

final class Remote extends WebSocketListener {
    final Main owner;
    final String identity;
    final boolean control;
    final Surface screen;
    final Wire wire;
    volatile WebSocket socket;
    volatile boolean ready,closed;
    private final AtomicBoolean redraw=new AtomicBoolean();
    private Bitmap bitmap;
    Remote(Main m,String expected,boolean input)throws Exception {
        owner=m; identity=expected; control=input; wire=new Wire(); screen=new Surface();
    }
    void stop(){
        closed=true;
        if(socket!=null)socket.close(1000,"");
    }
    void finish(String reason){
        if(closed)return;
        stop();
        owner.runOnUiThread(()->{if(owner.remote==this)owner.leave(reason);});
    }
    @Override public void onOpen(WebSocket s,Response r){
        socket=s;
        if(closed){s.cancel();return;}
        try{s.send(ByteString.of(wire.hello()));}
        catch(Exception e){finish("No se pudo iniciar el canal seguro.");}
    }
    @Override public void onClosing(WebSocket s,int code,String reason){finish("Sesión finalizada.");}
    @Override public void onFailure(WebSocket s,Throwable t,Response r){finish("Se cortó el enlace con el servidor. Volvé a conectar.");}
    synchronized void send(byte[] msg){
        if(!ready||closed)return;
        try{if(!socket.send(ByteString.of(wire.seal(msg))))finish("La sesión se cerró.");}
        catch(Exception e){finish("No se pudo enviar el mensaje.");}
    }
    void input(byte[] msg){if(control&&screen.hasImage)send(msg);}
    void press(int key){input(Wire.key(key,true));input(Wire.key(key,false));}
    @Override public void onMessage(WebSocket s,ByteString message){
        if(closed)return;
        try{
            if(!ready){
                s.send(ByteString.of(wire.authenticate(message.toByteArray(),identity)));
                ready=true;
                send(Wire.hybrid());send(Wire.policy());
                send(Wire.packet(2,17,0).array());
                return;
            }
            if(message.size()>32*1024*1024)throw new IllegalArgumentException();
            ByteBuffer buf=wire.open(message.toByteArray());
            int type=buf.getInt();
            if(type==2){
                int cmd=buf.getInt();
                if(cmd==4)finish("El equipo finalizó la conexión.");
                if(cmd==0)send(Wire.packet(2,1,8).putLong(buf.getLong()).array());
                return;
            }
            if(type!=0)return;
            long start=SystemClock.elapsedRealtime(),seq=buf.getLong();
            buf.getLong();
            int w=buf.getInt(),h=buf.getInt(),encoding=buf.getInt();
            if(buf.getLong()!=buf.remaining()||w<=0||h<=0||w>8192||h>8192||(long)w*h>9000000)
                throw new IllegalArgumentException();
            if(encoding==3){send(Wire.ack(seq,0));return;} // previous codec still in flight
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
            if(redraw.compareAndSet(false,true))screen.post(()->{
                redraw.set(false);
                if(!closed){screen.hasImage=true;screen.invalidate();}
            });
            send(Wire.ack(seq,(int)(SystemClock.elapsedRealtime()-start)));
        }catch(Exception e){finish(ready?"No se pudo interpretar la transmisión.":message.size()==96?
            "El equipo no presentó su identidad. Si usa el servicio de Windows, actualizá el equipo remoto a 0.4.0-beta.1.":
            "No se pudo verificar la identidad del equipo. Conexión cancelada.");}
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
    final class Surface extends View {
        final RectF dest=new RectF();
        final Paint paint=new Paint(Paint.FILTER_BITMAP_FLAG);
        boolean hasImage,dragging,moved;
        float downX,downY,zoom=1,panX,panY,span,focusX,focusY;
        boolean multi;
        final Runnable hold=()->{
            if(!moved){input(Wire.button(true,true));input(Wire.button(true,false));moved=true;}
        };
        Surface(){super(owner);paint.setColor(Color.WHITE);paint.setTextAlign(Paint.Align.CENTER);paint.setTextSize(owner.dp(14));}
        @Override protected void onDraw(Canvas c){
            c.drawColor(0xff0e1729);
            synchronized(Remote.this){
                if(!hasImage||bitmap==null){c.drawText("Esperando imagen del equipo…",getWidth()/2f,getHeight()/2f,paint);return;}
                float scale=zoom*Math.min((float)getWidth()/bitmap.getWidth(),(float)getHeight()/bitmap.getHeight());
                float w=scale*bitmap.getWidth(),h=scale*bitmap.getHeight();
                float maxX=Math.max(0,(w-getWidth())/2),maxY=Math.max(0,(h-getHeight())/2);
                panX=Math.max(-maxX,Math.min(maxX,panX));panY=Math.max(-maxY,Math.min(maxY,panY));
                dest.set((getWidth()-w)/2,(getHeight()-h)/2,(getWidth()+w)/2,(getHeight()+h)/2);
                dest.offset(panX,panY);
                c.drawBitmap(bitmap,null,dest,paint);
            }
        }
        float clamp(float n){return Math.max(0,Math.min(1,n));}
        @Override public boolean onTouchEvent(MotionEvent e){
            if(!hasImage||dest.isEmpty())return false;
            float x=e.getX(),y=e.getY();
            int action=e.getActionMasked();
            if(action==MotionEvent.ACTION_DOWN)multi=false;
            if(e.getPointerCount()>=2){
                removeCallbacks(hold);
                if(dragging){input(Wire.button(false,false));dragging=false;}
                float cx=(x+e.getX(1))/2,cy=(y+e.getY(1))/2;
                float dist=(float)Math.hypot(x-e.getX(1),y-e.getY(1));
                if(multi&&action==MotionEvent.ACTION_MOVE&&span>1){
                    float next=Math.max(1,Math.min(5,zoom*dist/span));
                    panX=cx-getWidth()/2f+(panX+getWidth()/2f-focusX)*next/zoom;
                    panY=cy-getHeight()/2f+(panY+getHeight()/2f-focusY)*next/zoom;
                    zoom=next;invalidate();
                }
                multi=true;span=dist;focusX=cx;focusY=cy;return true;
            }
            if(multi||!control)return true;
            if(action==MotionEvent.ACTION_DOWN){
                if(!dest.contains(x,y)){multi=true;return true;}
                moved=dragging=false;downX=x;downY=y;postDelayed(hold,600);
            }
            if(action==MotionEvent.ACTION_MOVE&&!moved&&Math.hypot(x-downX,y-downY)>owner.dp(6)){
                removeCallbacks(hold);dragging=moved=true;input(Wire.button(false,true));
            }
            if(action!=MotionEvent.ACTION_CANCEL)input(Wire.move(clamp((x-dest.left)/dest.width()),clamp((y-dest.top)/dest.height())));
            if(action==MotionEvent.ACTION_UP||action==MotionEvent.ACTION_CANCEL){
                removeCallbacks(hold);
                if(!moved&&action==MotionEvent.ACTION_UP){input(Wire.button(false,true));input(Wire.button(false,false));}
                if(dragging)input(Wire.button(false,false));
            }
            return true;
        }
    }
}
