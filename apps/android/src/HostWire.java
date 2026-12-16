package ar.com.dolan.agentdesk.preview;

import com.southernstorm.noise.protocol.*;
import net.i2p.crypto.eddsa.*;
import net.i2p.crypto.eddsa.spec.*;
import java.io.*;
import java.nio.*;
import java.nio.charset.StandardCharsets;
import java.security.*;
import java.util.Arrays;

/**
 * El teléfono como equipo remoto (host): el lado "responder" del canal cifrado y los paquetes
 * que manda y recibe. Es Java puro (sin Android) para poder probarlo contra el visor en Rust.
 * Formato: crates/identity (Noise XX + prueba Ed25519) y crates/protocol (bincode, enteros LE).
 */
final class HostWire {
    /** Identidad Ed25519 del teléfono: la que registra en el servidor y firma cada canal. */
    static final class Key {
        private static final EdDSANamedCurveSpec CURVE=EdDSANamedCurveTable.getByName("Ed25519");
        final EdDSAPrivateKey priv;
        Key(byte[] seed){priv=new EdDSAPrivateKey(new EdDSAPrivateKeySpec(seed,CURVE));}
        /** Lee la semilla de 32 bytes del archivo o crea una nueva (solo legible por la app). */
        static Key loadOrCreate(File file)throws IOException{
            if(file.length()==32){
                byte[] seed=new byte[32];
                try(DataInputStream in=new DataInputStream(new FileInputStream(file))){in.readFully(seed);}
                return new Key(seed);
            }
            byte[] seed=new byte[32];
            new SecureRandom().nextBytes(seed);
            File tmp=new File(file.getPath()+".tmp");
            try(FileOutputStream out=new FileOutputStream(tmp)){out.write(seed);out.getFD().sync();}
            if(!tmp.renameTo(file))throw new IOException("no se pudo guardar la identidad");
            return new Key(seed);
        }
        byte[] pub(){return priv.getAbyte();}
        String pubHex(){return hex(pub());}
        byte[] sign(byte[] msg){
            try{
                EdDSAEngine e=new EdDSAEngine(MessageDigest.getInstance("SHA-512"));
                e.initSign(priv);e.update(msg);return e.sign();
            }catch(GeneralSecurityException ex){throw new IllegalStateException(ex);}
        }
        /** Firma para /clients/register: "agentdesk-register-v1:{pubhex}:{ms}". */
        String registerSignature(long signedAtMs){
            return hex(sign(("agentdesk-register-v1:"+pubHex()+":"+signedAtMs).getBytes(StandardCharsets.US_ASCII)));
        }
        /** "ADI1" + clave pública + firma de la clave estática Noise de este canal. */
        byte[] noiseProof(byte[] noiseStatic){
            byte[] prefix="agentdesk-noise-static-key:v1:".getBytes(StandardCharsets.US_ASCII);
            byte[] msg=ByteBuffer.allocate(prefix.length+32).put(prefix).put(noiseStatic).array();
            return ByteBuffer.allocate(100).put("ADI1".getBytes(StandardCharsets.US_ASCII)).put(pub()).put(sign(msg)).array();
        }
    }

    static String hex(byte[] b){
        StringBuilder s=new StringBuilder(b.length*2);
        for(byte x:b)s.append(Character.forDigit((x>>4)&15,16)).append(Character.forDigit(x&15,16));
        return s.toString();
    }

    private final HandshakeState hs;
    private final Key key;
    private CipherStatePair keys;
    HostWire(Key k)throws Exception{
        key=k;
        hs=new HandshakeState("Noise_XX_25519_ChaChaPoly_BLAKE2s",HandshakeState.RESPONDER);
        hs.getLocalKeyPair().generateKeyPair();
        hs.start();
    }
    /** Mensaje 1 del visor → mensaje 2 con la prueba de identidad del teléfono. */
    byte[] answer(byte[] m1)throws Exception{
        if(m1.length>4096)throw new SecurityException();
        hs.readMessage(m1,0,m1.length,new byte[4096],0);
        byte[] stat=new byte[32];
        hs.getLocalKeyPair().getPublicKey(stat,0);
        byte[] proof=key.noiseProof(stat);
        byte[] out=new byte[4096];
        return Arrays.copyOf(out,hs.writeMessage(out,0,proof,0,proof.length));
    }
    /** Mensaje 3 del visor: cierra el handshake. La prueba del visor (si la manda) no se exige. */
    void finish(byte[] m3)throws Exception{
        if(m3.length>4096)throw new SecurityException();
        hs.readMessage(m3,0,m3.length,new byte[4096],0);
        keys=hs.split();
        hs.destroy();
    }
    boolean ready(){return keys!=null;}

