package ar.com.dolan.agentdesk.preview;

import android.app.AlertDialog;
import android.util.Base64;
import android.webkit.*;
import android.widget.*;
import android.view.inputmethod.InputMethodManager;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicBoolean;
import okhttp3.Request;

final class TerminalPage {
    final Main owner;
    final WebView web;
    final TextView status;
    final SshLink link;
    final ExecutorService writer=Executors.newSingleThreadExecutor();
    final AtomicBoolean started=new AtomicBoolean(),accepted=new AtomicBoolean();
    final CountDownLatch decision=new CountDownLatch(1);
    final String key;
    volatile boolean closed;
    AlertDialog prompt;
    TerminalPage(Main m,String name,String identity,Request request,String username,String password){
        owner=m;key=identity;
        web=new WebView(m);
        link=new SshLink(m.http,request);
        m.root.removeAllViews();
        LinearLayout bar=m.add(m.root,m.box(true),0);
        status=m.add(bar,m.text("  SSH · "+name,14,Main.INK,true),1);status.setMaxLines(2);
        m.add(bar,m.button("Teclado",false,()->{
            web.requestFocus();web.evaluateJavascript("term.focus()",null);
            ((InputMethodManager)m.getSystemService(Main.INPUT_METHOD_SERVICE)).showSoftInput(web,0);
        }),0);
        m.add(bar,m.button("Salir",true,()->m.leave("Terminal cerrada.")),0);
        m.add(m.root,web,1);
        web.setBackgroundColor(0xff101827);
        WebSettings settings=web.getSettings();
        settings.setAllowFileAccess(false);settings.setAllowContentAccess(false);
        settings.setBlockNetworkLoads(true);settings.setJavaScriptEnabled(true);
        settings.setTextZoom(100);
        web.setWebViewClient(new WebViewClient(){
            @Override public boolean shouldOverrideUrlLoading(WebView v,WebResourceRequest req){return true;}
        });
        web.addJavascriptInterface(new Object(){
            @JavascriptInterface public void ready(){
                if(closed||!started.compareAndSet(false,true))return;
                new Thread(()->{
                    try{
                        link.run(username,password,TerminalPage.this::trust,TerminalPage.this::output);
                        finish("Terminal cerrada.");
                    }catch(Exception e){finish(link.stage+".");}
                },"agentdesk-ssh").start();
            }
            @JavascriptInterface public void input(String data){
                if(!closed&&data.length()<8192)queue(()->{
                    try{link.write(Base64.decode(data,Base64.NO_WRAP));}
                    catch(Exception e){finish("No se pudo escribir en la terminal.");}
                });
            }
            @JavascriptInterface public void resize(int cols,int rows){
                queue(()->link.size(cols,rows));
            }
        },"Bridge");
        web.loadUrl("file:///android_asset/terminal.html");
        web.postDelayed(()->{if(!started.get())finish("Actualizá Android System WebView para abrir la terminal.");},12000);
    }
    void queue(Runnable job){
        if(!closed)try{writer.execute(job);}catch(RejectedExecutionException ignored){}
    }
    boolean trust(String fp){
        String old=owner.prefs.getString(key,null);
        if(old!=null)return old.equals(fp);
        owner.runOnUiThread(()->{
            if(closed)return;
            prompt=new AlertDialog.Builder(owner).setTitle("Verificar servidor SSH")
                .setMessage("Compará esta huella con la del servidor antes de aceptar.\n\n"+fp)
                .setPositiveButton("Confiar",(d,i)->{accepted.set(true);decision.countDown();})
                .setNegativeButton("Cancelar",null).setOnDismissListener(d->decision.countDown()).show();
        });
        try{
            if(!decision.await(60,TimeUnit.SECONDS)||closed||!accepted.get())return false;
            owner.prefs.edit().putString(key,fp).apply();return true;
        }catch(InterruptedException e){Thread.currentThread().interrupt();return false;}
    }
    void output(byte[] buf,int n)throws Exception{
        String value=Base64.encodeToString(buf,0,n,Base64.NO_WRAP);
        CountDownLatch rendered=new CountDownLatch(1);
        owner.runOnUiThread(()->{
            if(closed){rendered.countDown();return;}
            web.evaluateJavascript("receive('"+value+"')",x->rendered.countDown());
        });
        if(!rendered.await(20,TimeUnit.SECONDS))throw new TimeoutException();
    }
    void finish(String reason){owner.runOnUiThread(()->{if(owner.terminal==this)owner.leave(reason);});}
    void close(){
        closed=true;decision.countDown();if(prompt!=null)prompt.dismiss();
        writer.shutdownNow();new Thread(link::close,"agentdesk-close").start();
        web.removeJavascriptInterface("Bridge");owner.root.removeView(web);web.destroy();
    }
}
