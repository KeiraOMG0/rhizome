package dev.rhizome.helper;

import android.app.ActivityManager;
import android.app.usage.StorageStats;
import android.app.usage.StorageStatsManager;
import android.content.Context;
import android.content.Intent;
import android.content.IntentSender;
import android.content.pm.ApplicationInfo;
import android.content.pm.InstallSourceInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.content.pm.SigningInfo;
import android.content.pm.VersionedPackage;
import android.os.UserHandle;
import android.os.storage.StorageManager;

import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.lang.reflect.Method;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

import dev.rhizome.helper.Main.HelperException;
import dev.rhizome.proto.Protocol.AppDetail;
import dev.rhizome.proto.Protocol.AppInstallRequest;
import dev.rhizome.proto.Protocol.AppList;
import dev.rhizome.proto.Protocol.AppOpResult;
import dev.rhizome.proto.Protocol.AppPermission;
import dev.rhizome.proto.Protocol.AppPermissionSetRequest;
import dev.rhizome.proto.Protocol.AppStorage;
import dev.rhizome.proto.Protocol.BackupInstallRequest;
import dev.rhizome.proto.Protocol.AppSummary;
import dev.rhizome.proto.Protocol.AppUninstallRequest;
import dev.rhizome.proto.Protocol.AppsListRequest;
import dev.rhizome.proto.Protocol.ErrorCode;

/**
 * apps.* operations on PackageManager / PackageInstaller. One instance per Android user: the
 * user's Context (createContextAsUser) makes ApplicationPackageManager, PackageInstaller and
 * ActivityManager.forceStopPackage act for that user (they pass Context.getUserId()).
 */
@SuppressWarnings("deprecation") // int-flag overloads: still supported, and needed for API 29-32
final class Packages {
    private static final long RESULT_TIMEOUT_S = 300;
    private final Context ctx;
    private final PackageManager pm;

    private final java.util.Map<Integer, Packages> users = new java.util.HashMap<>();
    private final int user;

    Packages(Context ctx) {
        this(ctx, 0);
    }

    private Packages(Context ctx, int user) {
        this.ctx = ctx;
        this.pm = ctx.getPackageManager();
        this.user = user;
    }

    /** UserHandle for an Android user id (UserHandle.of is not in the public stubs; uid = user * 100000). */
    static UserHandle handle(int userId) {
        return UserHandle.getUserHandleForUid(userId * 100000);
    }

    Context context() {
        return ctx;
    }

    /** The instance for Android user {@code userId} (0 = this one). */
    synchronized Packages forUser(int userId) throws Exception {
        if (userId == user) return this;
        if (userId < 0 || userId > 21474) throw new HelperException(ErrorCode.INVALID_REQUEST, String.valueOf(userId), "invalid Android user id");
        Packages p = users.get(userId);
        if (p == null) {
            p = new Packages(userContext(ctx, userId), userId);
            users.put(userId, p);
        }
        return p;
    }

    private static Context userContext(Context base, int userId) throws Exception {
        UserHandle h = handle(userId);
        try {
            // API 30+ (@SystemApi): createContextAsUser(UserHandle, int)
            return (Context) Context.class.getMethod("createContextAsUser", UserHandle.class, int.class).invoke(base, h, 0);
        } catch (NoSuchMethodException e) {
            // API 29: hidden createPackageContextAsUser(String, int, UserHandle); "android" keeps the system package
            return (Context) Context.class.getMethod("createPackageContextAsUser", String.class, int.class, UserHandle.class).invoke(base, "android", 0, h);
        }
    }

    AppList list(AppsListRequest req) {
        int flags = PackageManager.MATCH_DISABLED_COMPONENTS | PackageManager.MATCH_DISABLED_UNTIL_USED_COMPONENTS;
        List<PackageInfo> all = pm.getInstalledPackages(flags);
        List<AppSummary> out = new ArrayList<>();
        for (PackageInfo pi : all) {
            if (pi.applicationInfo == null) continue;
            if (!req.getIncludeSystem() && isSystem(pi.applicationInfo)) continue;
            out.add(summary(pi));
        }
        Collections.sort(out, (a, b) -> a.getPackage().compareTo(b.getPackage()));
        return AppList.newBuilder().addAllApps(out).build();
    }

