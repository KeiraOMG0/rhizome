package dev.rhizome.helper;

import android.content.Intent;
import android.content.IntentFilter;
import android.os.Binder;
import android.os.Build;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Process;

import java.lang.reflect.Field;
import java.lang.reflect.Method;

/**
 * Hidden framework APIs used by the diag.* operations, all through reflection (the helper is
 * compiled against the public android.jar). An app_process process has no ProcessRecord in the
 * ActivityManager, so calls that go through the system context's ApplicationThread
 * (Context.registerReceiver, ContentResolver) can be refused with "Unable to find app for
 * caller"; these helpers call IActivityManager directly with a null caller instead (the same
 * approach as scrcpy).
 */
final class Hidden {
    private Hidden() {}

    // ---- ServiceManager

    static String[] listServices() throws Exception {
        Class<?> sm = Class.forName("android.os.ServiceManager");
        return (String[]) sm.getMethod("listServices").invoke(null);
    }

    /** Non-blocking lookup (null when the service is not registered). */
    static IBinder checkService(String name) throws Exception {
        Class<?> sm = Class.forName("android.os.ServiceManager");
        return (IBinder) sm.getMethod("checkService", String.class).invoke(null, name);
    }

    /** {@code <Iface>.Stub.asInterface(ServiceManager.checkService(name))}, or null. */
    static Object service(String name, String iface) throws Exception {
        IBinder b = checkService(name);
        if (b == null) return null;
        return Class.forName(iface + "$Stub").getMethod("asInterface", IBinder.class).invoke(null, b);
    }

    // ---- ActivityManager

    static Object activityManager() throws Exception {
        Class<?> am = Class.forName("android.app.ActivityManager");
        Method m = am.getDeclaredMethod("getService");
        m.setAccessible(true);
        return m.invoke(null);
    }

    /**
     * The current sticky broadcast for {@code action} (e.g. ACTION_BATTERY_CHANGED):
     * IActivityManager.registerReceiver[WithFeature](caller = null, receiver = null, filter, ...).
     * The parameter list changed between releases (29: registerReceiver(7 args), 30:
     * registerReceiverWithFeature(8), 31+: (9) with a receiverId), so arguments are filled by
     * type: the IntentFilter, null for every object, 0 for every int (userId 0 = system user,
     * flags 0; a sticky-only registration needs no exported flag).
     */
    static Intent stickyBroadcast(String action) throws Exception {
        Object am = activityManager();
        Method best = null;
        for (Method m : am.getClass().getMethods()) {
            String n = m.getName();
            if (!n.equals("registerReceiverWithFeature") && !n.equals("registerReceiver")) continue;
            boolean hasFilter = false;
            for (Class<?> p : m.getParameterTypes()) if (p == IntentFilter.class) hasFilter = true;
            if (!hasFilter || m.getReturnType() != Intent.class) continue;
            if (best == null || n.equals("registerReceiverWithFeature")) best = m;
        }
        if (best == null) throw new NoSuchMethodException("IActivityManager.registerReceiver");
        best.setAccessible(true); // the binder proxy class is not public
        IntentFilter filter = new IntentFilter(action);
        Class<?>[] types = best.getParameterTypes();
        Object[] args = new Object[types.length];
        boolean pkgSet = false;
        for (int i = 0; i < types.length; i++) {
            if (types[i] == IntentFilter.class) args[i] = filter;
            else if (types[i] == String.class && !pkgSet) { args[i] = callingPackage(); pkgSet = true; } // callerPackage: matches this uid
            else if (types[i] == int.class) args[i] = 0;
            else if (types[i] == boolean.class) args[i] = false;
            else if (types[i] == long.class) args[i] = 0L;
            else args[i] = null;
        }
        return (Intent) best.invoke(am, args);
    }

    /**
     * A Settings.System value read through the settings provider without an ApplicationThread:
     * IActivityManager.getContentProviderExternal("settings", 0, token, tag), then
     * IContentProvider.call(..., "GET_system", name, null). Read only. Null when unavailable.
     */
    static String systemSetting(String name) throws Exception {
        Object am = activityManager();
        IBinder token = new Binder();
        Method get = null;
        for (Method m : am.getClass().getMethods()) {
            if (m.getName().equals("getContentProviderExternal")) get = m;
        }
        if (get == null) throw new NoSuchMethodException("IActivityManager.getContentProviderExternal");
        get.setAccessible(true);
        Class<?>[] gt = get.getParameterTypes();
        Object holder;
        if (gt.length == 4) { // (String name, int userId, IBinder token, String tag): API 29+
            holder = get.invoke(am, "settings", 0, token, "rhizome-helper");
        } else if (gt.length == 3) { // (String name, int userId, IBinder token): older
            holder = get.invoke(am, "settings", 0, token);
        } else {
            throw new NoSuchMethodException("IActivityManager.getContentProviderExternal/" + gt.length);
        }
        if (holder == null) return null;
        try {
            Field pf = holder.getClass().getDeclaredField("provider");
            pf.setAccessible(true);
            Object provider = pf.get(holder);
            if (provider == null) return null;
            Bundle out = callProvider(provider, "GET_system", name);
            return out == null ? null : out.getString("value");
        } finally {
            try {
                for (Method m : am.getClass().getMethods()) {
                    m.setAccessible(true);
                    if (m.getName().equals("removeContentProviderExternalAsUser") && m.getParameterTypes().length == 3) {
                        m.invoke(am, "settings", token, 0);
                        break;
                    }
                    if (m.getName().equals("removeContentProviderExternal") && m.getParameterTypes().length == 2) {
                        m.invoke(am, "settings", token);
                        break;
                    }
                }
            } catch (Throwable ignored) {
                // the reference is dropped when this process exits anyway
            }
        }
    }

