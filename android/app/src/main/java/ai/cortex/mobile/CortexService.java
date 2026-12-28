package ai.cortex.mobile;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.util.Log;

import java.io.BufferedReader;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStreamReader;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.Map;

/**
 * One native process: libcortex.so — HTTP core + our Rust neural net.
 * No llama.cpp, no downloaded GGUF.
 */
public class CortexService extends Service {
    static final int PORT = 8765;
    static final String ACTION_BOOT = "boot";

    private static final String TAG = "cortex";
    private static final int NOTIF = 1;
    private static final String CHANNEL = "cortex";

    private static final Object LOCK = new Object();
    private static boolean ready;
    private static String lastError = "";
    private static String status = "";
    private static Listener listener;

    interface Listener {
        void onStatus(String msg, long got, long total);
        void onReady();
        void onFailed(String msg);
    }

    static void setListener(Listener l) {
        synchronized (LOCK) {
            listener = l;
        }
    }

    static void ensure(Context ctx) {
        Intent i = new Intent(ctx, CortexService.class);
        i.setAction(ACTION_BOOT);
        if (Build.VERSION.SDK_INT >= 26) {
            ctx.startForegroundService(i);
        } else {
            ctx.startService(i);
        }
    }

    static boolean waitUntilReady(long timeoutMs) {
        long deadline = System.currentTimeMillis() + timeoutMs;
        synchronized (LOCK) {
            while (!ready && lastError.isEmpty() && System.currentTimeMillis() < deadline) {
                try {
                    LOCK.wait(200);
                } catch (InterruptedException e) {
                    break;
                }
            }
            return ready;
        }
    }

    static boolean isReady() {
        synchronized (LOCK) {
            return ready;
        }
    }

    static String lastError() {
        synchronized (LOCK) {
            return lastError == null ? "" : lastError;
        }
    }

    static File dataRoot(Context ctx) {
        return new File(ctx.getFilesDir(), "cortex");
    }

    private Process cortexProcess;
    private PowerManager.WakeLock wakeLock;

