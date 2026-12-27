package ai.cortex.mobile;

import android.content.Context;
import android.util.Log;

import java.io.BufferedInputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.net.HttpURLConnection;
import java.net.URL;

/**
 * The neural net is a file, not the APK. Budget: 2 GB on disk, same as desktop.
 */
final class ModelStore {
    static final long LIMIT_BYTES = 2L * 1024L * 1024L * 1024L;
    private static final String TAG = "cortex-model";

    static final class Spec {
        final String id;
        final String filename;
        final String url;
        final String title;
        final String hint;
        final String cortexName;

        Spec(String id, String filename, String url, String title, String hint, String cortexName) {
            this.id = id;
            this.filename = filename;
            this.url = url;
            this.title = title;
            this.hint = hint;
            this.cortexName = cortexName;
        }
    }

    /** Default: coder model, Q4 so a phone has RAM left for the KV cache. */
    static final Spec QWEN = new Spec(
            "qwen-1.5b-q4",
            "qwen2.5-coder-1.5b-instruct-q4_k_m.gguf",
            "https://huggingface.co/Qwen/Qwen2.5-Coder-1.5B-Instruct-GGUF/resolve/main/qwen2.5-coder-1.5b-instruct-q4_k_m.gguf",
            "Qwen2.5-Coder 1.5B",
            "~1 ГБ · программирование · полностью локально",
            "qwen2.5-coder-1.5b"
    );

    static final Spec TINY = new Spec(
            "tinyllama-1.1b-q4",
            "tinyllama-1.1b-chat-v1.0.Q4_K_M.gguf",
            "https://huggingface.co/TheBloke/TinyLlama-1.1B-Chat-v1.0-GGUF/resolve/main/tinyllama-1.1b-chat-v1.0.Q4_K_M.gguf",
            "TinyLlama 1.1B",
            "~0.7 ГБ · легче, слабее в коде",
            "tinyllama-1.1b"
    );

    interface Progress {
        void onProgress(long got, long total, String msg);
    }

    private ModelStore() {}

    static File root(Context ctx) {
        return new File(ctx.getFilesDir(), "cortex");
    }

    static File modelsDir(Context ctx) {
        File d = new File(root(ctx), "models");
        if (!d.exists() && !d.mkdirs()) {
            Log.w(TAG, "cannot mkdir " + d);
        }
        return d;
    }

    static File fileFor(Context ctx, Spec spec) {
        return new File(modelsDir(ctx), spec.filename);
    }

    /** First complete GGUF in the models directory, or null. */
    static File installed(Context ctx) {
        File dir = modelsDir(ctx);
        File[] files = dir.listFiles((d, name) -> name.endsWith(".gguf") && !name.endsWith(".part"));
        if (files == null || files.length == 0) {
            return null;
        }
        File best = files[0];
        for (File f : files) {
            if (f.length() > best.length()) {
                best = f;
            }
        }
        if (best.length() < 10_000_000L) {
            return null;
        }
        return best;
    }

    static Spec specForFile(File f) {
        if (f == null) {
            return QWEN;
        }
        if (f.getName().equals(TINY.filename)) {
            return TINY;
        }
        return QWEN;
    }

    static File download(Context ctx, Spec spec, Progress progress) throws IOException {
        File dest = fileFor(ctx, spec);
        if (dest.exists() && dest.length() > 10_000_000L) {
            if (progress != null) {
                progress.onProgress(dest.length(), dest.length(), "уже скачано");
            }
            return dest;
        }
        File part = new File(dest.getAbsolutePath() + ".part");
        long have = part.exists() ? part.length() : 0L;

        HttpURLConnection c = open(spec.url, have);
        int code = c.getResponseCode();
        if (code == 416 && have > 0 && part.exists()) {
            c.disconnect();
            if (!part.renameTo(dest)) {
                throw new IOException("не удалось переименовать докачанный файл");
            }
            return dest;
        }
        if (code != 200 && code != 206) {
            throw new IOException("HTTP " + code + " с " + spec.url);
        }
        long total = have;
        long cl = c.getContentLengthLong();
        if (cl > 0) {
            total = have + cl;
        }
        if (total > LIMIT_BYTES) {
            c.disconnect();
            throw new IOException("модель больше 2 ГБ (" + gb(total) + " ГБ). Это запрещено бюджетом.");
        }
        if (progress != null) {
            progress.onProgress(have, total, "скачиваю " + spec.title);
        }

        try (BufferedInputStream in = new BufferedInputStream(c.getInputStream());
             FileOutputStream out = new FileOutputStream(part, have > 0 && code == 206)) {
            byte[] buf = new byte[64 * 1024];
            long got = have;
            long lastUi = 0;
            int n;
            while ((n = in.read(buf)) >= 0) {
                out.write(buf, 0, n);
                got += n;
                if (got > LIMIT_BYTES) {
                    throw new IOException("скачивание превысило 2 ГБ, останавливаю");
                }
                if (progress != null && got - lastUi > 2_000_000L) {
                    lastUi = got;
                    progress.onProgress(got, total, gb(got) + " / " + (total > 0 ? gb(total) : "?") + " ГБ");
                }
            }
            out.flush();
        } finally {
            c.disconnect();
        }
        if (part.length() > LIMIT_BYTES) {
            //noinspection ResultOfMethodCallIgnored
            part.delete();
            throw new IOException("файл больше 2 ГБ");
        }
        if (dest.exists()) {
            //noinspection ResultOfMethodCallIgnored
            dest.delete();
        }
        if (!part.renameTo(dest)) {
            throw new IOException("не удалось сохранить модель");
        }
        if (progress != null) {
            progress.onProgress(dest.length(), dest.length(), "готово " + gb(dest.length()) + " ГБ");
        }
        return dest;
    }

    private static HttpURLConnection open(String url, long resumeFrom) throws IOException {
        URL u = new URL(url);
        HttpURLConnection c = (HttpURLConnection) u.openConnection();
        c.setInstanceFollowRedirects(true);
        c.setConnectTimeout(30_000);
        c.setReadTimeout(120_000);
        c.setRequestProperty("User-Agent", "cortex-android/0.2");
        c.setRequestProperty("Accept-Encoding", "identity");
        if (resumeFrom > 0) {
            c.setRequestProperty("Range", "bytes=" + resumeFrom + "-");
        }
        return c;
    }

    static String gb(long bytes) {
        return String.format(java.util.Locale.US, "%.2f", bytes / 1073741824.0);
    }
}
