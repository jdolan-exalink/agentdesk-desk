package ar.com.dolan.agentdesk.preview;

/**
 * Rutas del explorador remoto y lectura de unidades NAL de H.264 (lógica pura, sin Android).
 *
 *   javac -cp "android.jar:..." -d out apps/android/src/*.java apps/android/tests/ViewerTest.java
 *   java -cp "android.jar:...:out" ar.com.dolan.agentdesk.preview.ViewerTest
 */
public class ViewerTest {
    static void eq(Object a, Object b) { if (a == null ? b != null : !a.equals(b)) throw new AssertionError(a + " != " + b); }

    public static void main(String[] x) {
        eq(Files.join("C:\\", "Users"), "C:\\Users");
        eq(Files.join("C:\\Users", "juan"), "C:\\Users\\juan");
        eq(Files.join("/home", "juan"), "/home/juan");
        eq(Files.join("/", "etc"), "/etc");
        eq(Files.parent("C:\\Users\\juan"), "C:\\Users");
        eq(Files.parent("C:\\Users"), "C:\\");
        eq(Files.parent("C:\\"), null);
        eq(Files.parent("/home/juan"), "/home");
        eq(Files.parent("/home"), "/");
        eq(Files.parent("/"), null);
        eq(Files.size(1536), "1.5 KB");

        byte[] au = {0, 0, 0, 1, 0x67, 1, 2, 3, 0, 0, 0, 1, 0x68, 4, 5, 0, 0, 1, 0x65, 9, 9};
        eq(H264.has(au, 0, au.length, 5), true);
        eq(H264.has(au, 0, au.length, 1), false);
        eq(java.util.Arrays.toString(H264.nal(au, 0, au.length, 7)), java.util.Arrays.toString(new byte[]{0, 0, 0, 1, 0x67, 1, 2, 3}));
        eq(java.util.Arrays.toString(H264.nal(au, 0, au.length, 8)), java.util.Arrays.toString(new byte[]{0, 0, 0, 1, 0x68, 4, 5}));
        eq(H264.nal(au, 0, au.length, 6), null);
        System.out.println("ViewerTest OK");
    }
}
