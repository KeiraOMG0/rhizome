package dev.rhizome.helper;

import android.content.Context;
import android.content.Intent;
import android.graphics.Point;
import android.hardware.display.DisplayManager;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.wifi.WifiInfo;
import android.net.wifi.WifiManager;
import android.os.BatteryManager;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.os.StatFs;
import android.os.storage.StorageManager;
import android.os.storage.StorageVolume;
import android.provider.Settings;
import android.telephony.TelephonyManager;
import android.util.DisplayMetrics;
import android.view.Display;

import java.io.BufferedReader;
import java.io.File;
import java.io.FileReader;
import java.net.InetAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Enumeration;
import java.util.List;
import java.util.TreeSet;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;

import dev.rhizome.helper.Main.HelperException;
import dev.rhizome.proto.Protocol.BatteryInfo;
import dev.rhizome.proto.Protocol.DiagRequest;
import dev.rhizome.proto.Protocol.DisplayInfo;
import dev.rhizome.proto.Protocol.ErrorCode;
import dev.rhizome.proto.Protocol.NetInterface;
import dev.rhizome.proto.Protocol.NetworkInfo;
import dev.rhizome.proto.Protocol.Service;
import dev.rhizome.proto.Protocol.ServiceList;
import dev.rhizome.proto.Protocol.StorageInfo;
import dev.rhizome.proto.Protocol.ThermalInfo;
import dev.rhizome.proto.Protocol.ThermalZone;
import dev.rhizome.proto.Protocol.Volume;

/**
 * The "android" diagnostics source: diag.services / battery / thermal / display / storage /
 * network answered with the framework APIs of the system context. The daemon fills DiagMeta;
 * meta is left empty here. Every field is read on its own (one failing API never fails the
 * answer); an operation fails only when nothing useful could be read, and then the daemon falls
 * back to the next source in the topic's chain. What Android reports is what is returned: no
 * plausibility checks beyond the documented current sign normalisation.
 */
@SuppressWarnings("deprecation") // getRealSize, WifiManager.getConnectionInfo, getNetworkType: still the API on 29-36
final class Diag {
    /** Total budget for the service probes (ping + interface descriptor). */
    private static final long SERVICES_BUDGET_MS = 400;

    private final Context ctx;

    Diag(Context ctx) {
        this.ctx = ctx;
    }

    private static void log(String s) {
        System.err.println("helper: diag: " + s);
    }

    // ---- services

    ServiceList services(DiagRequest req) throws Exception {
        String[] names;
        try {
            names = Hidden.listServices();
        } catch (Throwable t) {
            throw new HelperException(ErrorCode.UNSUPPORTED_OPERATION, "", "ServiceManager.listServices failed: " + Hidden.why(t));
        }
        if (names == null) throw new HelperException(ErrorCode.INTERNAL, "", "ServiceManager.listServices returned nothing");
        TreeSet<String> wanted = new TreeSet<>();
        for (String n : names) if (n != null && DiagMap.matches(n, req.getFilter())) wanted.add(n);

        // Probe in parallel with a total budget: a wedged service must not hold the answer.
        // Unfinished probes keep "found" (registered) as alive and no interface.
        ConcurrentHashMap<String, Service> done = new ConcurrentHashMap<>();
        CountDownLatch latch = new CountDownLatch(wanted.size());
        ExecutorService pool = Executors.newFixedThreadPool(Math.max(1, Math.min(8, wanted.size())), r -> {
            Thread t = new Thread(r, "diag-services");
            t.setDaemon(true);
            return t;
        });
        try {
            for (String n : wanted) {
                pool.execute(() -> {
                    try {
                        done.put(n, probe(n));
                    } finally {
                        latch.countDown();
                    }
                });
            }
            latch.await(SERVICES_BUDGET_MS, TimeUnit.MILLISECONDS);
        } finally {
            pool.shutdownNow();
        }
        ServiceList.Builder b = ServiceList.newBuilder();
        int late = 0;
        for (String n : wanted) {
            Service s = done.get(n);
            if (s == null) {
                late++;
                s = Service.newBuilder().setName(n).setAlive(true).build();
            }
            b.addServices(s);
        }
        if (late > 0) log("services: " + late + " probe(s) did not finish within " + SERVICES_BUDGET_MS + " ms");
        return b.build();
    }

