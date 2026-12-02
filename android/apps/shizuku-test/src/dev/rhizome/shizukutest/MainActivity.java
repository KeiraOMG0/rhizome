package dev.rhizome.shizukutest;

import android.app.Activity;
import android.os.Bundle;
import android.os.IBinder;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

/**
 * Buttons for each step of the emulator test plan (docs/SHIZUKU.md); results are shown here and
 * printed to logcat (tag System.out, prefix "shizuku-test:"). Binder calls run off the UI thread.
 */
public final class MainActivity extends Activity {
    private TextView out;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        int pad = (int) (16 * getResources().getDisplayMetrics().density);
        root.setPadding(pad, pad, pad, pad);
        add(root, "Status", () -> Client.log("binder alive=" + Client.alive() + " server uid=" + Client.serverUid + " version=" + Client.serverVersion + " granted=" + Client.granted));
        add(root, "Attach again", () -> Client.attach(getPackageName()));
        add(root, "Request permission", () -> Client.requestPermission(42));
        add(root, "getUid / getVersion", () -> Client.log("getUid=" + Client.intCall(4) + " getVersion=" + Client.intCall(3)));
        add(root, "newProcess: id", () -> Client.log("id: " + Client.run("id")));
        add(root, "getSystemProperty ro.build.version.sdk", () -> Client.log("sdk=" + Client.getSystemProperty("ro.build.version.sdk")));
        add(root, "transactRemote: package service descriptor", () -> Client.log("descriptor via server: " + Client.remoteDescriptor(packageService())));
        out = new TextView(this);
        out.setTextIsSelectable(true);
        root.addView(out);
        ScrollView sv = new ScrollView(this);
        sv.addView(root);
        setContentView(sv);
        Client.listen(s -> runOnUiThread(() -> out.append(s + "\n")));
        Client.log("started; waiting for the server binder (sent on app start by Rhizome)");
    }

    private static IBinder packageService() throws Exception {
        // what Shizuku apps do (SystemServiceHelper.getSystemService): ServiceManager by reflection
        Class<?> sm = Class.forName("android.os.ServiceManager");
        return (IBinder) sm.getMethod("getService", String.class).invoke(null, "package");
    }

    interface Step {
        void run() throws Exception;
    }

    private void add(LinearLayout root, String label, Step step) {
        Button b = new Button(this);
        b.setText(label);
        b.setOnClickListener(v -> new Thread(() -> {
            try {
                step.run();
            } catch (Exception e) {
                Client.log(label + " failed: " + e);
            }
        }).start());
        root.addView(b);
    }
}
