package ar.com.dolan.agentdesk.preview;

import android.app.AlertDialog;
import android.content.ContentValues;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import android.widget.TextView;
import java.io.*;
import java.nio.ByteBuffer;
import java.util.*;
import java.util.function.Consumer;

/**
 * Archivos con el equipo remoto (explorador v1 del protocolo, el mismo del escritorio):
 * recorrer carpetas, bajar un archivo al celular (Descargas/AgentDesk) y subir uno del celular.
 * Solo se aceptan los archivos que pidió el técnico; lo demás se rechaza.
 */
final class Files {
    private final Main owner;
    private final Remote remote;
    volatile boolean ready;
    private long nextReq=1;
    private final Map<Long,Consumer<Wire.FsReply>> waiting=new HashMap<>();
    // Bajada en curso (una por vez).
    private UUID downJob;
    private OutputStream file;
    private Uri fileUri;
    private File fileOld;
    private String fileName="",savedName="";
    private long total,done;
    private int saved;
    // Subida en curso.
    private volatile UUID upJob;
    private volatile boolean upCancel;
    private AlertDialog progress;
    private TextView progressText;

    Files(Main m,Remote r){owner=m;remote=r;}

    // ------------------------------------------------------------ interfaz
    void open(){
        if(!ready){owner.notifyUser("Este equipo no ofrece sus archivos. Actualizá AgentDesk en el equipo remoto y conectate con control.");return;}
        if(downJob!=null||upJob!=null){owner.notifyUser("Esperá a que termine la copia en curso.");return;}
        request(Wire.fsDrives(nextReq),this::showList);
    }
    private synchronized void request(byte[] msgWithReq,Consumer<Wire.FsReply> then){
        waiting.put(nextReq++,then);
        remote.send(msgWithReq);
    }
    private void list(String path){
        long id;synchronized(this){id=nextReq;}
        request(Wire.fsList(id,path),this::showList);
    }
    private void showList(Wire.FsReply r){
        if(r.error!=null){owner.notifyUser(r.error);return;}
        List<Wire.Entry> items=new ArrayList<>(r.entries);
        List<String> labels=new ArrayList<>();
        List<Runnable> actions=new ArrayList<>();
        if(r.path==null){
            for(Wire.Entry e:items){labels.add("💽  "+e.name);actions.add(()->list(e.path));}
        }else{
            String here=r.path;
            labels.add("⬆  Subir un archivo del celular acá");actions.add(()->owner.pickFile(uri->upload(here,uri)));
            labels.add("↩  Carpeta anterior");actions.add(()->{String up=parent(here);if(up==null)open();else list(up);});
            items.sort((a,b)->a.dir!=b.dir?(a.dir?-1:1):a.name.compareToIgnoreCase(b.name));
            for(Wire.Entry e:items){
                String full=join(here,e.name);
                if(e.dir){labels.add("📁  "+e.name);actions.add(()->list(full));}
                else{labels.add("📄  "+e.name+"   ·   "+size(e.size));actions.add(()->confirmDownload(full,e.name,e.size));}
            }
        }
        if(!owner.foreground||owner.remote!=remote)return;
        new AlertDialog.Builder(owner).setTitle(r.path==null?"Archivos del equipo":r.path)
            .setItems(labels.toArray(new String[0]),(d,i)->actions.get(i).run())
            .setNegativeButton("Cerrar",null).show();
    }
    private void confirmDownload(String path,String name,long size){
        new AlertDialog.Builder(owner).setTitle("Bajar al celular").setMessage(name+"\n"+size(size)+"\n\nSe guarda en Descargas/AgentDesk.")
            .setNegativeButton("Cancelar",null).setPositiveButton("Bajar",(d,i)->download(path,name)).show();
    }
    private void showProgress(String title,Runnable cancel){
        progressText=owner.text("",15,Main.INK,false);
        progressText.setPadding(owner.dp(22),owner.dp(14),owner.dp(22),owner.dp(6));
        progress=new AlertDialog.Builder(owner).setTitle(title).setView(progressText).setCancelable(false)
            .setNegativeButton("Cancelar",(d,i)->cancel.run()).show();
    }
    private void setProgress(String name,long n,long of){
        owner.runOnUiThread(()->{
            if(progressText!=null)progressText.setText(name+"\n"+size(n)+" de "+size(of)+(of>0?"   ·   "+(n*100/of)+" %":""));
        });
    }
    private void endProgress(String message){
        owner.runOnUiThread(()->{
            if(progress!=null)try{progress.dismiss();}catch(Exception ignored){}
            progress=null;progressText=null;
            if(message!=null)owner.notifyUser(message);
        });
    }

