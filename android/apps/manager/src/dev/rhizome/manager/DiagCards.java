package dev.rhizome.manager;

import android.content.Context;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

import dev.rhizome.proto.Protocol.BatteryInfo;
import dev.rhizome.proto.Protocol.DiagAttempt;
import dev.rhizome.proto.Protocol.DiagMeta;
import dev.rhizome.proto.Protocol.Display;
import dev.rhizome.proto.Protocol.DisplayInfo;
import dev.rhizome.proto.Protocol.Mount;
import dev.rhizome.proto.Protocol.MountList;
import dev.rhizome.proto.Protocol.NetInterface;
import dev.rhizome.proto.Protocol.NetworkInfo;
import dev.rhizome.proto.Protocol.Property;
import dev.rhizome.proto.Protocol.PropertyList;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.SecurityInfo;
import dev.rhizome.proto.Protocol.Service;
import dev.rhizome.proto.Protocol.ServiceList;
import dev.rhizome.proto.Protocol.StorageInfo;
import dev.rhizome.proto.Protocol.ThermalInfo;
import dev.rhizome.proto.Protocol.ThermalZone;
import dev.rhizome.proto.Protocol.Volume;

/**
 * Renders one diagnostics answer (diag.&lt;topic&gt;) into a card, with the source that answered.
 * Used by the Device overview and by Sources' "Ask one source" (rhizome device &lt;topic&gt; --source).
 * Values are shown as Android / the device reported them.
 */
final class DiagCards {
    private static final int MAX_ZONES = 12;
    /** Rows shown for list topics in a card (the Properties / Mounts / Services screens show all). */
    private static final int MAX_ROWS = 40;

    static String title(String topic) {
        return topic.substring(0, 1).toUpperCase(Locale.ROOT) + topic.substring(1);
    }

    /** A card for {@code topic} holding {@code r}, or the reason it is missing. */
    static LinearLayout card(Context ctx, String topic, Response r, Exception error) {
        LinearLayout c = Ui.card(ctx, title(topic));
        if (r == null) {
            String why = error == null ? "No answer." : Daemon.unsupported(error)
                    ? "Not provided by the installed Rhizome module. Update the module." : Daemon.explain(error);
            c.addView(Ui.colored(ctx, why, 13, Ui.AMBER));
            return c;
        }
        switch (r.getResultCase()) {
            case DIAG_SECURITY: security(c, r.getDiagSecurity()); break;
            case DIAG_BATTERY: battery(c, r.getDiagBattery()); break;
            case DIAG_THERMAL: thermal(c, r.getDiagThermal()); break;
            case DIAG_DISPLAY: display(c, r.getDiagDisplay()); break;
            case DIAG_STORAGE: storage(c, r.getDiagStorage()); break;
            case DIAG_NETWORK: network(c, r.getDiagNetwork()); break;
            case DIAG_PROPERTIES: properties(c, r.getDiagProperties()); break;
            case DIAG_MOUNTS: mounts(c, r.getDiagMounts()); break;
            case DIAG_SERVICES: services(c, r.getDiagServices()); break;
            default: c.addView(Ui.muted(ctx, "(" + r.getResultCase() + ")", 12));
        }
        return c;
    }

    private static void security(LinearLayout c, SecurityInfo s) {
        Ui.row(c, "SELinux", selinux(s));
        Ui.row(c, "Verified boot", s.getVerifiedBootState());
        Ui.row(c, "Bootloader", s.getBootloaderLocked());
        Ui.row(c, "Encryption", join(s.getEncryptionState(), s.getEncryptionType()));
        Ui.row(c, "Build", join(s.getBuildType(), s.getBuildTags()));
        Ui.row(c, "Debuggable", yesNo(s.getDebuggable()));
        Ui.row(c, "ro.secure", yesNo(s.getSecure()));
        Ui.row(c, "ADB", s.getAdbEnabled() ? "enabled" : "disabled");
        Ui.row(c, "Security patch", s.getSecurityPatch());
        if (!s.getVendorSecurityPatch().isEmpty()) Ui.row(c, "Vendor patch", s.getVendorSecurityPatch());
        Ui.row(c, "Kernel", s.getKernelRelease());
        Ui.row(c, "Root provider", s.getRootProvider());
        source(c, s.getMeta());
    }

