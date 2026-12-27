package ai.cortex.mobile;

import android.content.Context;
import android.content.SharedPreferences;

/**
 * The only state the shell keeps: where the core is and the bearer token
 * for a non-loopback bind. Everything else lives in the server.
 */
final class Prefs {
    private static final String FILE = "cortex";
    private static final String URL = "server_url";
    private static final String TOKEN = "token";
    static final String DEFAULT_URL = "http://127.0.0.1:8765";

    private Prefs() {}

    private static SharedPreferences p(Context ctx) {
        return ctx.getApplicationContext().getSharedPreferences(FILE, Context.MODE_PRIVATE);
    }

    static String url(Context ctx) {
        String v = p(ctx).getString(URL, DEFAULT_URL);
        if (v == null || v.trim().isEmpty()) {
            return DEFAULT_URL;
        }
        return v.trim().replaceAll("/+$", "");
    }

    static String token(Context ctx) {
        String v = p(ctx).getString(TOKEN, "");
        return v == null ? "" : v.trim();
    }

    static void save(Context ctx, String url, String token) {
        p(ctx).edit()
                .putString(URL, url == null ? DEFAULT_URL : url.trim())
                .putString(TOKEN, token == null ? "" : token.trim())
                .apply();
    }

    /** Loopback means the core inside this APK, not a computer on the desk. */
    static boolean usesEmbeddedCore(Context ctx) {
        try {
            android.net.Uri u = android.net.Uri.parse(url(ctx));
            String host = u.getHost();
            return host == null
                    || host.equals("127.0.0.1")
                    || host.equals("localhost")
                    || host.equals("::1");
        } catch (Exception e) {
            return true;
        }
    }
}
