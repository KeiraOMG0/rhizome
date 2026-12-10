package dev.rhizome.shizuku;

import android.app.ActivityManager;
import android.content.Context;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.ProviderInfo;
import android.os.Binder;
import android.os.Build;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Looper;
import android.os.Process;

import java.io.FileInputStream;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

import dev.rhizome.shizuku.core.Codes;

/**
 * Hidden framework APIs, all through reflection (compiled against the public android.jar;
 * app_process processes have no hidden-API restrictions, the same approach as the framework
 * helper and scrcpy). Signatures checked against AOSP 10-16.
 */
final class Hidden {
    private Hidden() {}

    static final int PER_USER_RANGE = 100000;
    static final int FIRST_APPLICATION_UID = 10000;

    @SuppressWarnings("deprecation") // prepareMainLooper: still how a non-app process gets a main looper
    static Context systemContext() throws Exception {
        if (Looper.getMainLooper() == null) Looper.prepareMainLooper();
        Class<?> at = Class.forName("android.app.ActivityThread");
        Constructor<?> ctor = at.getDeclaredConstructor();
        ctor.setAccessible(true);
        Object thread = ctor.newInstance();
        Field current = at.getDeclaredField("sCurrentActivityThread");
        current.setAccessible(true);
        current.set(null, thread);
        Method getSystemContext = at.getDeclaredMethod("getSystemContext");
        getSystemContext.setAccessible(true);
        return (Context) getSystemContext.invoke(thread);
    }

    static Object activityManager() throws Exception {
        Method m = ActivityManager.class.getDeclaredMethod("getService");
        m.setAccessible(true);
        return m.invoke(null);
    }

    /** Package name matching our uid for binder calls that check it (see helper Hidden.callingPackage). */
    static String callingPackage() {
        int uid = Process.myUid();
        return uid == 0 ? "root" : uid == 2000 ? "com.android.shell" : "android";
    }

    static boolean isApp(int uid) {
        return uid % PER_USER_RANGE >= FIRST_APPLICATION_UID;
    }

    static String seLinuxContext() {
        try (FileInputStream in = new FileInputStream("/proc/self/attr/current")) {
            byte[] b = new byte[256];
            int n = in.read(b);
            String s = n > 0 ? new String(b, 0, n, StandardCharsets.UTF_8) : "";
            int nul = s.indexOf('\0');
            return (nul >= 0 ? s.substring(0, nul) : s).trim();
        } catch (Exception e) {
            return "";
        }
    }

    static String getSystemProperty(String name, String def) throws Exception {
        Class<?> sp = Class.forName("android.os.SystemProperties");
        return (String) sp.getMethod("get", String.class, String.class).invoke(null, name, def);
    }

    static void setSystemProperty(String name, String value) throws Exception {
        Class<?> sp = Class.forName("android.os.SystemProperties");
        try {
            sp.getMethod("set", String.class, String.class).invoke(null, name, value);
        } catch (java.lang.reflect.InvocationTargetException e) {
            Throwable c = e.getCause();
            if (c instanceof RuntimeException) throw (RuntimeException) c;
            throw e;
        }
    }

    /** IActivityManager.checkPermission(permission, pid, uid) for this process's uid. */
    static int checkPermission(String permission) throws Exception {
        Object am = activityManager();
        Method m = am.getClass().getMethod("checkPermission", String.class, int.class, int.class);
        return (Integer) m.invoke(am, permission, Process.myPid(), Process.myUid());
    }

    static void forceStop(String pkg, int userId) {
        try {
            Object am = activityManager();
            Method m = am.getClass().getMethod("forceStopPackage", String.class, int.class);
            m.invoke(am, pkg, userId);
        } catch (Throwable t) {
            System.err.println("shizuku: force-stop " + pkg + " failed: " + t);
        }
    }

    /** Uids with a running app process. */
    static List<Integer> runningUids() {
        List<Integer> out = new ArrayList<>();
        try {
            Object am = activityManager();
            @SuppressWarnings("unchecked")
            List<ActivityManager.RunningAppProcessInfo> l = (List<ActivityManager.RunningAppProcessInfo>) am.getClass().getMethod("getRunningAppProcesses").invoke(am);
            if (l != null) for (ActivityManager.RunningAppProcessInfo p : l) if (!out.contains(p.uid)) out.add(p.uid);
        } catch (Throwable t) {
            System.err.println("shizuku: getRunningAppProcesses failed: " + t);
        }
        return out;
    }

