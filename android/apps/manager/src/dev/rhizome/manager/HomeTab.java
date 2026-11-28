package dev.rhizome.manager;

import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;

import dev.rhizome.client.Capabilities;
import dev.rhizome.proto.Protocol.CapabilityInfo;
import dev.rhizome.proto.Protocol.CapabilityList;
import dev.rhizome.proto.Protocol.HelloResponse;

/** Daemon status from the handshake and the capability list (capabilities.describe). */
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
        // describe returns null for a daemon that predates capabilities.describe
        call(Daemon::describe, this::render, this::renderError);
    }

    private void render(HelloResponse h, CapabilityList caps) {
        content.removeAllViews();
        content.addView(Ui.colored(a, "●  Connected", 18, Ui.GREEN));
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

        content.addView(Ui.header(a, "Capabilities"));
        if (caps != null) {
            for (CapabilityInfo c : caps.getCapabilitiesList()) capability(c);
        } else {
            content.addView(Ui.muted(a, "The installed Rhizome module is too old to explain its capabilities. "
                    + "Showing what it detected; update the module for details.", 13));
            for (String c : h.getCapabilitiesList()) {
                capability(CapabilityInfo.newBuilder().setName(c).setDetected(true)
                        .setGranted(h.getGrantedCapabilitiesList().contains(c))
                        .setDangerous(Capabilities.isDangerous(c)).build());
            }
        }
        addRefresh("Refresh");
    }

    private void capability(CapabilityInfo c) {
        LinearLayout box = Ui.vertical(a);
        box.setPadding(0, dp(6), 0, dp(6));
        String mark = c.getDetected() ? "✓  " : "✗  ";
        String title = mark + c.getName() + (c.getDangerous() ? "  ⚠" : "");
        box.addView(Ui.colored(a, title, 15, c.getDetected() ? Ui.GREEN : Ui.RED));
        String desc = Capabilities.describe(c.getName());
        if (!desc.equals(c.getName())) box.addView(Ui.text(a, desc, 13));
        StringBuilder more = new StringBuilder();
        if (c.getDetected()) {
            if (!c.getBackend().isEmpty()) more.append("via ").append(c.getBackend()).append(" · ");
            more.append(c.getGranted() ? "available to the manager" : "not used by the manager");
        } else {
            more.append(c.getReason().isEmpty() ? "unavailable" : c.getReason());
        }
        if ("advanced".equals(c.getTier())) more.append(" · advanced tier");
        box.addView(Ui.muted(a, more.toString(), 12));
        content.addView(box);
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
