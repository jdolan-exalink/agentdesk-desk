package ar.com.dolan.agentdesk.preview;

import android.app.AlertDialog;
import android.view.View;
import android.widget.*;
import java.util.UUID;
import org.json.*;

/**
 * Entrar a Windows con el usuario y la contraseña guardados en la cuenta para este equipo.
 *
 * El equipo avisa cuando está en la pantalla de bloqueo o de inicio de sesión y es él quien
 * escribe; acá solo se muestra el botón 🔑. Un toque es un intento: nunca se reintenta solo,
 * porque una contraseña vieja repetida puede bloquear la cuenta de Windows. «Entrar solo al
 * conectar» hace ese único intento al llegar, y el servidor lo pausa hasta saber que salió bien.
 */
final class Logon {
    // El equipo espera hasta 25 s a que Windows abra la sesión; pasado esto, la respuesta se perdió.
    private static final long WAIT_MS=40000;
    private final Main owner;
    private final Remote session;
    private final String host,bearer,path;
    private final LinearLayout row;
    private final TextView enter,edit;
    /** Usuario guardado; null si no hay. La contraseña no se conserva acá. */
    private String saved;
    private String screenUser="";
    private boolean available,waiting,busy;
    /** Entrar solo al conectar: si el servidor conoce la opción, si está elegida y si quedó en pausa. */
    private boolean knowsAuto=true,autoSignIn,autoPaused;
    /** Todavía no se decidió el intento de esta conexión / el intento en curso lo hizo solo. */
    private boolean arriving=true,auto;
    private String screen="";
    /** Se cambió lo guardado mientras se esperaba el resultado del intento anterior. */
    private boolean changed;
    private final Runnable timeout;

    Logon(Main m,Remote s,String host,String bearer,String device,LinearLayout row){
        owner=m;session=s;this.host=host;this.bearer=bearer;this.row=row;
        path="devices/"+UUID.fromString(device)+"/windows-credential";
        enter=m.add(row,m.button("",true,()->{if(saved==null)edit();else signIn(false,false);}),1);
        edit=m.add(row,m.button("✏ Cambiar",false,this::edit),0);edit.setContentDescription("Cambiar el usuario de Windows guardado");
        timeout=()->{if(alive()&&busy){busy=false;render();owner.notifyUser("El equipo no contestó. Mirá la pantalla antes de probar de nuevo.");}};
        render();
        // Con un servidor viejo o sin permiso no se ofrece.
        background(()->{String json=owner.api(host,path,bearer,null);JSONObject c=credential(json);return ()->{stored(c);available=true;arrive();};},e->{});
    }

    private boolean alive(){return !session.closed&&owner.remote==session;}
    private static JSONObject credential(String json)throws JSONException{
        return "null".equals(json.trim())?null:new JSONObject(json);
    }
    private void stored(JSONObject c){
        saved=c==null?null:c.optString("username");
        knowsAuto=c==null||c.has("auto_sign_in");
        autoSignIn=c!=null&&c.optBoolean("auto_sign_in");autoPaused=c!=null&&c.optBoolean("auto_paused");
    }
    /** Al llegar: entra solo si está elegido. Si después bloquean la sesión, ya no. */
    private void arrive(){
        if(!arriving||screen.isEmpty())return;
        if("desktop".equals(screen)){arriving=false;return;}
        if(!available||!waiting)return;
        arriving=false;
        if(saved==null||!autoSignIn)return;
        if(autoPaused)owner.notifyUser("Entrar solo está en pausa: la última vez Windows no abrió la sesión. Entrá con 🔑 o corregí la contraseña.");
        else signIn(false,true);
    }
    /** Windows abrió la sesión o no se escribió nada: la próxima conexión puede volver a entrar sola. */
    private void rearm(){
        background(()->{owner.api(host,path+"/rearm",bearer,new JSONObject());return ()->autoPaused=false;},e->{});
    }
    private interface Failed{void run(String why);}
    private void background(Main.Task task,Failed failed){
        new Thread(()->{
            Runnable done;
            try{done=task.run();}
            catch(Exception e){String why=e instanceof Main.Problem?e.getMessage():"Revisá la conexión y probá de nuevo.";done=()->failed.run(why);}
            Runnable result=done;
            owner.runOnUiThread(()->{if(alive()){result.run();render();}});
        },"agentdesk-logon").start();
    }

    private void render(){
        row.setVisibility(available&&waiting?View.VISIBLE:View.GONE);
        enter.setEnabled(!busy);
        edit.setVisibility(saved==null?View.GONE:View.VISIBLE);
        enter.setText(busy?"Entrando…":saved==null?"🔑 Guardar usuario de Windows":"🔑 Entrar como "+saved);
    }

    /** Mensaje del equipo (en el hilo de la pantalla). */
    void onMessage(String action,String json){
        try{
            JSONObject v=new JSONObject(json);
            if("winlogon-state".equals(action)){
                screen=v.getString("screen");
                waiting=!"desktop".equals(screen)&&v.optBoolean("can_type");
                screenUser=v.optString("user");
                render();arrive();
            }else if("winlogon-result".equals(action))result(v.getString("outcome"),v.optString("user"));
        }catch(JSONException ignored){}
    }