    AppDetail info(String pkg) throws Exception {
        PackageInfo pi = packageInfo(pkg, PackageManager.GET_PERMISSIONS | PackageManager.GET_SIGNING_CERTIFICATES);
        ApplicationInfo ai = pi.applicationInfo;
        AppDetail.Builder b = AppDetail.newBuilder()
                .setSummary(summary(pi))
                .setTargetSdk(ai.targetSdkVersion)
                .setMinSdk(ai.minSdkVersion)
                .setDataDir(ai.dataDir == null ? "" : ai.dataDir)
                .setDebuggable((ai.flags & ApplicationInfo.FLAG_DEBUGGABLE) != 0)
                .setEnabledState(enabledState(pm.getApplicationEnabledSetting(pkg)));
        if (ai.sourceDir != null) b.addApkPaths(ai.sourceDir);
        if (ai.splitSourceDirs != null) for (String s : ai.splitSourceDirs) b.addApkPaths(s);
        SigningInfo si = pi.signingInfo;
        if (si != null) {
            Signature[] sigs = si.hasMultipleSigners() ? si.getApkContentsSigners() : si.getSigningCertificateHistory();
            if (sigs != null) {
                // history is oldest-first; report the current cert first
                for (int i = sigs.length - 1; i >= 0; i--) b.addSigningCertSha256(sha256(sigs[i].toByteArray()));
            }
        }
        if (pi.requestedPermissions != null) {
            for (int i = 0; i < pi.requestedPermissions.length; i++) {
                boolean granted = pi.requestedPermissionsFlags != null
                        && (pi.requestedPermissionsFlags[i] & PackageInfo.REQUESTED_PERMISSION_GRANTED) != 0;
                b.addPermissions(AppPermission.newBuilder().setName(pi.requestedPermissions[i]).setGranted(granted));
            }
        }
        return b.build();
    }

    AppOpResult setEnabled(String pkg, boolean enable) throws Exception {
        PackageInfo pi = packageInfo(pkg, 0);
        refuseProtected(pi, enable ? "enable" : "disable");
        // Same states the Settings app and `pm enable` / `pm disable-user` use; fully reversible.
        int state = enable ? PackageManager.COMPONENT_ENABLED_STATE_ENABLED : PackageManager.COMPONENT_ENABLED_STATE_DISABLED_USER;
        pm.setApplicationEnabledSetting(pkg, state, 0);
        int now = pm.getApplicationEnabledSetting(pkg);
        if (now != state) {
            throw new HelperException(ErrorCode.INTERNAL, pkg, "state is " + enabledState(now) + " after the change");
        }
        return AppOpResult.newBuilder().setPackage(pkg).setMessage(enable ? "enabled" : "disabled").build();
    }

    AppOpResult install(AppInstallRequest req) throws Exception {
        File apk = new File(req.getPath());
        try {
            if (!apk.isFile()) throw new HelperException(ErrorCode.NOT_FOUND, req.getPath(), "no such file on the device");
            PackageInstaller installer = pm.getPackageInstaller();
            PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
            params.setSize(apk.length());
            // Update in place like `adb install -r`: hidden SessionParams.installFlags |=
            // PackageManager.INSTALL_REPLACE_EXISTING (0x2), which `pm install` also sets.
            addInstallFlags(params, 0x2);
            if (req.getAllowDowngrade()) callHidden(params, "setRequestDowngrade", true);
            int id = installer.createSession(params);
            try (PackageInstaller.Session s = installer.openSession(id)) {
                try (InputStream in = new FileInputStream(apk); OutputStream os = s.openWrite("base.apk", 0, apk.length())) {
                    byte[] buf = new byte[1 << 16];
                    int n;
                    while ((n = in.read(buf)) > 0) os.write(buf, 0, n);
                    s.fsync(os);
                }
                Result r = new Result();
                s.commit(r.sender());
                return r.await("apps.install", req.getPath());
            } catch (Exception e) {
                try {
                    installer.abandonSession(id);
                } catch (Exception ignored) {
                }
                throw e;
            }
        } finally {
            if (req.getDeleteAfter()) {
                //noinspection ResultOfMethodCallIgnored
                apk.delete();
            }
        }
    }

