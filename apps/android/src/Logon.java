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
 * porque una contraseña vieja repetida puede bloquear la cuenta de Windows.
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
    /** Se cambió lo guardado mientras se esperaba el resultado del intento anterior. */
    private boolean changed;
    private final Runnable timeout;

    Logon(Main m,Remote s,String host,String bearer,String device,LinearLayout row){
        owner=m;session=s;this.host=host;this.bearer=bearer;this.row=row;
        path="devices/"+UUID.fromString(device)+"/windows-credential";
        enter=m.add(row,m.button("",true,()->{if(saved==null)edit();else signIn(false);}),1);
        edit=m.add(row,m.button("✏ Cambiar",false,this::edit),0);edit.setContentDescription("Cambiar el usuario de Windows guardado");
        timeout=()->{if(alive()&&busy){busy=false;render();owner.notifyUser("El equipo no contestó. Mirá la pantalla antes de probar de nuevo.");}};
        render();
        // Con un servidor viejo o sin permiso no se ofrece.
        background(()->{String user=username(owner.api(host,path,bearer,null));return ()->{saved=user;available=true;};},e->{});
    }

    private boolean alive(){return !session.closed&&owner.remote==session;}
    private static String username(String json)throws JSONException{
        return "null".equals(json.trim())?null:new JSONObject(json).getString("username");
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
                waiting=!"desktop".equals(v.getString("screen"))&&v.optBoolean("can_type");
                screenUser=v.optString("user");
                render();
            }else if("winlogon-result".equals(action))result(v.getString("outcome"),v.optString("user"));
        }catch(JSONException ignored){}
    }

    private void signIn(boolean force){
        if(busy)return;
        busy=true;changed=false;render();
        session.screen.postDelayed(timeout,WAIT_MS);
        background(()->{
            JSONObject c=new JSONObject(owner.api(host,path+"/use",bearer,new JSONObject()));
            String data=new JSONObject().put("username",c.getString("username")).put("password",c.getString("password")).put("force",force).toString();
            return ()->session.send(Wire.sessionAction("winlogon-signin",data));
        },why->{idle();owner.notifyUser("No se pudo leer la contraseña guardada. "+why);});
    }
    private void idle(){busy=false;session.screen.removeCallbacks(timeout);}

    private void result(String outcome,String user){
        idle();render();
        switch(outcome){
            case "ok":Toast.makeText(owner,"Sesión de Windows iniciada.",Toast.LENGTH_SHORT).show();break;
            case "other_user":
                new AlertDialog.Builder(owner).setTitle("La pantalla muestra a otro usuario")
                    .setMessage("Windows está pidiendo la contraseña de "+(user.isEmpty()?"un usuario que no se pudo leer":user)+" y guardaste la de "+saved
                        +". Si no son la misma cuenta, cancelá y elegí «Otro usuario» en la pantalla.")
                    .setNegativeButton("Cancelar",null).setPositiveButton("Escribir igual",(a,i)->{if(alive())signIn(true);}).show();
                break;
            case "rejected":
                if(changed){owner.notifyUser("Ya podés probar con la nueva contraseña.");break;}
                new AlertDialog.Builder(owner).setTitle("Windows no abrió la sesión")
                    .setMessage("Mirá qué dice la pantalla antes de probar de nuevo. Si la contraseña cambió, actualizala.")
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
        LinearLayout l=owner.form();
        EditText user=owner.add(l,owner.input("Administrador o DOMINIO\\usuario",false),0);user.setText(saved!=null?saved:screenUser);
        owner.gap(l,8);
        EditText password=owner.add(l,owner.input(saved!=null?"●●●●●●●● guardada":"Contraseña de Windows",true),0);
        owner.gap(l,8);owner.add(l,owner.text("Se guardan cifrados en tu cuenta, solo para este equipo.",13,Main.MUTED,false),0);
        if(saved!=null){owner.gap(l,8);CheckBox forget=owner.add(l,new CheckBox(owner),0);forget.setText("Borrar lo guardado");
            owner.dialog("🔑 Usuario de Windows",l,waiting&&!busy?"Guardar y entrar":"Guardar",()->{if(forget.isChecked())forget();else save(user,password);});
        }else owner.dialog("🔑 Usuario de Windows",l,"Guardar y entrar",()->save(user,password));
    }
    private void save(EditText user,EditText password){
        String name=user.getText().toString().trim(),secret=password.getText().toString();
        if(name.isEmpty()||(secret.isEmpty()&&saved==null)){owner.notifyUser("Completá usuario y contraseña.");return;}
        background(()->{
            JSONObject body=new JSONObject().put("username",name);
            if(!secret.isEmpty())body.put("password",secret);
            String stored=username(owner.api(host,path,bearer,body,"PUT"));
            return ()->{saved=stored;if(busy){changed=true;Toast.makeText(owner,"Guardada. Cuando termine el intento anterior, tocá «Entrar».",Toast.LENGTH_LONG).show();}else if(waiting)signIn(false);};
        },why->owner.notifyUser("No se guardó. "+why));
    }
    private void forget(){
        background(()->{
            owner.api(host,path,bearer,new JSONObject(),"DELETE");
            return ()->{saved=null;Toast.makeText(owner,"Usuario y contraseña de Windows borrados.",Toast.LENGTH_SHORT).show();};
        },why->owner.notifyUser("No se borró. "+why));
    }
}
