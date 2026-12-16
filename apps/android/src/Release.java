package ar.com.dolan.agentdesk.preview;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import net.i2p.crypto.eddsa.*;
import net.i2p.crypto.eddsa.spec.*;

/** Firma y versiones de los releases (sin Android: se prueba en tests/ReleaseTest.java). */
final class Release {
    /** Misma clave que apps/desktop-gpui/src/updater.rs (RELEASE_PUBKEY_HEX). */
    static final String PUBKEY_HEX = "64299d5e222291646ab16c088d14553d205086b046ac7695ac5a74ccf766c249";
    /** crates/identity/src/release.rs: UPDATE_SIGNING_DOMAIN. */
    static final byte[] DOMAIN = "agentdesk-update-v1\n".getBytes(StandardCharsets.US_ASCII);

    static boolean verify(byte[] payload, byte[] signature, String pubkeyHex) throws Exception {
        EdDSAEngine v = new EdDSAEngine(MessageDigest.getInstance("SHA-512"));
        v.initVerify(new EdDSAPublicKey(new EdDSAPublicKeySpec(hex(pubkeyHex), EdDSANamedCurveTable.getByName("Ed25519"))));
        v.update(DOMAIN);
        v.update(payload);
        return signature.length == 64 && v.verify(signature);
    }

    static byte[] hex(String s) {
        if (s.length() % 2 != 0) throw new SecurityException();
        byte[] out = new byte[s.length() / 2];
        for (int i = 0; i < out.length; i++) {
            int hi = Character.digit(s.charAt(2 * i), 16), lo = Character.digit(s.charAt(2 * i + 1), 16);
            if (hi < 0 || lo < 0) throw new SecurityException();
            out[i] = (byte) (hi * 16 + lo);
        }
        return out;
    }

    /** ¿`a` es más nueva que `b`? 0.4.1 > 0.4.0 > 0.4.0-beta.2 > 0.4.0-beta.1. */
    static boolean newer(String a, String b) { return compare(a, b) > 0; }

    static int compare(String a, String b) {
        String[] pa = a.split("-", 2), pb = b.split("-", 2);
        String[] ca = pa[0].split("\\."), cb = pb[0].split("\\.");
        for (int i = 0; i < Math.max(ca.length, cb.length); i++) {
            long x = i < ca.length ? num(ca[i]) : 0, y = i < cb.length ? num(cb[i]) : 0;
            if (x != y) return x > y ? 1 : -1;
        }
        boolean ra = pa.length > 1, rb = pb.length > 1;
        if (!ra || !rb) return ra == rb ? 0 : (ra ? -1 : 1);
        String[] sa = pa[1].split("\\."), sb = pb[1].split("\\.");
        for (int i = 0; i < Math.max(sa.length, sb.length); i++) {
            if (i >= sa.length) return -1;
            if (i >= sb.length) return 1;
            long x = num(sa[i]), y = num(sb[i]);
            int c = x >= 0 && y >= 0 ? Long.compare(x, y) : sa[i].compareTo(sb[i]);
            if (c != 0) return c > 0 ? 1 : -1;
        }
        return 0;
    }

    static long num(String s) { try { return Long.parseLong(s); } catch (NumberFormatException e) { return -1; } }

}
