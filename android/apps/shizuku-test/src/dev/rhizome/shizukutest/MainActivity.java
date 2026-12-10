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
        add(root, "checkSelfPermission / rationale", () -> Client.log("checkSelfPermission=" + Client.boolCall(16) + " shouldShowRationale=" + Client.boolCall(17)));
        add(root, "getSELinuxContext", () -> Client.log("server context=" + Client.getSELinuxContext()));
        add(root, "bindUserService", () -> Client.log("addUserService=" + Client.addUserService(getPackageName(), false, false)));
        add(root, "peekUserService", () -> Client.log("peekUserService=" + Client.addUserService(getPackageName(), false, true)));
        add(root, "User service: whoami", () -> Client.log("user service: " + Client.userServiceWhoami()));
        add(root, "unbindUserService (remove)", () -> Client.log("removeUserService=" + Client.removeUserService(getPackageName())));
        out = new TextView(this);
        out.setTextIsSelectable(true);
        root.addView(out);
        ScrollView sv = new ScrollView(this);
        sv.addView(root);
        setContentView(sv);
        Client.listen(s -> runOnUiThread(() -> out.append(s + "\n")));
        Client.log("started; waiting for the server binder (sent on app start by Rhizome)");
        runSteps(getIntent());
    }

    @Override
    protected void onNewIntent(android.content.Intent intent) {
        super.onNewIntent(intent);
        runSteps(intent);
    }

    /**
     * Automation for scripts/e2e_shizuku.sh: {@code am start ... --es steps status,request,...}
     * runs the steps in order on a worker thread (each result is a logcat line "shizuku-test: ...";
     * "step <name> done" / "step <name> failed: ..." mark each one).
     */
    private void runSteps(android.content.Intent intent) {
        String steps = intent == null ? null : intent.getStringExtra("steps");
        if (steps == null || steps.isEmpty()) return;
        new Thread(() -> {
            for (String step : steps.split(",")) {
                try {
                    runStep(step.trim());
                    Client.log("step " + step.trim() + " done");
                } catch (Exception e) {
                    Client.log("step " + step.trim() + " failed: " + e);
                }
            }
        }).start();
    }

    private void runStep(String step) throws Exception {
        switch (step) {
            case "wait": // up to 10 s for the binder
                for (int i = 0; i < 100 && !Client.alive(); i++) Thread.sleep(100);
                Client.log("binder alive=" + Client.alive());
                break;
            case "status": Client.log("binder alive=" + Client.alive() + " server uid=" + Client.serverUid + " version=" + Client.serverVersion + " granted=" + Client.granted); break;
            case "attach": Client.attach(getPackageName()); break;
            case "request": Client.requestPermission(42); break;
            case "uid": Client.log("getUid=" + Client.intCall(4) + " getVersion=" + Client.intCall(3)); break;
            case "id": Client.log("id: " + Client.run("id")); break;
            case "prop": Client.log("sdk=" + Client.getSystemProperty("ro.build.version.sdk")); break;
            case "transact": Client.log("descriptor via server: " + Client.remoteDescriptor(packageService())); break;
            case "self": Client.log("checkSelfPermission=" + Client.boolCall(16) + " shouldShowRationale=" + Client.boolCall(17)); break;
            case "context": Client.log("server context=" + Client.getSELinuxContext()); break;
            case "bind": Client.log("addUserService=" + Client.addUserService(getPackageName(), false, false)); break;
            case "peek": Client.log("peekUserService=" + Client.addUserService(getPackageName(), false, true)); break;
            case "whoami":
                for (int i = 0; i < 100 && Client.userService == null; i++) Thread.sleep(100);
                Client.log("user service: " + Client.userServiceWhoami());
                break;
            case "unbind": Client.log("removeUserService=" + Client.removeUserService(getPackageName())); break;
            default: throw new IllegalArgumentException("unknown step " + step);
        }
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
