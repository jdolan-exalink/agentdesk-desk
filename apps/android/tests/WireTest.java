package ar.com.dolan.agentdesk.preview;

import java.nio.ByteBuffer;
import java.nio.file.*;
import java.util.*;

/**
 * Los paquetes que arma Wire.java a mano tienen que ser idénticos a los de bincode
 * (wire-fixtures.txt lo genera y lo verifica crates/protocol/tests/android_wire.rs).
 *
 *   javac -cp "android.jar:noise-java.jar:eddsa.jar:lz4-java.jar:okio.jar" -d out apps/android/src/Wire.java apps/android/tests/WireTest.java
 *   java -cp "...:out" ar.com.dolan.agentdesk.preview.WireTest apps/android/tests/wire-fixtures.txt
 */
public class WireTest {
    static void check(boolean ok, String what) { if (!ok) throw new AssertionError(what); }
    static String hex(byte[] b) { StringBuilder s = new StringBuilder(); for (byte x : b) s.append(String.format("%02x", x)); return s.toString(); }
    static byte[] unhex(String h) { byte[] b = new byte[h.length() / 2]; for (int i = 0; i < b.length; i++) b[i] = (byte) Integer.parseInt(h.substring(2 * i, 2 * i + 2), 16); return b; }
    /** Salta tipo de paquete (2 = control) y devuelve la variante; el buffer queda en los campos. */
    static ByteBuffer body(byte[] raw, int variant) {
        ByteBuffer b = Wire.le(raw);
        check(b.getInt() == 2 && b.getInt() == variant, "variante " + variant);
        return b;
    }

    public static void main(String[] a) throws Exception {
        Map<String, String> fx = new HashMap<>();
        for (String line : Files.readAllLines(Paths.get(a.length > 0 ? a[0] : "apps/android/tests/wire-fixtures.txt"))) {
            String[] p = line.trim().split(" ");
            if (p.length == 2) fx.put(p[0], p[1]);
        }
        UUID job = UUID.fromString("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0");
        Map<String, byte[]> mine = new LinkedHashMap<>();
        mine.put("ping", Wire.ping(1234567));
        mine.put("select_monitor", Wire.selectMonitor(2));
        mine.put("clipboard", Wire.clipboard("hola ñ €"));
        mine.put("special", Wire.special("Ctrl+Alt+Del"));
        mine.put("session_action", Wire.sessionAction("fs2"));
        mine.put("session_action_json", Wire.sessionAction("winlogon-signin", "{\"username\":\"ñandú\"}"));
        mine.put("keyframe", Wire.keyframe());
        mine.put("codec_auto", Wire.codec(0));
        mine.put("fs_drives", Wire.fsDrives(7));
        mine.put("fs_list", Wire.fsList(8, "C:\\Users"));
        mine.put("fs_get", Wire.fsGet(9, job, "C:\\a.txt"));
        mine.put("fs_job_start", Wire.fsJobStart(job, "C:\\Users", 5));
        mine.put("fs_item", Wire.fsItem(job, "foto.jpg", 5, 1700000000000L));
        mine.put("fs_data", Wire.fsData(job, new byte[]{1, 2, 3, 4, 5, 9, 9}, 5));
        mine.put("fs_job_end", Wire.fsJobEnd(job, true, ""));
        mine.put("fs_job_result", Wire.fsJobResult(job, false, "Transferencia rechazada"));
        for (Map.Entry<String, byte[]> e : mine.entrySet())
            check(hex(e.getValue()).equals(fx.get(e.getKey())), e.getKey() + ": " + hex(e.getValue()) + " != " + fx.get(e.getKey()));

        int[] active = new int[1];
        List<Wire.Monitor> ms = Wire.monitors(body(unhex(fx.get("monitor_list")), 5), active);
        check(ms.size() == 2 && active[0] == 1 && ms.get(0).primary && ms.get(1).width == 1280 && "DISPLAY2".equals(ms.get(1).name), "monitores");

        ByteBuffer b = body(unhex(fx.get("fs_listing")), 36);
        Wire.FsReply r = Wire.fsReply(b);
        check(r.req == 8 && "C:\\Users".equals(r.path) && r.entries.size() == 1 && r.entries.get(0).dir && "juan".equals(r.entries.get(0).name) && !b.hasRemaining(), "listado");
        b = body(unhex(fx.get("fs_drives_reply")), 36);
        r = Wire.fsReply(b);
        check(r.req == 7 && r.path == null && r.entries.size() == 1 && "C:\\".equals(r.entries.get(0).path) && !b.hasRemaining(), "unidades");
        r = Wire.fsReply(body(unhex(fx.get("fs_error")), 36));
        check(r.req == 3 && "sin acceso".equals(r.error), "error");

        ByteBuffer j = body(Wire.fsJobStart(job, "x", 1), 37);
        check(Wire.uuid(j).equals(job), "uuid ida y vuelta");
        System.out.println("WireTest OK (" + mine.size() + " encoders, 4 decoders)");
    }
}
