package dev.rhizome.manager;

import android.app.Activity;
import android.content.res.Configuration;
import android.graphics.Typeface;
import android.os.Bundle;
import android.view.Gravity;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.RadioButton;
import android.widget.RadioGroup;
import android.widget.TextView;

import dev.rhizome.proto.Protocol.HelloResponse;
import dev.rhizome.proto.Protocol.ShizukuApp;
import dev.rhizome.proto.Protocol.ShizukuAppList;
import dev.rhizome.proto.Protocol.ShizukuStatus;

/**
 * "App X wants Shizuku access" prompt with the level choice (Shell, default / Root). Started by
 * the root daemon only (not exported). What it shows comes from the daemon (shizuku.apps), not
 * from the intent; the answer goes back with shizuku.decide, which the daemon accepts only from
 * the genuine manager (certificate pin).
 */
public final class ShizukuPromptActivity extends Activity {
    private String pendingId;
    private boolean answered;
    private LinearLayout box;
    private Button allow;
    private Button deny;
    private CheckBox remember;
    private RadioButton root;

    @Override
    protected void onCreate(Bundle state) {
        boolean night = (getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
        setTheme(night ? android.R.style.Theme_DeviceDefault_Dialog_Alert : android.R.style.Theme_DeviceDefault_Light_Dialog_Alert);
        super.onCreate(state);
        setFinishOnTouchOutside(false);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        pendingId = getIntent().getStringExtra("id");
        box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        int p = dp(20);
        box.setPadding(p, p, p, p);
        box.addView(MainActivity.text(this, "Loading request…", 15));
        setContentView(box);
        if (pendingId == null) {
            finish();
            return;
        }
        Daemon.run(c -> new Object[]{Shizuku.status(c), Shizuku.apps(c)}, new Daemon.Done<Object[]>() {
            @Override
            public void ok(HelloResponse h, Object[] r) {
                for (ShizukuApp app : ((ShizukuAppList) r[1]).getAppsList()) {
                    if (app.getPendingId().equals(pendingId)) {
                        show(app, Shizuku.shellUsable((ShizukuStatus) r[0]));
                        return;
                    }
                }
                message("This request was already answered or has expired.");
            }

            @Override
            public void failed(Exception e) {
                message(Daemon.explain(e));
            }
        });
    }

    private void show(ShizukuApp app, boolean shellUsable) {
        box.removeAllViews();
        LinearLayout head = new LinearLayout(this);
        head.setGravity(Gravity.CENTER_VERTICAL);
        ImageView icon = new ImageView(this);
        icon.setImageDrawable(Daemon.icon(this, app.getPackage()));
        head.addView(icon, new LinearLayout.LayoutParams(dp(48), dp(48)));
        LinearLayout names = new LinearLayout(this);
        names.setOrientation(LinearLayout.VERTICAL);
        names.setPadding(dp(12), 0, 0, 0);
        TextView name = MainActivity.text(this, Daemon.label(this, app.getPackage()).toString(), 20);
        name.setTypeface(Typeface.DEFAULT_BOLD);
        names.addView(name);
        names.addView(MainActivity.text(this, app.getPackage() + " · uid " + app.getUid(), 12));
        head.addView(names);
        box.addView(head);

        TextView ask = MainActivity.text(this, "wants Shizuku access through Rhizome. Give it:", 15);
        ask.setPadding(0, dp(16), 0, dp(4));
        box.addView(ask);
        RadioGroup levels = new RadioGroup(this);
        RadioButton shell = new RadioButton(this);
        shell.setId(1);
        shell.setText("Shell: what adb can do (recommended)");
        shell.setEnabled(shellUsable);
        root = new RadioButton(this);
        root.setId(2);
        root.setText("Root: everything (uid 0)  ⚠");
        root.setTextColor(Ui.RED);
        levels.addView(shell);
        levels.addView(root);
        levels.check(shellUsable ? 1 : 2);
        box.addView(levels);
        if (!shellUsable) box.addView(MainActivity.text(this, "The shell level is not available on this device.", 12));

        remember = new CheckBox(this);
        remember.setText("Remember my choice");
        remember.setChecked(true);
        box.addView(remember);

        LinearLayout buttons = new LinearLayout(this);
        buttons.setGravity(Gravity.END);
        deny = new Button(this);
        deny.setText("Deny");
        allow = new Button(this);
        allow.setText("Allow");
        for (Button b : new Button[]{deny, allow}) {
            b.setFilterTouchesWhenObscured(true); // ignore taps when another window covers us
            buttons.addView(b);
        }
        allow.setEnabled(false);
        allow.postDelayed(() -> allow.setEnabled(true), 1000);
        deny.setOnClickListener(v -> answer(false));
        allow.setOnClickListener(v -> answer(true));
        box.addView(buttons);
    }

    private void answer(boolean yes) {
        if (answered) return;
        answered = true;
        allow.setEnabled(false);
        deny.setEnabled(false);
        boolean keep = remember.isChecked();
        String level = root.isChecked() ? "root" : "shell";
        Daemon.run(c -> Shizuku.decide(c, pendingId, yes, level, keep), new Daemon.Done<ShizukuAppList>() {
            @Override
            public void ok(HelloResponse h, ShizukuAppList l) {
                finish();
            }

            @Override
            public void failed(Exception e) {
                message(Daemon.explain(e));
            }
        });
    }

    private void message(String s) {
        box.removeAllViews();
        box.addView(MainActivity.text(this, s, 15));
        Button ok = new Button(this);
        ok.setText("OK");
        ok.setOnClickListener(v -> finish());
        box.addView(ok);
    }

    @Override
    public void onBackPressed() {
        // Back = deny this time (not remembered).
        if (allow != null && !answered) {
            remember.setChecked(false);
            answer(false);
        } else {
            super.onBackPressed();
        }
    }

    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }
}
