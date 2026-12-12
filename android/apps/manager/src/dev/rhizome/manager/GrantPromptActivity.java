package dev.rhizome.manager;

import android.app.Activity;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.Typeface;
import android.os.Bundle;
import android.os.CountDownTimer;
import android.view.Gravity;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import dev.rhizome.client.Capabilities;
import dev.rhizome.client.DaemonClient;
import dev.rhizome.manager.support.PromptTimer;
import dev.rhizome.proto.Protocol.GrantList;
import dev.rhizome.proto.Protocol.HelloResponse;
import dev.rhizome.proto.Protocol.PendingRequest;
import dev.rhizome.proto.Protocol.SettingEntry;
import dev.rhizome.proto.Protocol.SettingsList;

/**
 * The "app X wants to use Rhizome" prompt. Started by the root daemon only (not exported).
 * What it shows comes from the daemon's pending list, not from the intent, and the answer goes
 * back over the socket, where the daemon checks this app's signing certificate.
 */
public final class GrantPromptActivity extends Activity {
    private String pendingId;
    private boolean answered;
    private CountDownTimer timer;
    private LinearLayout box;
    private Button allow;
    private Button deny;
    private CheckBox remember;
    private TextView countdown;

    @Override
    protected void onCreate(Bundle state) {
        // Follow the system light/dark setting (the DayNight dialog theme is not public).
        boolean night = (getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
        setTheme(night ? android.R.style.Theme_DeviceDefault_Dialog_Alert : android.R.style.Theme_DeviceDefault_Light_Dialog_Alert);
        super.onCreate(state);
        setFinishOnTouchOutside(false);
        // Hide this window from screenshots / screen recording overlays of other apps.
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
        // The pending list and the daemon's grants.prompt_timeout (for the countdown), one session.
        Daemon.run(c -> new Object[]{Daemon.list(c), promptTimeout(c)}, new Daemon.Done<Object[]>() {
            @Override
            public void ok(HelloResponse h, Object[] got) {
                GrantList l = (GrantList) got[0];
                for (PendingRequest r : l.getPendingList()) {
                    if (r.getId().equals(pendingId)) {
                        show(r, (Integer) got[1]);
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

    /** grants.prompt_timeout in use (settings.get, device.read); the default when unknown. */
    private static int promptTimeout(DaemonClient c) {
        try {
            SettingsList s = SettingsTab.get(c);
            if (s != null) {
                for (SettingEntry e : s.getSettingsList()) {
                    if (e.getKey().equals("grants.prompt_timeout")) return PromptTimer.timeoutSecs(e.getRunning());
                }
            }
        } catch (Exception ignored) {
            // an older daemon or a refusal: the countdown uses the default
        }
        return PromptTimer.DEFAULT_SECS;
    }

    private void show(PendingRequest r, int timeoutSecs) {
        box.removeAllViews();
        LinearLayout head = new LinearLayout(this);
        head.setGravity(Gravity.CENTER_VERTICAL);
        ImageView icon = new ImageView(this);
        icon.setImageDrawable(Daemon.icon(this, r.getPackage()));
        head.addView(icon, new LinearLayout.LayoutParams(dp(48), dp(48)));
        LinearLayout names = new LinearLayout(this);
        names.setOrientation(LinearLayout.VERTICAL);
        names.setPadding(dp(12), 0, 0, 0);
        TextView name = MainActivity.text(this, Daemon.label(this, r.getPackage()).toString(), 20);
        name.setTypeface(Typeface.DEFAULT_BOLD);
        names.addView(name);
        names.addView(MainActivity.text(this, r.getPackage() + " · uid " + r.getUid(), 12));
        head.addView(names);
        box.addView(head);

        TextView ask = MainActivity.text(this, "wants to use Rhizome (root) to:", 15);
        ask.setPadding(0, dp(16), 0, dp(4));
        box.addView(ask);
        for (String cap : r.getRequestedCapabilitiesList()) {
            TextView t = MainActivity.text(this, "•  " + Capabilities.describe(cap) + (Capabilities.isDangerous(cap) ? "  ⚠" : ""), 14);
            if (Capabilities.isDangerous(cap)) t.setTextColor(Color.rgb(0xd3, 0x2f, 0x2f));
            box.addView(t);
        }

        remember = new CheckBox(this);
        remember.setText("Remember my choice");
        remember.setChecked(true);
        box.addView(remember);

        countdown = MainActivity.text(this, "", 12);
        box.addView(countdown);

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
        // Avoid accidental taps on a prompt that just popped up.
        allow.setEnabled(false);
        allow.postDelayed(() -> allow.setEnabled(true), 1000);
        deny.setOnClickListener(v -> answer(false));
        allow.setOnClickListener(v -> answer(true));
        box.addView(buttons);

        // Count down to the daemon's own timeout: then the app gets TIMEOUT and the request stays
        // pending in More › App access (it is not denied), so the prompt closes.
        long left = PromptTimer.millisLeft(r.getRequestedAtMs(), timeoutSecs, System.currentTimeMillis());
        countdown.setText(PromptTimer.countdownText(left));
        timer = new CountDownTimer(left, 1_000) {
            @Override
            public void onTick(long ms) {
                countdown.setText(PromptTimer.countdownText(ms));
            }

            @Override
            public void onFinish() {
                finish(); // the daemon stops waiting on its side; the request stays pending
            }
        }.start();
    }

    private void answer(boolean yes) {
        if (answered) return;
        answered = true;
        if (timer != null) timer.cancel();
        allow.setEnabled(false);
        deny.setEnabled(false);
        boolean keep = remember.isChecked();
        Daemon.run(c -> Daemon.decide(c, pendingId, yes, keep), new Daemon.Done<GrantList>() {
            @Override
            public void ok(HelloResponse h, GrantList l) {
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

    @Override
    protected void onDestroy() {
        if (timer != null) timer.cancel();
        super.onDestroy();
    }

    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }
}