    /**
     * backup.install (internal: only the daemon's restore sends it): one MODE_FULL_INSTALL session
     * holding base.apk and every split, named after the files. setAppPackageName makes
     * PackageManager reject APKs of another package. The daemon deletes the staged files.
     */
    AppOpResult installApks(BackupInstallRequest req) throws Exception {
        if (req.getApkPathsCount() == 0) throw new HelperException(ErrorCode.INVALID_REQUEST, req.getPackage(), "no APKs");
        long total = 0;
        List<File> files = new ArrayList<>();
        for (String p : req.getApkPathsList()) {
            File f = new File(p);
            if (!f.isFile()) throw new HelperException(ErrorCode.NOT_FOUND, p, "no such file on the device");
            files.add(f);
            total += f.length();
        }
        PackageInstaller installer = pm.getPackageInstaller();
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setSize(total);
        params.setAppPackageName(req.getPackage());
        addInstallFlags(params, 0x2); // INSTALL_REPLACE_EXISTING, as in install()
        if (req.getAllowDowngrade()) callHidden(params, "setRequestDowngrade", true);
        int id = installer.createSession(params);
        try (PackageInstaller.Session s = installer.openSession(id)) {
            byte[] buf = new byte[1 << 16];
            for (File f : files) {
                try (InputStream in = new FileInputStream(f); OutputStream os = s.openWrite(f.getName(), 0, f.length())) {
                    int n;
                    while ((n = in.read(buf)) > 0) os.write(buf, 0, n);
                    s.fsync(os);
                }
            }
            Result r = new Result();
            s.commit(r.sender());
            return r.await("backup.install", req.getPackage());
        } catch (Exception e) {
            try {
                installer.abandonSession(id);
            } catch (Exception ignored) {
            }
            throw e;
        }
    }

    AppOpResult uninstall(AppUninstallRequest req) throws Exception {
        String pkg = req.getPackage();
        PackageInfo pi = packageInfo(pkg, 0);
        refuseProtected(pi, "uninstall");
        PackageInstaller installer = pm.getPackageInstaller();
        Result r = new Result();
        if (req.getKeepData()) {
            // @SystemApi uninstall(VersionedPackage, int flags, IntentSender); DELETE_KEEP_DATA = 0x1
            Method m = PackageInstaller.class.getMethod("uninstall", VersionedPackage.class, int.class, IntentSender.class);
            m.invoke(installer, new VersionedPackage(pkg, PackageManager.VERSION_CODE_HIGHEST), 0x1, r.sender());
        } else {
            installer.uninstall(pkg, r.sender());
        }
        return r.await("apps.uninstall", pkg);
    }

    AppOpResult setPermission(AppPermissionSetRequest req) throws Exception {
        String pkg = req.getPackage();
        String perm = req.getPermission();
        PackageInfo pi = packageInfo(pkg, PackageManager.GET_PERMISSIONS);
        refuseProtected(pi, "change permissions of");
        boolean requested = false;
        if (pi.requestedPermissions != null) for (String r : pi.requestedPermissions) requested |= r.equals(perm);
        if (!requested) throw new HelperException(ErrorCode.INVALID_REQUEST, pkg, perm + " is not requested by this app");
        // @SystemApi PackageManager.grantRuntimePermission / revokeRuntimePermission(String, String, UserHandle)
        String name = req.getGrant() ? "grantRuntimePermission" : "revokeRuntimePermission";
        Method m = PackageManager.class.getMethod(name, String.class, String.class, UserHandle.class);
        try {
            m.invoke(pm, pkg, perm, handle(user));
        } catch (java.lang.reflect.InvocationTargetException e) {
            Throwable c = e.getCause();
            if (c instanceof IllegalArgumentException || c instanceof SecurityException) {
                // e.g. not a runtime (dangerous) permission, or a fixed/policy permission
                throw new HelperException(ErrorCode.INVALID_REQUEST, pkg, c.getMessage());
            }
            throw e;
        }
        boolean now = pm.checkPermission(perm, pkg) == PackageManager.PERMISSION_GRANTED;
        if (now != req.getGrant()) {
            throw new HelperException(ErrorCode.INTERNAL, pkg, perm + " is still " + (now ? "granted" : "denied") + " after the change");
        }
        return AppOpResult.newBuilder().setPackage(pkg).setMessage((req.getGrant() ? "granted " : "revoked ") + perm).build();
    }

