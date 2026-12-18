package ar.com.dolan.agentdesk.preview;

import android.app.*;
import android.content.*;
import android.content.pm.PackageInstaller;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;
import android.widget.*;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.Locale;
import okhttp3.*;
import org.json.*;

/**
 * Actualización desde la app, como en el escritorio: baja el manifiesto firmado
 * `/api/v1/updates/android`, verifica la firma Ed25519 de los releases con la clave
 * compilada, descarga el APK comprobando tamaño y SHA-256 y se lo pasa al instalador
 * de Android (PackageInstaller). Android pide confirmación al usuario y solo acepta
 * el APK si está firmado con la misma clave que la app instalada.
 */
final class Updater {
    static final String ACTION = "ar.com.dolan.agentdesk.INSTALL_STATUS";
    static final long AUTO_EVERY_MS = 6L * 3600_000L;

    final Main app;
    boolean running;
    volatile int session = -1;
    BroadcastReceiver receiver;

    Updater(Main app) { this.app = app; }

    static String installed(Context c) {
        try { return c.getPackageManager().getPackageInfo(c.getPackageName(), 0).versionName; }
        catch (Exception e) { return "0"; }
    }

    /** Busca actualización. `manual`: lo pidió el usuario (avisa también si no hay nada). */
    void check(boolean manual) {
        if (running) return;
        long now = System.currentTimeMillis();
        if (!manual && now - app.prefs.getLong("update_checked", 0) < AUTO_EVERY_MS) return;
        running = true;
        String host = app.base;
        new Thread(() -> {
            Info info = null; String error = null;
            try { info = fetch(host); app.prefs.edit().putLong("update_checked", now).apply(); }
            catch (Exception e) { error = e instanceof SecurityException ? "La actualización no tiene una firma válida. No se instaló nada." : null; }
            Info found = info; String problem = error;
            app.runOnUiThread(() -> {
                running = false;
                if (app.isFinishing() || app.isDestroyed()) return;
                String current = installed(app);
                if (found != null && Release.newer(found.version, current)) offer(host, found, current);
                else if (problem != null) app.notifyUser(problem);
                else if (manual) app.notifyUser(found == null ? "No se pudo consultar el servidor de actualizaciones." : "Ya tenés la última versión (" + current + ").");
            });
        }, "agentdesk-update").start();
    }

    static final class Info {
        String version, filename, sha256, path;
        long size;
        final StringBuilder notes = new StringBuilder();
    }

    Info fetch(String host) throws Exception {
        Request rq = new Request.Builder().url(host + "/api/v1/updates/" + app.updateProduct()).build();
        String body;
        try (Response r = app.http.newCall(rq).execute()) {
            if (r.code() == 404) return null;
            if (!r.isSuccessful()) throw new IOException("HTTP " + r.code());
            body = r.body().string();
        }
        JSONObject signed = new JSONObject(body);
        String payload = signed.getString("payload");
        if (!Release.verify(payload.getBytes(StandardCharsets.UTF_8), Release.hex(signed.getString("signature")), Release.PUBKEY_HEX)) throw new SecurityException();
        JSONObject p = new JSONObject(payload);
        if (!app.updateProduct().equals(p.optString("product"))) throw new SecurityException();
        Info i = new Info();
        i.version = p.getString("version");
        i.filename = p.getString("filename");
        i.sha256 = p.getString("sha256").toLowerCase(Locale.ROOT);
        i.size = p.getLong("size_bytes");
        i.path = p.getString("download_path");
        if (!i.path.startsWith("/downloads/file/") || i.path.contains("..") || !i.filename.endsWith(".apk")) throw new SecurityException();
        JSONArray log = p.optJSONArray("changelog");
        String current = installed(app);
        for (int k = 0; log != null && k < log.length() && k < 4; k++) {
            JSONObject e = log.getJSONObject(k);
            if (!Release.newer(e.optString("version"), current)) continue;
            JSONArray items = e.optJSONArray("items");
            for (int j = 0; items != null && j < items.length(); j++) i.notes.append("• ").append(items.getString(j)).append('\n');
        }
        return i;
    }

    void offer(String host, Info i, String current) {
        String msg = "Tenés la " + current + ". ¿Instalar la " + i.version + " (" + String.format(Locale.ROOT, "%.1f", i.size / 1048576.0) + " MB)?"
            + (i.notes.length() > 0 ? "\n\n" + i.notes.toString().trim() : "");
        new AlertDialog.Builder(app).setTitle("Nueva versión " + i.version).setMessage(msg)
            .setNegativeButton("Más tarde", null)
            .setPositiveButton("Actualizar", (d, w) -> start(host, i)).show();
    }

