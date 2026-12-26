package ar.com.dolan.agentdesk.preview;

import com.southernstorm.noise.protocol.*;
import net.i2p.crypto.eddsa.*;
import net.i2p.crypto.eddsa.spec.*;
import net.jpountz.lz4.LZ4Factory;
import java.nio.*;
import java.nio.charset.StandardCharsets;
import java.security.*;
import java.util.Arrays;

// See crates/identity and crates/protocol at v0.3.27. All bincode integers are LE.
final class Wire {
    private final HandshakeState hs;
    private CipherStatePair keys;
    Wire() throws Exception {
        hs = new HandshakeState("Noise_XX_25519_ChaChaPoly_BLAKE2s", HandshakeState.INITIATOR);
        hs.getLocalKeyPair().generateKeyPair();
        hs.start();
    }
    byte[] hello() throws Exception {
        byte[] out = new byte[4096];
        return Arrays.copyOf(out, hs.writeMessage(out,0,new byte[0],0,0));
    }
    byte[] authenticate(byte[] m, String expected) throws Exception {
        byte[] proof=new byte[4096], remote=new byte[32];
        if(m.length>4096 || hs.readMessage(m,0,m.length,proof,0)!=100 ||
            !new String(proof,0,4,StandardCharsets.US_ASCII).equals("ADI1")) throw new SecurityException();
        hs.getRemotePublicKey().getPublicKey(remote,0);
        byte[] pub=Arrays.copyOfRange(proof,4,36);
        if(!okio.ByteString.of(pub).hex().equalsIgnoreCase(expected)) throw new SecurityException();
        EdDSAEngine verifier=new EdDSAEngine(MessageDigest.getInstance("SHA-512"));
        verifier.initVerify(new EdDSAPublicKey(new EdDSAPublicKeySpec(pub,EdDSANamedCurveTable.getByName("Ed25519"))));
        byte[] prefix="agentdesk-noise-static-key:v1:".getBytes(StandardCharsets.US_ASCII);
        verifier.update(ByteBuffer.allocate(prefix.length+32).put(prefix).put(remote).array());
        if(!verifier.verify(Arrays.copyOfRange(proof,36,100))) throw new SecurityException();
        byte[] reply=hello();
        keys=hs.split();
        hs.destroy();
        return reply;
    }
    static ByteBuffer le(byte[] data){return ByteBuffer.wrap(data).order(ByteOrder.LITTLE_ENDIAN);}
    static ByteBuffer packet(int kind,int variant,int length){
        return le(new byte[length+8]).putInt(kind).putInt(variant);
    }
    static byte[] hybrid(){return packet(2,24,4).putInt(2).array();}
    static byte[] policy(){return packet(2,18,5).putShort((short)1280).put((byte)72).put((byte)15).put((byte)1).array();}
    static byte[] ack(long seq,int ms){return packet(2,16,10).putLong(seq).putShort((short)Math.min(65535,ms)).array();}
    static byte[] move(float x,float y){return packet(1,0,8).putFloat(x).putFloat(y).array();}
    static byte[] button(boolean right,boolean down){return packet(1,1,5).putInt(right?1:0).put((byte)(down?1:0)).array();}
    /** Rueda: unidades de Windows (120 = una muesca; positivo = hacia arriba). */
    static byte[] wheel(int delta){return packet(1,2,4).putInt(delta).array();}
    static byte[] key(int vk,boolean down){return packet(1,3,3).putShort((short)vk).put((byte)(down?1:0)).array();}
    static byte[] character(int cp){
        byte[] utf=new String(Character.toChars(cp)).getBytes(StandardCharsets.UTF_8);
        return packet(1,4,utf.length).put(utf).array();
    }
    // ---- Control (bincode 1: enteros LE, String/Vec = largo u64 + datos, enum = índice u32) ----
    /** Escritor bincode mínimo para los mensajes de control que manda el celular. */
    static final class Enc {
        private final java.io.ByteArrayOutputStream out=new java.io.ByteArrayOutputStream();
        private final ByteBuffer tmp=le(new byte[8]);
        Enc(int kind,int variant){u32(kind).u32(variant);}
        static Enc ctrl(int variant){return new Enc(2,variant);}
        Enc u8(int v){out.write(v);return this;}
        Enc bool(boolean v){return u8(v?1:0);}
        Enc u32(int v){tmp.clear();tmp.putInt(v);out.write(tmp.array(),0,4);return this;}
        Enc u64(long v){tmp.clear();tmp.putLong(v);out.write(tmp.array(),0,8);return this;}
        Enc bytes(byte[] b,int off,int len){u64(len);out.write(b,off,len);return this;}
        Enc str(String s){byte[] b=s.getBytes(StandardCharsets.UTF_8);return bytes(b,0,b.length);}
        Enc uuid(java.util.UUID id){
            return u64(16).u64Be(id.getMostSignificantBits()).u64Be(id.getLeastSignificantBits());
        }
        private Enc u64Be(long v){for(int i=7;i>=0;i--)out.write((int)(v>>>(i*8))&255);return this;}
        byte[] done(){return out.toByteArray();}
    }
    /** Lector bincode con límites (cualquier dato raro tira excepción). */
    static String str(ByteBuffer b){
        long n=b.getLong();
        if(n<0||n>b.remaining())throw new IllegalArgumentException();
        String s=new String(b.array(),b.arrayOffset()+b.position(),(int)n,StandardCharsets.UTF_8);
        b.position(b.position()+(int)n);
        return s;
    }
    static java.util.UUID uuid(ByteBuffer b){
        if(b.getLong()!=16)throw new IllegalArgumentException();
        ByteBuffer be=ByteBuffer.wrap(new byte[16]);b.get(be.array());
        return new java.util.UUID(be.getLong(),be.getLong());
    }
    static int count(ByteBuffer b,int max){
        long n=b.getLong();
        if(n<0||n>max)throw new IllegalArgumentException();
        return (int)n;
    }
    static final class Monitor {
        int index,width,height;String name;boolean primary;
        @Override public String toString(){
            return (index+1)+" · "+(name.startsWith("\\\\.\\")?name.substring(4):name)+" · "+width+"×"+height+(primary?" · principal":"");
        }
    }
    /** `MonitorList` (después del índice de variante); devuelve los monitores y deja el activo en [0]. */
    static java.util.List<Monitor> monitors(ByteBuffer b,int[] active){
        int n=count(b,64);
        java.util.List<Monitor> list=new java.util.ArrayList<>();
        for(int i=0;i<n;i++){
            Monitor m=new Monitor();m.index=(int)b.getLong();m.name=str(b);m.width=b.getInt();m.height=b.getInt();m.primary=b.get()!=0;
            list.add(m);
        }
        active[0]=(int)b.getLong();
        return list;
    }
    static final class Entry {
        String name,path;boolean dir;long size;
        Entry(String n,String p,boolean d,long s){name=n;path=p;dir=d;size=s;}
    }
    /** Respuesta del explorador: `error` si falló; `path` = null para la lista de unidades. */
    static final class FsReply {
        long req;String error,path;boolean done;final java.util.List<Entry> entries=new java.util.ArrayList<>();
    }
    static FsReply fsReply(ByteBuffer b){
        FsReply r=new FsReply();r.req=b.getLong();
        if(b.getInt()!=0){r.error=str(b);return r;}
        int kind=b.getInt();
        if(kind==0){
            for(int list=0;list<2;list++){
                int n=count(b,4096);
                for(int i=0;i<n;i++){
                    String path=str(b),label=str(b);b.getLong();b.getLong();str(b);
                    r.entries.add(new Entry(label.isEmpty()?path:label+" ("+path+")",path,true,0));
                }
            }
        }else if(kind==1){
            r.path=str(b);
            int n=count(b,200000);
            for(int i=0;i<n;i++){
                String name=str(b);boolean dir=b.get()!=0;long size=b.getLong();b.getLong();b.get();
                r.entries.add(new Entry(name,null,dir,size));
            }
        }else if(kind==2)r.done=true;
        else throw new IllegalArgumentException();
        return r;
    }
    static byte[] ping(long ms){return Enc.ctrl(0).u64(ms).done();}
    static byte[] selectMonitor(int index){return Enc.ctrl(6).u64(index).done();}
    static byte[] clipboard(String text){return Enc.ctrl(7).str(text).done();}
    static byte[] special(String combo){return Enc.ctrl(8).str(combo).done();}
    static byte[] sessionAction(String action){return Enc.ctrl(14).str(action).u8(0).u8(0).done();}
    /** Acción con datos JSON (el equipo los lee de `target_user`). */
    static byte[] sessionAction(String action,String json){return Enc.ctrl(14).str(action).u8(1).str(json).u8(0).done();}
    static byte[] keyframe(){return Enc.ctrl(17).done();}
    /** 0 = Auto (H.264 si el equipo puede), 2 = mosaicos. */
    static byte[] codec(int preference){return Enc.ctrl(24).u32(preference).done();}
    // Explorador de archivos (protocolo v1: sin acks por archivo).
    static byte[] fsDrives(long req){return Enc.ctrl(35).u64(req).u32(0).done();}
    static byte[] fsList(long req,String path){return Enc.ctrl(35).u64(req).u32(1).str(path).done();}
    /** Pide al equipo que mande `path`; el destino es solo una etiqueta (el celular decide dónde guarda). */
    static byte[] fsGet(long req,java.util.UUID job,String path){
        return Enc.ctrl(35).u64(req).u32(5).uuid(job).u64(1).str(path).u32(0).str("Android").u32(0).done();
    }
    static byte[] fsJobStart(java.util.UUID job,String dir,long size){
        return Enc.ctrl(37).uuid(job).u32(0).str(dir).u32(1).u64(size).u32(1).done();
    }
    static byte[] fsItem(java.util.UUID job,String name,long size,long mtime){
        return Enc.ctrl(38).uuid(job).str(name).u64(size).bool(false).u64(mtime).done();
    }
    static byte[] fsData(java.util.UUID job,byte[] data,int len){return Enc.ctrl(39).uuid(job).bytes(data,0,len).done();}
    static byte[] fsJobEnd(java.util.UUID job,boolean ok,String message){return Enc.ctrl(40).uuid(job).bool(ok).str(message).done();}
    static byte[] fsJobResult(java.util.UUID job,boolean ok,String message){return Enc.ctrl(41).uuid(job).bool(ok).str(message).done();}
    synchronized byte[] seal(byte[] raw) throws Exception {
        if(raw.length>61440)throw new IllegalArgumentException();
        byte[] out=new byte[raw.length+24];
        int len=keys.getSender().encryptWithAd(null,raw,0,out,8,raw.length);
        le(out).putInt(1).putInt(len);
        return out;
    }
    ByteBuffer open(byte[] encrypted) throws Exception {
        ByteBuffer in=le(encrypted);
        int count=in.getInt();
        if(count<1 || count>512 || encrypted.length>32*1024*1024)throw new IllegalArgumentException();
        byte[] out=new byte[encrypted.length];
        int pos=0;
        for(int i=0;i<count;i++){
            int n=in.getInt();
            if(n<16 || n>61456 || n>in.remaining())throw new IllegalArgumentException();
            pos+=keys.getReceiver().decryptWithAd(null,encrypted,in.position(),out,pos,n);
            in.position(in.position()+n);
        }
        if(in.hasRemaining())throw new IllegalArgumentException();
        ByteBuffer result=le(out);
        result.limit(pos);
        return result;
    }
    static byte[] unpack(ByteBuffer src,int len,int pixels){
        if(len<5 || len>src.remaining() || pixels<1 || pixels>9000000 || src.getInt()!=pixels*4)
            throw new IllegalArgumentException();
        byte[] raw=new byte[pixels*4];
        int n=LZ4Factory.safeInstance().safeDecompressor().decompress(src.array(),src.position(),len-4,raw,0,raw.length);
        if(n!=raw.length) throw new IllegalArgumentException();
        return raw;
    }
}
