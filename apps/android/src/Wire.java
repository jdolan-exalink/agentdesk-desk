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
