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
import android.widget.Button;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.TextView;

import android.app.Activity;

public class MainActivity extends Activity implements CortexService.Listener {
    private WebView web;
    private LinearLayout error;
    private TextView errorText;
    private ProgressBar progress;
    private ScrollView setup;
    private ProgressBar dlBar;
    private TextView dlStatus;
    private Button dlQwen;
    private Button dlTiny;
    private String loadedUrl;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        setContentView(R.layout.activity_main);
        web = findViewById(R.id.webview);
        error = findViewById(R.id.error);
        errorText = findViewById(R.id.error_text);
        progress = findViewById(R.id.progress);
        setup = findViewById(R.id.setup);
        dlBar = findViewById(R.id.dl_bar);
        dlStatus = findViewById(R.id.dl_status);
        dlQwen = findViewById(R.id.dl_qwen);
        dlTiny = findViewById(R.id.dl_tiny);

        ImageButton settings = findViewById(R.id.settings);
        settings.setOnClickListener(v ->
                startActivity(new Intent(this, SettingsActivity.class)));
        findViewById(R.id.retry).setOnClickListener(v -> load());
        dlQwen.setOnClickListener(v -> startDownload(ModelStore.QWEN.id));
        dlTiny.setOnClickListener(v -> startDownload(ModelStore.TINY.id));

        configureWebView();
        load();
    }

    @Override
    protected void onResume() {
        super.onResume();
        CortexService.setListener(this);
        if (loadedUrl == null || !Prefs.url(this).equals(loadedUrl)) {
            load();
        }
    }

    @Override
    protected void onPause() {
        CortexService.setListener(null);
        super.onPause();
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
                return true;
            }

            @Override
            public void onPageStarted(WebView view, String url, Bitmap favicon) {
                showWeb();
            }

            @Override
            public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError err) {
                if (request.isForMainFrame()) {
                    showStatus(getString(R.string.cannot_reach)
                            + "\n\n" + Prefs.url(MainActivity.this), false);
                }
            }
        });
    }

    private void load() {
        String url = Prefs.url(this);
        loadedUrl = url;
        if (!Prefs.usesEmbeddedCore(this)) {
            showWeb();
            web.loadUrl(url + "/");
            return;
        }
        CortexService.setListener(this);
        CortexService.ensure(this);
        if (ModelStore.installed(this) == null) {
            showSetup();
            return;
        }
        showStatus(getString(R.string.starting_llama), true);
        new Thread(() -> {
            boolean ok = CortexService.waitUntilReady(180_000);
            runOnUiThread(() -> {
                if (ok) {
                    openUi(url);
                } else {
                    showStatus(
                            getString(R.string.cannot_start) + "\n\n" + CortexService.lastError(),
                            false
                    );
                }
            });
        }, "cortex-wait").start();
    }

    private void startDownload(String id) {
        dlQwen.setEnabled(false);
        dlTiny.setEnabled(false);
        dlBar.setVisibility(View.VISIBLE);
        dlBar.setProgress(0);
        dlStatus.setText("начинаю…");
        CortexService.setListener(this);
        CortexService.download(this, id);
    }

    private void openUi(String url) {
        showWeb();
        web.loadUrl(url + "/");
    }

    private void showWeb() {
        setup.setVisibility(View.GONE);
        error.setVisibility(View.GONE);
        progress.setVisibility(View.GONE);
        web.setVisibility(View.VISIBLE);
    }

    private void showSetup() {
        web.setVisibility(View.GONE);
        error.setVisibility(View.GONE);
        setup.setVisibility(View.VISIBLE);
        dlQwen.setEnabled(true);
        dlTiny.setEnabled(true);
    }

    private void showStatus(String msg, boolean spinning) {
        setup.setVisibility(View.GONE);
        web.setVisibility(View.GONE);
        error.setVisibility(View.VISIBLE);
        errorText.setText(msg);
        progress.setVisibility(spinning ? View.VISIBLE : View.GONE);
        findViewById(R.id.retry).setVisibility(spinning ? View.GONE : View.VISIBLE);
    }

    @Override
    public void onStatus(String msg, long got, long total) {
        runOnUiThread(() -> {
            if (setup.getVisibility() == View.VISIBLE) {
                dlBar.setVisibility(View.VISIBLE);
                if (total > 0) {
                    dlBar.setProgress((int) Math.min(1000, got * 1000 / total));
                }
                dlStatus.setText(msg);
            } else {
                errorText.setText(msg);
            }
        });
    }

    @Override
    public void onReady() {
        runOnUiThread(() -> {
            if (ModelStore.installed(this) == null) {
                showSetup();
                return;
            }
            openUi(Prefs.url(this));
        });
    }

    @Override
    public void onFailed(String msg) {
        runOnUiThread(() -> {
            dlQwen.setEnabled(true);
            dlTiny.setEnabled(true);
            if (setup.getVisibility() == View.VISIBLE) {
                dlStatus.setText(msg);
            } else {
                showStatus(msg, false);
            }
        });
    }

    @Override
    public void onBackPressed() {
        if (web.getVisibility() == View.VISIBLE && web.canGoBack()) {
            web.goBack();
        } else {
            super.onBackPressed();
        }
    }

    public class Shell {
        @JavascriptInterface
        public String token() {
            return Prefs.token(MainActivity.this);
        }

        @JavascriptInterface
        public String serverUrl() {
            return Prefs.url(MainActivity.this);
        }

        @JavascriptInterface
        public boolean modelReady() {
            return CortexService.hasLlama();
        }
    }
}