    private static void battery(LinearLayout c, BatteryInfo b) {
        if (!b.getPresent()) Ui.row(c, "Battery", "not present");
        Ui.row(c, "Level", b.getLevelPercent() + " %");
        Ui.row(c, "Status", b.getStatus());
        Ui.row(c, "Plugged", b.getPlugged());
        Ui.row(c, "Health", b.getHealth());
        if (b.getTemperatureDecicelsius() != 0) {
            Ui.row(c, "Temperature", String.format(Locale.US, "%.1f °C", b.getTemperatureDecicelsius() / 10.0));
        }
        if (b.getVoltageMv() != 0) Ui.row(c, "Voltage", String.format(Locale.US, "%.3f V", b.getVoltageMv() / 1000.0));
        if (b.getCurrentNowUa() != 0) {
            Ui.row(c, "Current", String.format(Locale.US, "%+.1f mA (as reported, + = charging)", b.getCurrentNowUa() / 1000.0));
        }
        if (b.getChargeCounterUah() > 0) Ui.row(c, "Charge", String.format(Locale.US, "%.0f mAh", b.getChargeCounterUah() / 1000.0));
        if (b.getFullCapacityUah() > 0) Ui.row(c, "Full capacity", String.format(Locale.US, "%.0f mAh", b.getFullCapacityUah() / 1000.0));
        if (b.getDesignCapacityUah() > 0) Ui.row(c, "Design capacity", String.format(Locale.US, "%.0f mAh", b.getDesignCapacityUah() / 1000.0));
        Ui.row(c, "Cycles", b.getCycleCount() > 0 ? String.valueOf(b.getCycleCount()) : "unknown");
        if (!b.getTechnology().isEmpty()) Ui.row(c, "Technology", b.getTechnology());
        source(c, b.getMeta());
    }

    private static void thermal(LinearLayout c, ThermalInfo t) {
        Context ctx = c.getContext();
        Ui.row(c, "Status", t.getStatus());
        Ui.row(c, "Headroom", t.getHeadroom() >= 0 ? String.format(Locale.US, "%.2f (1.0 = throttling)", t.getHeadroom()) : "unknown");
        List<ThermalZone> zones = new ArrayList<>(t.getZonesList());
        zones.sort((x, y) -> Integer.compare(y.getTemperatureMillicelsius(), x.getTemperatureMillicelsius()));
        for (int i = 0; i < zones.size() && i < MAX_ZONES; i++) {
            ThermalZone z = zones.get(i);
            Ui.row(c, z.getName() + (z.getKind().isEmpty() || z.getKind().equals("other") ? "" : " (" + z.getKind() + ")"),
                    String.format(Locale.US, "%.1f °C", z.getTemperatureMillicelsius() / 1000.0));
        }
        if (zones.size() > MAX_ZONES) c.addView(Ui.muted(ctx, "and " + (zones.size() - MAX_ZONES) + " more sensors", 12));
        if (zones.isEmpty()) c.addView(Ui.muted(ctx, "No temperature sensors reported.", 12));
        source(c, t.getMeta());
    }

    private static void display(LinearLayout c, DisplayInfo info) {
        Context ctx = c.getContext();
        for (Display x : info.getDisplaysList()) {
            c.addView(Ui.bold(ctx, "#" + x.getId() + (x.getName().isEmpty() ? "" : "  " + x.getName()), 14));
            Ui.row(c, "Resolution", x.getWidthPx() + " × " + x.getHeightPx() + (x.getDensityDpi() > 0 ? "  ·  " + x.getDensityDpi() + " dpi" : ""));
            StringBuilder hz = new StringBuilder(String.format(Locale.US, "%.0f Hz", x.getRefreshHz()));
            if (x.getSupportedRefreshHzCount() > 1) {
                hz.append("  (");
                for (int i = 0; i < x.getSupportedRefreshHzCount(); i++) {
                    if (i > 0) hz.append(", ");
                    hz.append(String.format(Locale.US, "%.0f", x.getSupportedRefreshHz(i)));
                }
                hz.append(")");
            }
            Ui.row(c, "Refresh", hz.toString());
            Ui.row(c, "State", x.getState() + "  ·  rotation " + x.getRotationDegrees() + "°" + (x.getHdr() ? "  ·  HDR" : ""));
        }
        if (info.getDisplaysCount() == 0) c.addView(Ui.muted(ctx, "No displays reported.", 12));
        Ui.row(c, "Brightness", info.getBrightness() > 0 ? info.getBrightness() + " / 255" : "unknown");
        source(c, info.getMeta());
    }

    private static void storage(LinearLayout c, StorageInfo s) {
        Context ctx = c.getContext();
        for (Volume v : s.getVolumesList()) {
            String title = v.getLabel().isEmpty() ? v.getPath() : v.getLabel();
            List<String> flags = new ArrayList<>();
            if (v.getPrimary()) flags.add("primary");
            if (v.getRemovable()) flags.add("removable");
            if (!v.getFsType().isEmpty()) flags.add(v.getFsType());
            if (!v.getState().isEmpty()) flags.add(v.getState());
            c.addView(Ui.bold(ctx, title, 14));
            if (!v.getPath().equals(title)) c.addView(Ui.muted(ctx, v.getPath(), 12));
            if (v.getTotalBytes() > 0) {
                long used = v.getTotalBytes() - v.getFreeBytes();
                Ui.row(c, "Used", Ui.bytes(used) + " of " + Ui.bytes(v.getTotalBytes()) + "  ·  " + Ui.bytes(v.getFreeBytes()) + " free");
            }
            if (!flags.isEmpty()) c.addView(Ui.muted(ctx, String.join(" · ", flags), 12));
        }
        if (s.getVolumesCount() == 0) c.addView(Ui.muted(ctx, "No volumes reported.", 12));
        source(c, s.getMeta());
    }