    /** Whether {@code pkg} is a Shizuku API client: it requests the client permission or declares
     *  the {@code <pkg>.shizuku} provider (rikka.shizuku.ShizukuProvider). Installed for user 0.
     *  {perm, provider, shizukuManager}: the Shizuku app itself also declares that provider, but
     *  it is a server's manager, never a client (docs/SHIZUKU.md "Coexistence"). */
    @SuppressWarnings("deprecation") // getPackageInfo(String, int): the long-flags overload is API 33+
    static boolean[] clientKind(PackageManager pm, String pkg) {
        boolean perm = false, provider = false, manager = false;
        try {
            PackageInfo pi = pm.getPackageInfo(pkg, PackageManager.GET_PERMISSIONS | PackageManager.GET_PROVIDERS);
            if (pi.requestedPermissions != null) for (String p : pi.requestedPermissions) if (Codes.CLIENT_PERMISSION.equals(p)) perm = true;
            if (pi.providers != null) for (ProviderInfo p : pi.providers) if ((pkg + Codes.PROVIDER_SUFFIX).equals(p.authority)) provider = true;
            manager = Codes.isShizukuManager(pkg, pi.requestedPermissions);
        } catch (Throwable ignored) {
            // not installed for this user
        }
        return new boolean[] {perm && !manager, provider && !manager, manager};
    }

    /**
     * Hands {@code binder} to the app's ShizukuProvider: {@code call("sendBinder")} with the binder
     * in a BinderContainer extra, like the upstream server's BinderSender. Starts the app's
     * process if needed (the provider lives in it).
     */
    static void sendBinder(String pkg, int userId, IBinder binder) throws Exception {
        Bundle extras = new Bundle();
        extras.putParcelable(Codes.EXTRA_BINDER, new moe.shizuku.api.BinderContainer(binder));
        callAppProvider(pkg + Codes.PROVIDER_SUFFIX, userId, Codes.PROVIDER_METHOD_SEND_BINDER, extras);
    }

    /**
     * The Shizuku binder that the process behind a ShizukuProvider holds now
     * ({@code call("getBinder")}, which the provider answers for callers holding
     * INTERACT_ACROSS_USERS_FULL, as root and shell do), or null.
     */
    @SuppressWarnings("deprecation") // getParcelable(String): the typed overload is API 33+
    static IBinder providerBinder(String pkg, int userId) throws Exception {
        Bundle reply = callAppProvider(pkg + Codes.PROVIDER_SUFFIX, userId, Codes.PROVIDER_METHOD_GET_BINDER, new Bundle());
        if (reply == null) return null;
        reply.setClassLoader(moe.shizuku.api.BinderContainer.class.getClassLoader());
        moe.shizuku.api.BinderContainer c = reply.getParcelable(Codes.EXTRA_BINDER);
        return c == null || c.binder == null || !c.binder.pingBinder() ? null : c.binder;
    }

    /**
     * {@code IContentProvider.call(method, extras)} on an app's provider, by authority, through
     * IActivityManager.getContentProviderExternal (starts the app's process if needed).
     */
    static Bundle callAppProvider(String authority, int userId, String method, Bundle extras) throws Exception {
        Object am = activityManager();
        IBinder token = new Binder();
        Method get = null;
        for (Method m : am.getClass().getMethods()) {
            if (m.getName().equals("getContentProviderExternal")) get = m;
        }
        if (get == null) throw new NoSuchMethodException("IActivityManager.getContentProviderExternal");
        get.setAccessible(true);
        Object holder;
        if (get.getParameterTypes().length == 4) holder = get.invoke(am, authority, userId, token, "rhizome-shizuku");
        else holder = get.invoke(am, authority, userId, token);
        if (holder == null) throw new IllegalStateException("provider " + authority + " not found");
        try {
            Field pf = holder.getClass().getDeclaredField("provider");
            pf.setAccessible(true);
            Object provider = pf.get(holder);
            if (provider == null) throw new IllegalStateException("provider " + authority + " has no binder");
            return callProvider(provider, authority, method, extras);
        } finally {
            try {
                for (Method m : am.getClass().getMethods()) {
                    if (m.getName().equals("removeContentProviderExternalAsUser") && m.getParameterTypes().length == 3) {
                        m.invoke(am, authority, token, userId);
                        break;
                    }
                    if (m.getName().equals("removeContentProviderExternal") && m.getParameterTypes().length == 2) {
                        m.invoke(am, authority, token);
                        break;
                    }
                }
            } catch (Throwable ignored) {
                // dropped when this process exits anyway
            }
        }
    }

    /**
     * IContentProvider.call across releases (31+: AttributionSource; 30: pkg, featureId; 29: pkg).
     * Picks the newest signature present: Android 16 also keeps a deprecated 4-argument default
     * method that sends the authority "unknown", which providers refuse, so the first match is
     * not good enough.
     */
    private static Bundle callProvider(Object provider, String authority, String method, Bundle extras) throws Exception {
        String pkg = callingPackage();
        Method attribution = null, six = null, five = null, four = null;
        for (Method m : provider.getClass().getMethods()) {
            if (!m.getName().equals("call") || m.getReturnType() != Bundle.class) continue;
            Class<?>[] t = m.getParameterTypes();
            if (t.length == 5 && t[0].getName().equals("android.content.AttributionSource")) attribution = m;
            else if (t.length == 6 && t[0] == String.class) six = m;
            else if (t.length == 5 && t[0] == String.class) five = m;
            else if (t.length == 4 && t[0] == String.class) four = m;
        }
        if (attribution != null && Build.VERSION.SDK_INT >= 31) {
            attribution.setAccessible(true);
            Object source = new android.content.AttributionSource.Builder(Process.myUid()).setPackageName(pkg).build();
            return (Bundle) attribution.invoke(provider, source, authority, method, null, extras);
        }
        if (six != null) {
            six.setAccessible(true);
            return (Bundle) six.invoke(provider, pkg, null, authority, method, null, extras);
        }
        if (five != null) {
            five.setAccessible(true);
            return (Bundle) five.invoke(provider, pkg, authority, method, null, extras);
        }
        if (four != null) {
            four.setAccessible(true);
            return (Bundle) four.invoke(provider, pkg, method, null, extras);
        }
        throw new NoSuchMethodException("IContentProvider.call");
    }

