package ar.com.dolan.agentdesk.preview;

import android.app.AlertDialog;
import android.content.*;
import android.media.projection.MediaProjectionManager;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;
import android.widget.*;

/** Pantalla "Compartir esta pantalla": ID, contraseña, estado del control y el pedido de conexión. */
final class HostPage implements HostService.Listener {
    static final int CAPTURE=52;
    final Main m;
    private HostService.Pending asked;
    private AlertDialog dialog;
    private final long openedAt;

    private HostPage(Main main,boolean starting){m=main;openedAt=starting?android.os.SystemClock.elapsedRealtime():0;}

    /** Abre la pantalla y, si no estaba, arranca el servicio. */
    static void open(Main m){open(m,true);}
    /** `start` false: solo muestra el estado (QuickSupport después de «Dejar de compartir»). */
    static void open(Main m,boolean start){
        if(start){
            if(Build.VERSION.SDK_INT>=33&&m.checkSelfPermission("android.permission.POST_NOTIFICATIONS")!=android.content.pm.PackageManager.PERMISSION_GRANTED)
                m.requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"},53);
            HostService s=HostService.running;
            if(s==null||!m.base.equals(s.base))HostService.start(m,m.base);
        }
        HostPage p=new HostPage(m,start&&HostService.running==null);
        m.initPage();
        m.hostPage=p;
        HostService.listener=p;
        p.render();
    }
    boolean visible(){return m.hostPage==this&&!m.isDestroyed();}
    @Override public void hostChanged(){if(visible())render();}

    static String spaced(String code){
        String c=code.replaceAll("\\s","");
        StringBuilder b=new StringBuilder();
        for(int i=0;i<c.length();i++){if(i>0&&i%3==0)b.append(' ');b.append(c.charAt(i));}
        return b.toString();
    }

    void render(){
        HostService s=HostService.running;
        LinearLayout body=m.body;
        body.removeAllViews();
        LinearLayout top=m.add(body,m.box(true),0);
        m.add(top,m.text("Compartir esta pantalla",22,Main.INK,true),1);
        if(!m.quickSupport())m.add(top,m.button("Volver",false,this::back),0);
        m.add(body,m.text(m.appName()+" · v"+Updater.installed(m),12,Main.MUTED,false),0);
        m.gap(body,12);
        if(s==null&&android.os.SystemClock.elapsedRealtime()-openedAt<4000){
            m.add(body,m.text("Iniciando…",16,Main.MUTED,false),0);
            body.postDelayed(()->{if(visible())render();},400);
            return;
        }
        if(s==null){
            m.add(body,m.text("No se está compartiendo la pantalla.",16,Main.MUTED,false),0);
            m.gap(body,16);m.add(body,m.button("Empezar a compartir",true,()->open(m)),0);
            return;
        }
        boolean live=s.session!=null;
        if(live){
            m.add(body,m.text("● Compartiendo con "+s.sessionWith,18,Main.GREEN,true),0);
            m.gap(body,6);
            m.add(body,m.text("Ve tu pantalla"+(HostInput.enabled()?" y puede tocarla y escribir.":"."),15,Main.MUTED,false),0);
            m.gap(body,16);m.add(body,m.button("Terminar la sesión",true,s::endSession),0);
        }else{
            m.add(body,m.text("Pasale estos datos a quien te va a ayudar desde AgentDesk en su PC.",15,Main.MUTED,false),0);
            m.gap(body,14);
            LinearLayout card=m.add(body,m.box(false),0);card.setBackground(m.shape(Main.WHITE,18));
            card.setPadding(m.dp(16),m.dp(14),m.dp(16),m.dp(14));
            m.add(card,m.text("ID",12,Main.MUTED,true),0);
            TextView id=m.add(card,m.text(s.code.isEmpty()?"…":spaced(s.code),32,Main.INK,true),0);
            id.setTextIsSelectable(true);
            m.gap(card,10);
            m.add(card,m.text("CONTRASEÑA (cambia después de cada sesión)",12,Main.MUTED,true),0);
            LinearLayout pw=m.add(card,m.box(true),0);
            TextView pass=m.add(pw,m.text(s.password.isEmpty()?"…":s.password,26,Main.INK,true),1);
            pass.setTypeface(android.graphics.Typeface.MONOSPACE);
            m.add(pw,m.button("Copiar",false,()->{
                ((ClipboardManager)m.getSystemService(Context.CLIPBOARD_SERVICE)).setPrimaryClip(
                    ClipData.newPlainText("AgentDesk","ID "+spaced(s.code)+" · contraseña "+s.password));
                Toast.makeText(m,"ID y contraseña copiados",Toast.LENGTH_SHORT).show();
            }),0);
            m.gap(body,8);
            m.add(body,m.text((s.online?"● ":"○ ")+s.status,13,s.online?Main.GREEN:Main.MUTED,false),0);
        }
        m.gap(body,22);
        m.add(body,m.text("CONTROL REMOTO",12,Main.MUTED,true),0);m.gap(body,6);
        if(!HostInput.declared(m)){
            m.add(body,m.text("Solo ver: el técnico ve tu pantalla y te guía, pero no puede tocar ni escribir.",15,Main.MUTED,false),0);
        }else if(HostInput.enabled()){
            m.add(body,m.text("✓ Activado: el técnico puede tocar, deslizar, volver atrás y escribir.",15,Main.GREEN,false),0);
        }else{
            m.add(body,m.text("Sin esto el técnico solo ve la pantalla. Android pide activarlo a mano una vez: "+
                "Ajustes › Accesibilidad › Apps instaladas › «AgentDesk · control» › Activar.",15,Main.MUTED,false),0);
            m.gap(body,10);m.add(body,m.button("Activar control remoto",false,this::accessibility),0);
            if(Build.VERSION.SDK_INT>=33){
                m.gap(body,8);
                m.add(body,m.text("Si aparece gris («configuración restringida»): Información de la app › menú ⋮ › "+
                    "Permitir configuración restringida, y volvé a intentar.",13,Main.MUTED,false),0);
                m.gap(body,6);m.add(body,m.button("Abrir información de la app",false,this::appInfo),0);
            }
        }
        if(!live){
            m.gap(body,22);
            m.add(body,m.text("Al conectarse te vamos a preguntar si aceptás, y Android te pide permiso para compartir la pantalla. "+
                "Podés cortar cuando quieras desde la notificación.",13,Main.MUTED,false),0);
            m.gap(body,14);
            m.add(body,m.button("Dejar de compartir",false,()->{HostService.stop(m);m.home();}),0);
        }
        HostService.Pending p=s.pending;
        if(p!=null&&p!=asked)askConsent(s,p);
        if(p==null&&dialog!=null){dialog.dismiss();dialog=null;}
    }

