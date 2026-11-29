package dev.rhizome.helper;

/**
 * Pure mappings used by the diag.* operations (no Android classes, so this class also runs on a
 * desktop JVM). Constants are the framework's values, copied here (several are hidden APIs):
 * BatteryManager.BATTERY_STATUS_* / BATTERY_HEALTH_* / BATTERY_PLUGGED_*,
 * PowerManager.THERMAL_STATUS_*, android.os.Temperature.TYPE_*, Display.STATE_*,
 * NetworkCapabilities.TRANSPORT_* and TelephonyManager.NETWORK_TYPE_*.
 *
 * Self-check on a desktop JVM after scripts/build_apks.py:
 * {@code java -cp build/apps/helper/classes dev.rhizome.helper.DiagMap}
 */
final class DiagMap {
    private DiagMap() {}

    // ---- battery

    static String batteryStatus(int s) {
        switch (s) {
            case 2: return "charging";
            case 3: return "discharging";
            case 4: return "not_charging";
            case 5: return "full";
            default: return "unknown"; // 1 = BATTERY_STATUS_UNKNOWN
        }
    }

    static String batteryHealth(int h) {
        switch (h) {
            case 2: return "good";
            case 3: return "overheat";
            case 4: return "dead";
            case 5: return "over_voltage";
            case 6: return "failure"; // BATTERY_HEALTH_UNSPECIFIED_FAILURE
            case 7: return "cold";
            default: return "unknown";
        }
    }

    /** BATTERY_PLUGGED_* is a bit mask; several sources are joined with '+'. 0 = "none". */
    static String plugged(int mask) {
        if (mask <= 0) return "none";
        StringBuilder sb = new StringBuilder();
        if ((mask & 1) != 0) sb.append("ac+");
        if ((mask & 2) != 0) sb.append("usb+");
        if ((mask & 4) != 0) sb.append("wireless+");
        if ((mask & 8) != 0) sb.append("dock+");
        if (sb.length() == 0) return "unknown";
        sb.setLength(sb.length() - 1);
        return sb.toString();
    }

    /**
     * BATTERY_PROPERTY_CURRENT_NOW is documented as positive = charging, but some devices report
     * the opposite sign. When the battery status is unambiguous (charging / discharging) and the
     * sign disagrees with it, the value is negated; otherwise it is kept as reported. The
     * magnitude (and its unit: some kernels report mA instead of uA) is never changed.
     * Integer.MIN_VALUE (the framework's "unsupported" marker) becomes 0.
     */
    static int normaliseCurrent(long raw, String status) {
        if (raw == Integer.MIN_VALUE || raw == Long.MIN_VALUE) return 0;
        if (raw > Integer.MAX_VALUE || raw < -Integer.MAX_VALUE) return 0;
        int v = (int) raw;
        if ("charging".equals(status) && v < 0) return -v;
        if ("discharging".equals(status) && v > 0) return -v;
        return v;
    }

    // ---- thermal

    static String thermalStatus(int s) {
        switch (s) {
            case 0: return "none";
            case 1: return "light";
            case 2: return "moderate";
            case 3: return "severe";
            case 4: return "critical";
            case 5: return "emergency";
            case 6: return "shutdown";
            default: return "unknown";
        }
    }

    /** android.os.Temperature.TYPE_* -> ThermalZone.kind; null = not a temperature (BCL_*). */
    static String temperatureKind(int type) {
        switch (type) {
            case 0: return "cpu";
            case 1: return "gpu";
            case 2: return "battery";
            case 3: return "skin";
            case 6: // TYPE_BCL_VOLTAGE
            case 7: // TYPE_BCL_CURRENT
            case 8: // TYPE_BCL_PERCENTAGE
                return null;
            case 9: return "npu";
            case 10: return "npu"; // TYPE_TPU
            case 12: return "modem";
            default: return "other"; // usb_port, power_amplifier, display, soc, wifi, camera, ...
        }
    }

    // ---- display

    static String displayState(int s) {
        switch (s) {
            case 1: return "off";
            case 2: // STATE_ON
            case 5: // STATE_VR
            case 6: // STATE_ON_SUSPEND
                return "on";
            case 3: // STATE_DOZE
            case 4: // STATE_DOZE_SUSPEND
                return "doze";
            default: return "unknown";
        }
    }

    // ---- network

    /** Transport present on the active network, most specific first; null = no active network. */
    static String transport(java.util.function.IntPredicate has) {
        if (has == null) return "none";
        if (has.test(4)) return "vpn";       // TRANSPORT_VPN
        if (has.test(1)) return "wifi";      // TRANSPORT_WIFI
        if (has.test(0)) return "cellular";  // TRANSPORT_CELLULAR
        if (has.test(3)) return "ethernet";  // TRANSPORT_ETHERNET
        if (has.test(2)) return "bluetooth"; // TRANSPORT_BLUETOOTH
        if (has.test(5)) return "wifi";      // TRANSPORT_WIFI_AWARE
        return "none";
    }

    static String networkType(int t) {
        switch (t) {
            case 1: return "gprs";
            case 2: return "edge";
            case 3: return "umts";
            case 4: return "cdma";
            case 5: return "evdo_0";
            case 6: return "evdo_a";
            case 7: return "1xrtt";
            case 8: return "hsdpa";
            case 9: return "hsupa";
            case 10: return "hspa";
            case 11: return "iden";
            case 12: return "evdo_b";
            case 13: return "lte";
            case 14: return "ehrpd";
            case 15: return "hspap";
            case 16: return "gsm";
            case 17: return "td_scdma";
            case 18: return "iwlan";
            case 19: return "lte_ca";
            case 20: return "nr";
            default: return ""; // 0 = NETWORK_TYPE_UNKNOWN
        }
    }