    @Override
    public void onCreate() {
        super.onCreate();
        startAsForeground();
        try {
            PowerManager pm = (PowerManager) getSystemService(POWER_SERVICE);
            if (pm != null) {
                wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "cortex:core");
                wakeLock.acquire();
            }
        } catch (Exception e) {
            Log.w(TAG, "wakelock: " + e.getMessage());
        }
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        startAsForeground();
        new Thread(this::boot, "cortex-boot").start();
        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        destroyProc(cortexProcess);
        if (wakeLock != null && wakeLock.isHeld()) {
            wakeLock.release();
        }
        synchronized (LOCK) {
            ready = false;
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private void boot() {
        try {
            if (httpOk("http://127.0.0.1:" + PORT + "/api/v1/health")) {
                markReady();
                return;
            }
            File root = dataRoot(this);
            if (!root.exists() && !root.mkdirs()) {
                markFailed("не удалось создать " + root.getAbsolutePath());
                return;
            }
            writeNativeConfig();
            if (!startCortex()) {
                return;
            }
            markReady();
        } catch (Exception e) {
            markFailed("не удалось запустить ядро: " + e.getMessage());
        }
    }

    private boolean startCortex() {
        File bin = nativeBin("libcortex.so");
        if (bin == null) {
            markFailed("в APK нет ядра (libcortex.so).");
            return false;
        }
        if (isRunning(cortexProcess) && httpOk("http://127.0.0.1:" + PORT + "/api/v1/health")) {
            return true;
        }
        try {
            ProcessBuilder pb = new ProcessBuilder(
                    bin.getAbsolutePath(),
                    "server",
                    "--bind", "127.0.0.1",
                    "--port", String.valueOf(PORT)
            );
            File root = dataRoot(this);
            pb.directory(root);
            pb.redirectErrorStream(true);
            withCommonEnv(pb);
            Log.i(TAG, "cortex server in " + root.getAbsolutePath());
            setStatus("запускаю свою нейросеть…", 0, 0);
            cortexProcess = pb.start();
            startDrain(cortexProcess, "cortex");
            for (int i = 0; i < 90; i++) {
                if (!isRunning(cortexProcess)) {
                    markFailed("ядро завершилось сразу после запуска. См. logcat: cortex");
                    return false;
                }
                if (httpOk("http://127.0.0.1:" + PORT + "/api/v1/health")) {
                    Log.i(TAG, "cortex health ok");
                    return true;
                }
                if (i % 8 == 0) {
                    setStatus("создаю веса сети… " + i + "с", 0, 0);
                }
                Thread.sleep(250);
            }
            markFailed("ядро не ответило на :" + PORT);
            return false;
        } catch (Exception e) {
            markFailed("cortex: " + e.getMessage());
            return false;
        }
    }

    private File nativeBin(String name) {
        File bin = new File(getApplicationInfo().nativeLibraryDir, name);
        return bin.exists() ? bin : null;
    }

    private void withCommonEnv(ProcessBuilder pb) {
        Map<String, String> env = pb.environment();
        File root = dataRoot(this);
        env.put("CORTEX_ROOT", root.getAbsolutePath());
        env.put("HOME", root.getAbsolutePath());
        env.put("TMPDIR", getCacheDir().getAbsolutePath());
        String lib = getApplicationInfo().nativeLibraryDir;
        String lp = env.get("LD_LIBRARY_PATH");
        env.put("LD_LIBRARY_PATH", lib + (lp == null ? "" : ":" + lp));
        String path = env.get("PATH");
        env.put("PATH", "/system/bin:/system/xbin" + (path == null ? "" : ":" + path));
    }

    private void writeNativeConfig() {
        File root = dataRoot(this);
        File cfg = new File(root, "cortex.json");
        File weights = new File(root, "cortex.cortexnet");
        if (cfg.exists()) {
            try {
                java.io.FileInputStream in = new java.io.FileInputStream(cfg);
                byte[] raw = new byte[(int) Math.min(cfg.length(), 65536)];
                int n = in.read(raw);
                in.close();
                String t = new String(raw, 0, Math.max(0, n), StandardCharsets.UTF_8);
                if (t.contains("\"native\"")) {
                    return;
                }
            } catch (Exception e) {
                Log.w(TAG, "read config: " + e.getMessage());
            }
        }
        String json = "{\n"
                + "  \"backend\": \"native\",\n"
                + "  \"base_url\": \"\",\n"
                + "  \"model\": \"cortex-native\",\n"
                + "  \"context_window\": 128,\n"
                + "  \"max_tokens\": 64,\n"
                + "  \"temperature\": 0.8,\n"
                + "  \"model_path\": \"" + escape(weights.getAbsolutePath()) + "\",\n"
                + "  \"fixture\": { \"default\": \"\", \"rules\": [] }\n"
                + "}\n";
        try (FileOutputStream out = new FileOutputStream(cfg)) {
            out.write(json.getBytes(StandardCharsets.UTF_8));
        } catch (Exception e) {
            Log.w(TAG, "config: " + e.getMessage());
        }
    }

    private static String escape(String s) {
        return s.replace("\\", "\\\\").replace("\"", "\\\"");
    }

    private static boolean httpOk(String url) {
        HttpURLConnection c = null;
        try {
            c = (HttpURLConnection) new URL(url).openConnection();
            c.setConnectTimeout(400);
            c.setReadTimeout(800);
            c.setUseCaches(false);
            return c.getResponseCode() == 200;
        } catch (Exception e) {
            return false;
        } finally {
            if (c != null) {
                c.disconnect();
            }
        }
    }

    private boolean isRunning(Process p) {
        if (p == null) {
            return false;
        }
        try {
            p.exitValue();
            return false;
        } catch (IllegalThreadStateException e) {
            return true;
        }
    }

    private void destroyProc(Process p) {
        if (p == null) {
            return;
        }
        p.destroy();
        try {
            p.waitFor();
        } catch (InterruptedException ignored) {
        }
    }

    private void startDrain(Process p, String tag) {
        Thread t = new Thread(() -> {
            try (BufferedReader r = new BufferedReader(new InputStreamReader(p.getInputStream(), StandardCharsets.UTF_8))) {
                String line;
                while ((line = r.readLine()) != null) {
                    Log.i(tag, line);
                }
            } catch (Exception e) {
                Log.w(tag, "drain: " + e.getMessage());
            }
        }, tag + "-log");
        t.setDaemon(true);
        t.start();
    }

    private void setStatus(String msg, long got, long total) {
        Log.i(TAG, msg);
        Listener l;
        synchronized (LOCK) {
            status = msg;
            l = listener;
        }
        if (l != null) {
            l.onStatus(msg, got, total);
        }
    }

    private void markReady() {
        Listener l;
        synchronized (LOCK) {
            ready = true;
            lastError = "";
            status = "готово";
            l = listener;
            LOCK.notifyAll();
        }
        if (l != null) {
            l.onReady();
        }
    }

    private void markFailed(String msg) {
        Log.e(TAG, msg);
        Listener l;
        synchronized (LOCK) {
            ready = false;
            lastError = msg;
            status = msg;
            l = listener;
            LOCK.notifyAll();
        }
        if (l != null) {
            l.onFailed(msg);
        }
    }

    private void startAsForeground() {
        try {
            Notification n = notification();
            if (Build.VERSION.SDK_INT >= 34) {
                startForeground(NOTIF, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
            } else {
                startForeground(NOTIF, n);
            }
        } catch (Exception e) {
            Log.w(TAG, "startForeground: " + e.getMessage());
        }
    }

    private Notification notification() {
        if (Build.VERSION.SDK_INT >= 26) {
            NotificationChannel ch = new NotificationChannel(
                    CHANNEL, "cortex", NotificationManager.IMPORTANCE_LOW);
            ch.setDescription("Локальное ядро и своя нейросеть");
            NotificationManager nm = getSystemService(NotificationManager.class);
            if (nm != null) {
                nm.createNotificationChannel(ch);
            }
        }
        Intent open = new Intent(this, MainActivity.class);
        int flags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= 23) {
            flags |= PendingIntent.FLAG_IMMUTABLE;
        }
        PendingIntent pi = PendingIntent.getActivity(this, 0, open, flags);
        Notification.Builder b;
        if (Build.VERSION.SDK_INT >= 26) {
            b = new Notification.Builder(this, CHANNEL);
        } else {
            b = new Notification.Builder(this);
        }
        b.setContentTitle("cortex")
                .setContentText("Своя нейросеть на Rust")
                .setSmallIcon(android.R.drawable.ic_menu_manage)
                .setContentIntent(pi)
                .setOngoing(true);
        return b.build();
    }
}