    /** Primero nuestro aviso (quién y qué pide), después el permiso de captura de Android. */
    private void askConsent(HostService s,HostService.Pending p){
        asked=p;
        if(dialog!=null)dialog.dismiss();
        TextView msg=m.text(p.technician+" quiere "+(p.control&&HostInput.declared(m)?"ver y controlar":"ver")+" este teléfono.\n\n"+
            "Aceptá solo si esperabas esta ayuda. Después Android te pide confirmar que compartís la pantalla"+
            (Build.VERSION.SDK_INT>=34?" (elegí «Pantalla completa»).":"."),15,Main.INK,false);
        msg.setPadding(m.dp(22),m.dp(14),m.dp(22),0);
        dialog=new AlertDialog.Builder(m).setTitle("Pedido de conexión").setView(msg).setCancelable(false)
            .setNegativeButton("Rechazar",(a,i)->{dialog=null;s.reject();})
            .setPositiveButton("Aceptar",(a,i)->{
                dialog=null;
                try{
                    MediaProjectionManager mpm=m.getSystemService(MediaProjectionManager.class);
                    m.startActivityForResult(mpm.createScreenCaptureIntent(),CAPTURE);
                }catch(RuntimeException e){s.reject();}
            }).create();
        dialog.show();
    }
    /** Resultado del permiso de captura (Main.onActivityResult). */
    static void captured(int result,Intent data){
        HostService s=HostService.running;
        if(s==null)return;
        if(result==android.app.Activity.RESULT_OK&&data!=null)s.accept(result,data);
        else s.reject();
    }
    private void accessibility(){
        try{m.startActivity(new Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS));}
        catch(RuntimeException e){m.notifyUser("Abrí Ajustes › Accesibilidad y activá «AgentDesk · control».");}
    }
    private void appInfo(){
        try{m.startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,Uri.fromParts("package",m.getPackageName(),null)));}
        catch(RuntimeException ignored){}
    }
    void back(){
        if(dialog!=null){dialog.dismiss();dialog=null;}
        if(HostService.listener==this)HostService.listener=null;
        m.hostPage=null;
        m.home();
    }
}