    /**
     * Whether Sui runs: its bridge in system_server answers ACTION_GET_BINDER on the "activity"
     * service with a binder (the same probe the Shizuku API's Sui.init makes). Without Sui the
     * activity service does not know the code and the transaction returns false.
     */
    static boolean suiActive() {
        android.os.Parcel d = android.os.Parcel.obtain(), r = android.os.Parcel.obtain();
        try {
            Class<?> sm = Class.forName("android.os.ServiceManager");
            IBinder am = (IBinder) sm.getMethod("getService", String.class).invoke(null, "activity");
            if (am == null) return false;
            d.writeInterfaceToken(Codes.SUI_BRIDGE_DESCRIPTOR);
            d.writeInt(Codes.SUI_ACTION_GET_BINDER);
            if (!am.transact(Codes.SUI_BRIDGE_CODE, d, r, 0)) return false;
            r.readException();
            return r.readStrongBinder() != null;
        } catch (Throwable t) {
            return false;
        } finally {
            d.recycle();
            r.recycle();
        }
    }

    /** Context.createPackageContextAsUser(pkg, INCLUDE_CODE | IGNORE_SECURITY, user) (hidden API). */
    static Context packageContext(Context system, String pkg, int userId) throws Exception {
        Method m = Context.class.getMethod("createPackageContextAsUser", String.class, int.class, android.os.UserHandle.class);
        Object user = android.os.UserHandle.class.getMethod("of", int.class).invoke(null, userId);
        return (Context) m.invoke(system, pkg, Context.CONTEXT_INCLUDE_CODE | Context.CONTEXT_IGNORE_SECURITY, user);
    }

    /** Observer of app uids becoming active / gone. */
    interface UidListener {
        void onUidActive(int uid);

        void onUidGone(int uid);
    }

    private static final String UID_OBSERVER = "android.app.IUidObserver";
    private static final int UID_OBSERVER_GONE = 1 << 1;
    private static final int UID_OBSERVER_ACTIVE = 1 << 3;

    /**
     * IActivityManager.registerUidObserver(observer, GONE | ACTIVE, PROCESS_STATE_UNKNOWN,
     * callingPackage). The observer is a plain Binder answering the oneway IUidObserver calls
     * (onUidGone = 1, onUidActive = 2: first two methods in every release; both start with the
     * uid), wrapped in a java.lang.reflect.Proxy of the hidden interface whose asBinder() returns
     * it. Needs INTERACT_ACROSS_USERS_FULL or usage-stats access: root and shell have it.
     */
    static void registerUidObserver(UidListener l) throws Exception {
        final Binder raw = new Binder() {
            @Override
            protected boolean onTransact(int code, android.os.Parcel data, android.os.Parcel reply, int flags) {
                if (code == 1 || code == 2) {
                    try {
                        data.enforceInterface(UID_OBSERVER);
                        int uid = data.readInt();
                        if (code == 1) l.onUidGone(uid);
                        else l.onUidActive(uid);
                    } catch (Throwable t) {
                        System.err.println("shizuku: uid observer: " + t);
                    }
                    return true;
                }
                if (code >= FIRST_CALL_TRANSACTION && code <= LAST_CALL_TRANSACTION) return true; // other oneway events
                try {
                    return super.onTransact(code, data, reply, flags);
                } catch (Exception e) {
                    return false;
                }
            }
        };
        raw.attachInterface(null, UID_OBSERVER);
        Class<?> iface = Class.forName(UID_OBSERVER);
        Object observer = Proxy.newProxyInstance(iface.getClassLoader(), new Class<?>[] {iface}, (proxy, method, args) -> {
            switch (method.getName()) {
                case "asBinder": return raw;
                case "hashCode": return System.identityHashCode(proxy);
                case "equals": return proxy == args[0];
                case "toString": return "RhizomeUidObserver";
                default: return null;
            }
        });
        Object am = activityManager();
        for (Method m : am.getClass().getMethods()) {
            Class<?>[] t = m.getParameterTypes();
            if (m.getName().equals("registerUidObserver") && t.length == 4 && t[0] == iface) {
                m.invoke(am, observer, UID_OBSERVER_GONE | UID_OBSERVER_ACTIVE, -1, callingPackage());
                return;
            }
        }
        throw new NoSuchMethodException("IActivityManager.registerUidObserver(IUidObserver, int, int, String)");
    }
}
