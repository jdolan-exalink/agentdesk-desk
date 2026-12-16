package ar.com.dolan.agentdesk.preview;

import java.nio.charset.StandardCharsets;

/**
 * Firma de manifiestos y orden de versiones del actualizador de Android.
 * El manifiesto lo firmó `agentdesk-release-sign sign --product android` con una clave de prueba.
 *
 *   javac -cp eddsa-0.3.0.jar -d out apps/android/src/Release.java apps/android/tests/ReleaseTest.java
 *   java -cp "eddsa-0.3.0.jar:out" ar.com.dolan.agentdesk.preview.ReleaseTest
 */
public class ReleaseTest {
    static final String PUB = "0e7fa1c99f1b8ed5e04b7745e6e39c36f1e42e545fedd0fd66f0629924396cba";
    static final String PAYLOAD = "{\"product\":\"android\",\"version\":\"0.4.1\",\"filename\":\"AgentDesk-v0.4.1-android.apk\",\"sha256\":\"ba9efdc4b78684c08d54f473d821c763cdce372ba49375ed95f9853b8560982b\",\"size_bytes\":3000,\"download_path\":\"/downloads/file/AgentDesk-v0.4.1-android.apk\",\"published_at\":1797451887,\"changelog\":[{\"version\":\"0.4.1\",\"date\":\"2026-12-16\",\"items\":[\"Se actualiza sola.\"]},{\"version\":\"0.4.0\",\"date\":\"2026-12-16\",\"items\":[\"App Android.\"]}]}";
    static final String SIG = "383bd2bc461144fe70441e27e023fb96aa341d2cd1f13bfee3b9ef1cd17addfe6417e8a540aca6b01cb7342b1f334a6740fb7d822f8d9edef1172e09f72e6a0b";

    static void check(boolean ok, String what) { if (!ok) throw new AssertionError(what); }

    public static void main(String[] a) throws Exception {
        byte[] p = PAYLOAD.getBytes(StandardCharsets.UTF_8);
        check(Release.verify(p, Release.hex(SIG), PUB), "firma válida");
        byte[] tampered = PAYLOAD.replace("0.4.1", "0.4.9").getBytes(StandardCharsets.UTF_8);
        check(!Release.verify(tampered, Release.hex(SIG), PUB), "payload alterado");
        check(!Release.verify(p, Release.hex(SIG), Release.PUBKEY_HEX), "otra clave");
        check(Release.newer("0.4.1", "0.4.0"), "0.4.1 > 0.4.0");
        check(Release.newer("0.4.0", "0.4.0-beta.1"), "estable > beta");
        check(Release.newer("0.4.0-beta.2", "0.4.0-beta.1"), "beta.2 > beta.1");
        check(Release.newer("0.10.0", "0.9.9"), "numérico");
        check(!Release.newer("0.4.0", "0.4.0"), "igual");
        check(!Release.newer("0.3.27", "0.4.0"), "más vieja");
        System.out.println("ReleaseTest OK");
    }
}
