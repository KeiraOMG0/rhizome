package dev.adbultimate.manager;

import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.graphics.drawable.Drawable;
import android.os.Handler;
import android.os.Looper;

import java.util.Arrays;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import dev.adbultimate.client.DaemonClient;
import dev.adbultimate.proto.Protocol.GrantDecideRequest;
import dev.adbultimate.proto.Protocol.GrantList;
import dev.adbultimate.proto.Protocol.GrantRevokeRequest;
import dev.adbultimate.proto.Protocol.GrantsListRequest;
import dev.adbultimate.proto.Protocol.HelloResponse;
import dev.adbultimate.proto.Protocol.Request;

/** Manager-side calls to the daemon, run off the main thread with results posted back. */
final class Daemon {
    static final String VERSION = "0.3.0";
    private static final ExecutorService IO = Executors.newSingleThreadExecutor();
    private static final Handler MAIN = new Handler(Looper.getMainLooper());

    interface Call<T> {
        T run(DaemonClient c) throws Exception;
    }

    interface Done<T> {
        void ok(HelloResponse hello, T result);

        void failed(Exception e);
    }

    /** Opens a manager session (asks for grants.manage), runs {@code call}, closes. */
    static <T> void run(Call<T> call, Done<T> done) {
        IO.execute(() -> {
            try (DaemonClient c = DaemonClient.connect("ADB Ultimate manager", VERSION,
                    Arrays.asList("device.read", "grants.manage"), 10_000)) {
                T r = call.run(c);
                HelloResponse h = c.hello();
                MAIN.post(() -> done.ok(h, r));
            } catch (Exception e) {
                MAIN.post(() -> done.failed(e));
            }
        });
    }

    static GrantList list(DaemonClient c) throws Exception {
        return c.call("grants.list", Request.newBuilder().setGrantsList(GrantsListRequest.getDefaultInstance())).getGrantList();
    }

    static GrantList revoke(DaemonClient c, String pkg) throws Exception {
        return c.call("grants.revoke", Request.newBuilder().setGrantRevoke(GrantRevokeRequest.newBuilder().setPackage(pkg))).getGrantList();
    }

    static GrantList decide(DaemonClient c, String pendingId, boolean allow, boolean remember) throws Exception {
        GrantDecideRequest d = GrantDecideRequest.newBuilder().setPendingId(pendingId).setAllow(allow).setRemember(remember).build();
        return c.call("grants.decide", Request.newBuilder().setGrantDecide(d)).getGrantList();
    }

    /** Explains a failure in one line for the UI. */
    static String explain(Exception e) {
        if (e instanceof DaemonClient.DaemonException) {
            DaemonClient.DaemonException d = (DaemonClient.DaemonException) e;
            if ("PERMISSION_DENIED".equals(d.code)) {
                return "The daemon does not trust this app: " + d.reason
                        + "\nIs this the build that matches the installed module?";
            }
            return d.code + ": " + d.reason;
        }
        if (e instanceof java.io.IOException) {
            return "Cannot reach the daemon (" + e.getMessage() + ").\nIs the ADB Ultimate module installed and running?";
        }
        return e.toString();
    }

    static CharSequence label(Context ctx, String pkg) {
        try {
            PackageManager pm = ctx.getPackageManager();
            ApplicationInfo ai = pm.getApplicationInfo(pkg, 0);
            return pm.getApplicationLabel(ai);
        } catch (PackageManager.NameNotFoundException e) {
            return pkg;
        }
    }

    static Drawable icon(Context ctx, String pkg) {
        try {
            return ctx.getPackageManager().getApplicationIcon(pkg);
        } catch (PackageManager.NameNotFoundException e) {
            return ctx.getPackageManager().getDefaultActivityIcon();
        }
    }

    private Daemon() {}
}