    void start(String host, Info i) {
        if (Build.VERSION.SDK_INT >= 26 && !app.getPackageManager().canRequestPackageInstalls()) {
            new AlertDialog.Builder(app).setTitle("Permitir actualizaciones")
                .setMessage("Para instalar la versión nueva, Android pide permitir que " + app.appName() + " instale apps. Activalo y volvé.")
                .setNegativeButton("Cancelar", null)
                .setPositiveButton("Abrir ajustes", (d, w) -> {
                    try {
                        app.startActivity(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + app.getPackageName())));
                    } catch (Exception e) { app.notifyUser("Abrí Ajustes › Apps › " + app.appName() + " › Instalar apps desconocidas."); }
                }).show();
            return;
        }
        ProgressBar bar = new ProgressBar(app, null, android.R.attr.progressBarStyleHorizontal);
        bar.setMax(1000);
        int pad = app.dp(20);
        bar.setPadding(pad, pad, pad, pad);
        AlertDialog progress = new AlertDialog.Builder(app).setTitle("Descargando " + i.version + "…").setView(bar).setCancelable(false).show();
        new Thread(() -> {
            String problem = null;
            try { install(host, i, bar); }
            catch (SecurityException e) { problem = "El archivo descargado no coincide con el publicado. No se instaló nada."; }
            catch (Exception e) { problem = "No se pudo descargar la actualización. Probá de nuevo más tarde."; }
            String p = problem;
            app.runOnUiThread(() -> {
                if (app.isDestroyed()) return;
                progress.dismiss();
                if (p != null) app.notifyUser(p);
            });
        }, "agentdesk-update-dl").start();
    }

    void install(String host, Info i, ProgressBar bar) throws Exception {
        PackageInstaller pi = app.getPackageManager().getPackageInstaller();
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(app.getPackageName());
        params.setSize(i.size);
        int id = pi.createSession(params);
        boolean committed = false;
        try (PackageInstaller.Session s = pi.openSession(id)) {
            Request rq = new Request.Builder().url(host + i.path).build();
            try (Response r = app.http.newCall(rq).execute()) {
                if (!r.isSuccessful()) throw new IOException("HTTP " + r.code());
                MessageDigest sha = MessageDigest.getInstance("SHA-256");
                long total = 0;
                try (InputStream in = r.body().byteStream(); OutputStream out = s.openWrite("agentdesk.apk", 0, i.size)) {
                    byte[] buf = new byte[64 * 1024];
                    for (int n; (n = in.read(buf)) > 0; ) {
                        total += n;
                        if (total > i.size) throw new SecurityException();
                        sha.update(buf, 0, n);
                        out.write(buf, 0, n);
                        int pct = (int) (total * 1000 / Math.max(1, i.size));
                        app.runOnUiThread(() -> bar.setProgress(pct));
                    }
                    s.fsync(out);
                }
                if (total != i.size || !okio.ByteString.of(sha.digest()).hex().equals(i.sha256)) throw new SecurityException();
            }
            session = id;
            app.runOnUiThread(this::listen);
            Intent status = new Intent(ACTION).setPackage(app.getPackageName());
            int flags = PendingIntent.FLAG_UPDATE_CURRENT | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0);
            s.commit(PendingIntent.getBroadcast(app, id, status, flags).getIntentSender());
            committed = true;
        } finally {
            if (!committed) try { pi.abandonSession(id); } catch (Exception ignored) {}
        }
    }

    /** Recibe el estado de la instalación: Android pide confirmación con una pantalla propia. */
    void listen() {
        if (receiver != null) return;
        receiver = new BroadcastReceiver() {
            @Override public void onReceive(Context c, Intent intent) {
                // Solo la sesión que abrimos nosotros (en Android 12 o anterior el receptor es público).
                if (session < 0 || intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -2) != session) return;
                int st = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
                if (st == PackageInstaller.STATUS_PENDING_USER_ACTION) {
                    Intent confirm = intent.getParcelableExtra(Intent.EXTRA_INTENT);
                    if (confirm != null) try { app.startActivity(confirm); } catch (Exception ignored) {}
                } else if (st != PackageInstaller.STATUS_SUCCESS && st != PackageInstaller.STATUS_FAILURE_ABORTED) {
                    String m = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE);
                    app.notifyUser("Android no instaló la actualización" + (m != null ? ": " + m : "."));
                }
            }
        };
        IntentFilter f = new IntentFilter(ACTION);
        if (Build.VERSION.SDK_INT >= 33) app.registerReceiver(receiver, f, Context.RECEIVER_NOT_EXPORTED);
        else app.registerReceiver(receiver, f);
    }

    void close() {
        if (receiver != null) try { app.unregisterReceiver(receiver); } catch (Exception ignored) {}
        receiver = null;
    }
}
