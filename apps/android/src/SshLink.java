package ar.com.dolan.agentdesk.preview;

import com.jcraft.jsch.*;
import java.io.*;
import java.net.Socket;
import java.util.concurrent.*;
import okhttp3.*;
import okio.*;

// TCP byte stream carried by the authenticated AgentDesk SSH relay.
final class SshLink extends WebSocketListener implements com.jcraft.jsch.SocketFactory, AutoCloseable {
    interface HostCheck { boolean approve(String fingerprint); }
    interface Output { void accept(byte[] bytes,int length) throws Exception; }
    private final Pipe pipe=new Pipe(1024*1024);
    private final CountDownLatch open=new CountDownLatch(1);
    private volatile WebSocket ws;
    private volatile Session session;
    private volatile ChannelShell shell;
    private volatile boolean closed;
    private volatile OutputStream stdin;
    volatile String stage="Abriendo el túnel SSH";
    private int cols=80,rows=24;
    private final Socket bridge=new Socket(){
        @Override public synchronized void close(){ endPipe(); }
        @Override public void setTcpNoDelay(boolean on){}
        @Override public synchronized void setSoTimeout(int ms){
            pipe.source().timeout().timeout(ms,TimeUnit.MILLISECONDS);
        }
    };
    SshLink(OkHttpClient http,Request request){
        ws=http.newWebSocket(request,this);
    }
    @Override public void onOpen(WebSocket w,Response response){open.countDown();}
    @Override public void onMessage(WebSocket w,ByteString data){
        if(closed)return;
        try{pipe.sink().write(new okio.Buffer().write(data),data.size());}
        catch(IOException|IllegalStateException e){w.cancel();}
    }
    private void endPipe(){
        open.countDown();
        try{pipe.sink().close();}catch(IOException ignored){}
    }
    @Override public void onClosing(WebSocket w,int code,String message){endPipe();w.close(1000,"");}
    @Override public void onFailure(WebSocket w,Throwable e,Response r){endPipe();}
    @Override public Socket createSocket(String ignored,int port){return bridge;}
    @Override public InputStream getInputStream(Socket ignored){return Okio.buffer(pipe.source()).inputStream();}
    @Override public OutputStream getOutputStream(Socket ignored){
        return new OutputStream(){
            public void write(int value)throws IOException{write(new byte[]{(byte)value},0,1);}
            public void write(byte[] data,int start,int length)throws IOException{
                if(closed||!ws.send(ByteString.of(data,start,length)))throw new EOFException();
            }
        };
    }
    synchronized void size(int w,int h){
        cols=Math.max(10,Math.min(w,500));rows=Math.max(2,Math.min(h,250));
        if(shell!=null)shell.setPtySize(cols,rows,0,0);
    }
    void write(byte[] bytes)throws IOException{
        OutputStream out=stdin;
        if(!closed&&out!=null){out.write(bytes);out.flush();}
    }
    void run(String user,String password,HostCheck check,Output receiver)throws Exception{
        if(!open.await(15,TimeUnit.SECONDS)||closed)throw new IOException();
        Session s=new JSch().getSession(user,"agentdesk-relay",22);
        session=s;
        s.setConfig("StrictHostKeyChecking","yes");
        s.setConfig("PreferredAuthentications","password");
        // Android's built-in providers support ECDH, ECDSA, RSA-SHA2 and AES-CTR.
        s.setConfig("kex","ecdh-sha2-nistp256,ecdh-sha2-nistp384,diffie-hellman-group14-sha256");
        s.setConfig("server_host_key","ecdsa-sha2-nistp256,ecdsa-sha2-nistp384,rsa-sha2-512,rsa-sha2-256");
        s.setConfig("cipher.c2s","aes128-ctr,aes256-ctr");
        s.setConfig("cipher.s2c","aes128-ctr,aes256-ctr");
        s.setHostKeyRepository(new HostKeyRepository(){
            public int check(String host,byte[] key){
                String fp="SHA256:"+ByteString.of(key).sha256().base64().replace("=","");
                stage="La huella SSH cambió o no fue aceptada";
                if(!check.approve(fp))return CHANGED;
                stage="Verificá usuario y contraseña de Linux";
                return OK;
            }
            public HostKey[] getHostKey(){return new HostKey[0];}
            public HostKey[] getHostKey(String h,String t){return getHostKey();}
            public String getKnownHostsRepositoryID(){return "AgentDesk";}
            public void add(HostKey k,UserInfo u){}
            public void remove(String h,String t){}
            public void remove(String h,String t,byte[] k){}
        });
        stage="Negociando SSH con el servidor Linux";
        s.setSocketFactory(this);s.setPassword(password);s.setServerAliveInterval(15000);s.setServerAliveCountMax(2);
        s.connect(20000);
        if(closed){s.disconnect();return;}
        stage="Abriendo la terminal";
        ChannelShell sh=(ChannelShell)s.openChannel("shell");
        InputStream output=sh.getInputStream();
        synchronized(this){shell=sh;sh.setPtyType("xterm-256color",cols,rows,0,0);}
        OutputStream input=sh.getOutputStream();
        sh.connect(15000);
        stdin=input;
        synchronized(this){size(cols,rows);}
        stage="La terminal perdió la conexión";
        byte[] buf=new byte[8192];
        for(int n;!closed&&(n=output.read(buf))>=0;)receiver.accept(buf,n);
    }
    @Override public void close(){
        closed=true;
        try{pipe.source().close();}catch(IOException ignored){}
        endPipe();ws.close(1000,"");
        if(session!=null)session.disconnect();
    }
}
