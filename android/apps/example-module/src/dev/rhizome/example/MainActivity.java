package dev.rhizome.example;

import android.app.Activity;
import android.graphics.Typeface;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.Arrays;

import dev.rhizome.client.DaemonClient;
import dev.rhizome.proto.Protocol.ModuleCall;
import dev.rhizome.proto.Protocol.Request;

/**
 * Example module app. Once the user enabled the module with root, this app holds
 * {@code device.read} and {@code mod.dev.rhizome.example} and can call its own root worker.
 */
public final class MainActivity extends Activity {
    private static final String OP = "mod.dev.rhizome.example.hello";
    private TextView out;
    private Button go;
    private final Handler main = new Handler(Looper.getMainLooper());

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        ScrollView scroll = new ScrollView(this);
        scroll.setFitsSystemWindows(true);
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        int p = Math.round(16 * getResources().getDisplayMetrics().density);
        box.setPadding(p, p, p, p);
        scroll.addView(box);
        setContentView(scroll);

        TextView about = new TextView(this);
        about.setText("An example Rhizome module. Enable it in the Rhizome manager (Modules, "
                + "\"runs as root\"), then tap the button to call its root worker.");
        box.addView(about);

        go = new Button(this);
        go.setText("Say hello as root");
        go.setOnClickListener(v -> call());
        box.addView(go);

        out = new TextView(this);
        out.setTextIsSelectable(true);
        out.setTypeface(Typeface.MONOSPACE);
        box.addView(out);
    }

    private void call() {
        go.setEnabled(false);
        out.setText("Calling " + OP + "…");
        new Thread(() -> {
            String text;
            try (DaemonClient c = DaemonClient.connect("Rhizome example module", dev.rhizome.client.RhizomeVersion.NAME,
                    Arrays.asList("device.read", "mod.dev.rhizome.example"), 30_000)) {
                String r = c.call(OP, Request.newBuilder().setModuleCall(ModuleCall.getDefaultInstance()))
                        .getModuleResult().getPayload().toStringUtf8();
                text = "Granted: " + c.hello().getGrantedCapabilitiesList() + "\n\n" + r;
            } catch (DaemonClient.DaemonException e) {
                text = e.code + "\n" + e.reason + (e.target.isEmpty() ? "" : "\n(" + e.target + ")");
            } catch (Exception e) {
                text = "Cannot reach the daemon: " + e;
            }
            String t = text;
            main.post(() -> {
                out.setText(t);
                go.setEnabled(true);
            });
        }).start();
    }
}
