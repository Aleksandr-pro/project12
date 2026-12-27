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
 * Runs the cortex binary that ships inside the APK (libcortex.so) and keeps
 * it alive as a foreground service. 127.0.0.1 on the phone is *this* process,
 * not a computer on the desk.
 */
public class CortexService extends Service {
    static final int PORT = 8765;
    private static final String TAG = "cortex";
    private static final int NOTIF = 1;
    private static final String CHANNEL = "cortex";

    private static final Object LOCK = new Object();
    private static boolean ready;
    private static String lastError = "";

    private Process process;
    private Thread waiter;

    static void ensure(Context ctx) {
        Intent i = new Intent(ctx, CortexService.class);
        if (Build.VERSION.SDK_INT >= 26) {
            ctx.startForegroundService(i);
        } else {
            ctx.startService(i);
        }
    }

    static boolean waitUntilReady(long timeoutMs) {
        long deadline = System.currentTimeMillis() + timeoutMs;
        synchronized (LOCK) {
            while (!ready && System.currentTimeMillis() < deadline) {
                try {
                    LOCK.wait(200);
                } catch (InterruptedException e) {
                    break;
                }
            }
            return ready;
        }
    }

    static String lastError() {
        synchronized (LOCK) {
            return lastError == null ? "" : lastError;
        }
    }

    static boolean isHealthy() {
        HttpURLConnection c = null;
        try {
            c = (HttpURLConnection) new URL("http://127.0.0.1:" + PORT + "/api/v1/health").openConnection();
            c.setConnectTimeout(400);
            c.setReadTimeout(400);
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

    private static void markReady() {
        synchronized (LOCK) {
            ready = true;
            lastError = "";
            LOCK.notifyAll();
        }
    }

    private static void markFailed(String msg) {
        Log.e(TAG, msg);
        synchronized (LOCK) {
            ready = false;
            lastError = msg;
            LOCK.notifyAll();
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        startAsForeground();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        startAsForeground();
        if (isRunning() && isHealthy()) {
            markReady();
            return START_STICKY;
        }
        if (waiter == null || !waiter.isAlive()) {
            waiter = new Thread(this::boot, "cortex-boot");
            waiter.start();
        }
        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        if (process != null) {
            process.destroy();
            process = null;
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
            if (isHealthy()) {
                markReady();
                return;
            }
            File bin = new File(getApplicationInfo().nativeLibraryDir, "libcortex.so");
            if (!bin.exists()) {
                markFailed("в APK нет ядра (libcortex.so). Нужна сборка с GitHub Actions.");
                return;
            }
            File root = new File(getFilesDir(), "cortex");
            if (!root.exists() && !root.mkdirs()) {
                markFailed("не удалось создать " + root.getAbsolutePath());
                return;
            }
            writeDefaultConfig(root);

            ProcessBuilder pb = new ProcessBuilder(
                    bin.getAbsolutePath(),
                    "server",
                    "--bind", "127.0.0.1",
                    "--port", String.valueOf(PORT)
            );
            pb.directory(root);
            pb.redirectErrorStream(true);
            Map<String, String> env = pb.environment();
            env.put("CORTEX_ROOT", root.getAbsolutePath());
            env.put("HOME", root.getAbsolutePath());
            env.put("TMPDIR", getCacheDir().getAbsolutePath());
            String path = env.get("PATH");
            env.put("PATH", "/system/bin:/system/xbin" + (path == null ? "" : ":" + path));

            Log.i(TAG, "starting " + bin.getAbsolutePath() + " in " + root.getAbsolutePath());
            process = pb.start();
            Thread logger = new Thread(() -> drain(process), "cortex-log");
            logger.setDaemon(true);
            logger.start();

            for (int i = 0; i < 60; i++) {
                if (!isRunning()) {
                    markFailed("ядро завершилось сразу после запуска. См. logcat: cortex");
                    return;
                }
                if (isHealthy()) {
                    Log.i(TAG, "health ok");
                    markReady();
                    return;
                }
                try {
                    Thread.sleep(250);
                } catch (InterruptedException e) {
                    return;
                }
            }
            markFailed("ядро не ответило на http://127.0.0.1:" + PORT + " за 15 с");
        } catch (Exception e) {
            markFailed("не удалось запустить ядро: " + e.getMessage());
        }
    }

    private boolean isRunning() {
        if (process == null) {
            return false;
        }
        try {
            process.exitValue();
            return false;
        } catch (IllegalThreadStateException e) {
            return true;
        }
    }

    private void drain(Process p) {
        try (BufferedReader r = new BufferedReader(new InputStreamReader(p.getInputStream(), StandardCharsets.UTF_8))) {
            String line;
            while ((line = r.readLine()) != null) {
                Log.i(TAG, line);
            }
        } catch (Exception e) {
            Log.w(TAG, "log drain: " + e.getMessage());
        }
    }

    /**
     * First launch on a phone has no llama-server. Use the fixture backend so
     * memory/search work and answers are honestly labelled as a fixture, not
     * as a hanging connection to 127.0.0.1:8080.
     */
    private void writeDefaultConfig(File root) {
        File cfg = new File(root, "cortex.json");
        if (cfg.exists()) {
            return;
        }
        String json = "{\n"
                + "  \"backend\": \"fixture\",\n"
                + "  \"base_url\": \"http://127.0.0.1:8080\",\n"
                + "  \"model\": \"local\",\n"
                + "  \"context_window\": 8192,\n"
                + "  \"max_tokens\": 1024,\n"
                + "  \"temperature\": 0.2,\n"
                + "  \"model_path\": null,\n"
                + "  \"fixture\": {\n"
                + "    \"default\": \"На этом телефоне нет локальной модели. Память и поиск работают; ответ модели появится после настройки во вкладке «Ещё».\",\n"
                + "    \"rules\": []\n"
                + "  }\n"
                + "}\n";
        try (FileOutputStream out = new FileOutputStream(cfg)) {
            out.write(json.getBytes(StandardCharsets.UTF_8));
        } catch (Exception e) {
            Log.w(TAG, "default config: " + e.getMessage());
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
            ch.setDescription("Локальное ядро");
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
                .setContentText("Локальное ядро запущено")
                .setSmallIcon(android.R.drawable.ic_menu_manage)
                .setContentIntent(pi)
                .setOngoing(true);
        return b.build();
    }
}
