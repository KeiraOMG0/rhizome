package dev.rhizome.manager;

import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import dev.rhizome.proto.Protocol.GrantList;
import dev.rhizome.proto.Protocol.HelloResponse;

/**
 * Daemon status from the handshake, apps waiting for approval (opens More > App access) and a
 * short capability summary (details in More > Capabilities).
 */
final class HomeTab extends MainActivity.Tab {
    private LinearLayout content;

    HomeTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        ScrollView scroll = new ScrollView(a);
        content = Ui.page(a);
        content.addView(Ui.muted(a, "Connecting to the daemon…", 14));
        scroll.addView(content);
        return scroll;
    }

    @Override
    void refresh() {
        call(c -> {
            try {
                return Daemon.list(c);
            } catch (dev.rhizome.client.DaemonClient.DaemonException e) {
                return null; // status still shows without the grant list
            }
        }, this::render, this::renderError);
    }

    private void render(HelloResponse h, GrantList grants) {
        content.removeAllViews();
        content.addView(Ui.colored(a, "●  Connected", 18, Ui.GREEN));
        if (grants != null && grants.getPendingCount() > 0) {
            TextView t = Ui.colored(a, grants.getPendingCount() + (grants.getPendingCount() == 1 ? " app is" : " apps are")
                    + " waiting for your approval  ›", 16, Ui.AMBER);
            t.setPadding(0, dp(12), 0, dp(12));
            Ui.tappable(t);
            t.setOnClickListener(v -> a.openMore(MoreTab.ACCESS));
            content.addView(t);
        }
        String variant = h.getRootProviderVariant().isEmpty() ? "" : " (" + h.getRootProviderVariant() + ")";
        row("Manager", "Rhizome manager " + managerVersion());
        row("Daemon", h.getDaemonName() + " " + h.getDaemonVersion());
        if (!managerVersion().equals(h.getDaemonVersion())) {
            content.addView(Ui.colored(a, "The manager (" + managerVersion() + ") and the module's daemon ("
                    + h.getDaemonVersion() + ") are different versions. Update the older one.", 13, Ui.RED));
        }
        row("Root provider", Ui.provider(h) + variant);
        row("Device", h.getModel());
        row("Android", h.getAndroidRelease() + " (API " + h.getAndroidApi() + ")");
        row("Architecture", h.getArchitecture());
        row("SELinux", Ui.selinux(h));
        if (!h.getVerifiedBoot().isEmpty()) row("Verified boot", h.getVerifiedBoot() + " (as reported)");
        row("This app", "connected as " + h.getPeerClass());
        if (grants != null) row("Apps with access", String.valueOf(grants.getGrantsCount()));

        content.addView(Ui.header(a, "Capabilities"));
        content.addView(Ui.text(a, h.getGrantedCapabilitiesCount() + " of " + h.getCapabilitiesCount()
                + " detected capabilities are available to the manager.", 14));
        TextView more = Ui.colored(a, "Details  ›", 14, Ui.GREEN);
        more.setPadding(0, dp(8), 0, dp(8));
        Ui.tappable(more);
        more.setOnClickListener(v -> a.openMore(MoreTab.CAPABILITIES));
        content.addView(more);
        addRefresh("Refresh");
    }

    /** This app's version as Android reports it (versionName), falling back to the built-in one. */
    private String managerVersion() {
        try {
            String v = a.getPackageManager().getPackageInfo(a.getPackageName(), 0).versionName;
            return v != null ? v : Daemon.VERSION;
        } catch (Exception e) {
            return Daemon.VERSION;
        }
    }

    private void renderError(Exception e) {
        content.removeAllViews();
        content.addView(Ui.colored(a, "●  Not connected", 18, Ui.RED));
        row("Manager", "Rhizome manager " + managerVersion());
        content.addView(Ui.text(a, Daemon.explain(e), 14));
        content.addView(Ui.muted(a, "The Rhizome daemon runs from the Rhizome module of your root manager "
                + "(KernelSU, Magisk or APatch). Check that the module is installed and enabled, then reboot.", 13));
        addRefresh("Retry");
    }

    private void row(String key, String value) {
        LinearLayout r = new LinearLayout(a);
        r.setPadding(0, dp(4), 0, 0);
        r.addView(Ui.muted(a, key, 14), new LinearLayout.LayoutParams(dp(120), Ui.WRAP));
        r.addView(Ui.text(a, value.isEmpty() ? "?" : value, 14), Ui.weight(1f));
        content.addView(r);
    }

    private void addRefresh(String label) {
        Button b = Ui.button(a, label);
        b.setOnClickListener(v -> refresh());
        LinearLayout.LayoutParams lp = Ui.wrap();
        lp.topMargin = dp(16);
        content.addView(b, lp);
    }
}