    // ------------------------------------------------------------ bajar
    private void download(String path,String name){
        UUID job=UUID.randomUUID();
        synchronized(this){downJob=job;saved=0;total=done=0;fileName=name;}
        showProgress("Bajando "+name,()->{remote.send(Wire.fsJobResult(job,false,"Cancelado"));abortDown(null);});
        long id;synchronized(this){id=nextReq;}
        request(Wire.fsGet(id,job,path),r->{if(r.error!=null)abortDown(r.error);});
    }
    private synchronized void closeFile(boolean keep){
        if(file==null)return;
        try{file.close();}catch(IOException ignored){}
        file=null;
        if(Build.VERSION.SDK_INT>=29&&fileUri!=null){
            if(keep){
                ContentValues v=new ContentValues();v.put(MediaStore.MediaColumns.IS_PENDING,0);
                owner.getContentResolver().update(fileUri,v,null,null);
            }else owner.getContentResolver().delete(fileUri,null,null);
        }else if(!keep&&fileOld!=null)fileOld.delete();
        if(keep){saved++;savedName=fileName;}
        fileUri=null;fileOld=null;
    }
    private synchronized void openFile(String name)throws IOException{
        closeFile(true);
        fileName=name;
        if(Build.VERSION.SDK_INT>=29){
            ContentValues v=new ContentValues();
            v.put(MediaStore.MediaColumns.DISPLAY_NAME,name);
            v.put(MediaStore.MediaColumns.RELATIVE_PATH,Environment.DIRECTORY_DOWNLOADS+"/AgentDesk");
            v.put(MediaStore.MediaColumns.IS_PENDING,1);
            fileUri=owner.getContentResolver().insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI,v);
            if(fileUri==null)throw new IOException("No se pudo crear el archivo en Descargas.");
            file=owner.getContentResolver().openOutputStream(fileUri);
        }else{
            File dir=new File(owner.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS),"AgentDesk");
            if(!dir.isDirectory()&&!dir.mkdirs())throw new IOException("No se pudo crear la carpeta de descargas.");
            fileOld=new File(dir,name);
            file=new FileOutputStream(fileOld);
        }
        if(file==null)throw new IOException("No se pudo escribir en Descargas.");
    }
    private synchronized void abortDown(String message){
        closeFile(false);
        downJob=null;
        endProgress(message);
    }

    // ------------------------------------------------------------ subir
    private void upload(String dir,Uri uri){
        String name="archivo";long length=-1;
        try(Cursor c=owner.getContentResolver().query(uri,null,null,null,null)){
            if(c!=null&&c.moveToFirst()){
                int n=c.getColumnIndex(OpenableColumns.DISPLAY_NAME),s=c.getColumnIndex(OpenableColumns.SIZE);
                if(n>=0&&!c.isNull(n))name=c.getString(n).replaceAll("[\\\\/:*?\"<>|]","_");
                if(s>=0&&!c.isNull(s))length=c.getLong(s);
            }
        }catch(Exception ignored){}
        if(length<0){owner.notifyUser("No se pudo leer el tamaño del archivo.");return;}
        UUID job=UUID.randomUUID();upJob=job;upCancel=false;
        String fname=name;long size=length;
        showProgress("Subiendo "+name,()->upCancel=true);
        new Thread(()->{
            try(InputStream in=owner.getContentResolver().openInputStream(uri)){
                if(in==null)throw new IOException();
                remote.send(Wire.fsJobStart(job,dir,size));
                remote.send(Wire.fsItem(job,fname,size,System.currentTimeMillis()));
                byte[] buf=new byte[48*1024];long sent=0;int n;
                while(sent<size&&(n=in.read(buf,0,(int)Math.min(buf.length,size-sent)))>0){
                    if(upCancel||remote.closed){remote.send(Wire.fsJobEnd(job,false,"Cancelado"));upJob=null;endProgress(null);return;}
                    while(remote.queued()>(1<<20)&&!remote.closed)Thread.sleep(15);
                    remote.send(Wire.fsData(job,buf,n));
                    sent+=n;setProgress(fname,sent,size);
                }
                if(sent!=size)throw new IOException();
                remote.send(Wire.fsJobEnd(job,true,""));
                setProgress(fname+"\nEsperando confirmación del equipo…",sent,size);
            }catch(Exception e){
                remote.send(Wire.fsJobEnd(job,false,"No se pudo leer el archivo"));
                upJob=null;endProgress("No se pudo leer el archivo del celular.");
            }
        },"agentdesk-subida").start();
    }

    // ------------------------------------------------------------ mensajes del equipo
    /** Mensajes 34..44 del protocolo (después del índice de variante). Corre en el hilo del socket. */
    void handle(int cmd,ByteBuffer b){
        try{
            switch(cmd){
                case 34: ready=true;break;
                case 36:{
                    Wire.FsReply r=Wire.fsReply(b);
                    Consumer<Wire.FsReply> then;
                    synchronized(this){then=waiting.remove(r.req);}
                    if(then!=null)owner.runOnUiThread(()->then.accept(r));
                    break;
                }
                case 37: case 44:{
                    UUID job=Wire.uuid(b);
                    if(b.getInt()==0)Wire.str(b);
                    b.getInt();long bytes=b.getLong();
                    synchronized(this){
                        if(cmd==37&&job.equals(downJob)){total=bytes;done=0;}
                        else remote.send(Wire.fsJobResult(job,false,"Transferencia rechazada"));
                    }
                    break;
                }
                case 38:{
                    UUID job=Wire.uuid(b);String rel=Wire.str(b);b.getLong();boolean dir=b.get()!=0;
                    synchronized(this){
                        if(!job.equals(downJob))break;
                        if(dir)closeFile(true);
                        else{
                            String base=rel.replace('\\','/');base=base.substring(base.lastIndexOf('/')+1);
                            if(base.isEmpty()||base.equals("..")||base.equals("."))throw new IOException("nombre inválido");
                            openFile(base);
                        }
                    }
                    break;
                }
                case 39:{
                    UUID job=Wire.uuid(b);int n=Wire.count(b,b.remaining());
                    synchronized(this){
                        if(!job.equals(downJob)||file==null)break;
                        file.write(b.array(),b.arrayOffset()+b.position(),n);
                        done+=n;
                    }
                    setProgress(fileName,done,total);
                    break;
                }
                case 40:{
                    UUID job=Wire.uuid(b);boolean ok=b.get()!=0;String msg=Wire.str(b);
                    synchronized(this){
                        if(!job.equals(downJob))break;
                        if(ok){
                            closeFile(true);
                            remote.send(Wire.fsJobResult(job,true,saved+" archivo(s) recibidos"));
                            downJob=null;
                            endProgress(saved==1?"✅ "+savedName+" quedó en Descargas/AgentDesk.":"✅ "+saved+" archivos en Descargas/AgentDesk.");
                        }else abortDown(msg.isEmpty()?"El equipo canceló la copia.":msg);
                    }
                    break;
                }
                case 41:{
                    UUID job=Wire.uuid(b);boolean ok=b.get()!=0;String msg=Wire.str(b);
                    if(job.equals(upJob)){upJob=null;endProgress(ok?"✅ Archivo subido al equipo.":"No se pudo subir: "+msg);}
                    break;
                }
                default: break;
            }
        }catch(Exception e){
            UUID job;synchronized(this){job=downJob;}
            if(job!=null){remote.send(Wire.fsJobResult(job,false,"Error en el celular"));abortDown("No se pudo guardar el archivo en el celular.");}
        }
    }
    void close(){
        upCancel=true;
        synchronized(this){if(downJob!=null){closeFile(false);downJob=null;}}
        endProgress(null);
    }

    // ------------------------------------------------------------ rutas
    static String sep(String path){return path.indexOf('\\')>=0||path.matches("^[A-Za-z]:.*")?"\\":"/";}
    static String join(String dir,String name){String s=sep(dir);return dir.endsWith(s)?dir+name:dir+s+name;}
    /** Carpeta de arriba; null = ya es la raíz de una unidad (se vuelve a la lista de unidades). */
    static String parent(String path){
        String s=sep(path);
        if(path.equals("/"))return null;
        String p=path.endsWith(s)&&path.length()>1?path.substring(0,path.length()-1):path;
        int i=p.lastIndexOf(s);
        if(i<0||p.matches("^[A-Za-z]:$")||p.equals(""))return null;
        String up=p.substring(0,i+1);
        if(up.matches("^[A-Za-z]:\\\\$")||up.equals("/"))return up;
        return up.length()>1?up.substring(0,up.length()-1):up;
    }
    static String size(long n){
        if(n<1024)return n+" B";
        if(n<1<<20)return String.format(Locale.ROOT,"%.1f KB",n/1024.0);
        if(n<1L<<30)return String.format(Locale.ROOT,"%.1f MB",n/1048576.0);
        return String.format(Locale.ROOT,"%.2f GB",n/1073741824.0);
    }
}