    private static void network(LinearLayout c, NetworkInfo n) {
        Ui.row(c, "Active", n.getActiveTransport()
                + (n.getActiveTransport().equals("none") ? "" : (n.getValidated() ? "  ·  validated" : "  ·  not validated")
                + (n.getMetered() ? "  ·  metered" : "  ·  unmetered")));
        if (n.getWifiRssiDbm() != 0 || !n.getWifiSsid().isEmpty()) {
            String ssid = n.getWifiSsid().isEmpty() ? "(name not available)" : n.getWifiSsid();
            Ui.row(c, "Wi-Fi", ssid + (n.getWifiRssiDbm() != 0 ? "  ·  " + n.getWifiRssiDbm() + " dBm" : "")
                    + (n.getWifiLinkMbps() > 0 ? "  ·  " + n.getWifiLinkMbps() + " Mbps" : ""));
        }
        if (!n.getCellularOperator().isEmpty() || !n.getCellularNetworkType().isEmpty()) {
            Ui.row(c, "Mobile", join(n.getCellularOperator(), n.getCellularNetworkType()));
        }
        if (n.getDnsServersCount() > 0) Ui.row(c, "DNS", String.join(", ", n.getDnsServersList()));
        for (NetInterface i : n.getInterfacesList()) {
            if (!i.getUp() || i.getName().equals("lo") || i.getAddressesCount() == 0) continue;
            StringBuilder v = new StringBuilder(String.join("\n", i.getAddressesList()));
            if (!i.getMac().isEmpty()) v.append("\n").append(i.getMac());
            if (i.getRxBytes() > 0 || i.getTxBytes() > 0) {
                v.append("\n↓ ").append(Ui.bytes(i.getRxBytes())).append("  ↑ ").append(Ui.bytes(i.getTxBytes()));
            }
            Ui.row(c, i.getName(), v.toString());
        }
        source(c, n.getMeta());
    }

    private static void properties(LinearLayout c, PropertyList l) {
        for (int i = 0; i < l.getPropertiesCount() && i < MAX_ROWS; i++) {
            Property p = l.getProperties(i);
            c.addView(Ui.mono(c.getContext(), p.getName() + " = " + p.getValue(), 12));
        }
        more(c, l.getPropertiesCount());
        source(c, l.getMeta());
    }

    private static void mounts(LinearLayout c, MountList l) {
        for (int i = 0; i < l.getMountsCount() && i < MAX_ROWS; i++) {
            Mount m = l.getMounts(i);
            c.addView(Ui.mono(c.getContext(), m.getMountPoint() + "  " + m.getFsType() + (m.getReadOnly() ? " ro" : " rw"), 12));
        }
        more(c, l.getMountsCount());
        source(c, l.getMeta());
    }

    private static void services(LinearLayout c, ServiceList l) {
        for (int i = 0; i < l.getServicesCount() && i < MAX_ROWS; i++) {
            Service s = l.getServices(i);
            c.addView(Ui.mono(c.getContext(), (s.getAlive() ? "" : "(dead) ") + s.getName(), 12));
        }
        more(c, l.getServicesCount());
        source(c, l.getMeta());
    }

    private static void more(LinearLayout c, int n) {
        if (n > MAX_ROWS) c.addView(Ui.muted(c.getContext(), "and " + (n - MAX_ROWS) + " more (see its own screen)", 12));
        if (n == 0) c.addView(Ui.muted(c.getContext(), "Nothing reported.", 12));
    }

    /** "source: android (12 ms)" plus the sources that failed before it. */
    static void source(LinearLayout card, DiagMeta m) {
        if (m == null || m.getSource().isEmpty()) return;
        card.addView(sourceView(card.getContext(), m));
    }

    static TextView sourceView(Context ctx, DiagMeta m) {
        StringBuilder sb = new StringBuilder("source: ").append(m.getSource());
        if (m.getElapsedMs() > 0) sb.append(" (").append(m.getElapsedMs()).append(" ms)");
        for (DiagAttempt t : m.getAttemptsList()) {
            if (!t.getError().isEmpty()) sb.append("\n").append(t.getSource()).append(" failed: ").append(t.getError());
        }
        TextView tv = Ui.muted(ctx, sb.toString(), 12);
        tv.setPadding(0, Ui.dp(ctx, 6), 0, 0);
        return tv;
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

    private DiagCards() {}
}
