package dev.adbultimate.demo;

import android.app.Activity;
import android.graphics.Typeface;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.Collections;

import dev.adbultimate.client.DaemonClient;
import dev.adbultimate.proto.Protocol.DeviceInfo;
import dev.adbultimate.proto.Protocol.DeviceInfoRequest;
import dev.adbultimate.proto.Protocol.Request;

/**
 * Example third-party app: asks the daemon for device.read and shows device info.
 * The first time, the daemon makes the manager show a grant prompt and this call waits for it.
 */
public final class MainActivity extends Activity {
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
        about.setText("A test client. It asks the ADB Ultimate daemon for permission to read device "
                + "information. The first time, ADB Ultimate asks you to allow or deny it.");
        box.addView(about);

        go = new Button(this);
        go.setText("Ask for device info");
        go.setOnClickListener(v -> request());
        box.addView(go);

        out = new TextView(this);
        out.setTextIsSelectable(true);
        out.setTypeface(Typeface.MONOSPACE);
        box.addView(out);
    }

    private void request() {
        go.setEnabled(false);
        out.setText("Connecting… (answer the prompt if one appears)");
        new Thread(() -> {
            String text;
            try (DaemonClient c = DaemonClient.connect("ADB Ultimate demo", "0.3.0",
                    Collections.singletonList("device.read"), 60_000)) {
                DeviceInfo d = c.call("device.info", Request.newBuilder().setDeviceInfo(DeviceInfoRequest.getDefaultInstance())).getDeviceInfo();
                text = "Granted: " + c.hello().getGrantedCapabilitiesList()
                        + "\nPeer class: " + c.hello().getPeerClass()
                        + "\n\nModel: " + d.getManufacturer() + " " + d.getModel() + " (" + d.getDevice() + ")"
                        + "\nAndroid: " + d.getAndroidRelease() + " (API " + d.getAndroidApi() + ")"
                        + "\nArch: " + d.getArchitecture()
                        + "\nSecurity patch: " + d.getSecurityPatch()
                        + "\nKernel: " + d.getKernelRelease()
                        + "\nFingerprint: " + d.getBuildFingerprint();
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
