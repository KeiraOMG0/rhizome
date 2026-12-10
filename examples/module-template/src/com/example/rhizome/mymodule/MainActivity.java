package com.example.rhizome.mymodule;

import android.app.Activity;
import android.os.Bundle;
import android.widget.TextView;

/**
 * The module's app screen. A module is an ordinary app: this activity is only what the user sees
 * when opening it. To use the daemon as a client (for the capabilities in
 * {@code rhizome.module.capabilities}), add Rhizome's Java client (android/apps/common in the
 * Rhizome repository: DaemonClient, FrameChannel) to {@code src/} and connect to
 * /dev/rhizome/daemon.sock; see docs/MODULE_AUTHORS.md.
 */
public final class MainActivity extends Activity {
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        TextView t = new TextView(this);
        int p = (int) (16 * getResources().getDisplayMetrics().density);
        t.setPadding(p, p, p, p);
        t.setText("My Rhizome module\n\nEnable it in the Rhizome manager (More › Modules). Its root operations are "
                + "mod.com.example.rhizome.mymodule.ping and .uptime:\n\n"
                + "rhizome mod com.example.rhizome.mymodule ping --payload hi");
        setContentView(t);
    }
}