    static final int CHUNK=60*1024;
    synchronized byte[] seal(byte[] raw)throws Exception{
        int count=Math.max(1,(raw.length+CHUNK-1)/CHUNK);
        if(count>512)throw new IllegalArgumentException();
        byte[] out=new byte[4+raw.length+count*20];
        ByteBuffer b=Wire.le(out).putInt(count);
        for(int i=0;i<count;i++){
            int off=i*CHUNK,len=Math.min(CHUNK,raw.length-off);
            int pos=b.position()+4;
            int n=keys.getSender().encryptWithAd(null,raw,off,out,pos,len);
            b.putInt(n);b.position(pos+n);
        }
        return Arrays.copyOf(out,b.position());
    }
    ByteBuffer open(byte[] encrypted)throws Exception{
        ByteBuffer in=Wire.le(encrypted);
        int count=in.getInt();
        if(count<1||count>512||encrypted.length>32*1024*1024)throw new IllegalArgumentException();
        byte[] out=new byte[encrypted.length];
        int pos=0;
        for(int i=0;i<count;i++){
            int n=in.getInt();
            if(n<16||n>CHUNK+16||n>in.remaining())throw new IllegalArgumentException();
            pos+=keys.getReceiver().decryptWithAd(null,encrypted,in.position(),out,pos,n);
            in.position(in.position()+n);
        }
        if(in.hasRemaining())throw new IllegalArgumentException();
        ByteBuffer r=Wire.le(out);r.limit(pos);return r;
    }

    // --- Paquetes que manda el teléfono (DataPacket en bincode) ---
    /** VideoFrame con encoding Jpeg (0): el visor de la PC lo decodifica en todas las versiones. */
    static byte[] frame(long seq,long ts,int w,int h,byte[] jpeg,int len){
        // DataPacket::VideoFrame = variante 0, luego VideoFrame { seq, timestamp_ms, width, height, encoding, payload }.
        ByteBuffer b=Wire.le(new byte[4+8+8+4+4+4+8+len]);
        b.putInt(0).putLong(seq).putLong(ts).putInt(w).putInt(h).putInt(0).putLong(len).put(jpeg,0,len);
        return b.array();
    }
    static byte[] str(int kind,int variant,String... fields){
        byte[][] enc=new byte[fields.length][];
        int total=0;
        for(int i=0;i<fields.length;i++){enc[i]=fields[i].getBytes(StandardCharsets.UTF_8);total+=8+enc[i].length;}
        ByteBuffer b=Wire.packet(kind,variant,total);
        for(byte[] e:enc)b.putLong(e.length).put(e);
        return b.array();
    }
    static byte[] pong(long ts){return Wire.packet(2,1,8).putLong(ts).array();}
    static byte[] chat(String sender,String text){return str(2,2,sender,text);}
    static byte[] terminate(String reason){return str(2,4,reason);}
    static byte[] clipboard(String text){return str(2,7,text);}

    /** Lo que el visor le puede mandar al teléfono. Lo desconocido se ignora. */
    interface Peer {
        void move(float x,float y);
        /** button: 0 izquierdo, 1 derecho, 2 medio. */
        void button(int button,boolean down);
        void wheel(int delta);
        void key(int vk,boolean down);
        void character(int codePoint);
        void ping(long ts);
        void ack(long seq);
        void keyframe();
        void policy(int maxWidth,int quality,int fps);
        void clipboard(String text);
        void special(String combo);
        void terminate(String reason);
    }
    /** Interpreta un DataPacket ya descifrado y llama al método que corresponde. */
    static void dispatch(ByteBuffer b,Peer p){
        int type=b.getInt(),v=b.getInt();
        if(type==1){
            switch(v){
                case 0:p.move(b.getFloat(),b.getFloat());break;
                case 1:{int btn=b.getInt();p.button(btn,b.get()!=0);break;}
                case 2:p.wheel(b.getInt());break;
                case 3:{int vk=b.getShort()&65535;p.key(vk,b.get()!=0);break;}
                case 4:p.character(readChar(b));break;
                default:
            }
        }else if(type==2){
            switch(v){
                case 0:p.ping(b.getLong());break;
                case 3:{b.get();int fps=b.get()&255;p.policy(0,0,fps);break;} // SetQuality { jpeg_quality, max_fps }
                case 4:p.terminate(readString(b));break;
                case 7:p.clipboard(readString(b));break;
                case 8:p.special(readString(b));break;
                case 16:p.ack(b.getLong());break;
                case 17:p.keyframe();break;
                case 18:{int w=b.getShort()&65535,q=b.get()&255,fps=b.get()&255;p.policy(w,q,fps);break;}
                default:
            }
        }
    }

    /** Lee un String de bincode (u64 largo + UTF-8). */
    static String readString(ByteBuffer b){
        long n=b.getLong();
        if(n<0||n>b.remaining())throw new IllegalArgumentException();
        String s=new String(b.array(),b.arrayOffset()+b.position(),(int)n,StandardCharsets.UTF_8);
        b.position(b.position()+(int)n);
        return s;
    }
    /** Lee un char de bincode (UTF-8 de 1 a 4 bytes, sin largo). */
    static int readChar(ByteBuffer b){
        int first=b.get()&255;
        int extra=first<0x80?0:first<0xE0?1:first<0xF0?2:3;
        if(extra>b.remaining())throw new IllegalArgumentException();
        byte[] utf=new byte[extra+1];utf[0]=(byte)first;b.get(utf,1,extra);
        return new String(utf,StandardCharsets.UTF_8).codePointAt(0);
    }
}
