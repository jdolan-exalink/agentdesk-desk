package ar.com.dolan.agentdesk.preview;
import java.io.*;
import java.nio.ByteBuffer;
import java.nio.file.Files;
import java.util.*;

/**
 * El host Java del teléfono (HostWire) contra un visor Rust (tests/host_peer.rs) que usa las
 * crates reales: handshake Noise XX como responder, prueba Ed25519 aceptada por
 * verify_noise_peer_proof, lectura de entradas del visor y paquetes del teléfono (Pong,
 * VideoFrame JPEG de 150 000 bytes en varios bloques, Chat, ClipboardText, Terminate).
 * Uso: java -cp clases:dependencias ar.com.dolan.agentdesk.preview.HostInterop target/debug/hostpeer
 */
public class HostInterop {
    static DataInputStream in;
    static DataOutputStream out;
    static byte[] recv()throws IOException{byte[] b=new byte[in.readInt()];in.readFully(b);return b;}
    static void send(byte[] b)throws IOException{out.writeInt(b.length);out.write(b);out.flush();}
    public static void main(String[] args)throws Exception{
        File keyFile=Files.createTempFile("agentdesk-host",".key").toFile();
        keyFile.delete();
        HostWire.Key key=HostWire.Key.loadOrCreate(keyFile);
        if(!HostWire.Key.loadOrCreate(keyFile).pubHex().equals(key.pubHex()))throw new AssertionError("identidad no persiste");
        keyFile.delete();
        Process peer=new ProcessBuilder(args[0]).redirectError(ProcessBuilder.Redirect.INHERIT).start();
        in=new DataInputStream(peer.getInputStream());out=new DataOutputStream(peer.getOutputStream());
        send(key.pubHex().getBytes("US-ASCII"));
        HostWire w=new HostWire(key);
        send(w.answer(recv()));
        w.finish(recv());
        List<String> got=new ArrayList<>();
        HostWire.Peer log=new HostWire.Peer(){
            public void move(float x,float y){got.add("move "+x+" "+y);}
            public void button(int b,boolean d){got.add("button "+b+" "+d);}
            public void wheel(int d){got.add("wheel "+d);}
            public void key(int vk,boolean d){got.add("key "+vk+" "+d);}
            public void character(int cp){got.add("char "+new String(Character.toChars(cp)));}
            public void ping(long ts){got.add("ping "+ts);}
            public void ack(long seq){got.add("ack "+seq);}
            public void keyframe(){got.add("keyframe");}
            public void policy(int w,int q,int fps){got.add("policy "+w+" "+q+" "+fps);}
            public void clipboard(String t){got.add("clip "+t);}
            public void special(String c){got.add("special "+c);}
            public void terminate(String r){got.add("terminate "+r);}
        };
        for(int i=0;i<13;i++)HostWire.dispatch(w.open(recv()),log);
        List<String> want=Arrays.asList("ping 77","policy 1280 72 15","ack 25","keyframe","move 0.25 0.75",
            "button 1 true","wheel -120","key 27 false","char ñ","char 😀","clip hola ñandú","special Ctrl+Alt+Del","terminate fin");
        if(!got.equals(want))throw new AssertionError(got.toString());
        send(w.seal(HostWire.pong(77)));
        byte[] jpeg=new byte[150010];Arrays.fill(jpeg,(byte)81);
        send(w.seal(HostWire.frame(3,99,1080,2400,jpeg,150000)));
        send(w.seal(HostWire.chat("Teléfono","Atrás ⟵")));
        send(w.seal(HostWire.clipboard("copiado")));
        send(w.seal(HostWire.terminate("chau")));
        if(peer.waitFor()!=0)throw new AssertionError("el visor Rust falló");
        System.out.println("OK: host Java ↔ visor Rust (Noise responder, identidad, entradas, video JPEG, chat, portapapeles)");
    }
}