    AppStorage storage(String pkg) throws Exception {
        packageInfo(pkg, 0);
        StorageStatsManager ssm = ctx.getSystemService(StorageStatsManager.class);
        if (ssm == null) throw new HelperException(ErrorCode.CAPABILITY_UNAVAILABLE, pkg, "StorageStatsManager is not available");
        StorageStats st = ssm.queryStatsForPackage(StorageManager.UUID_DEFAULT, pkg, handle(user));
        AppStorage.Builder b = AppStorage.newBuilder()
                .setPackage(pkg)
                .setAppBytes(st.getAppBytes())
                .setDataBytes(st.getDataBytes())
                .setCacheBytes(st.getCacheBytes());
        if (android.os.Build.VERSION.SDK_INT >= 31) b.setExternalCacheBytes(st.getExternalCacheBytes());
        return b.build();
    }

    AppOpResult forceStop(String pkg) throws Exception {
        PackageInfo pi = packageInfo(pkg, 0);
        refuseProtected(pi, "force-stop");
        ActivityManager am = ctx.getSystemService(ActivityManager.class);
        // hidden ActivityManager.forceStopPackage(String), what Settings > Force stop uses; it stops
        // the package for this instance's user (forceStopPackageAsUser(pkg, ctx.getUserId()))
        ActivityManager.class.getMethod("forceStopPackage", String.class).invoke(am, pkg);
        return AppOpResult.newBuilder().setPackage(pkg).setMessage("force-stopped").build();
    }

    // ---- helpers

    private PackageInfo packageInfo(String pkg, int flags) throws HelperException {
        try {
            return pm.getPackageInfo(pkg, flags | PackageManager.MATCH_DISABLED_COMPONENTS | PackageManager.MATCH_DISABLED_UNTIL_USED_COMPONENTS);
        } catch (PackageManager.NameNotFoundException e) {
            throw new HelperException(ErrorCode.NOT_FOUND, pkg, user == 0 ? "package is not installed" : "package is not installed for user " + user);
        }
    }

    /** M2 refuses to disable or uninstall preinstalled (system) apps: that can break the OS. */
    private void refuseProtected(PackageInfo pi, String what) throws HelperException {
        if (isSystem(pi.applicationInfo)) {
            throw new HelperException(ErrorCode.PERMISSION_DENIED, pi.packageName,
                    "refusing to " + what + " a system app (not supported in this version; it can break the OS)");
        }
    }

    private static boolean isSystem(ApplicationInfo ai) {
        return (ai.flags & (ApplicationInfo.FLAG_SYSTEM | ApplicationInfo.FLAG_UPDATED_SYSTEM_APP)) != 0;
    }

    private AppSummary summary(PackageInfo pi) {
        ApplicationInfo ai = pi.applicationInfo;
        AppSummary.Builder b = AppSummary.newBuilder()
                .setPackage(pi.packageName)
                .setLabel(label(ai))
                .setVersionName(pi.versionName == null ? "" : pi.versionName)
                .setVersionCode(pi.getLongVersionCode())
                .setUid(ai.uid)
                .setSystem(isSystem(ai))
                .setEnabled(ai.enabled)
                .setFirstInstallMs(pi.firstInstallTime)
                .setLastUpdateMs(pi.lastUpdateTime);
        try {
            InstallSourceInfo src = pm.getInstallSourceInfo(pi.packageName);
            if (src.getInstallingPackageName() != null) b.setInstaller(src.getInstallingPackageName());
        } catch (Exception ignored) {
        }
        return b.build();
    }

    private String label(ApplicationInfo ai) {
        try {
            CharSequence l = pm.getApplicationLabel(ai);
            if (l != null) return l.toString();
        } catch (Exception ignored) {
            // resources of that app could not be loaded; fall back below
        }
        return ai.nonLocalizedLabel != null ? ai.nonLocalizedLabel.toString() : ai.packageName;
    }

    private static String enabledState(int s) {
        switch (s) {
            case PackageManager.COMPONENT_ENABLED_STATE_DEFAULT: return "default";
            case PackageManager.COMPONENT_ENABLED_STATE_ENABLED: return "enabled";
            case PackageManager.COMPONENT_ENABLED_STATE_DISABLED: return "disabled";
            case PackageManager.COMPONENT_ENABLED_STATE_DISABLED_USER: return "disabled_user";
            case PackageManager.COMPONENT_ENABLED_STATE_DISABLED_UNTIL_USED: return "disabled_until_used";
            default: return "unknown(" + s + ")";
        }
    }