    private void signIn(boolean force,boolean alone){
        if(busy)return;
        busy=true;changed=false;arriving=false;auto=alone;render();
        session.screen.postDelayed(timeout,WAIT_MS);
        background(()->{
            JSONObject c=new JSONObject(owner.api(host,path+"/use",bearer,new JSONObject().put("auto",alone)));
            String data=new JSONObject().put("username",c.getString("username")).put("password",c.getString("password")).put("force",force).toString();
            return ()->{if(alone)autoPaused=true;session.send(Wire.sessionAction("winlogon-signin",data));};
        },why->{idle();owner.notifyUser("No se pudo leer la contraseña guardada. "+why);});
    }
    private void idle(){busy=false;session.screen.removeCallbacks(timeout);}

    private void result(String outcome,String user){
        boolean alone=auto;auto=false;
        idle();render();
        if("ok".equals(outcome)?alone||autoPaused:alone&&!"rejected".equals(outcome))rearm();
        switch(outcome){
            case "ok":Toast.makeText(owner,"Sesión de Windows iniciada.",Toast.LENGTH_SHORT).show();break;
            case "other_user":
                new AlertDialog.Builder(owner).setTitle("La pantalla muestra a otro usuario")
                    .setMessage("Windows está pidiendo la contraseña de "+(user.isEmpty()?"un usuario que no se pudo leer":user)+" y guardaste la de "+saved
                        +". Si no son la misma cuenta, cancelá y elegí «Otro usuario» en la pantalla.")
                    .setNegativeButton("Cancelar",null).setPositiveButton("Escribir igual",(a,i)->{if(alive())signIn(true,false);}).show();
                break;
            case "rejected":
                if(changed){owner.notifyUser("Ya podés probar con la nueva contraseña.");break;}
                new AlertDialog.Builder(owner).setTitle("Windows no abrió la sesión")
                    .setMessage("Mirá qué dice la pantalla antes de probar de nuevo. Si la contraseña cambió, actualizala."+(alone?" Entrar solo queda en pausa hasta entonces.":""))
                    .setNegativeButton("Cerrar",null).setPositiveButton("Cambiar contraseña",(a,i)->{if(alive())edit();}).show();
                break;
            case "not_logon":owner.notifyUser("El equipo ya no está en la pantalla de inicio de sesión: no se escribió nada.");break;
            case "no_secure_attention":owner.notifyUser("Windows pide Ctrl+Alt+Supr y no lo aceptó por software: no se escribió nada. Puede bloquearlo una directiva del dominio.");break;
            case "busy":owner.notifyUser("Ya se está intentando entrar.");break;
            default:owner.notifyUser("En este momento AgentDesk no puede escribir en esa pantalla: no se escribió nada.");
        }
    }

    /** Agregar, cambiar o borrar lo guardado. La contraseña guardada nunca se muestra. */
    private void edit(){
        arriving=false;
        LinearLayout l=owner.form();
        EditText user=owner.add(l,owner.input("Administrador o DOMINIO\\usuario",false),0);user.setText(saved!=null?saved:screenUser);
        owner.gap(l,8);
        EditText password=owner.add(l,owner.input(saved!=null?"●●●●●●●● guardada":"Contraseña de Windows",true),0);
        CheckBox alone=null;
        if(knowsAuto){owner.gap(l,8);alone=owner.add(l,new CheckBox(owner),0);alone.setText("Entrar solo al conectar");alone.setChecked(autoSignIn);}
        CheckBox option=alone;
        owner.gap(l,8);owner.add(l,owner.text("Se guardan cifrados en tu cuenta, solo para este equipo.",13,Main.MUTED,false),0);
        if(saved!=null){owner.gap(l,8);CheckBox forget=owner.add(l,new CheckBox(owner),0);forget.setText("Borrar lo guardado");
            owner.dialog("🔑 Usuario de Windows",l,waiting&&!busy?"Guardar y entrar":"Guardar",()->{if(forget.isChecked())forget();else save(user,password,option);});
        }else owner.dialog("🔑 Usuario de Windows",l,"Guardar y entrar",()->save(user,password,option));
    }
    private void save(EditText user,EditText password,CheckBox option){
        String name=user.getText().toString().trim(),secret=password.getText().toString();
        if(name.isEmpty()||(secret.isEmpty()&&saved==null)){owner.notifyUser("Completá usuario y contraseña.");return;}
        Boolean alone=option==null?null:option.isChecked();
        background(()->{
            JSONObject body=new JSONObject().put("username",name);
            if(alone!=null)body.put("auto_sign_in",alone.booleanValue());
            if(!secret.isEmpty())body.put("password",secret);
            JSONObject c=credential(owner.api(host,path,bearer,body,"PUT"));
            return ()->{stored(c);if(busy){changed=true;Toast.makeText(owner,"Guardada. Cuando termine el intento anterior, tocá «Entrar».",Toast.LENGTH_LONG).show();}else if(waiting)signIn(false,false);};
        },why->owner.notifyUser("No se guardó. "+why));
    }
    private void forget(){
        background(()->{
            owner.api(host,path,bearer,new JSONObject(),"DELETE");
            return ()->{stored(null);Toast.makeText(owner,"Usuario y contraseña de Windows borrados.",Toast.LENGTH_SHORT).show();};
        },why->owner.notifyUser("No se borró. "+why));
    }
}
