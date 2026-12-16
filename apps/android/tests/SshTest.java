package ar.com.dolan.agentdesk.preview;

import okhttp3.*;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

public class SshTest {
    public static void main(String[] args)throws Exception{
        OkHttpClient client=new OkHttpClient.Builder().readTimeout(12,TimeUnit.SECONDS).build();
        Request req=new Request.Builder().url("http://127.0.0.1:"+Integer.parseInt(args[0])+"/ws/relay/test?role=viewer").build();
        try{
            AtomicBoolean checked=new AtomicBoolean();
            try(SshLink link=new SshLink(client,req)){
                try{
                    link.run("demo","test-only",fp->{checked.set(true);return false;},
                        (bytes,n)->{throw new AssertionError("unexpected shell");});
                    throw new AssertionError("unexpected acceptance");
                }catch(com.jcraft.jsch.JSchException expected){
                    if(!checked.get())throw expected;
                }
            }
            StringBuilder log=new StringBuilder();
            try(SshLink link=new SshLink(client,req)){
                link.size(38,24);
                link.run("demo","test-only",fp->fp.equals(args[1]),(bytes,n)->{
                    log.append(new String(bytes,0,n,"UTF-8"));
                    if(log.toString().equals("ready")){
                        link.size(78,15);link.write("prueba\r".getBytes("UTF-8"));
                    }
                });
            }
            if(!"readyOK".equals(log.toString()))throw new AssertionError(log);
            System.out.println("SSH OK: rejected unknown key, verified expected key, PTY 38x24 -> 78x15, keyboard and output");
        }finally{
            client.dispatcher().executorService().shutdownNow();
            client.connectionPool().evictAll();
        }
    }
}
