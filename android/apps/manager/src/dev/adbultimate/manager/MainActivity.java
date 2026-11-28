package dev.adbultimate.manager;

import android.app.Activity;
import android.content.Context;
import android.graphics.Typeface;
import android.os.Bundle;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import dev.adbultimate.client.Capabilities;
import dev.adbultimate.proto.Protocol.Grant;
import dev.adbultimate.proto.Protocol.GrantList;
import dev.adbultimate.proto.Protocol.HelloResponse;
import dev.adbultimate.proto.Protocol.PendingRequest;

/** Daemon status, apps waiting for approval, and stored decisions (revoke). */
public final class MainActivity extends Activity {
    private LinearLayout content;
    private TextView status;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        ScrollView scroll = new ScrollView(this);
        scroll.setFitsSystemWindows(true);
        content = new LinearLayout(this);
        content.setOrientation(LinearLayout.VERTICAL);
        int p = dp(16);
        content.setPadding(p, p, p, p);
        scroll.addView(content);
        setContentView(scroll);

        status = text(this, "Connecting to the daemon…", 14);
        content.addView(status);
        Button refresh = new Button(this);
        refresh.setText("Refresh");
        refresh.setOnClickListener(v -> load());
        content.addView(refresh, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));
    }

    @Override
    protected void onResume() {
        super.onResume();
        load();
    }

    private void load() {
        Daemon.run(Daemon::list, new Daemon.Done<GrantList>() {
            @Override
            public void ok(HelloResponse h, GrantList l) {
                String provider = h.getRootProvider() == dev.adbultimate.proto.Protocol.RootProvider.ROOT_PROVIDER_KERNELSU ? "KernelSU"
                        : h.getRootProvider().name().replace("ROOT_PROVIDER_", "").toLowerCase();
                status.setText("Daemon " + h.getDaemonVersion() + " · " + provider
                        + " · Android " + h.getAndroidRelease() + " (API " + h.getAndroidApi() + ")"
                        + " · SELinux " + h.getSelinux().name().replace("SELINUX_MODE_", "").toLowerCase());
                render(l);
            }

            @Override
            public void failed(Exception e) {
                status.setText(Daemon.explain(e));
                render(GrantList.getDefaultInstance());
            }
        });
    }

    private void render(GrantList l) {
        // keep status and refresh button (the action bar shows the title)
        while (content.getChildCount() > 2) content.removeViewAt(2);

        if (l.getPendingCount() > 0) {
            content.addView(header("Waiting for approval"));
            for (PendingRequest r : l.getPendingList()) content.addView(pendingRow(r));
        }
        content.addView(header("Apps"));
        if (l.getGrantsCount() == 0) {
            content.addView(text(this, "No app has asked yet. Apps appear here after you answer their request.", 14));
        }
        for (Grant g : l.getGrantsList()) content.addView(grantRow(g));
    }

    private View pendingRow(PendingRequest r) {
        LinearLayout row = appRow(r.getPackage(), "wants: " + String.join(", ", r.getRequestedCapabilitiesList()));
        Button allow = small("Allow");
        Button deny = small("Deny");
        allow.setOnClickListener(v -> act(c -> Daemon.decide(c, r.getId(), true, true)));
        deny.setOnClickListener(v -> act(c -> Daemon.decide(c, r.getId(), false, true)));
        row.addView(deny);
        row.addView(allow);
        return row;
    }

    private View grantRow(Grant g) {
        String what = g.getDenied() ? "Denied (remembered)" : "Allowed: " + String.join(", ", g.getCapabilitiesList());
        for (String c : g.getCapabilitiesList()) {
            if (Capabilities.isDangerous(c)) {
                what += "  ⚠";
                break;
            }
        }
        LinearLayout row = appRow(g.getPackage(), what);
        Button revoke = small(g.getDenied() ? "Forget" : "Revoke");
        revoke.setOnClickListener(v -> act(c -> Daemon.revoke(c, g.getPackage())));
        row.addView(revoke);
        return row;
    }

    private void act(Daemon.Call<GrantList> call) {
        Daemon.run(call, new Daemon.Done<GrantList>() {
            @Override
            public void ok(HelloResponse h, GrantList l) {
                render(l);
            }

            @Override
            public void failed(Exception e) {
                status.setText(Daemon.explain(e));
            }
        });
    }

    private LinearLayout appRow(String pkg, String detail) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(0, dp(8), 0, dp(8));
        ImageView icon = new ImageView(this);
        icon.setImageDrawable(Daemon.icon(this, pkg));
        row.addView(icon, new LinearLayout.LayoutParams(dp(40), dp(40)));
        LinearLayout texts = new LinearLayout(this);
        texts.setOrientation(LinearLayout.VERTICAL);
        texts.setPadding(dp(12), 0, dp(8), 0);
        TextView name = text(this, Daemon.label(this, pkg).toString(), 16);
        name.setTypeface(Typeface.DEFAULT_BOLD);
        texts.addView(name);
        texts.addView(text(this, pkg, 12));
        texts.addView(text(this, detail, 13));
        row.addView(texts, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        return row;
    }

    private TextView header(String s) {
        TextView t = text(this, s, 18);
        t.setTypeface(Typeface.DEFAULT_BOLD);
        t.setPadding(0, dp(20), 0, dp(4));
        return t;
    }

    private Button small(String label) {
        Button b = new Button(this);
        b.setText(label);
        b.setFilterTouchesWhenObscured(true); // no tapjacking of grant buttons
        return b;
    }

    static TextView text(Context ctx, String s, int sp) {
        TextView t = new TextView(ctx);
        t.setText(s);
        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        return t;
    }

    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }
}
