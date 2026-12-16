package ar.com.dolan.agentdesk.preview;
import java.io.*;
import java.nio.ByteBuffer;
import java.util.Arrays;
import net.jpountz.lz4.LZ4Factory;
public class Interop {
    static DataInputStream in;
    static DataOutputStream out;
    static byte[] recv()throws IOException{byte[] b=new byte[in.readInt()];in.readFully(b);return b;}
    static void send(byte[] b)throws IOException{out.writeInt(b.length);out.write(b);out.flush();}
    public static void main(String[] args)throws Exception{
        Process peer=new ProcessBuilder(args[0]).redirectError(ProcessBuilder.Redirect.INHERIT).start();
        in=new DataInputStream(peer.getInputStream());out=new DataOutputStream(peer.getOutputStream());
        Wire w=new Wire();
        send(w.hello());
        String expected=new String(recv(),"US-ASCII");
        send(w.authenticate(recv(),expected));
        for(byte[] raw:new byte[][]{Wire.hybrid(),Wire.policy(),Wire.ack(25,4),Wire.move(.25f,.75f),Wire.character('ñ')})send(w.seal(raw));
        ByteBuffer data=w.open(recv());
        if(data.remaining()!=150000)throw new AssertionError();
        while(data.hasRemaining())if(data.get()!=81)throw new AssertionError();
        if(peer.waitFor()!=0)throw new AssertionError();
        byte[] pixels=new byte[4096]; Arrays.fill(pixels,(byte)42);
        byte[] packed=LZ4Factory.safeInstance().fastCompressor().compress(pixels);
        ByteBuffer src=Wire.le(new byte[4+packed.length]);src.putInt(4096).put(packed);src.flip();
        if(!Arrays.equals(pixels,Wire.unpack(src,packed.length+4,1024)))throw new AssertionError();
        System.out.println("OK: Noise XX, Ed25519, HybridTiles, ACK, input, chunks and LZ4");
    }
}
