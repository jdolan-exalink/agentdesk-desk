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
    HostPage hostPage;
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
            new AlertDialog.Builder(this).setTitle(appName()+" "+Updater.installed(this)).setMessage(s).setPositiveButton("Aceptar",null).show();
    }
    void initPage(){
        hostPage=null;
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
        if(!quickSupport()&&getIntent().getBooleanExtra("host",false))HostPage.open(this);
        updater=new Updater(this);updater.check(false);
    }
    /** Las sobrescribe QuickSupport (la otra app: solo compartir la pantalla del teléfono). */
    boolean quickSupport(){return false;}
    String appName(){return "AgentDesk";}
    /** Producto del manifiesto de actualización (`/api/v1/updates/<producto>`). */
    String updateProduct(){return "android";}
    void home(){
        initPage();
        LinearLayout brand=add(body,box(true),0);
        ImageView logo=new ImageView(this);logo.setImageDrawable(getApplicationInfo().loadIcon(getPackageManager()));
        brand.addView(logo,dp(32),dp(32));add(brand,text("  AgentDesk",20,INK,true),0);
        TextView version=add(brand,text("  v"+Updater.installed(this),13,MUTED,false),1);version.setSingleLine();
        add(brand,button(token.isEmpty()?"Ingresar":"Cuenta",false,()->{if(token.isEmpty())login();else account();}),0);
        gap(body,21);add(body,text("Dispositivos",27,INK,true),0);
        gap(body,10);
        if(token.isEmpty()){
            add(body,text("Ingresá a tu cuenta para conectarte a otros equipos y ver tu libreta.",16,MUTED,false),0);
            gap(body,18);
            if(Bio.saved(prefs)&&base.equals(prefs.getString("bio_server",""))){
                add(body,button("👆  Entrar con huella · "+prefs.getString("bio_user",""),true,this::bioLogin),0);gap(body,10);
            }
            add(body,button("Conectar por ID",true,()->connectDialog(null)),0);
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
                add(name,text(d.optString("os_name")+"  ·  "+(online(d)?"En línea":"Sin conexión")+
                    (d.isNull("agent_version")||d.optString("agent_version").isEmpty()?"":"  ·  v"+d.optString("agent_version")),12,MUTED,false),0);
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
            "\nID  "+d.optString("public_code")+"\n"+d.optString("folder")+"\nVersión  "+d.optString("agent_version");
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
            if(r.code()==401&&payload.contains("login_required"))throw new Problem("Ingresá a tu cuenta de AgentDesk para conectarte a otros equipos.");
            // connect-by-id ahora va con la sesión: un 401 ahí es la clave del equipo, no la sesión.
            if(r.code()==401&&path.equals("sessions/connect-by-id"))throw new Problem("ID o contraseña del equipo incorrectos.");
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
                return ()->{token=bearer;user=mail;scope=base+":"+uid;home();sync(true);offerBio(bearer,mail,uid);};
            });
        });
    }
    /** Después de ingresar con contraseña: ofrece entrar con huella la próxima vez (una sola vez por cuenta). */
    void offerBio(String bearer,String mail,String uid){
        String asked="bio_asked:"+base+":"+uid;
        if(!Bio.available(this)||(Bio.saved(prefs)&&uid.equals(prefs.getString("bio_uid","")))||prefs.getBoolean(asked,false))return;
        prefs.edit().putBoolean(asked,true).apply();
        new AlertDialog.Builder(this).setTitle("👆 Entrar con huella").setMessage("¿Querés entrar con tu huella la próxima vez, sin escribir la contraseña ni el código MFA?")
            .setNegativeButton("Ahora no",null).setPositiveButton("Activar",(a,i)->Bio.save(this,bearer,mail,uid,base)).show();
    }
    void bioLogin(){
        String host=base;
        Bio.unlock(this,saved->runTask("Entrando…",()->{
            JSONObject me;
            try{me=new JSONObject(api(host,"auth/me",saved,null));}
            catch(Problem e){
                if(String.valueOf(e.getMessage()).contains("vencida"))runOnUiThread(()->{Bio.forget(prefs);home();});
                throw e;
            }
            String mail=me.optString("email",prefs.getString("bio_user","")),uid=me.getString("id");
            return ()->{token=saved;user=mail;scope=host+":"+uid;home();sync(true);};
        }));
    }
    void account(){
        new AlertDialog.Builder(this).setTitle(user).setMessage(base+"\nVersión "+Updater.installed(this)+" · Favoritos locales")
            .setNegativeButton("Volver",null).setNeutralButton("Actualizar app",(a,i)->updater.check(true)).setPositiveButton("Cerrar sesión",(a,i)->{
                String old=token,host=base;
                jobs.execute(()->{try{api(host,"auth/logout",old,new JSONObject());}catch(Exception ignored){}});
                Bio.forget(prefs);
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
                .put("allow_clipboard",true).put("allow_files",true);
            if(typed!=null)body.put("device_password",typed);
            JSONObject answer;
            try{answer=new JSONObject(api(host,"sessions",bearer,body));}
            catch(NeedPassword e){return ()->askDevicePassword(d,d.optString("title"),(p,keep)->managedConnect(d,p,keep));}
            if(save&&typed!=null)saveDevicePassword(host,bearer,id,typed);
            String expected=d.getString("ed25519_pubkey");
            String[] tok={null};
            Request request=relay(host,answer,expected,tok);
            Remote.Again again=()->{
                JSONObject next=new JSONObject().put("device_id",UUID.fromString(id).toString()).put("allow_control",true)
                    .put("allow_clipboard",true).put("allow_files",true).put("reconnect_token",tok[0]);
                return relay(host,new JSONObject(api(host,"sessions",bearer,next)),expected,tok);
            };
            String pk=answer.getString("device_pubkey");
            return ()->startRemote(d,d.optString("title"),pk,true,request,tok[0]==null?null:again);
        });
    }
    /** Valida la respuesta de sesión, guarda el token de reconexión nuevo y arma el pedido al relay. */
    Request relay(String host,JSONObject answer,String expectedPk,String[] tok)throws Exception{
        String path=answer.getString("relay_ws_path"),pk=answer.getString("device_pubkey");
        if(!path.matches("/ws/relay/[a-fA-F0-9-]{36}")||!pk.matches("[a-fA-F0-9]{64}")||(expectedPk!=null&&!pk.equalsIgnoreCase(expectedPk)))
            throw new Problem("La identidad no coincide con el equipo seleccionado.");
        String next=answer.optString("reconnect_token","");
        if(!next.isEmpty()&&!"null".equals(next))tok[0]=next;
        return new Request.Builder().url(host+path+"?role=viewer")
            .header("Authorization","Bearer "+answer.getString("viewer_relay_token")).build();
    }
    void connectDialog(JSONObject device){
        // Como TeamViewer: sin cuenta no hay conexiones salientes (el servidor también lo exige).
        if(token.isEmpty()){notifyUser("Ingresá a tu cuenta de AgentDesk para conectarte a otros equipos.");login();return;}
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
                String host=base,auth=token;
                JSONObject body=new JSONObject().put("connection_id",code).put("password",pw)
                    .put("caller_name","AgentDesk Android").put("allow_control",input)
                    .put("allow_clipboard",input).put("require_consent",ask);
                JSONObject answer=new JSONObject(api(host,"sessions/connect-by-id",auth,body));
                String[] tok={null};
                Request request=relay(host,answer,device!=null?device.getString("ed25519_pubkey"):null,tok);
                // La identidad del primer contacto queda fija para las reconexiones.
                String first=answer.getString("device_pubkey");
                Remote.Again again=()->{
                    JSONObject next=new JSONObject().put("connection_id",code).put("password","")
                        .put("caller_name","AgentDesk Android").put("allow_control",input)
                        .put("allow_clipboard",input).put("require_consent",false).put("reconnect_token",tok[0]);
                    return relay(host,new JSONObject(api(host,"sessions/connect-by-id",auth,next)),first,tok);
                };
                return ()->startRemote(device,answer.optString("target_hostname"),first,input,request,tok[0]==null?null:again);
            });
        });
    }
    void startRemote(JSONObject d,String name,String pk,boolean input,Request request,Remote.Again again){
        if(!foreground)return;
        try{
            Remote session=new Remote(this,pk,input);remote=session;session.again=again;
            TextView hint=text("",12,MUTED,false);
            root.removeAllViews();
            LinearLayout top=add(root,box(true),0);
            TextView label=add(top,text("  "+name,14,INK,true),1);label.setMaxLines(1);label.setEllipsize(TextUtils.TruncateAt.END);
            HorizontalScrollView scroller=new HorizontalScrollView(this);scroller.setHorizontalScrollBarEnabled(false);
            top.addView(scroller,new LinearLayout.LayoutParams(-2,-2));
            LinearLayout bar=box(true);scroller.addView(bar);
            LinearLayout keys=box(false);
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
                TextView kb=add(bar,button("⌨",false,null),0);kb.setContentDescription("Teclado");
                EditText typer=keyStrip(session,keys);
                kb.setOnClickListener(v->{
                    boolean show=keys.getVisibility()!=View.VISIBLE;
                    keys.setVisibility(show?View.VISIBLE:View.GONE);
                    android.view.inputmethod.InputMethodManager im=(android.view.inputmethod.InputMethodManager)getSystemService(INPUT_METHOD_SERVICE);
                    if(show){typer.requestFocus();im.showSoftInput(typer,0);}
                    else im.hideSoftInputFromWindow(typer.getWindowToken(),0);
                });
                TextView clip=add(bar,button("📋",false,()->clipboardMenu(session)),0);clip.setContentDescription("Portapapeles");
                monitorButton=add(bar,button("🖥",false,()->pickMonitor(session)),0);
                monitorButton.setContentDescription("Elegir monitor");monitorButton.setVisibility(View.GONE);
                TextView files=add(bar,button("📁",false,session.files::open),0);files.setContentDescription("Archivos");
                clipWatch(true);
            }
            add(bar,button("Salir",true,()->leave("Sesión cerrada.")),0);
            if(input&&d!=null&&!token.isEmpty()&&!d.optString("id").isEmpty())
                session.logon=new Logon(this,session,base,token,d.optString("id"),add(root,box(true),0));
            add(root,session.view,1);
            keys.setVisibility(View.GONE);add(root,keys,0);
            hint.setText(hintFor(input,session.screen.mouseMode));add(root,hint,0);
            session.start(http,request);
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

    // ------------------------------------------------------------ teclado completo
    static final String SENTINEL="\u200B";
    final boolean[] mods=new boolean[4]; // Ctrl, Alt, Shift, Win (se sueltan después de la próxima tecla)
    static final int[] MOD_VK={0x11,0x12,0x10,0x5B};
    final TextView[] modViews=new TextView[4];
    TextView monitorButton;
    void paintMods(){
        for(int i=0;i<4;i++)if(modViews[i]!=null){
            modViews[i].setBackground(shape(mods[i]?BLUE:SOFT,24));modViews[i].setTextColor(mods[i]?WHITE:BLUE);
        }
    }
    /** Tecla con los modificadores marcados (Ctrl, Alt, Shift, Win) y después los suelta. */
    void combo(Remote s,int vk){
        for(int i=0;i<4;i++)if(mods[i])s.input(Wire.key(MOD_VK[i],true));
        s.press(vk);
        for(int i=3;i>=0;i--)if(mods[i])s.input(Wire.key(MOD_VK[i],false));
        Arrays.fill(mods,false);paintMods();
    }
    void typeChar(Remote s,int cp){
        boolean chord=mods[0]||mods[1]||mods[3];
        if(chord&&cp<128&&Character.isLetterOrDigit(cp))combo(s,Character.toUpperCase(cp));
        else{s.input(Wire.character(cp));if(mods[2]){Arrays.fill(mods,false);paintMods();}}
    }
    EditText keyStrip(Remote s,LinearLayout panel){
        panel.setBackgroundColor(0xffe9eef7);panel.setPadding(dp(4),dp(4),dp(4),dp(4));
        HorizontalScrollView sc=new HorizontalScrollView(this);sc.setHorizontalScrollBarEnabled(false);
        panel.addView(sc,new LinearLayout.LayoutParams(-1,-2));
        LinearLayout row=box(true);sc.addView(row);
        String[] modNames={"Ctrl","Alt","⇧","⊞"};
        for(int i=0;i<4;i++){
            int k=i;
            modViews[i]=add(row,button(modNames[i],false,()->{mods[k]=!mods[k];paintMods();}),0);
        }
        Object[][] keys={{"Esc",27},{"Tab",9},{"↵",13},{"⌫",8},{"Supr",46},{"←",37},{"↑",38},{"↓",40},{"→",39},
            {"Inicio",36},{"Fin",35},{"RePág",33},{"AvPág",34},{"Ins",45}};
        for(Object[] k:keys){int vk=(Integer)k[1];add(row,button((String)k[0],false,()->combo(s,vk)),0);}
        for(int f=1;f<=12;f++){int vk=111+f;add(row,button("F"+f,false,()->combo(s,vk)),0);}
        add(row,button("Ctrl+Alt+Supr",false,()->{if(s.control&&s.screen.hasImage)s.send(Wire.special("Ctrl+Alt+Del"));}),0);
        add(row,button("Alt+Tab",false,()->{if(s.control&&s.screen.hasImage)s.send(Wire.special("Alt+Tab"));}),0);
        add(row,button("🔒",false,()->{if(s.control&&s.screen.hasImage)s.send(Wire.special("Lock"));}),0);
        // Campo invisible que recibe el teclado del teléfono y manda cada letra al instante.
        EditText typer=new EditText(this);
        typer.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        typer.setImeOptions(android.view.inputmethod.EditorInfo.IME_FLAG_NO_EXTRACT_UI|android.view.inputmethod.EditorInfo.IME_ACTION_SEND);
        typer.setSingleLine();typer.setBackground(null);typer.setTextColor(0);typer.setCursorVisible(false);
        typer.setText(SENTINEL);typer.setSelection(1);
        panel.addView(typer,new LinearLayout.LayoutParams(dp(2),dp(2)));
        typer.addTextChangedListener(new TextWatcher(){
            boolean self;
            public void beforeTextChanged(CharSequence c,int a,int b,int n){}
            public void onTextChanged(CharSequence c,int a,int b,int n){}
            public void afterTextChanged(Editable e){
                if(self)return;
                String t=e.toString();
                if(!t.startsWith(SENTINEL)){combo(s,8);t=t.replace(SENTINEL,"");}else t=t.substring(1);
                t.codePoints().forEach(cp->{if(cp=='\n')combo(s,13);else typeChar(s,cp);});
                self=true;e.replace(0,e.length(),SENTINEL);typer.setSelection(1);self=false;
            }
        });
        typer.setOnEditorActionListener((v,a,ev)->{combo(s,13);return true;});
        typer.setOnKeyListener((v,code,ev)->{
            int vk=vkFor(code);
            if(vk==0)return false;
            if(ev.getAction()==KeyEvent.ACTION_DOWN)combo(s,vk);
            return true;
        });
        return typer;
    }
    /** Teclas de un teclado físico (Bluetooth/USB) que no son letras. */
    static int vkFor(int code){
        switch(code){
            case KeyEvent.KEYCODE_DPAD_LEFT:return 37;case KeyEvent.KEYCODE_DPAD_UP:return 38;
            case KeyEvent.KEYCODE_DPAD_RIGHT:return 39;case KeyEvent.KEYCODE_DPAD_DOWN:return 40;
            case KeyEvent.KEYCODE_ESCAPE:return 27;case KeyEvent.KEYCODE_TAB:return 9;
            case KeyEvent.KEYCODE_FORWARD_DEL:return 46;case KeyEvent.KEYCODE_MOVE_HOME:return 36;
            case KeyEvent.KEYCODE_MOVE_END:return 35;case KeyEvent.KEYCODE_PAGE_UP:return 33;
            case KeyEvent.KEYCODE_PAGE_DOWN:return 34;case KeyEvent.KEYCODE_INSERT:return 45;
            default:
                if(code>=KeyEvent.KEYCODE_F1&&code<=KeyEvent.KEYCODE_F12)return 112+code-KeyEvent.KEYCODE_F1;
                return 0;
        }
    }

    // ------------------------------------------------------------ portapapeles
    String lastClip="";
    android.content.ClipboardManager.OnPrimaryClipChangedListener clipListener;
    String localClip(){
        android.content.ClipboardManager cm=(android.content.ClipboardManager)getSystemService(CLIPBOARD_SERVICE);
        ClipData c=cm==null?null:cm.getPrimaryClip();
        if(c==null||c.getItemCount()==0)return "";
        CharSequence t=c.getItemAt(0).coerceToText(this);
        return t==null?"":t.toString();
    }
    /** Lo que se copia en el celular durante la sesión pasa solo al equipo (y al revés). */
    void clipWatch(boolean on){
        android.content.ClipboardManager cm=(android.content.ClipboardManager)getSystemService(CLIPBOARD_SERVICE);
        if(cm==null)return;
        if(clipListener!=null){cm.removePrimaryClipChangedListener(clipListener);clipListener=null;}
        if(!on)return;
        lastClip=localClip();
        clipListener=()->{
            String t=localClip();
            if(remote!=null&&remote.control&&!t.isEmpty()&&!t.equals(lastClip)&&t.length()<=1_000_000){lastClip=t;remote.send(Wire.clipboard(t));}
        };
        cm.addPrimaryClipChangedListener(clipListener);
    }
    void remoteClipboard(String text){
        if(text.isEmpty()||text.equals(lastClip))return;
        lastClip=text;
        android.content.ClipboardManager cm=(android.content.ClipboardManager)getSystemService(CLIPBOARD_SERVICE);
        if(cm!=null)cm.setPrimaryClip(ClipData.newPlainText("AgentDesk",text));
    }
    void clipboardMenu(Remote s){
        String mine=localClip();
        String preview=mine.isEmpty()?"(vacío)":mine.length()>60?mine.substring(0,60)+"…":mine;
        new AlertDialog.Builder(this).setTitle("📋 Portapapeles · "+preview)
            .setItems(new String[]{"Pegar en el equipo (Ctrl+V)","Escribir el texto letra por letra (pantallas de inicio de sesión)","Lo que copies en el equipo llega solo al celular"},(a,i)->{
                if(mine.isEmpty()&&i<2){notifyUser("El portapapeles del celular está vacío.");return;}
                if(i==0){lastClip=mine;s.send(Wire.clipboard(mine));s.screen.postDelayed(()->{Arrays.fill(mods,false);mods[0]=true;combo(s,'V');},150);}
                else if(i==1)mine.codePoints().limit(2000).forEach(cp->{if(cp=='\n')s.press(13);else if(cp!='\r')s.input(Wire.character(cp));});
            }).setNegativeButton("Cerrar",null).show();
    }

    // ------------------------------------------------------------ monitores
    java.util.List<Wire.Monitor> monitorList=new ArrayList<>();
    int activeMonitor;
    void monitors(Remote s,java.util.List<Wire.Monitor> list,int active){
        if(remote!=s||monitorButton==null)return;
        monitorList=list;activeMonitor=active;
        monitorButton.setVisibility(list.size()>1?View.VISIBLE:View.GONE);
        monitorButton.setText("🖥 "+(active+1));
    }
    void pickMonitor(Remote s){
        String[] names=new String[monitorList.size()];
        int checked=0;
        for(int i=0;i<names.length;i++){names[i]=monitorList.get(i).toString();if(monitorList.get(i).index==activeMonitor)checked=i;}
        new AlertDialog.Builder(this).setTitle("🖥 Monitor").setSingleChoiceItems(names,checked,(a,i)->{
            a.dismiss();
            activeMonitor=monitorList.get(i).index;
            s.send(Wire.selectMonitor(activeMonitor));s.send(Wire.keyframe());
            monitorButton.setText("🖥 "+(activeMonitor+1));
        }).setNegativeButton("Cerrar",null).show();
    }

    // ------------------------------------------------------------ reconexión y archivos
    void reconnecting(Remote s,boolean on){
        if(remote!=s)return;
        s.screen.banner=on?"🔄 Se cortó la red · reconectando…":null;
        s.screen.invalidate();
    }
    static final int PICK_FILE=41;
    boolean picking;
    java.util.function.Consumer<android.net.Uri> picked;
    void pickFile(java.util.function.Consumer<android.net.Uri> then){
        Intent i=new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*");
        picked=then;picking=true;
        try{startActivityForResult(i,PICK_FILE);}
        catch(Exception e){picking=false;notifyUser("No hay una app para elegir archivos.");}
    }
    @Override protected void onActivityResult(int code,int result,Intent data){
        super.onActivityResult(code,result,data);
        if(code==HostPage.CAPTURE){HostPage.captured(result,data);return;}
        if(code!=PICK_FILE)return;
        picking=false;
        java.util.function.Consumer<android.net.Uri> then=picked;picked=null;
        if(result==RESULT_OK&&data!=null&&data.getData()!=null&&then!=null&&remote!=null)then.accept(data.getData());
    }
    void leave(String reason){
        if(remote!=null)remote.stop();remote=null;
        clipWatch(false);monitorButton=null;
        if(getCurrentFocus()!=null)((android.view.inputmethod.InputMethodManager)getSystemService(INPUT_METHOD_SERVICE))
            .hideSoftInputFromWindow(getCurrentFocus().getWindowToken(),0);
        if(terminal!=null)terminal.close();terminal=null;
        home();notifyUser(reason);
    }
    @Override public void onBackPressed(){
        if(remote!=null||terminal!=null)leave("Sesión cerrada.");
        else if(hostPage!=null)hostPage.back();
        else super.onBackPressed();
    }
    /** Notificación del modo compartir (pedido de conexión): abre esa pantalla. */
    @Override protected void onNewIntent(Intent i){
        super.onNewIntent(i);setIntent(i);
        if(i.getBooleanExtra("host",false)&&remote==null&&terminal==null)HostPage.open(this);
    }
    @Override protected void onStart(){super.onStart();foreground=true;if(hostPage!=null)hostPage.render();}
    @Override protected void onStop(){
        foreground=false;super.onStop();
        // Elegir un archivo para subir abre otra pantalla: la sesión sigue.
        if(!picking&&(remote!=null||terminal!=null))leave("Sesión cerrada al salir de la app.");
    }
    @Override protected void onDestroy(){
        epoch++;if(updater!=null)updater.close();if(remote!=null)remote.stop();if(terminal!=null)terminal.close();http.dispatcher().cancelAll();jobs.shutdownNow();super.onDestroy();
    }
}