    /**
     * IContentProvider.call across releases:
     * 29: (String callingPkg, String method, String arg, Bundle extras);
     * 30: (String callingPkg, String featureId, String authority, String method, String arg, Bundle extras);
     * 31+: (AttributionSource source, String authority, String method, String arg, Bundle extras).
     */
    private static Bundle callProvider(Object provider, String method, String arg) throws Exception {
        final String pkg = callingPackage();
        for (Method m : provider.getClass().getMethods()) {
            if (!m.getName().equals("call") || m.getReturnType() != Bundle.class) continue;
            Class<?>[] t = m.getParameterTypes();
            m.setAccessible(true);
            if (t.length == 5 && t[0].getName().equals("android.content.AttributionSource") && Build.VERSION.SDK_INT >= 31) {
                Object source = new android.content.AttributionSource.Builder(Process.myUid()).setPackageName(pkg).build();
                return (Bundle) m.invoke(provider, source, "settings", method, arg, null);
            }
            if (t.length == 6 && t[0] == String.class) {
                return (Bundle) m.invoke(provider, pkg, null, "settings", method, arg, null);
            }
            if (t.length == 5 && t[0] == String.class) { // some 30 builds: (pkg, authority, method, arg, extras)
                return (Bundle) m.invoke(provider, pkg, "settings", method, arg, null);
            }
            if (t.length == 4 && t[0] == String.class) {
                return (Bundle) m.invoke(provider, pkg, method, arg, null);
            }
        }
        throw new NoSuchMethodException("IContentProvider.call");
    }

    /**
     * The package name to attribute binder calls to, matching the calling uid the way the
     * platform's own command-line tools do (frameworks/base cmds/content Content.java and
     * SettingsService resolveCallingPackage(): ROOT_UID -> "root", SHELL_UID ->
     * "com.android.shell"). AppOpsManager.checkPackage(uid, pkg), which the settings provider and
     * WifiServiceImpl run on the given package, accepts "root" only for uid 0 and
     * "com.android.shell" only for uid 2000; any other pairing throws SecurityException ("Specified
     * package ... under uid 0 but it is not"), which is why a hard-coded "com.android.shell" failed
     * when the helper runs as root.
     */
    static String callingPackage() {
        return DiagMap.callingPackage(Process.myUid());
    }

    /**
     * IWifiManager.getConnectionInfo(callingPackage[, callingFeatureId]) called directly with the
     * package that matches this uid. WifiServiceImpl un-redacts SSID/BSSID only when
     * enforceCanAccessScanResults passes: checkPackage(uid, pkg), then a bypass for callers with
     * NETWORK_SETTINGS (granted to uid 0). WifiManager from the system context sends "android",
     * which fails checkPackage for uid 0, so the answer came back as "<unknown ssid>".
     */
    static Object wifiConnectionInfo() throws Exception {
        Object wifi = service("wifi", "android.net.wifi.IWifiManager");
        if (wifi == null) return null;
        for (Method m : wifi.getClass().getMethods()) {
            if (!m.getName().equals("getConnectionInfo")) continue;
            Class<?>[] t = m.getParameterTypes();
            Object[] args = new Object[t.length];
            boolean ok = true;
            for (int i = 0; i < t.length; i++) {
                if (t[i] == String.class) args[i] = i == 0 ? callingPackage() : null;
                else ok = false;
            }
            if (!ok) continue;
            m.setAccessible(true);
            return m.invoke(wifi, args);
        }
        throw new NoSuchMethodException("IWifiManager.getConnectionInfo");
    }

    // ---- small reflection helpers

    static Object call(Object target, String method) throws Exception {
        Method m = target.getClass().getMethod(method);
        m.setAccessible(true);
        return m.invoke(target);
    }

    static Object field(Object target, String name) throws Exception {
        Class<?> c = target.getClass();
        while (c != null) {
            try {
                Field f = c.getDeclaredField(name);
                f.setAccessible(true);
                return f.get(target);
            } catch (NoSuchFieldException e) {
                c = c.getSuperclass();
            }
        }
        throw new NoSuchFieldException(name);
    }

    /** Unwraps InvocationTargetException for messages. */
    static String why(Throwable t) {
        if (t instanceof java.lang.reflect.InvocationTargetException && t.getCause() != null) t = t.getCause();
        String m = t.getMessage();
        return t.getClass().getSimpleName() + (m == null ? "" : ": " + m);
    }
}
