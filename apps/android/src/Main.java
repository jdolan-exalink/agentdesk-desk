package ar.com.dolan.agentdesk.preview;

import android.app.*;
import android.content.*;
import android.graphics.*;
import android.graphics.drawable.*;
import android.os.*;
import android.text.*;
import android.view.*;
import android.widget.*;
import java.io.IOException;
import java.util.*;
import java.util.concurrent.*;
import okhttp3.*;
import org.json.*;

public class Main extends Activity {
    static final int BG=0xfff3f6fb, INK=0xff172740, MUTED=0xff526680, BLUE=0xff235adb,
        SOFT=0xffe3ecff, WHITE=Color.WHITE, GREEN=0xff087458;
    final OkHttpClient http=new OkHttpClient.Builder().followRedirects(false).followSslRedirects(false)
        .connectTimeout(12,TimeUnit.SECONDS).readTimeout(90,TimeUnit.SECONDS).pingInterval(15,TimeUnit.SECONDS).build();
    final ExecutorService jobs=Executors.newSingleThreadExecutor();
    final List<JSONObject> devices=new ArrayList<>();
    final Set<String> collapsed=new HashSet<>();
    SharedPreferences prefs;
    String base,token="",user="",query="",scope="";
    int filter,epoch;
    LinearLayout root,body,rows;
    ScrollView scroll;
    Remote remote;
    TerminalPage terminal;
    Updater updater;
    boolean busy,foreground;
    int dp(int n){return Math.round(n*getResources().getDisplayMetrics().density);}
    GradientDrawable shape(int color,int radius){
        GradientDrawable g=new GradientDrawable();g.setColor(color);g.setCornerRadius(dp(radius));return g;
    }
    LinearLayout box(boolean horizontal){
        LinearLayout l=new LinearLayout(this);l.setOrientation(horizontal?0:1);
        if(horizontal)l.setGravity(Gravity.CENTER_VERTICAL);
        return l;
    }
    <T extends View>T add(LinearLayout parent,T child,int weight){
        boolean h=parent.getOrientation()==0;
        parent.addView(child,new LinearLayout.LayoutParams(h?(weight>0?0:-2):-1,!h&&weight>0?0:-2,weight));return child;
    }
    void gap(LinearLayout parent,int height){parent.addView(new Space(this),1,dp(height));}
    TextView text(String s,int size,int color,boolean bold){
        TextView v=new TextView(this);v.setText(s);v.setTextSize(size);v.setTextColor(color);
        if(bold)v.setTypeface(Typeface.create("sans-serif-medium",Typeface.NORMAL));
        return v;
    }
    TextView button(String s,boolean main,Runnable action){
        TextView v=text(s,14,main?WHITE:BLUE,true);v.setGravity(Gravity.CENTER);v.setMinHeight(dp(48));
        v.setPadding(dp(10),dp(5),dp(10),dp(5));
        v.setBackground(new RippleDrawable(android.content.res.ColorStateList.valueOf(0x220d387a),shape(main?BLUE:SOFT,24),null));
        v.setOnClickListener(x->action.run());v.setFocusable(true);return v;
    }
    EditText input(String hint,boolean password){
        EditText e=new EditText(this);e.setHint(hint);e.setTextSize(16);e.setSingleLine();e.setTextColor(INK);
        e.setHintTextColor(MUTED);e.setMinHeight(dp(51));e.setSaveEnabled(false);
        e.setInputType(InputType.TYPE_CLASS_TEXT|(password?InputType.TYPE_TEXT_VARIATION_PASSWORD:InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS));
        GradientDrawable bg=shape(WHITE,14);bg.setStroke(dp(1),0xffdbe3ef);e.setBackground(bg);
        e.setPadding(dp(14),0,dp(12),0);return e;
    }
    void notifyUser(String s){
        if(!isFinishing()&&!isDestroyed()&&foreground)
            new AlertDialog.Builder(this).setTitle("AgentDesk · beta 1").setMessage(s).setPositiveButton("Aceptar",null).show();
    }
    void initPage(){
        root.removeAllViews();root.setBackgroundColor(BG);
        scroll=add(root,new ScrollView(this),1);scroll.setFillViewport(true);
        body=box(false);body.setPadding(dp(17),dp(14),dp(17),dp(20));scroll.addView(body);
    }
    @Override public void onCreate(Bundle state){
        super.onCreate(state);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        getWindow().setStatusBarColor(BG);
        getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR);
        prefs=getSharedPreferences("preview",MODE_PRIVATE);
        base=prefs.getString("server","https://agentdesk.dolan.com.ar");
        root=box(false);
        root.setOnApplyWindowInsetsListener((v,i)->{
            int l=i.getSystemWindowInsetLeft(),t=i.getSystemWindowInsetTop(),r=i.getSystemWindowInsetRight(),b=i.getSystemWindowInsetBottom();
            if(Build.VERSION.SDK_INT>=30){
                android.graphics.Insets in=i.getInsets(WindowInsets.Type.systemBars()|WindowInsets.Type.displayCutout()|WindowInsets.Type.ime());
                l=in.left;t=in.top;r=in.right;b=in.bottom;
            }
            v.setPadding(l,t,r,b);return i;
        });
        setContentView(root);home();
        updater=new Updater(this);updater.check(false);
    }
    void home(){
        initPage();
        LinearLayout brand=add(body,box(true),0);
        ImageView logo=new ImageView(this);logo.setImageDrawable(getApplicationInfo().loadIcon(getPackageManager()));
        brand.addView(logo,dp(32),dp(32));add(brand,text("  AgentDesk",20,INK,true),1);
        add(brand,button(token.isEmpty()?"Ingresar":"Cuenta",false,()->{if(token.isEmpty())login();else account();}),0);
        gap(body,21);add(body,text("Dispositivos",27,INK,true),0);
        gap(body,10);
        if(token.isEmpty()){
            add(body,text("Conectate con el ID del equipo o ingresá a tu cuenta para ver la libreta.",16,MUTED,false),0);
            gap(body,18);add(body,button("Conectar por ID",true,()->connectDialog(null)),0);
            gap(body,10);add(body,button("Abrir mi libreta",false,this::login),0);
            gap(body,24);add(body,text("SERVIDOR",12,MUTED,true),0);
            gap(body,6);add(body,text(base,15,INK,false),0);gap(body,8);
            add(body,button("Cambiar servidor",false,this::changeServer),0);
            gap(body,10);add(body,button("Buscar actualizaciones",false,()->updater.check(true)),0);
            gap(body,26);add(body,text(Updater.installed(this)+"   ·   Android",13,MUTED,false),0);
            return;
        }
        EditText find=add(body,input("Buscar nombre, ID o IP",false),0);find.setText(query);
        find.setSelection(query.length());
        find.addTextChangedListener(new TextWatcher(){
            public void beforeTextChanged(CharSequence s,int a,int b,int c){}
            public void onTextChanged(CharSequence s,int a,int b,int c){}
            public void afterTextChanged(Editable s){query=s.toString();renderRows();}
        });
        gap(body,10);
        LinearLayout tabs=add(body,box(true),0);
        String[] names={"Todos","Favoritos","Recientes"};
        for(int i=0;i<3;i++){final int f=i;add(tabs,button(names[i],filter==i,()->{filter=f;home();}),1);}
        rows=add(body,box(false),0);renderRows();
        LinearLayout actions=add(root,box(true),0);actions.setPadding(dp(12),dp(8),dp(12),dp(8));
        add(actions,button("Actualizar",false,()->sync(false)),1);
        add(actions,button("Conectar por ID",true,()->connectDialog(null)),2);
    }
    String pref(JSONObject d,String kind){return scope+":"+kind+":"+d.optString("id");}
    boolean fav(JSONObject d){return prefs.getBoolean(pref(d,"fav"),d.optBoolean("favorite"));}
    long recent(JSONObject d){return prefs.getLong(pref(d,"recent"),0);}
    String clean(String s){return s.replace(" ","").toLowerCase(Locale.ROOT);}
    boolean online(JSONObject d){return "online".equalsIgnoreCase(d.optString("status"));}
    void renderRows(){
        rows.removeAllViews();
        Map<String,List<JSONObject>> folders=new TreeMap<>(String.CASE_INSENSITIVE_ORDER);
        for(JSONObject d:devices){
            if((filter==1&&!fav(d))||(filter==2&&recent(d)==0))continue;
            String fields=d.optString("title")+" "+d.optString("hostname")+" "+d.optString("public_code")+" "+d.optString("lan_ips")+" "+d.optString("folder");
            if(!clean(fields).contains(clean(query)))continue;
            folders.computeIfAbsent(filter==2?"Últimas conexiones":d.optString("folder"),k->new ArrayList<>()).add(d);
        }
        if(folders.isEmpty()){gap(rows,20);add(rows,text(filter==2?"Todavía no hay conexiones desde este teléfono.":"Sin equipos para esta vista.",15,MUTED,false),0);}
        for(String group:folders.keySet()){
            List<JSONObject> set=folders.get(group);
            if(filter==2)set.sort((x,y)->Long.compare(recent(y),recent(x)));
            boolean hidden=collapsed.contains(group)&&query.isEmpty();
            TextView header=add(rows,text((hidden?"▸  ":"▾  ")+group+"   ·   "+set.size(),14,MUTED,true),0);
            header.setGravity(Gravity.CENTER_VERTICAL);header.setMinHeight(dp(48));
            header.setOnClickListener(v->{if(!collapsed.add(group))collapsed.remove(group);renderRows();});
            if(hidden)continue;
            LinearLayout panel=add(rows,box(false),0);panel.setBackground(shape(WHITE,18));
            for(JSONObject d:set){
                LinearLayout item=add(panel,box(true),0);item.setPadding(dp(12),dp(10),dp(6),dp(10));
                TextView dot=text("●  ",17,online(d)?GREEN:MUTED,false);add(item,dot,0);
                LinearLayout name=add(item,box(false),1);
                add(name,text(d.optString("title"),16,INK,true),0);
                add(name,text(d.optString("os_name")+"  ·  "+(online(d)?"En línea":"Sin conexión"),12,MUTED,false),0);
                item.setOnClickListener(v->detail(d));
                TextView star=add(item,button(fav(d)?"★":"☆",false,()->{
                    prefs.edit().putBoolean(pref(d,"fav"),!fav(d)).apply();renderRows();
                }),0);
                star.setBackground(null);star.setTextSize(23);star.setMinWidth(dp(48));star.setTextColor(fav(d)?0xffb06b00:MUTED);
                star.setContentDescription("Alternar favorito de "+d.optString("title"));
            }
        }
    }
    void detail(JSONObject d){
        String details=d.optString("hostname")+"  ·  "+d.optString("os_name")+
            "\nID  "+d.optString("public_code")+"\n"+d.optString("folder")+"\nAgente  "+d.optString("agent_version");
        JSONArray ips=d.optJSONArray("lan_ips");
        if(ips!=null&&ips.length()>0)details+="\nIP  "+ips.optString(0);
        AlertDialog.Builder dialog=new AlertDialog.Builder(this).setTitle(d.optString("title")).setNegativeButton("Volver",null);
        if(!online(d))details+="\n\nEquipo sin conexión.";
        else if("server".equals(d.optString("kind")))dialog.setPositiveButton("Abrir SSH",(a,i)->sshDialog(d));
        else dialog.setPositiveButton("Conectar",(a,i)->{if(token.isEmpty())connectDialog(d);else managedConnect(d,null,false);});
        dialog.setMessage(details).show();
    }
    LinearLayout form(){LinearLayout l=box(false);l.setPadding(dp(20),dp(12),dp(20),dp(8));return l;}
    void dialog(String title,LinearLayout fields,String ok,Runnable submit){
        ScrollView scroll=new ScrollView(this);scroll.addView(fields);
        AlertDialog d=new AlertDialog.Builder(this).setTitle(title).setView(scroll).setNegativeButton("Cancelar",null)
            .setPositiveButton(ok,(a,i)->submit.run()).create();
        d.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);d.show();
    }
    void changeServer(){
        LinearLayout l=form();EditText url=add(l,input("https://servidor",false),0);url.setText(base);
        dialog("Servidor HTTPS",l,"Guardar",()->{
            HttpUrl u=HttpUrl.parse(url.getText().toString().trim());
            if(u==null||!u.isHttps()||!u.username().isEmpty()||!u.password().isEmpty()||!u.encodedPath().equals("/")||u.query()!=null||u.fragment()!=null){
                notifyUser("Ingresá solo el origen HTTPS, sin rutas ni credenciales.");return;
            }
            base=u.toString().substring(0,u.toString().length()-1);prefs.edit().putString("server",base).apply();home();
        });
    }
    static class Problem extends IOException {Problem(String s){super(s);}}
    /** El servidor pide la contraseña del equipo (no hay una guardada en la cuenta). */
    static class NeedPassword extends Problem {NeedPassword(){super("Ingresá la contraseña del equipo.");}}
    String api(String host,String path,String bearer,JSONObject body)throws Exception{return api(host,path,bearer,body,"POST");}
    String api(String host,String path,String bearer,JSONObject body,String method)throws Exception{
        Request.Builder rb=new Request.Builder().url(host+"/api/v1/"+path);
        if(!bearer.isEmpty())rb.header("Authorization","Bearer "+bearer);
        if(body!=null)rb.method(method,RequestBody.create(MediaType.parse("application/json"),body.toString()));
        try(Response r=http.newCall(rb.build()).execute()){
            String payload=r.body().string();
            if(r.isSuccessful())return payload;
            if(r.code()==429)throw new Problem("Demasiados intentos. Esperá antes de volver a probar.");
            if(r.code()==401&&payload.contains("device_password_required"))throw new NeedPassword();
            if(path.endsWith("/ssh")){
                if(payload.contains("device_password_required"))throw new Problem("Ingresá también la contraseña de acceso de AgentDesk del servidor.");
                if(payload.contains("contraseña del servidor incorrecta"))throw new Problem("Contraseña de acceso de AgentDesk incorrecta.");
                if(r.code()==403)throw new Problem("Tu usuario no tiene permiso para abrir SSH en este equipo.");
            }
            if(payload.contains("rechazó la conexión"))throw new Problem("El usuario remoto rechazó la conexión.");
            if(payload.contains("no respondió"))throw new Problem("El usuario remoto no respondió a tiempo.");
            if(payload.contains("sin pantalla"))throw new Problem("Abrí SSH desde la ficha del servidor en Dispositivos.");
            if(r.code()==401&&!bearer.isEmpty())throw new Problem("Sesión vencida. Volvé a iniciar sesión.");
            if(payload.contains("mfa_code_required"))throw new Problem("Ingresá también el código de verificación.");
            if(r.code()==401)throw new Problem("Verificá el ID, correo, contraseña o segundo factor.");
            throw new Problem("El servidor rechazó la solicitud (HTTP "+r.code()+").");
        }
    }
    interface Task{Runnable run()throws Exception;}
    void runTask(String title,Task task){
        if(busy)return;
        busy=true;int generation=++epoch;
        AlertDialog pending=new AlertDialog.Builder(this).setMessage(title).setCancelable(false)
            .setNegativeButton("Cancelar",(a,i)->{epoch++;busy=false;http.dispatcher().cancelAll();}).show();
        jobs.execute(()->{
            Runnable result;
            try{result=task.run();}
            catch(Exception e){String reason=e instanceof Problem?e.getMessage():"No se pudo completar la operación. Revisá el servidor, la red y el certificado.";result=()->notifyUser(reason);}
            Runnable next=result;
            runOnUiThread(()->{
                if(isDestroyed()||isFinishing()||epoch!=generation)return;
                busy=false;pending.dismiss();next.run();
            });
        });
    }
    void login(){
        LinearLayout l=form();add(l,text(base,13,MUTED,false),0);gap(l,12);
        EditText email=add(l,input("Correo",false),0);gap(l,8);
        EditText pass=add(l,input("Contraseña",true),0);gap(l,8);
        EditText mfa=add(l,input("Código MFA si corresponde",false),0);
        dialog("Iniciar sesión",l,"Ingresar",()->{
            String mail=email.getText().toString().trim(),pw=pass.getText().toString(),code=mfa.getText().toString().trim();
            if(mail.isEmpty()||pw.isEmpty()){notifyUser("Completá correo y contraseña.");return;}
            runTask("Iniciando sesión…",()->{
                JSONObject body=new JSONObject().put("email",mail).put("password",pw);
                if(!code.isEmpty())body.put("totp_code",code);
                JSONObject auth=new JSONObject(api(base,"auth/login","",body));
                if(auth.optBoolean("mfa_enrollment_required"))throw new Problem("Configurá el segundo factor en el escritorio.");
                String bearer=auth.getString("token"),uid=auth.getJSONObject("user").getString("id");
                return ()->{token=bearer;user=mail;scope=base+":"+uid;home();sync(true);};
            });
        });
    }
    void account(){
        new AlertDialog.Builder(this).setTitle(user).setMessage(base+"\n"+Updater.installed(this)+" · Favoritos locales")
            .setNegativeButton("Volver",null).setNeutralButton("Actualizar app",(a,i)->updater.check(true)).setPositiveButton("Cerrar sesión",(a,i)->{
                String old=token,host=base;
                jobs.execute(()->{try{api(host,"auth/logout",old,new JSONObject());}catch(Exception ignored){}});
                token=user=query=scope="";filter=0;devices.clear();collapsed.clear();home();
            }).show();
    }
    void sync(boolean initial){
        String auth=token,host=base;
        runTask(initial?"Cargando libreta…":"Actualizando…",()->{
            JSONArray ds=new JSONArray(api(host,"devices",auth,null));
            Map<String,String> groups=new HashMap<>();
            Map<String,JSONObject> book=new HashMap<>();
            boolean partial=false;
            try{
                JSONArray gs=new JSONArray(api(host,"groups",auth,null));
                for(int i=0;i<gs.length();i++){JSONObject g=gs.getJSONObject(i);groups.put(g.getString("id"),g.getString("name"));}
                JSONArray entries=new JSONArray(api(host,"address-book",auth,null));
                for(int i=0;i<entries.length();i++){JSONObject a=entries.getJSONObject(i);book.put(a.optString("device_id"),a);}
            }catch(Exception e){partial=true;}
            List<JSONObject> result=new ArrayList<>();
            for(int i=0;i<ds.length();i++){
                JSONObject d=ds.getJSONObject(i),a=book.get(d.getString("id"));
                String alias=a==null?"":a.optString("alias").trim();
                String group=groups.get(d.optString("group_id"));
                if(group==null&&a!=null)group=groups.get(a.optString("group_id"));
                d.put("folder",group==null?"Sin carpeta":group).put("title",alias.isEmpty()?d.getString("hostname"):alias)
                    .put("favorite",a!=null&&a.optBoolean("is_favorite"));
                result.add(d);
            }
            boolean missing=partial;
            return ()->{devices.clear();devices.addAll(result);home();if(missing)notifyUser("No se pudieron cargar todos los grupos o alias.");};
        });
    }
    /** Guarda en la cuenta (en segundo plano) la contraseña fija del equipo: sigue al técnico a todos sus dispositivos. */
    void saveDevicePassword(String host,String bearer,String id,String pw){
        if(bearer.isEmpty()||pw.isEmpty())return;
        jobs.execute(()->{try{api(host,"devices/"+UUID.fromString(id)+"/saved-password",bearer,new JSONObject().put("password",pw),"PUT");}catch(Exception ignored){}});
    }
    /** SSH: usa el usuario y la contraseña de Linux guardados en la cuenta (como la PC); si no hay, los pide. */
    void sshDialog(JSONObject d){
        String id=d.optString("id"),host=base,bearer=token;
        runTask("Buscando credenciales guardadas…",()->{
            JSONArray creds=new JSONArray(api(host,"devices/"+UUID.fromString(id)+"/ssh-credentials",bearer,null));
            for(int i=0;i<creds.length();i++){
                JSONObject c=creds.getJSONObject(i);
                if(!c.optBoolean("has_password"))continue;
                JSONObject rev=new JSONObject(api(host,"devices/"+UUID.fromString(id)+"/ssh-credentials/reveal",bearer,new JSONObject().put("username",c.getString("username"))));
                String user=rev.getString("username"),secret=rev.getString("password");
                return ()->openSsh(d,user,secret,"",false,false);
            }
            return ()->sshForm(d,null);
        });
    }
    void sshForm(JSONObject d,String user){
        LinearLayout l=form();
        add(l,text("Credenciales de Linux",14,MUTED,true),0);gap(l,8);
        EditText login=add(l,input("Usuario SSH",false),0);if(user!=null)login.setText(user);gap(l,8);
        EditText password=add(l,input("Contraseña SSH",true),0);gap(l,8);
        CheckBox keep=add(l,new CheckBox(this),0);keep.setText("Guardar en mi cuenta");keep.setChecked(true);
        dialog("SSH · "+d.optString("title"),l,"Conectar",()->{
            String username=login.getText().toString().trim(),secret=password.getText().toString();
            if(username.isEmpty()||secret.isEmpty()){notifyUser("Completá usuario y contraseña de Linux.");return;}
            openSsh(d,username,secret,"",keep.isChecked(),false);
        });
    }
    /** Pide solo la contraseña de acceso de AgentDesk del equipo (cuando la cuenta no la tiene). */
    void askDevicePassword(JSONObject d,String title,java.util.function.BiConsumer<String,Boolean> then){
        LinearLayout l=form();add(l,text("Contraseña de acceso de AgentDesk de "+d.optString("title"),13,MUTED,false),0);gap(l,8);
        EditText pw=add(l,input("Contraseña del equipo",true),0);gap(l,8);
        CheckBox keep=add(l,new CheckBox(this),0);keep.setText("Guardar en mi cuenta");keep.setChecked(true);
        dialog(title,l,"Conectar",()->{
            String p=pw.getText().toString();
            if(p.isEmpty()){notifyUser("Ingresá la contraseña del equipo.");return;}
            then.accept(p,keep.isChecked());
        });
    }
    void openSsh(JSONObject d,String username,String secret,String access,boolean saveLinux,boolean saveAccess){
        String id=d.optString("id"),host=base,bearer=token;
        runTask("Abriendo túnel SSH…",()->{
            JSONObject req=new JSONObject();
            if(!access.isEmpty())req.put("device_password",access);
            JSONObject res;
            try{res=new JSONObject(api(host,"devices/"+UUID.fromString(id)+"/ssh",bearer,req));}
            catch(NeedPassword e){return ()->askDevicePassword(d,"SSH · "+d.optString("title"),(p,keep)->openSsh(d,username,secret,p,saveLinux,keep));}
            if(saveAccess)saveDevicePassword(host,bearer,id,access);
            if(saveLinux)try{api(host,"devices/"+UUID.fromString(id)+"/ssh-credentials",bearer,new JSONObject().put("username",username).put("password",secret),"PUT");}catch(Exception ignored){}
            String path=res.getString("relay_path");
            if(!path.equals("/ws/relay/"+UUID.fromString(res.getString("session_id"))))throw new Problem("Ruta de conexión inesperada.");
            Request request=new Request.Builder().url(host+path+"?role=viewer")
                .header("Authorization","Bearer "+res.getString("viewer_relay_token")).build();
            return ()->{
                if(!foreground)return;
                try{
                    terminal=new TerminalPage(this,d.optString("title"),pref(d,"sshKey"),request,username,secret);
                    prefs.edit().putLong(pref(d,"recent"),System.currentTimeMillis()).apply();
                }catch(RuntimeException e){leave("No se pudo iniciar la terminal. Verificá Android System WebView.");}
            };
        });
    }
    /** Desde la libreta, igual que la PC: con la sesión de la cuenta, sin pedir aceptación y con la contraseña guardada. */
    void managedConnect(JSONObject d,String typed,boolean save){
        String id=d.optString("id"),host=base,bearer=token;
        runTask("Conectando…",()->{
            JSONObject body=new JSONObject().put("device_id",UUID.fromString(id).toString()).put("allow_control",true)
                .put("allow_clipboard",false).put("allow_files",false);
            if(typed!=null)body.put("device_password",typed);
            JSONObject answer;
            try{answer=new JSONObject(api(host,"sessions",bearer,body));}
            catch(NeedPassword e){return ()->askDevicePassword(d,d.optString("title"),(p,keep)->managedConnect(d,p,keep));}
            if(save&&typed!=null)saveDevicePassword(host,bearer,id,typed);
            String path=answer.getString("relay_ws_path"),pk=answer.getString("device_pubkey");
            if(!path.matches("/ws/relay/[a-fA-F0-9-]{36}")||!pk.matches("[a-fA-F0-9]{64}")||!pk.equalsIgnoreCase(d.getString("ed25519_pubkey")))
                throw new Problem("La identidad no coincide con el equipo seleccionado.");
            Request request=new Request.Builder().url(host+path+"?role=viewer")
                .header("Authorization","Bearer "+answer.getString("viewer_relay_token")).build();
            return ()->startRemote(d,d.optString("title"),pk,true,request);
        });
    }
    void connectDialog(JSONObject device){
        LinearLayout l=form();add(l,text(base,13,MUTED,false),0);gap(l,10);
        EditText id=add(l,input("ID del equipo",false),0);
        if(device!=null){id.setText(device.optString("public_code"));id.setEnabled(false);}
        gap(l,8);EditText password=add(l,input("Contraseña del equipo",true),0);
        CheckBox control=add(l,new CheckBox(this),0);control.setText("Permitir control táctil");control.setChecked(true);
        CheckBox consent=add(l,new CheckBox(this),0);consent.setText("Pedir aceptación en el equipo");consent.setChecked(false);
        dialog(device==null?"Conectar por ID":device.optString("title"),l,"Conectar",()->{
            String code=id.getText().toString().replaceAll("[^a-zA-Z0-9]","").toUpperCase(Locale.ROOT);
            String pw=password.getText().toString();
            if(code.isEmpty()||pw.isEmpty()){notifyUser("Completá ID y contraseña.");return;}
            boolean input=control.isChecked(),ask=consent.isChecked();
            runTask(ask?"Esperando autorización del equipo…":"Conectando…",()->{
                JSONObject body=new JSONObject().put("connection_id",code).put("password",pw)
                    .put("caller_name","AgentDesk Android").put("allow_control",input)
                    .put("allow_clipboard",false).put("require_consent",ask);
                JSONObject answer=new JSONObject(api(base,"sessions/connect-by-id","",body));
                String path=answer.getString("relay_ws_path"),pk=answer.getString("device_pubkey");
                if(!path.matches("/ws/relay/[a-fA-F0-9-]{36}")||!pk.matches("[a-fA-F0-9]{64}")||
                    (device!=null&&!pk.equalsIgnoreCase(device.getString("ed25519_pubkey"))))
                    throw new Problem("La identidad no coincide con el equipo seleccionado.");
                Request request=new Request.Builder().url(base+path+"?role=viewer")
                    .header("Authorization","Bearer "+answer.getString("viewer_relay_token")).build();
                return ()->startRemote(device,answer.optString("target_hostname"),pk,input,request);
            });
        });
    }
    void startRemote(JSONObject d,String name,String pk,boolean input,Request request){
        if(!foreground)return;
        try{
            Remote session=new Remote(this,pk,input);remote=session;
            TextView hint=text("",12,MUTED,false);
            root.removeAllViews();LinearLayout bar=add(root,box(true),0);
            TextView label=add(bar,text("  "+name,14,INK,true),1);label.setMaxLines(2);
            if(input){
                session.screen.setMouseMode(!prefs.getBoolean("touchMode",false));
                TextView mode=add(bar,button(session.screen.mouseMode?"🖱":"👆",false,null),0);
                mode.setContentDescription("Cambiar entre modo mouse y modo táctil");
                mode.setOnClickListener(v->{
                    boolean mouse=!session.screen.mouseMode;session.screen.setMouseMode(mouse);
                    prefs.edit().putBoolean("touchMode",!mouse).apply();
                    mode.setText(mouse?"🖱":"👆");
                    hint.setText(hintFor(true,mouse));
                });
                add(bar,button("Teclado",false,()->keyboard(session)),0);
            }
            add(bar,button("Salir",true,()->leave("Sesión cerrada.")),0);
            add(root,session.screen,1);
            hint.setText(hintFor(input,session.screen.mouseMode));add(root,hint,0);
            session.socket=http.newWebSocket(request,session);
            session.screen.postDelayed(()->{
                if(remote==session&&!session.screen.hasImage)leave("Sin imagen después de 25 segundos.");
            },25000);
            if(d!=null)prefs.edit().putLong(pref(d,"recent"),System.currentTimeMillis()).apply();
        }catch(Exception e){leave("No se pudo abrir el visor.");}
    }
    static String hintFor(boolean input,boolean mouse){
        if(!input)return "  Solo vista · Dos dedos: zoom y mover la vista";
        return mouse?"  🖱 Arrastrá para mover el puntero · Toque = clic · Doble toque y arrastrar = arrastrar · Mantener o 2 dedos = clic derecho · 3 dedos = rueda"
            :"  👆 Toque = clic ahí · Arrastrar = arrastrar · Mantener o 2 dedos = clic derecho · 3 dedos = rueda";
    }
    void keyboard(Remote s){
        LinearLayout l=form();EditText field=add(l,input("Texto para enviar",false),0);
        field.setFilters(new InputFilter[]{new InputFilter.LengthFilter(300)});
        LinearLayout keys=add(l,box(true),0);
        String[] labels={"Esc","Tab","⌫","Enter"};int[] codes={27,9,8,13};
        for(int i=0;i<4;i++){int vk=codes[i];add(keys,button(labels[i],false,()->s.press(vk)),1);}
        dialog("Teclado remoto",l,"Enviar",()->field.getText().toString().codePoints().forEach(cp->s.input(Wire.character(cp))));
    }
    void leave(String reason){
        if(remote!=null)remote.stop();remote=null;
        if(terminal!=null)terminal.close();terminal=null;
        home();notifyUser(reason);
    }
    @Override public void onBackPressed(){if(remote!=null||terminal!=null)leave("Sesión cerrada.");else super.onBackPressed();}
    @Override protected void onStart(){super.onStart();foreground=true;}
    @Override protected void onStop(){foreground=false;super.onStop();if(remote!=null||terminal!=null)leave("Sesión cerrada al salir de la app.");}
    @Override protected void onDestroy(){
        epoch++;if(updater!=null)updater.close();if(remote!=null)remote.stop();if(terminal!=null)terminal.close();http.dispatcher().cancelAll();jobs.shutdownNow();super.onDestroy();
    }
}
