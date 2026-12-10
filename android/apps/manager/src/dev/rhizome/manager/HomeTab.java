package dev.rhizome.manager;

import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import dev.rhizome.proto.Protocol.DeviceInfo;
import dev.rhizome.proto.Protocol.GrantList;
import dev.rhizome.proto.Protocol.HelloResponse;

/**
 * Daemon status from the handshake plus device.info ({@code rhizome device info}), apps waiting
 * for approval (opens More > App access) and a short capability summary (details in
 * More > Capabilities).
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

    /** What one Home session reads besides the handshake; each part may be missing. */
    private static final class Status {
        GrantList grants;
        DeviceInfo device;
    }

    @Override
    void refresh() {
        call(c -> {
            Status st = new Status();
            try {
                st.grants = Daemon.list(c);
            } catch (dev.rhizome.client.DaemonClient.DaemonException e) {
                st.grants = null; // status still shows without the grant list
            }
            try {
                st.device = Daemon.deviceInfo(c);
            } catch (dev.rhizome.client.DaemonClient.DaemonException | Daemon.NotGranted e) {
                st.device = null; // the handshake's facts are shown instead
            }
            return st;
        }, this::render, this::renderError);
    }

    private void render(HelloResponse h, Status st) {
        GrantList grants = st.grants;
        DeviceInfo di = st.device;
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
        if (!BundledModule.strip(managerVersion()).equals(BundledModule.strip(h.getDaemonVersion()))) { // as Setup decides
            content.addView(Ui.colored(a, "The manager (" + managerVersion() + ") and the module's daemon ("
                    + h.getDaemonVersion() + ") are different versions. Update the older one.", 13, Ui.RED));
            TextView fix = Ui.colored(a, "Get the matching module  ›", 14, Ui.GREEN);
            fix.setPadding(0, dp(8), 0, dp(8));
            Ui.tappable(fix);
            fix.setOnClickListener(v -> a.openMore(MoreTab.HELP));
            content.addView(fix);
        }
        row("Root provider", Ui.provider(h) + variant);
        if (di != null && !di.getManufacturer().isEmpty()) {
            row("Device", di.getManufacturer() + " " + di.getModel() + (di.getDevice().isEmpty() ? "" : " (" + di.getDevice() + ")"));
        } else {
            row("Device", h.getModel());
        }
        row("Android", h.getAndroidRelease() + " (API " + h.getAndroidApi() + ")");
        if (di != null && !di.getSecurityPatch().isEmpty()) row("Security patch", di.getSecurityPatch());
        if (di != null && !di.getKernelRelease().isEmpty()) row("Kernel", di.getKernelRelease());
        if (di != null && !di.getBuildFingerprint().isEmpty()) row("Build", di.getBuildFingerprint());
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

    /** Not connected: the setup screen (why, and what to do; docs/ONBOARDING.md) instead of a bare error. */
    private void renderError(Exception e) {
        content.removeAllViews();
        Setup.render(a, content, Setup.diagnose(a, null, e), this::refresh);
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