    /** Calling package for a uid, as cmds/content and SettingsService resolve it; "android" for system. */
    static String callingPackage(int uid) {
        switch (uid) {
            case 0: return "root";
            case 2000: return "com.android.shell";
            default: return "android";
        }
    }

    /**
     * The backlight to report from /sys/class/backlight: "panel0-backlight" (Pixel and many
     * Qualcomm/Exynos panels) when present, else the first name in sorted order. Null if none.
     */
    static String pickBacklight(String[] names) {
        if (names == null || names.length == 0) return null;
        String[] s = names.clone();
        java.util.Arrays.sort(s);
        for (String n : s) if (n.equals("panel0-backlight")) return n;
        return s[0];
    }

    /** DisplayManager float brightness (0..1) -> Android's 1..255 int (BrightnessSynchronizer); 0 = unknown. */
    static int brightnessFloatToInt(float f) {
        if (Float.isNaN(f) || f < 0f || f > 1f) return 0;
        return Math.round(1f + f * 254f);
    }

    /** WifiInfo SSID: quotes removed; the redacted "<unknown ssid>" becomes "". */
    static String ssid(String raw) {
        if (raw == null) return "";
        String s = raw;
        if (s.length() >= 2 && s.startsWith("\"") && s.endsWith("\"")) s = s.substring(1, s.length() - 1);
        if (s.equals("<unknown ssid>") || s.equals("0x")) return "";
        return s;
    }

    /** An address in CIDR notation, without an IPv6 scope suffix ("fe80::1%wlan0" -> "fe80::1"). */
    static String cidr(String host, int prefix) {
        if (host == null) return "";
        int pct = host.indexOf('%');
        String h = pct >= 0 ? host.substring(0, pct) : host;
        return prefix >= 0 ? h + "/" + prefix : h;
    }

    /** Case-insensitive substring filter; an empty filter matches everything. */
    static boolean matches(String name, String filter) {
        if (filter == null || filter.isEmpty()) return true;
        return name != null && name.toLowerCase(java.util.Locale.ROOT).contains(filter.toLowerCase(java.util.Locale.ROOT));
    }

    // ---- self-check

    public static void main(String[] args) {
        check(normaliseCurrent(-500_000, "charging") == 500_000, "charging + negative -> positive");
        check(normaliseCurrent(500_000, "charging") == 500_000, "charging + positive kept");
        check(normaliseCurrent(300_000, "discharging") == -300_000, "discharging + positive -> negative");
        check(normaliseCurrent(-300_000, "discharging") == -300_000, "discharging + negative kept");
        check(normaliseCurrent(-1_000, "full") == -1_000, "full: kept as reported");
        check(normaliseCurrent(Integer.MIN_VALUE, "charging") == 0, "unsupported -> 0");
        check(normaliseCurrent(Long.MIN_VALUE, "charging") == 0, "unsupported (long) -> 0");
        check(temperatureKind(0).equals("cpu") && temperatureKind(3).equals("skin"), "cpu / skin");
        check(temperatureKind(10).equals("npu") && temperatureKind(12).equals("modem"), "tpu / modem");
        check(temperatureKind(7) == null && temperatureKind(-1).equals("other"), "bcl skipped, unknown -> other");
        check(transport(null).equals("none"), "no network");
        check(transport(t -> t == 1 || t == 4).equals("vpn"), "vpn over wifi");
        check(transport(t -> t == 0).equals("cellular"), "cellular");
        check(transport(t -> false).equals("none"), "no transports");
        check(plugged(0).equals("none") && plugged(2).equals("usb") && plugged(5).equals("ac+wireless"), "plugged");
        check(ssid("\"Home\"").equals("Home") && ssid("<unknown ssid>").isEmpty() && ssid(null).isEmpty(), "ssid");
        check(cidr("fe80::1%wlan0", 64).equals("fe80::1/64") && cidr("10.0.0.2", 24).equals("10.0.0.2/24"), "cidr");
        check(matches("SurfaceFlinger", "flinger") && !matches("activity", "x") && matches("a", ""), "filter");
        check(displayState(2).equals("on") && displayState(4).equals("doze") && displayState(0).equals("unknown"), "display state");
        check(thermalStatus(3).equals("severe") && thermalStatus(-1).equals("unknown"), "thermal status");
        check(networkType(13).equals("lte") && networkType(20).equals("nr") && networkType(0).isEmpty(), "network type");
        check(callingPackage(0).equals("root") && callingPackage(2000).equals("com.android.shell") && callingPackage(1000).equals("android"), "calling package");
        check("panel0-backlight".equals(pickBacklight(new String[]{"zz", "panel0-backlight", "a"})) && "a".equals(pickBacklight(new String[]{"b", "a"})) && pickBacklight(new String[0]) == null, "backlight");
        check(brightnessFloatToInt(0f) == 1 && brightnessFloatToInt(1f) == 255 && brightnessFloatToInt(0.5f) == 128 && brightnessFloatToInt(Float.NaN) == 0 && brightnessFloatToInt(-1f) == 0, "brightness float");
        System.out.println("DiagMap self-check: ok");
    }

    private static void check(boolean ok, String what) {
        if (!ok) throw new AssertionError(what);
    }
}