    private static Service probe(String name) {
        Service.Builder s = Service.newBuilder().setName(name);
        try {
            IBinder b = Hidden.checkService(name);
            if (b == null) return s.setAlive(false).build();
            boolean alive;
            try {
                alive = b.pingBinder();
            } catch (Throwable t) {
                alive = false;
            }
            s.setAlive(alive);
            if (alive) {
                try {
                    String d = b.getInterfaceDescriptor();
                    if (d != null) s.setInterface(d);
                } catch (Throwable ignored) {
                    // some services do not answer INTERFACE_TRANSACTION
                }
            }
        } catch (Throwable t) {
            s.setAlive(false);
        }
        return s.build();
    }

    // ---- battery

    BatteryInfo battery() throws Exception {
        BatteryInfo.Builder b = BatteryInfo.newBuilder();
        boolean any = false;
        Intent sticky = null;
        try {
            sticky = Hidden.stickyBroadcast(Intent.ACTION_BATTERY_CHANGED);
            if (sticky == null) log("battery: IActivityManager returned no sticky ACTION_BATTERY_CHANGED");
        } catch (Throwable t) {
            log("battery: sticky broadcast via IActivityManager failed: " + Hidden.why(t));
        }
        if (sticky == null) {
            try {
                sticky = ctx.registerReceiver(null, new android.content.IntentFilter(Intent.ACTION_BATTERY_CHANGED));
                if (sticky == null) log("battery: Context.registerReceiver returned no sticky intent");
            } catch (Throwable t) {
                log("battery: Context.registerReceiver failed: " + Hidden.why(t));
            }
        }
        String status = "unknown";
        if (sticky != null) {
            any = true;
            try {
                b.setPresent(sticky.getBooleanExtra(BatteryManager.EXTRA_PRESENT, true));
                int level = sticky.getIntExtra(BatteryManager.EXTRA_LEVEL, -1);
                int scale = sticky.getIntExtra(BatteryManager.EXTRA_SCALE, -1);
                if (level >= 0 && scale > 0) b.setLevelPercent(Math.round(level * 100f / scale));
                status = DiagMap.batteryStatus(sticky.getIntExtra(BatteryManager.EXTRA_STATUS, 1));
                b.setStatus(status);
                b.setHealth(DiagMap.batteryHealth(sticky.getIntExtra(BatteryManager.EXTRA_HEALTH, 1)));
                b.setPlugged(DiagMap.plugged(sticky.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0)));
                b.setTemperatureDecicelsius(sticky.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0));
                b.setVoltageMv(sticky.getIntExtra(BatteryManager.EXTRA_VOLTAGE, 0));
                String tech = sticky.getStringExtra(BatteryManager.EXTRA_TECHNOLOGY);
                if (tech != null) b.setTechnology(tech);
                int cycles = sticky.getIntExtra("android.os.extra.CYCLE_COUNT", -1); // EXTRA_CYCLE_COUNT, API 34+
                if (cycles > 0) b.setCycleCount(cycles);
            } catch (Throwable t) {
                log("battery: reading the sticky intent failed: " + Hidden.why(t));
            }
        }

        BatteryManager bm = null;
        try {
            bm = (BatteryManager) ctx.getSystemService(Context.BATTERY_SERVICE);
        } catch (Throwable t) {
            log("battery: no BatteryManager: " + Hidden.why(t));
        }
        if (bm != null) {
            if (sticky == null) {
                try {
                    int st = bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_STATUS);
                    if (st > 0) {
                        status = DiagMap.batteryStatus(st);
                        b.setStatus(status);
                        b.setPresent(true);
                        any = true;
                    }
                } catch (Throwable ignored) {
                    // optional
                }
            }
            if (b.getLevelPercent() == 0) {
                try {
                    int cap = bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY);
                    if (cap >= 0 && cap <= 100 && cap != Integer.MIN_VALUE) {
                        b.setLevelPercent(cap);
                        any = true;
                    }
                } catch (Throwable ignored) {
                    // optional
                }
            }
            try {
                long raw = bm.getLongProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW);
                int norm = DiagMap.normaliseCurrent(raw, status);
                b.setCurrentNowUa(norm);
                if (raw != Long.MIN_VALUE && raw != Integer.MIN_VALUE && norm != raw) {
                    log("battery: CURRENT_NOW reported " + raw + " while " + status + "; sign flipped to " + norm);
                }
            } catch (Throwable ignored) {
                // optional
            }
            try {
                long cc = bm.getLongProperty(BatteryManager.BATTERY_PROPERTY_CHARGE_COUNTER);
                if (cc != Long.MIN_VALUE && cc != Integer.MIN_VALUE && cc > 0) b.setChargeCounterUah(cc);
            } catch (Throwable ignored) {
                // optional
            }
        }
        if (!any) throw new HelperException(ErrorCode.INTERNAL, "", "neither ACTION_BATTERY_CHANGED nor BatteryManager answered");
        return b.build();
    }

    // ---- thermal

    ThermalInfo thermal() throws Exception {
        ThermalInfo.Builder b = ThermalInfo.newBuilder().setStatus("unknown").setHeadroom(-1f);
        boolean any = false;
        PowerManager pm = null;
        try {
            pm = (PowerManager) ctx.getSystemService(Context.POWER_SERVICE);
        } catch (Throwable t) {
            log("thermal: no PowerManager: " + Hidden.why(t));
        }
        if (pm != null) {
            try {
                b.setStatus(DiagMap.thermalStatus(pm.getCurrentThermalStatus()));
                any = true;
            } catch (Throwable t) {
                log("thermal: getCurrentThermalStatus failed: " + Hidden.why(t));
            }
            if (Build.VERSION.SDK_INT >= 30) {
                try {
                    float h = pm.getThermalHeadroom(10);
                    if (!Float.isNaN(h) && h >= 0) b.setHeadroom(h);
                } catch (Throwable t) {
                    log("thermal: getThermalHeadroom failed: " + Hidden.why(t));
                }
            }
        }
        try {
            Object ts = Hidden.service("thermalservice", "android.os.IThermalService");
            if (ts != null) {
                Object arr = Hidden.call(ts, "getCurrentTemperatures");
                List<ThermalZone> zones = new ArrayList<>();
                if (arr instanceof Object[]) {
                    for (Object t : (Object[]) arr) {
                        ThermalZone z = zone(t);
                        if (z != null) zones.add(z);
                    }
                }
                Collections.sort(zones, (x, y) -> x.getName().compareTo(y.getName()));
                b.addAllZones(zones);
                any = any || !zones.isEmpty();
            }
        } catch (Throwable t) {
            log("thermal: IThermalService.getCurrentTemperatures failed: " + Hidden.why(t));
        }
        if (!any) throw new HelperException(ErrorCode.INTERNAL, "", "neither PowerManager nor thermalservice answered");
        return b.build();
    }

    /** One android.os.Temperature (hidden class): getName(), getValue() in °C, getType(). */
    private static ThermalZone zone(Object t) {
        if (t == null) return null;
        try {
            int type = ((Number) Hidden.call(t, "getType")).intValue();
            String kind = DiagMap.temperatureKind(type);
            if (kind == null) return null; // BCL voltage / current / percentage: not a temperature
            float c = ((Number) Hidden.call(t, "getValue")).floatValue();
            if (Float.isNaN(c)) return null;
            Object name = Hidden.call(t, "getName");
            return ThermalZone.newBuilder()
                    .setName(name == null ? "" : name.toString())
                    .setTemperatureMillicelsius(Math.round(c * 1000f))
                    .setKind(kind)
                    .build();
        } catch (Throwable e) {
            return null;
        }
    }

    // ---- display

    DisplayInfo display() throws Exception {
        DisplayInfo.Builder b = DisplayInfo.newBuilder();
        DisplayManager dm;
        try {
            dm = (DisplayManager) ctx.getSystemService(Context.DISPLAY_SERVICE);
        } catch (Throwable t) {
            throw new HelperException(ErrorCode.INTERNAL, "", "no DisplayManager: " + Hidden.why(t));
        }
        Display[] displays = dm == null ? null : dm.getDisplays();
        if (displays == null) throw new HelperException(ErrorCode.INTERNAL, "", "DisplayManager.getDisplays returned nothing");
        for (Display d : displays) b.addDisplays(display(d));
        brightness(b, dm);
        return b.build();
    }

    private static dev.rhizome.proto.Protocol.Display display(Display d) {
        dev.rhizome.proto.Protocol.Display.Builder o = dev.rhizome.proto.Protocol.Display.newBuilder();
        try {
            o.setId(d.getDisplayId());
        } catch (Throwable ignored) {
            // optional
        }
        try {
            String n = d.getName();
            if (n != null) o.setName(n);
        } catch (Throwable ignored) {
            // optional
        }
        try {
            Point p = new Point();
            d.getRealSize(p);
            if (p.x > 0 && p.y > 0) {
                o.setWidthPx(p.x).setHeightPx(p.y);
            } else {
                Display.Mode m = d.getMode();
                o.setWidthPx(m.getPhysicalWidth()).setHeightPx(m.getPhysicalHeight());
            }
        } catch (Throwable ignored) {
            // optional
        }
        try {
            DisplayMetrics dm = new DisplayMetrics();
            d.getRealMetrics(dm);
            if (dm.densityDpi > 0) o.setDensityDpi(dm.densityDpi);
        } catch (Throwable ignored) {
            // optional
        }
        try {
            o.setRefreshHz(d.getRefreshRate());
        } catch (Throwable ignored) {
            // optional
        }
        try {
            TreeSet<Float> rates = new TreeSet<>();
            for (Display.Mode m : d.getSupportedModes()) rates.add(Math.round(m.getRefreshRate() * 100f) / 100f);
            o.addAllSupportedRefreshHz(rates);
        } catch (Throwable ignored) {
            // optional
        }
        try {
            o.setState(DiagMap.displayState(d.getState()));
        } catch (Throwable ignored) {
            o.setState("unknown");
        }
        try {
            boolean hdr = d.isHdr();
            if (!hdr) {
                Display.HdrCapabilities caps = d.getHdrCapabilities();
                hdr = caps != null && caps.getSupportedHdrTypes() != null && caps.getSupportedHdrTypes().length > 0;
            }
            o.setHdr(hdr);
        } catch (Throwable ignored) {
            // optional
        }
        try {
            o.setRotationDegrees(d.getRotation() * 90);
        } catch (Throwable ignored) {
            // optional
        }
        return o.build();
    }

    /**
     * Brightness, every reading on its own (all read only):
     * 1. Settings.System.SCREEN_BRIGHTNESS (0..255, what Android reports): through the
     *    ContentResolver, else IContentProvider.call("GET_system") attributed to the package
     *    that matches this uid ("root" for uid 0; see Hidden.callingPackage) -> source "settings";
     * 2. DisplayManager.getBrightness(DEFAULT_DISPLAY) (hidden, API 31+, float 0..1; needs
     *    CONTROL_DISPLAY_BRIGHTNESS, which uid 0 holds) -> brightness_float, and the 0..255 value
     *    via BrightnessSynchronizer's mapping when the setting was unreadable (source
     *    "displaymanager");
     * 3. /sys/class/backlight/<panel>/brightness + max_brightness: the raw panel level, reported
     *    as is (not converted: the framework's mapping to the panel is not linear).
     */
    private void brightness(DisplayInfo.Builder b, DisplayManager dm) {
        int v = 0;
        try {
            v = Settings.System.getInt(ctx.getContentResolver(), Settings.System.SCREEN_BRIGHTNESS);
        } catch (Throwable t) {
            log("display: Settings.System via the ContentResolver failed: " + Hidden.why(t));
        }
        if (v <= 0) {
            try {
                String s = Hidden.systemSetting(Settings.System.SCREEN_BRIGHTNESS);
                if (s != null) v = Math.max(0, Integer.parseInt(s.trim()));
            } catch (Throwable t) {
                log("display: settings provider call (as " + Hidden.callingPackage() + ") failed: " + Hidden.why(t));
            }
        }
        if (v > 0) b.setBrightness(Math.min(v, 255)).setBrightnessSource("settings");
        float f = -1f;
        if (Build.VERSION.SDK_INT >= 31 && dm != null) {
            try {
                java.lang.reflect.Method m = DisplayManager.class.getMethod("getBrightness", int.class);
                f = ((Number) m.invoke(dm, Display.DEFAULT_DISPLAY)).floatValue();
                if (Float.isNaN(f) || f < 0f || f > 1f) f = -1f;
            } catch (Throwable t) {
                log("display: DisplayManager.getBrightness failed: " + Hidden.why(t));
            }
        }
        b.setBrightnessFloat(f);
        if (v <= 0 && f >= 0f) b.setBrightness(DiagMap.brightnessFloatToInt(f)).setBrightnessSource("displaymanager");
        try {
            File dir = new File("/sys/class/backlight");
            String name = DiagMap.pickBacklight(dir.list());
            if (name != null) {
                long max = readLong(new File(dir, name + "/max_brightness"));
                long cur = readLong(new File(dir, name + "/brightness"));
                if (max > 0 && cur >= 0) {
                    b.setBacklightDevice(name).setBacklightMax((int) Math.min(max, Integer.MAX_VALUE)).setBacklightLevel((int) Math.min(cur, max));
                }
            }
        } catch (Throwable t) {
            log("display: /sys/class/backlight unreadable: " + Hidden.why(t));
        }
    }

    /** First line of a sysfs file as a number; -1 when unreadable. */
    private static long readLong(File f) {
        try (BufferedReader r = new BufferedReader(new FileReader(f))) {
            String s = r.readLine();
            return s == null ? -1 : Long.parseLong(s.trim());
        } catch (Throwable t) {
            return -1;
        }
    }

    // ---- storage

    StorageInfo storage() throws Exception {
        StorageInfo.Builder b = StorageInfo.newBuilder();
        List<String[]> mounts = mounts();
        Volume data = statVolume("/data", "data", mounts).setPrimary(false).setRemovable(false).build();
        boolean dataOk = data.getTotalBytes() > 0;
        if (dataOk) b.addVolumes(data);

        StorageManager sm = null;
        try {
            sm = (StorageManager) ctx.getSystemService(Context.STORAGE_SERVICE);
        } catch (Throwable t) {
            log("storage: no StorageManager: " + Hidden.why(t));
        }
        boolean listed = false;
        if (sm != null) {
            try {
                List<StorageVolume> vols = sm.getStorageVolumes();
                for (StorageVolume v : vols) {
                    String path = volumePath(v);
                    String label = "";
                    try {
                        String d = v.getDescription(ctx);
                        if (d != null) label = d;
                    } catch (Throwable ignored) {
                        // optional
                    }
                    Volume.Builder vb = statVolume(path, label, mounts);
                    try {
                        vb.setRemovable(v.isRemovable()).setPrimary(v.isPrimary());
                        String st = v.getState();
                        if (st != null) vb.setState(st);
                    } catch (Throwable ignored) {
                        // optional
                    }
                    b.addVolumes(vb);
                    listed = true;
                }
            } catch (Throwable t) {
                log("storage: getStorageVolumes failed: " + Hidden.why(t));
            }
            if (!listed) listed = hiddenVolumes(sm, b, mounts);
        }
        if (!dataOk && !listed) throw new HelperException(ErrorCode.INTERNAL, "", "neither StatFs(/data) nor StorageManager answered");
        return b.build();
    }

    private static String volumePath(StorageVolume v) {
        try {
            if (Build.VERSION.SDK_INT >= 30) {
                File f = v.getDirectory();
                if (f != null) return f.getPath();
            }
        } catch (Throwable ignored) {
            // fall through to the hidden getPath()
        }
        try {
            Object p = Hidden.call(v, "getPath");
            return p == null ? "" : p.toString();
        } catch (Throwable ignored) {
            return "";
        }
    }

    /**
     * StorageManager.getVolumes() (hidden, List<VolumeInfo>), used when getStorageVolumes() is
     * refused (it checks that the calling package belongs to the calling uid). Volumes without a
     * path and the private "/data" volume (already listed as "data") are skipped.
     */
    private boolean hiddenVolumes(StorageManager sm, StorageInfo.Builder b, List<String[]> mounts) {
        boolean any = false;
        try {
            Object list = Hidden.call(sm, "getVolumes");
            if (!(list instanceof List)) return false;
            for (Object vi : (List<?>) list) {
                Object f = Hidden.call(vi, "getPath");
                if (f == null || f.toString().equals("/data")) continue;
                Object desc = null;
                try {
                    desc = Hidden.call(vi, "getDescription");
                } catch (Throwable ignored) {
                    // optional
                }
                Volume.Builder vb = statVolume(f.toString(), desc == null ? "" : desc.toString(), mounts);
                try {
                    Object fs = Hidden.field(vi, "fsType");
                    if (fs != null) vb.setFsType(fs.toString());
                } catch (Throwable ignored) {
                    // optional
                }
                try {
                    vb.setPrimary(Boolean.TRUE.equals(Hidden.call(vi, "isPrimary")));
                    Object disk = Hidden.call(vi, "getDisk");
                    vb.setRemovable(disk != null);
                    int state = ((Number) Hidden.call(vi, "getState")).intValue();
                    Object env = Class.forName("android.os.storage.VolumeInfo").getMethod("getEnvironmentForState", int.class).invoke(null, state);
                    if (env != null) vb.setState(env.toString());
                } catch (Throwable ignored) {
                    // optional
                }
                b.addVolumes(vb);
                any = true;
            }
        } catch (Throwable t) {
            log("storage: StorageManager.getVolumes failed: " + Hidden.why(t));
        }
        return any;
    }

    private static Volume.Builder statVolume(String path, String label, List<String[]> mounts) {
        Volume.Builder vb = Volume.newBuilder().setPath(path == null ? "" : path).setLabel(label == null ? "" : label);
        if (path == null || path.isEmpty()) return vb;
        try {
            StatFs fs = new StatFs(path);
            vb.setTotalBytes(fs.getTotalBytes()).setFreeBytes(fs.getAvailableBytes()).setState("mounted");
        } catch (Throwable ignored) {
            // not mounted / not visible in this mount namespace
        }
        String type = fsType(path, mounts);
        if (!type.isEmpty()) vb.setFsType(type);
        return vb;
    }

    /** /proc/self/mounts as {mount point, fs type}; empty when unreadable. */
    private static List<String[]> mounts() {
        List<String[]> out = new ArrayList<>();
        try (BufferedReader r = new BufferedReader(new FileReader("/proc/self/mounts"))) {
            String line;
            while ((line = r.readLine()) != null) {
                String[] f = line.split(" ");
                if (f.length >= 3) out.add(new String[]{f[1].replace("\\040", " "), f[2]});
            }
        } catch (Throwable ignored) {
            // fs_type stays empty
        }
        return out;
    }

    /** The fs type of the longest mount point containing {@code path} (last mount wins on ties). */
    private static String fsType(String path, List<String[]> mounts) {
        String best = "";
        int bestLen = -1;
        for (String[] m : mounts) {
            String mp = m[0];
            boolean inside = path.equals(mp) || mp.equals("/") || path.startsWith(mp.endsWith("/") ? mp : mp + "/");
            if (inside && mp.length() >= bestLen) {
                best = m[1];
                bestLen = mp.length();
            }
        }
        return best;
    }

    // ---- network

    NetworkInfo network() throws Exception {
        NetworkInfo.Builder b = NetworkInfo.newBuilder().setActiveTransport("none");
        boolean any = false;
        WifiInfo transportWifi = null;
        try {
            ConnectivityManager cm = (ConnectivityManager) ctx.getSystemService(Context.CONNECTIVITY_SERVICE);
            Network active = cm.getActiveNetwork();
            any = true;
            if (active != null) {
                NetworkCapabilities caps = null;
                try {
                    caps = cm.getNetworkCapabilities(active);
                } catch (Throwable t) {
                    log("network: getNetworkCapabilities failed: " + Hidden.why(t));
                }
                if (caps != null) {
                    final NetworkCapabilities c = caps;
                    b.setActiveTransport(DiagMap.transport(c::hasTransport));
                    b.setValidated(c.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED));
                    b.setMetered(!c.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED));
                    try {
                        if (Build.VERSION.SDK_INT >= 29 && c.getTransportInfo() instanceof WifiInfo) {
                            transportWifi = (WifiInfo) c.getTransportInfo();
                        }
                    } catch (Throwable ignored) {
                        // optional
                    }
                }
                try {
                    LinkProperties lp = cm.getLinkProperties(active);
                    if (lp != null) {
                        for (InetAddress a : lp.getDnsServers()) b.addDnsServers(DiagMap.cidr(a.getHostAddress(), -1));
                    }
                } catch (Throwable t) {
                    log("network: getLinkProperties failed: " + Hidden.why(t));
                }
            }
        } catch (Throwable t) {
            log("network: ConnectivityManager failed: " + Hidden.why(t));
        }

        any |= wifi(b, transportWifi);
        any |= cellular(b);
        any |= interfaces(b);
        if (!any) throw new HelperException(ErrorCode.INTERNAL, "", "no network API answered");
        return b.build();
    }

    private boolean wifi(NetworkInfo.Builder b, WifiInfo fromCaps) {
        WifiInfo wi = null;
        // IWifiManager directly, attributed to "root" (uid 0): the only call that returns the SSID
        // unredacted to app_process (see Hidden.wifiConnectionInfo).
        try {
            Object o = Hidden.wifiConnectionInfo();
            if (o instanceof WifiInfo) wi = (WifiInfo) o;
        } catch (Throwable t) {
            log("network: IWifiManager.getConnectionInfo (as " + Hidden.callingPackage() + ") failed: " + Hidden.why(t));
        }
        if (wi == null) {
            try {
                WifiManager wm = (WifiManager) ctx.getSystemService(Context.WIFI_SERVICE);
                if (wm != null) wi = wm.getConnectionInfo();
            } catch (Throwable t) {
                log("network: WifiManager.getConnectionInfo failed: " + Hidden.why(t));
            }
        }
        if (fromCaps != null && (wi == null || wi.getNetworkId() == -1)) wi = fromCaps;
        if (wi == null) return false;
        if (DiagMap.ssid(wi.getSSID()).isEmpty() && fromCaps != null && !DiagMap.ssid(fromCaps.getSSID()).isEmpty()) wi = fromCaps;
        try {
            // "<unknown ssid>" when the framework redacts it (no location access): reported as ""
            b.setWifiSsid(DiagMap.ssid(wi.getSSID()));
        } catch (Throwable ignored) {
            // optional
        }
        try {
            int rssi = wi.getRssi();
            if (rssi > -127 && rssi < 0) b.setWifiRssiDbm(rssi);
        } catch (Throwable ignored) {
            // optional
        }
        try {
            int mbps = wi.getLinkSpeed();
            if (mbps > 0) b.setWifiLinkMbps(mbps);
        } catch (Throwable ignored) {
            // optional
        }
        return true;
    }

    private boolean cellular(NetworkInfo.Builder b) {
        TelephonyManager tm;
        try {
            tm = (TelephonyManager) ctx.getSystemService(Context.TELEPHONY_SERVICE);
        } catch (Throwable t) {
            return false;
        }
        if (tm == null) return false;
        boolean any = false;
        try {
            String op = tm.getNetworkOperatorName();
            if (op != null) {
                b.setCellularOperator(op);
                any = true;
            }
        } catch (Throwable t) {
            log("network: getNetworkOperatorName failed: " + Hidden.why(t));
        }
        try {
            int type = tm.getDataNetworkType();
            b.setCellularNetworkType(DiagMap.networkType(type));
            any = true;
        } catch (Throwable t) {
            try {
                b.setCellularNetworkType(DiagMap.networkType(tm.getNetworkType()));
                any = true;
            } catch (Throwable t2) {
                log("network: data network type unavailable: " + Hidden.why(t));
            }
        }
        return any;
    }

    private static boolean interfaces(NetworkInfo.Builder b) {
        List<NetInterface> out = new ArrayList<>();
        try {
            Enumeration<NetworkInterface> e = NetworkInterface.getNetworkInterfaces();
            if (e == null) return false;
            for (NetworkInterface ni : Collections.list(e)) {
                NetInterface.Builder o = NetInterface.newBuilder().setName(ni.getName());
                try {
                    o.setUp(ni.isUp());
                } catch (Throwable ignored) {
                    // optional
                }
                try {
                    int mtu = ni.getMTU();
                    if (mtu > 0) o.setMtu(mtu);
                } catch (Throwable ignored) {
                    // optional
                }
                try {
                    byte[] mac = ni.getHardwareAddress();
                    if (mac != null && mac.length > 0) o.setMac(mac(mac));
                } catch (Throwable ignored) {
                    // optional
                }
                try {
                    for (InterfaceAddress a : ni.getInterfaceAddresses()) {
                        if (a.getAddress() == null) continue;
                        o.addAddresses(DiagMap.cidr(a.getAddress().getHostAddress(), a.getNetworkPrefixLength()));
                    }
                } catch (Throwable ignored) {
                    // optional
                }
                long[] rxtx = traffic(ni.getName());
                if (rxtx[0] > 0) o.setRxBytes(rxtx[0]);
                if (rxtx[1] > 0) o.setTxBytes(rxtx[1]);
                out.add(o.build());
            }
        } catch (Throwable t) {
            log("network: NetworkInterface.getNetworkInterfaces failed: " + Hidden.why(t));
            return false;
        }
        Collections.sort(out, (x, y) -> x.getName().compareTo(y.getName()));
        b.addAllInterfaces(out);
        return !out.isEmpty();
    }

    /** TrafficStats.getRxBytes(String) / getTxBytes(String): system API, via reflection. */
    private static long[] traffic(String iface) {
        long[] r = {0, 0};
        try {
            Class<?> ts = Class.forName("android.net.TrafficStats");
            r[0] = (Long) ts.getMethod("getRxBytes", String.class).invoke(null, iface);
            r[1] = (Long) ts.getMethod("getTxBytes", String.class).invoke(null, iface);
        } catch (Throwable ignored) {
            // unavailable on this release: left 0
        }
        // Newer releases answer 0 (or UNSUPPORTED, -1) for other apps' callers: read the kernel's
        // counters instead, sysfs first, then /proc/net/dev.
        if (r[0] <= 0 && r[1] <= 0) {
            long rx = sysfsLong("/sys/class/net/" + iface + "/statistics/rx_bytes");
            long tx = sysfsLong("/sys/class/net/" + iface + "/statistics/tx_bytes");
            if (rx < 0 && tx < 0) {
                long[] d = procNetDev(iface);
                rx = d[0];
                tx = d[1];
            }
            r[0] = Math.max(rx, 0);
            r[1] = Math.max(tx, 0);
        }
        return r;
    }

    private static long sysfsLong(String path) {
        if (path.contains("..")) return -1;
        try (BufferedReader r = new BufferedReader(new FileReader(path))) {
            String l = r.readLine();
            return l == null ? -1 : Long.parseLong(l.trim());
        } catch (Throwable t) {
            return -1;
        }
    }

    /** rx and tx bytes of one interface from /proc/net/dev ("  wlan0: rx_bytes packets ... tx_bytes ..."). */
    static long[] procNetDev(String iface) {
        long[] r = {-1, -1};
        try (BufferedReader in = new BufferedReader(new FileReader("/proc/net/dev"))) {
            String l;
            while ((l = in.readLine()) != null) {
                int c = l.indexOf(':');
                if (c < 0 || !l.substring(0, c).trim().equals(iface)) continue;
                String[] f = l.substring(c + 1).trim().split("\\s+");
                if (f.length >= 9) {
                    r[0] = Long.parseLong(f[0]);
                    r[1] = Long.parseLong(f[8]);
                }
                break;
            }
        } catch (Throwable ignored) {
            // left -1
        }
        return r;
    }

    private static String mac(byte[] m) {
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < m.length; i++) {
            if (i > 0) sb.append(':');
            sb.append(String.format("%02x", m[i] & 0xff));
        }
        return sb.toString();
    }
}
