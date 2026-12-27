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
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.Map;

/**
 * Two native processes from the APK:
 *   libllama-server.so  — the neural net (needs a GGUF on disk)
 *   libcortex.so        — memory, planner, HTTP UI
 */
public class CortexService extends Service {
    static final int PORT = 8765;
    static final int LLAMA_PORT = 8080;
    static final String ACTION_BOOT = "boot";
    static final String ACTION_DOWNLOAD = "download";
    static final String EXTRA_MODEL = "model";

    private static final String TAG = "cortex";
    private static final int NOTIF = 1;
    private static final String CHANNEL = "cortex";

    private static final Object LOCK = new Object();
    private static boolean ready;
    private static boolean llamaReady;
    private static String lastError = "";
    private static String status = "";
    private static long dlGot;
    private static long dlTotal;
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
        start(ctx, i);
    }

    static void download(Context ctx, String modelId) {
        Intent i = new Intent(ctx, CortexService.class);
        i.setAction(ACTION_DOWNLOAD);
        i.putExtra(EXTRA_MODEL, modelId);
        start(ctx, i);
    }

    private static void start(Context ctx, Intent i) {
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

    static boolean hasLlama() {
        synchronized (LOCK) {
            return llamaReady;
        }
    }

    static String lastError() {
        synchronized (LOCK) {
            return lastError == null ? "" : lastError;
        }
    }

    static String status() {
        synchronized (LOCK) {
            return status == null ? "" : status;
        }
    }

    private Process cortexProcess;
    private Process llamaProcess;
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
        String action = intent == null || intent.getAction() == null ? ACTION_BOOT : intent.getAction();
        if (ACTION_DOWNLOAD.equals(action)) {
            String id = intent.getStringExtra(EXTRA_MODEL);
            new Thread(() -> runDownload(id), "cortex-dl").start();
        } else {
            new Thread(this::boot, "cortex-boot").start();
        }
        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        destroyProc(cortexProcess);
        destroyProc(llamaProcess);
        if (wakeLock != null && wakeLock.isHeld()) {
            wakeLock.release();
        }
        synchronized (LOCK) {
            ready = false;
            llamaReady = false;
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private void runDownload(String id) {
        ModelStore.Spec spec = ModelStore.TINY.id.equals(id) ? ModelStore.TINY : ModelStore.QWEN;
        try {
            setStatus("скачиваю " + spec.title, 0, 0);
            File gguf = ModelStore.download(this, spec, (got, total, msg) -> setStatus(msg, got, total));
            setStatus("модель на диске, запускаю нейросеть…", gguf.length(), gguf.length());
            if (!startLlama(gguf, spec)) {
                return;
            }
            writeLlamaConfig(gguf, spec);
            if (!isRunning(cortexProcess)) {
                if (!startCortex()) {
                    return;
                }
            } else {
                tellCortexAboutModel(gguf, spec);
            }
            markReady();
        } catch (Exception e) {
            markFailed("не удалось скачать модель: " + e.getMessage());
        }
    }

    private void boot() {
        try {
            if (httpOk("http://127.0.0.1:" + PORT + "/api/v1/health")) {
                if (httpOk("http://127.0.0.1:" + LLAMA_PORT + "/health")) {
                    synchronized (LOCK) {
                        llamaReady = true;
                    }
                }
                markReady();
                return;
            }
            File root = ModelStore.root(this);
            if (!root.exists() && !root.mkdirs()) {
                markFailed("не удалось создать " + root.getAbsolutePath());
                return;
            }
            File model = ModelStore.installed(this);
            if (model != null) {
                setStatus("запускаю нейросеть…", 0, 0);
                if (!startLlama(model, ModelStore.specForFile(model))) {
                    return;
                }
                writeLlamaConfig(model, ModelStore.specForFile(model));
            } else {
                writeFixtureConfig();
            }
            if (!startCortex()) {
                return;
            }
            markReady();
        } catch (Exception e) {
            markFailed("не удалось запустить ядро: " + e.getMessage());
        }
    }

    private boolean startLlama(File model, ModelStore.Spec spec) {
        File bin = nativeBin("libllama-server.so");
        if (bin == null) {
            markFailed("в APK нет llama-server. Обновите приложение с GitHub Releases.");
            return false;
        }
        if (isRunning(llamaProcess) && httpOk("http://127.0.0.1:" + LLAMA_PORT + "/health")) {
            synchronized (LOCK) {
                llamaReady = true;
            }
            return true;
        }
        destroyProc(llamaProcess);
        int threads = Math.max(2, Runtime.getRuntime().availableProcessors() - 1);
        try {
            ProcessBuilder pb = new ProcessBuilder(
                    bin.getAbsolutePath(),
                    "-m", model.getAbsolutePath(),
                    "--host", "127.0.0.1",
                    "--port", String.valueOf(LLAMA_PORT),
                    "-c", "2048",
                    "-t", String.valueOf(threads),
                    "-ngl", "0"
            );
            pb.directory(ModelStore.root(this));
            pb.redirectErrorStream(true);
            withCommonEnv(pb);
            Log.i(TAG, "llama-server " + model.getName() + " threads=" + threads);
            llamaProcess = pb.start();
            startDrain(llamaProcess, "llama");
            for (int i = 0; i < 180; i++) {
                if (!isRunning(llamaProcess)) {
                    markFailed("нейросеть завершилась при загрузке (мало RAM?). См. logcat: llama");
                    return false;
                }
                if (httpOk("http://127.0.0.1:" + LLAMA_PORT + "/health")) {
                    synchronized (LOCK) {
                        llamaReady = true;
                    }
                    setStatus("нейросеть готова", 0, 0);
                    Log.i(TAG, "llama health ok");
                    return true;
                }
                if (i % 8 == 0) {
                    setStatus("загружаю веса в память… " + i + "с", 0, 0);
                }
                Thread.sleep(1000);
            }
            markFailed("нейросеть не ответила за 3 минуты");
            return false;
        } catch (Exception e) {
            markFailed("llama-server: " + e.getMessage());
            return false;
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
            File root = ModelStore.root(this);
            pb.directory(root);
            pb.redirectErrorStream(true);
            withCommonEnv(pb);
            Log.i(TAG, "cortex server in " + root.getAbsolutePath());
            cortexProcess = pb.start();
            startDrain(cortexProcess, "cortex");
            for (int i = 0; i < 60; i++) {
                if (!isRunning(cortexProcess)) {
                    markFailed("ядро завершилось сразу после запуска. См. logcat: cortex");
                    return false;
                }
                if (httpOk("http://127.0.0.1:" + PORT + "/api/v1/health")) {
                    Log.i(TAG, "cortex health ok");
                    return true;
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
        File root = ModelStore.root(this);
        env.put("CORTEX_ROOT", root.getAbsolutePath());
        env.put("HOME", root.getAbsolutePath());
        env.put("TMPDIR", getCacheDir().getAbsolutePath());
        String lib = getApplicationInfo().nativeLibraryDir;
        String lp = env.get("LD_LIBRARY_PATH");
        env.put("LD_LIBRARY_PATH", lib + (lp == null ? "" : ":" + lp));
        String path = env.get("PATH");
        env.put("PATH", "/system/bin:/system/xbin" + (path == null ? "" : ":" + path));
    }

    private void writeLlamaConfig(File model, ModelStore.Spec spec) {
        String json = "{\n"
                + "  \"backend\": \"llama-cpp\",\n"
                + "  \"base_url\": \"http://127.0.0.1:" + LLAMA_PORT + "\",\n"
                + "  \"model\": \"" + spec.cortexName + "\",\n"
                + "  \"context_window\": 2048,\n"
                + "  \"max_tokens\": 512,\n"
                + "  \"temperature\": 0.2,\n"
                + "  \"model_path\": \"" + escape(model.getAbsolutePath()) + "\",\n"
                + "  \"fixture\": { \"default\": \"\", \"rules\": [] }\n"
                + "}\n";
        writeConfig(json);
    }

    private void writeFixtureConfig() {
        File cfg = new File(ModelStore.root(this), "cortex.json");
        if (cfg.exists()) {
            return;
        }
        String json = "{\n"
                + "  \"backend\": \"fixture\",\n"
                + "  \"base_url\": \"http://127.0.0.1:" + LLAMA_PORT + "\",\n"
                + "  \"model\": \"local\",\n"
                + "  \"context_window\": 2048,\n"
                + "  \"max_tokens\": 512,\n"
                + "  \"temperature\": 0.2,\n"
                + "  \"model_path\": null,\n"
                + "  \"fixture\": {\n"
                + "    \"default\": \"Нейросеть ещё не скачана. Нажмите «Скачать модель» — без этого ask/plan это не ИИ.\",\n"
                + "    \"rules\": []\n"
                + "  }\n"
                + "}\n";
        writeConfig(json);
    }

    private void writeConfig(String json) {
        File cfg = new File(ModelStore.root(this), "cortex.json");
        try (FileOutputStream out = new FileOutputStream(cfg)) {
            out.write(json.getBytes(StandardCharsets.UTF_8));
        } catch (Exception e) {
            Log.w(TAG, "config: " + e.getMessage());
        }
    }

    private void tellCortexAboutModel(File model, ModelStore.Spec spec) {
        String body = "{"
                + "\"backend\":\"llama-cpp\","
                + "\"base_url\":\"http://127.0.0.1:" + LLAMA_PORT + "\","
                + "\"model\":\"" + spec.cortexName + "\","
                + "\"model_path\":\"" + escape(model.getAbsolutePath()) + "\","
                + "\"context_window\":2048"
                + "}";
        HttpURLConnection c = null;
        try {
            c = (HttpURLConnection) new URL("http://127.0.0.1:" + PORT + "/api/v1/model").openConnection();
            c.setRequestMethod("POST");
            c.setDoOutput(true);
            c.setConnectTimeout(3000);
            c.setReadTimeout(5000);
            c.setRequestProperty("Content-Type", "application/json");
            try (OutputStream os = c.getOutputStream()) {
                os.write(body.getBytes(StandardCharsets.UTF_8));
            }
            int code = c.getResponseCode();
            Log.i(TAG, "POST /model -> " + code);
        } catch (Exception e) {
            Log.w(TAG, "POST /model: " + e.getMessage());
        } finally {
            if (c != null) {
                c.disconnect();
            }
        }
    }

    private static String escape(String s) {
        return s.replace("\\", "\\\\").replace("\"", "\\\"");
    }

    private static boolean httpOk(String url) {
        HttpURLConnection c = null;
        try {
            c = (HttpURLConnection) url(url);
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

    private static HttpURLConnection url(String u) throws Exception {
        return (HttpURLConnection) new URL(u).openConnection();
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
            dlGot = got;
            dlTotal = total;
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
            ch.setDescription("Локальное ядро и нейросеть");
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
                .setContentText("Локальная нейросеть")
                .setSmallIcon(android.R.drawable.ic_menu_manage)
                .setContentIntent(pi)
                .setOngoing(true);
        return b.build();
    }
}
