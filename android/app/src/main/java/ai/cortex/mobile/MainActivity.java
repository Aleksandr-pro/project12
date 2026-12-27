package ai.cortex.mobile;

import android.annotation.SuppressLint;
import android.content.Intent;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Bundle;
import android.view.View;
import android.webkit.JavascriptInterface;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.TextView;

import android.app.Activity;

/**
 * Thin WebView around `cortex server`. The interface itself is served by
 * the core and can be updated without shipping a new APK.
 */
public class MainActivity extends Activity {
    private WebView web;
    private LinearLayout error;
    private TextView errorText;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        setContentView(R.layout.activity_main);
        web = findViewById(R.id.webview);
        error = findViewById(R.id.error);
        errorText = findViewById(R.id.error_text);

        ImageButton settings = findViewById(R.id.settings);
        settings.setOnClickListener(v ->
                startActivity(new Intent(this, SettingsActivity.class)));
        findViewById(R.id.retry).setOnClickListener(v -> load());

        configureWebView();
        load();
    }

    @Override
    protected void onResume() {
        super.onResume();
        // Returning from settings: pick up a new URL/token.
        if (web.getUrl() == null || !web.getUrl().startsWith(Prefs.url(this))) {
            load();
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    private void configureWebView() {
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setDatabaseEnabled(true);
        s.setAllowFileAccess(false);
        s.setAllowContentAccess(false);
        s.setMixedContentMode(WebSettings.MIXED_CONTENT_ALWAYS_ALLOW);
        s.setCacheMode(WebSettings.LOAD_NO_CACHE);
        s.setSaveFormData(false);
        web.setWebChromeClient(new WebChromeClient());
        web.addJavascriptInterface(new Shell(), "CortexShell");
        web.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                Uri uri = request.getUrl();
                Uri origin = Uri.parse(Prefs.url(MainActivity.this));
                if (uri.getHost() != null && uri.getHost().equals(origin.getHost())) {
                    return false;
                }
                // Anything else stays out of this WebView — this shell is not a browser.
                return true;
            }

            @Override
            public void onPageStarted(WebView view, String url, Bitmap favicon) {
                error.setVisibility(View.GONE);
                web.setVisibility(View.VISIBLE);
            }

            @Override
            public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError err) {
                if (request.isForMainFrame()) {
                    web.setVisibility(View.GONE);
                    error.setVisibility(View.VISIBLE);
                    errorText.setText(getString(R.string.cannot_reach)
                            + "\n\n" + Prefs.url(MainActivity.this));
                }
            }
        });
    }

    private void load() {
        error.setVisibility(View.GONE);
        web.setVisibility(View.VISIBLE);
        web.loadUrl(Prefs.url(this) + "/");
    }

    @Override
    public void onBackPressed() {
        if (web.canGoBack()) {
            web.goBack();
        } else {
            super.onBackPressed();
        }
    }

    /**
     * Read-only bridge so the page can pick up the token the user typed in
     * settings, without us intercepting POST bodies.
     */
    public class Shell {
        @JavascriptInterface
        public String token() {
            return Prefs.token(MainActivity.this);
        }

        @JavascriptInterface
        public String serverUrl() {
            return Prefs.url(MainActivity.this);
        }
    }
}
