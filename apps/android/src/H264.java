package ar.com.dolan.agentdesk.preview;

import android.graphics.SurfaceTexture;
import android.media.MediaCodec;
import android.media.MediaFormat;
import android.os.Build;
import android.view.TextureView;
import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;

/**
 * Video H.264 (Annex B) del equipo remoto, decodificado por hardware (MediaCodec) directo a una
 * TextureView. Pesa mucho menos que los mosaicos JPEG/LZ4: más fluido y menos datos móviles.
 * Si se pierde un cuadro, se descartan los siguientes hasta el próximo cuadro clave (IDR), igual
 * que el visor de escritorio, así nunca se ven manchas grises.
 */
final class H264 implements TextureView.SurfaceTextureListener {
    final TextureView view;
    private final Runnable firstFrame;
    private volatile android.view.Surface out;
    private MediaCodec codec;
    private final MediaCodec.BufferInfo info=new MediaCodec.BufferInfo();
    private int w,h;
    private long lastSeq;
    private boolean waitingIdr=true,shown;

    H264(android.content.Context c,Runnable onFirstFrame){
        view=new TextureView(c);view.setSurfaceTextureListener(this);firstFrame=onFirstFrame;
    }
    @Override public void onSurfaceTextureAvailable(SurfaceTexture t,int a,int b){out=new android.view.Surface(t);}
    @Override public void onSurfaceTextureSizeChanged(SurfaceTexture t,int a,int b){}
    @Override public void onSurfaceTextureUpdated(SurfaceTexture t){}
    @Override public boolean onSurfaceTextureDestroyed(SurfaceTexture t){
        synchronized(this){release();}
        android.view.Surface s=out;out=null;
        if(s!=null)s.release();
        return true;
    }

    /** Después de reconectar: el host arranca la numeración de nuevo y manda un cuadro clave. */
    synchronized void reset(){release();lastSeq=0;}

    synchronized void release(){
        if(codec!=null){
            try{codec.stop();}catch(Exception ignored){}
            try{codec.release();}catch(Exception ignored){}
        }
        codec=null;waitingIdr=true;w=h=0;
    }

    /**
     * Decodifica un cuadro. Devuelve true si hace falta pedir un cuadro clave al host.
     * Una excepción significa que este teléfono no puede: el visor vuelve a los mosaicos.
     */
    synchronized boolean decode(long seq,int fw,int fh,byte[] data,int off,int len)throws Exception{
        if(lastSeq>0&&seq+1000<lastSeq)lastSeq=0; // el host reinició la captura
        if(lastSeq>0&&seq<=lastSeq)return false;   // duplicado o fuera de orden
        boolean gap=lastSeq>0&&seq!=lastSeq+1;
        lastSeq=seq;
        boolean idr=has(data,off,len,5);
        if(out==null){waitingIdr=true;return true;}
        if(codec==null||fw!=w||fh!=h){
            if(!idr){waitingIdr=true;return true;}
            configure(fw,fh,data,off,len);
        }else if(!idr&&(gap||waitingIdr)){waitingIdr=true;return true;}
        int index=codec.dequeueInputBuffer(20000);
        if(index<0){waitingIdr=true;return true;} // decodificador atrasado: se descarta hasta el próximo IDR
        ByteBuffer in=codec.getInputBuffer(index);
        if(in==null||in.capacity()<len)throw new IllegalStateException("buffer");
        in.clear();in.put(data,off,len);
        codec.queueInputBuffer(index,0,len,seq*1000,idr?MediaCodec.BUFFER_FLAG_KEY_FRAME:0);
        waitingIdr=false;
        drain();
        return false;
    }

    private void drain(){
        while(true){
            int index=codec.dequeueOutputBuffer(info,0);
            if(index>=0){
                codec.releaseOutputBuffer(index,true);
                if(!shown){shown=true;view.post(firstFrame);}
            }else if(index==MediaCodec.INFO_TRY_AGAIN_LATER)return;
        }
    }

    private void configure(int fw,int fh,byte[] data,int off,int len)throws Exception{
        release();
        byte[] sps=nal(data,off,len,7),pps=nal(data,off,len,8);
        if(sps==null||pps==null)throw new IllegalStateException("IDR sin SPS/PPS");
        MediaFormat f=MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC,fw,fh);
        f.setByteBuffer("csd-0",ByteBuffer.wrap(sps));
        f.setByteBuffer("csd-1",ByteBuffer.wrap(pps));
        f.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE,Math.max(fw*fh*3/2,1<<20));
        if(Build.VERSION.SDK_INT>=30)f.setInteger(MediaFormat.KEY_LOW_LATENCY,1);
        MediaCodec c=MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC);
        try{c.configure(f,out,null,0);c.start();}
        catch(Exception e){c.release();throw e;}
        codec=c;w=fw;h=fh;
    }

    /** Recorre las unidades NAL (códigos de inicio 00 00 01 / 00 00 00 01). */
    private static int next(byte[] d,int from,int end){
        for(int i=from;i+2<end;i++)if(d[i]==0&&d[i+1]==0&&d[i+2]==1)return i+3;
        return -1;
    }
    static boolean has(byte[] d,int off,int len,int type){
        for(int p=next(d,off,off+len);p>=0&&p<off+len;p=next(d,p,off+len))if((d[p]&0x1f)==type)return true;
        return false;
    }
    /** La NAL del tipo pedido con su código de inicio de 4 bytes (formato de csd-0/csd-1). */
    static byte[] nal(byte[] d,int off,int len,int type){
        int end=off+len;
        for(int p=next(d,off,end);p>=0&&p<end;){
            int q=next(d,p,end);
            if((d[p]&0x1f)==type){
                int stop=q<0?end:q-3;
                while(stop>p&&d[stop-1]==0)stop--; // ceros del siguiente código de inicio largo
                ByteArrayOutputStream o=new ByteArrayOutputStream();
                o.write(0);o.write(0);o.write(0);o.write(1);o.write(d,p,stop-p);
                return o.toByteArray();
            }
            p=q;
        }
        return null;
    }
}
