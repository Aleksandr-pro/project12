package ai.cortex.mobile;

import android.app.Activity;
import android.os.Bundle;
import android.widget.Button;
import android.widget.EditText;

public class SettingsActivity extends Activity {
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        setContentView(R.layout.activity_settings);

        EditText url = findViewById(R.id.url);
        EditText token = findViewById(R.id.token);
        url.setText(Prefs.url(this));
        token.setText(Prefs.token(this));

        Button save = findViewById(R.id.save);
        save.setOnClickListener(v -> {
            Prefs.save(this, url.getText().toString(), token.getText().toString());
            finish();
        });
    }
}
