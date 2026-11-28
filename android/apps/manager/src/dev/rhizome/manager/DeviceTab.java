package dev.rhizome.manager;

import android.graphics.drawable.GradientDrawable;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

import dev.rhizome.proto.Protocol.BatteryInfo;
import dev.rhizome.proto.Protocol.DiagAttempt;
import dev.rhizome.proto.Protocol.DiagMeta;
import dev.rhizome.proto.Protocol.Display;
import dev.rhizome.proto.Protocol.DisplayInfo;
import dev.rhizome.proto.Protocol.HelloResponse;
import dev.rhizome.proto.Protocol.NetInterface;
import dev.rhizome.proto.Protocol.NetworkInfo;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.SecurityInfo;
import dev.rhizome.proto.Protocol.SourceList;
import dev.rhizome.proto.Protocol.StorageInfo;
import dev.rhizome.proto.Protocol.ThermalInfo;
import dev.rhizome.proto.Protocol.ThermalZone;
import dev.rhizome.proto.Protocol.TopicSources;
import dev.rhizome.proto.Protocol.Volume;

/**
 * Live performance (perf.snapshot every ~2 s while this tab is on screen, see {@link PerfCard})
 * above the device diagnostics (diag.*): one card per topic as the daemon's source layer answers it, with
 * the source that answered, plus the source chains (read-only here). Values are shown as
 * Android / the device reported them.
 */
final class DeviceTab extends MainActivity.Tab {
    private static final int MAX_ZONES = 12;
    /** The diagnostics cards (rebuilt on refresh); the performance card stays above them. */
    private LinearLayout content;
    private PerfCard perf;

    DeviceTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        ScrollView scroll = new ScrollView(a);
        LinearLayout page = Ui.page(a);
        perf = new PerfCard(a, this);
        page.addView(perf.view(), new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        content = Ui.vertical(a);
        content.addView(Ui.muted(a, "Reading device information…", 14));
        page.addView(content, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        scroll.addView(page);
        return scroll;
    }

    @Override
    void refresh() {
        perf.start();
        call(Daemon::diagnostics, this::render, this::renderError);
    }

    private void render(HelloResponse h, Daemon.Diagnostics d) {
        content.removeAllViews();
        if (d.tooOld()) {
            content.addView(Ui.colored(a, "The installed Rhizome module (" + h.getDaemonVersion()
                    + ") does not provide device diagnostics yet. Update the module.", 15, Ui.AMBER));
            addRefresh();
            return;
        }
        security(d);
        battery(d);
        thermal(d);
        display(d);
        storage(d);
        network(d);
        sources(d);
        addRefresh();
    }

    private void renderError(Exception e) {
        content.removeAllViews();
        content.addView(Ui.colored(a, "●  Not connected", 18, Ui.RED));
        content.addView(Ui.text(a, Daemon.explain(e), 14));
        addRefresh();
    }

    // ---- cards

    private void security(Daemon.Diagnostics d) {
        LinearLayout c = card("Security");
        Response r = result(c, d, "security");
        if (r == null) return;
        SecurityInfo s = r.getDiagSecurity();
        row(c, "SELinux", selinux(s));
        row(c, "Verified boot", s.getVerifiedBootState());
        row(c, "Bootloader", s.getBootloaderLocked());
        row(c, "Encryption", join(s.getEncryptionState(), s.getEncryptionType()));
        row(c, "Build", join(s.getBuildType(), s.getBuildTags()));
        row(c, "Debuggable", yesNo(s.getDebuggable()));
        row(c, "ro.secure", yesNo(s.getSecure()));
        row(c, "ADB", s.getAdbEnabled() ? "enabled" : "disabled");
        row(c, "Security patch", s.getSecurityPatch());
        if (!s.getVendorSecurityPatch().isEmpty()) row(c, "Vendor patch", s.getVendorSecurityPatch());
        row(c, "Kernel", s.getKernelRelease());
        row(c, "Root provider", s.getRootProvider());
        source(c, s.getMeta());
    }

    private void battery(Daemon.Diagnostics d) {
        LinearLayout c = card("Battery");
        Response r = result(c, d, "battery");
        if (r == null) return;
        BatteryInfo b = r.getDiagBattery();
        if (!b.getPresent()) row(c, "Battery", "not present");
        row(c, "Level", b.getLevelPercent() + " %");
        row(c, "Status", b.getStatus());
        row(c, "Plugged", b.getPlugged());
        row(c, "Health", b.getHealth());
        if (b.getTemperatureDecicelsius() != 0) {
            row(c, "Temperature", String.format(Locale.US, "%.1f °C", b.getTemperatureDecicelsius() / 10.0));
        }
        if (b.getVoltageMv() != 0) row(c, "Voltage", String.format(Locale.US, "%.3f V", b.getVoltageMv() / 1000.0));
        if (b.getCurrentNowUa() != 0) {
            row(c, "Current", String.format(Locale.US, "%+.1f mA (as reported, + = charging)", b.getCurrentNowUa() / 1000.0));
        }
        if (b.getChargeCounterUah() > 0) row(c, "Charge", String.format(Locale.US, "%.0f mAh", b.getChargeCounterUah() / 1000.0));
        if (b.getFullCapacityUah() > 0) row(c, "Full capacity", String.format(Locale.US, "%.0f mAh", b.getFullCapacityUah() / 1000.0));
        if (b.getDesignCapacityUah() > 0) row(c, "Design capacity", String.format(Locale.US, "%.0f mAh", b.getDesignCapacityUah() / 1000.0));
        row(c, "Cycles", b.getCycleCount() > 0 ? String.valueOf(b.getCycleCount()) : "unknown");
        if (!b.getTechnology().isEmpty()) row(c, "Technology", b.getTechnology());
        source(c, b.getMeta());
    }

    private void thermal(Daemon.Diagnostics d) {
        LinearLayout c = card("Thermal");
        Response r = result(c, d, "thermal");
        if (r == null) return;
        ThermalInfo t = r.getDiagThermal();
        row(c, "Status", t.getStatus());
        row(c, "Headroom", t.getHeadroom() >= 0 ? String.format(Locale.US, "%.2f (1.0 = throttling)", t.getHeadroom()) : "unknown");
        List<ThermalZone> zones = new ArrayList<>(t.getZonesList());
        zones.sort((x, y) -> Integer.compare(y.getTemperatureMillicelsius(), x.getTemperatureMillicelsius()));
        for (int i = 0; i < zones.size() && i < MAX_ZONES; i++) {
            ThermalZone z = zones.get(i);
            row(c, z.getName() + (z.getKind().isEmpty() || z.getKind().equals("other") ? "" : " (" + z.getKind() + ")"),
                    String.format(Locale.US, "%.1f °C", z.getTemperatureMillicelsius() / 1000.0));
        }
        if (zones.size() > MAX_ZONES) c.addView(Ui.muted(a, "and " + (zones.size() - MAX_ZONES) + " more sensors", 12));
        if (zones.isEmpty()) c.addView(Ui.muted(a, "No temperature sensors reported.", 12));
        source(c, t.getMeta());
    }

    private void display(Daemon.Diagnostics d) {
        LinearLayout c = card("Display");
        Response r = result(c, d, "display");
        if (r == null) return;
        DisplayInfo info = r.getDiagDisplay();
        for (Display x : info.getDisplaysList()) {
            c.addView(Ui.bold(a, "#" + x.getId() + (x.getName().isEmpty() ? "" : "  " + x.getName()), 14));
            row(c, "Resolution", x.getWidthPx() + " × " + x.getHeightPx() + (x.getDensityDpi() > 0 ? "  ·  " + x.getDensityDpi() + " dpi" : ""));
            StringBuilder hz = new StringBuilder(String.format(Locale.US, "%.0f Hz", x.getRefreshHz()));
            if (x.getSupportedRefreshHzCount() > 1) {
                hz.append("  (");
                for (int i = 0; i < x.getSupportedRefreshHzCount(); i++) {
                    if (i > 0) hz.append(", ");
                    hz.append(String.format(Locale.US, "%.0f", x.getSupportedRefreshHz(i)));
                }
                hz.append(")");
            }
            row(c, "Refresh", hz.toString());
            row(c, "State", x.getState() + "  ·  rotation " + x.getRotationDegrees() + "°" + (x.getHdr() ? "  ·  HDR" : ""));
        }
        if (info.getDisplaysCount() == 0) c.addView(Ui.muted(a, "No displays reported.", 12));
        row(c, "Brightness", info.getBrightness() > 0 ? info.getBrightness() + " / 255" : "unknown");
        source(c, info.getMeta());
    }

    private void storage(Daemon.Diagnostics d) {
        LinearLayout c = card("Storage");
        Response r = result(c, d, "storage");
        if (r == null) return;
        StorageInfo s = r.getDiagStorage();
        for (Volume v : s.getVolumesList()) {
            String title = v.getLabel().isEmpty() ? v.getPath() : v.getLabel();
            List<String> flags = new ArrayList<>();
            if (v.getPrimary()) flags.add("primary");
            if (v.getRemovable()) flags.add("removable");
            if (!v.getFsType().isEmpty()) flags.add(v.getFsType());
            if (!v.getState().isEmpty()) flags.add(v.getState());
            c.addView(Ui.bold(a, title, 14));
            if (!v.getPath().equals(title)) c.addView(Ui.muted(a, v.getPath(), 12));
            if (v.getTotalBytes() > 0) {
                long used = v.getTotalBytes() - v.getFreeBytes();
                row(c, "Used", size(used) + " of " + size(v.getTotalBytes()) + "  ·  " + size(v.getFreeBytes()) + " free");
            }
            if (!flags.isEmpty()) c.addView(Ui.muted(a, String.join(" · ", flags), 12));
        }
        if (s.getVolumesCount() == 0) c.addView(Ui.muted(a, "No volumes reported.", 12));
        source(c, s.getMeta());
    }

    private void network(Daemon.Diagnostics d) {
        LinearLayout c = card("Network");
        Response r = result(c, d, "network");
        if (r == null) return;
        NetworkInfo n = r.getDiagNetwork();
        row(c, "Active", n.getActiveTransport()
                + (n.getActiveTransport().equals("none") ? "" : (n.getValidated() ? "  ·  validated" : "  ·  not validated")
                + (n.getMetered() ? "  ·  metered" : "  ·  unmetered")));
        if (n.getWifiRssiDbm() != 0 || !n.getWifiSsid().isEmpty()) {
            String ssid = n.getWifiSsid().isEmpty() ? "(name not available)" : n.getWifiSsid();
            row(c, "Wi-Fi", ssid + (n.getWifiRssiDbm() != 0 ? "  ·  " + n.getWifiRssiDbm() + " dBm" : "")
                    + (n.getWifiLinkMbps() > 0 ? "  ·  " + n.getWifiLinkMbps() + " Mbps" : ""));
        }
        if (!n.getCellularOperator().isEmpty() || !n.getCellularNetworkType().isEmpty()) {
            row(c, "Mobile", join(n.getCellularOperator(), n.getCellularNetworkType()));
        }
        if (n.getDnsServersCount() > 0) row(c, "DNS", String.join(", ", n.getDnsServersList()));
        for (NetInterface i : n.getInterfacesList()) {
            if (!i.getUp() || i.getName().equals("lo") || i.getAddressesCount() == 0) continue;
            StringBuilder v = new StringBuilder(String.join("\n", i.getAddressesList()));
            if (i.getRxBytes() > 0 || i.getTxBytes() > 0) {
                v.append("\n↓ ").append(size(i.getRxBytes())).append("  ↑ ").append(size(i.getTxBytes()));
            }
            row(c, i.getName(), v.toString());
        }
        source(c, n.getMeta());
    }

    private void sources(Daemon.Diagnostics d) {
        LinearLayout c = card("Sources");
        Response r = result(c, d, "sources");
        if (r == null) return;
        SourceList s = r.getDiagSources();
        c.addView(Ui.muted(a, "Where each topic is read from, in order (the first that answers wins).", 12));
        for (TopicSources t : s.getTopicsList()) {
            String chain = String.join(" → ", t.getChainList());
            if (!t.getConfiguredBy().isEmpty() && !t.getConfiguredBy().equals("default")) chain += "  (" + t.getConfiguredBy() + ")";
            row(c, t.getTopic(), chain.isEmpty() ? "?" : chain);
        }
    }

    // ---- helpers

    /** The topic's response, or null after showing why it is missing. */
    private Response result(LinearLayout card, Daemon.Diagnostics d, String topic) {
        Response r = d.results.get(topic);
        if (r != null) return r;
        Exception e = d.errors.get(topic);
        String why = e == null ? "No answer." : Daemon.unsupported(e)
                ? "Not provided by the installed Rhizome module. Update the module." : Daemon.explain(e);
        card.addView(Ui.colored(a, why, 13, Ui.AMBER));
        return null;
    }

    private LinearLayout card(String title) {
        LinearLayout c = Ui.vertical(a);
        int p = dp(12);
        c.setPadding(p, p, p, p);
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(10));
        bg.setStroke(Math.max(1, dp(1)), 0x44888888);
        c.setBackground(bg);
        c.addView(Ui.bold(a, title, 17));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP);
        lp.bottomMargin = dp(12);
        content.addView(c, lp);
        return c;
    }

    private void row(LinearLayout card, String key, String value) {
        LinearLayout r = new LinearLayout(a);
        r.setPadding(0, dp(3), 0, 0);
        r.addView(Ui.muted(a, key, 14), new LinearLayout.LayoutParams(dp(120), Ui.WRAP));
        TextView v = Ui.text(a, value == null || value.isEmpty() ? "?" : value, 14);
        v.setTextIsSelectable(true);
        r.addView(v, Ui.weight(1f));
        card.addView(r);
    }

    /** "source: android (12 ms)" plus the sources that failed before it. */
    private void source(LinearLayout card, DiagMeta m) {
        if (m == null || m.getSource().isEmpty()) return;
        StringBuilder sb = new StringBuilder("source: ").append(m.getSource());
        if (m.getElapsedMs() > 0) sb.append(" (").append(m.getElapsedMs()).append(" ms)");
        for (DiagAttempt t : m.getAttemptsList()) {
            if (!t.getError().isEmpty()) sb.append("\n").append(t.getSource()).append(" failed: ").append(t.getError());
        }
        TextView tv = Ui.muted(a, sb.toString(), 12);
        tv.setPadding(0, dp(6), 0, 0);
        card.addView(tv);
    }

    private void addRefresh() {
        Button b = Ui.button(a, "Refresh");
        b.setOnClickListener(v -> refresh());
        LinearLayout.LayoutParams lp = Ui.wrap();
        lp.topMargin = dp(4);
        content.addView(b, lp);
    }

    private static String selinux(SecurityInfo s) {
        switch (s.getSelinux()) {
            case SELINUX_MODE_ENFORCING:
                return "enforcing";
            case SELINUX_MODE_PERMISSIVE:
                return "permissive";
            case SELINUX_MODE_DISABLED:
                return "disabled";
            default:
                return "unknown";
        }
    }

    private static String yesNo(boolean b) {
        return b ? "yes" : "no";
    }

    private static String join(String a, String b) {
        if (a.isEmpty()) return b;
        if (b.isEmpty()) return a;
        return a + " · " + b;
    }

    private static String size(long b) {
        if (b >= 1L << 30) return String.format(Locale.US, "%.1f GB", b / (double) (1L << 30));
        return Ui.bytes(b);
    }
}