    private static String sha256(byte[] b) throws Exception {
        byte[] d = MessageDigest.getInstance("SHA-256").digest(b);
        StringBuilder sb = new StringBuilder();
        for (byte x : d) sb.append(String.format("%02x", x & 0xff));
        return sb.toString();
    }

    private static void addInstallFlags(PackageInstaller.SessionParams params, int flags) throws HelperException {
        try {
            java.lang.reflect.Field f = PackageInstaller.SessionParams.class.getField("installFlags");
            f.setInt(params, f.getInt(params) | flags);
        } catch (Exception e) {
            throw new HelperException(ErrorCode.CAPABILITY_UNAVAILABLE, "installFlags", "cannot set install flags on this Android version: " + e);
        }
    }

    private static void callHidden(Object target, String name, boolean arg) throws HelperException {
        try {
            Method m = target.getClass().getMethod(name, boolean.class);
            m.invoke(target, arg);
        } catch (Exception e) {
            throw new HelperException(ErrorCode.CAPABILITY_UNAVAILABLE, name, "not available on this Android version: " + e);
        }
    }

    /** Collects a PackageInstaller status Intent. */
    private static final class Result {
        private final CountDownLatch done = new CountDownLatch(1);
        private final AtomicReference<Intent> intent = new AtomicReference<>();

        IntentSender sender() throws Exception {
            return Env.intentSender(i -> {
                intent.set(i);
                done.countDown();
            });
        }

        AppOpResult await(String op, String target) throws Exception {
            if (!done.await(RESULT_TIMEOUT_S, TimeUnit.SECONDS)) {
                throw new HelperException(ErrorCode.TIMEOUT, target, "PackageInstaller did not report a result in " + RESULT_TIMEOUT_S + " s");
            }
            Intent i = intent.get();
            if (i == null) throw new HelperException(ErrorCode.INTERNAL, target, "empty PackageInstaller result");
            int status = i.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
            String msg = i.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE);
            String pkg = i.getStringExtra(PackageInstaller.EXTRA_PACKAGE_NAME);
            if (status == PackageInstaller.STATUS_SUCCESS) {
                return AppOpResult.newBuilder().setPackage(pkg == null ? "" : pkg).setMessage(msg == null ? "Success" : msg).build();
            }
            ErrorCode code;
            switch (status) {
                case PackageInstaller.STATUS_FAILURE_BLOCKED:
                case PackageInstaller.STATUS_PENDING_USER_ACTION:
                    code = ErrorCode.PERMISSION_DENIED;
                    break;
                case PackageInstaller.STATUS_FAILURE_INVALID:
                case PackageInstaller.STATUS_FAILURE_INCOMPATIBLE:
                case PackageInstaller.STATUS_FAILURE_CONFLICT:
                    code = ErrorCode.INVALID_REQUEST;
                    break;
                default:
                    code = ErrorCode.INTERNAL;
            }
            throw new HelperException(code, pkg != null ? pkg : target, statusName(status) + (msg == null ? "" : ": " + msg));
        }
    }

    private static String statusName(int s) {
        switch (s) {
            case PackageInstaller.STATUS_FAILURE: return "FAILURE";
            case PackageInstaller.STATUS_FAILURE_BLOCKED: return "FAILURE_BLOCKED";
            case PackageInstaller.STATUS_FAILURE_ABORTED: return "FAILURE_ABORTED";
            case PackageInstaller.STATUS_FAILURE_INVALID: return "FAILURE_INVALID";
            case PackageInstaller.STATUS_FAILURE_CONFLICT: return "FAILURE_CONFLICT";
            case PackageInstaller.STATUS_FAILURE_STORAGE: return "FAILURE_STORAGE";
            case PackageInstaller.STATUS_FAILURE_INCOMPATIBLE: return "FAILURE_INCOMPATIBLE";
            case PackageInstaller.STATUS_PENDING_USER_ACTION: return "PENDING_USER_ACTION";
            default: return "STATUS_" + s;
        }
    }
}
